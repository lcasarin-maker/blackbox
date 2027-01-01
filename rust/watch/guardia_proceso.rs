//! `bb-watch guardia-proceso`: port of `bin/bb-guardia-proceso`.
//!
//! It samples nothing itself: it follows `top_rss[0]` of `samples/<today>.jsonl` and escalates
//! warn, SIGTERM, SIGKILL against one process. Its observe mode is `BB_GUARDIA_DRY_RUN=1`.

use crate::host::{self, Host, local_date_and_stamp};
use crate::protected::Protected;
use crate::thermal::{now_epoch_secs, parse_rfc3339_epoch};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::thread;
use std::time::Duration;

const SAMPLE_MAX_AGE_S: f64 = 120.0;
const SAMPLE_MIN_INTERVAL_S: f64 = 45.0;
const SAMPLE_FUTURE_S: f64 = 5.0;
const TAIL_BYTES: u64 = 256 * 1024;
const KIB_PER_GIB: f64 = 1_048_576.0;
const MAX_THRESHOLD_GIB: f64 = 1_048_576.0;
const MAX_STREAK: f64 = 1_000.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub poll_s: f64,
    pub rate_kb: u64,
    pub ceiling_kb: u64,
    pub warn: u32,
    pub term: u32,
    pub kill: u32,
    pub dry_run: bool,
}

impl Config {
    /// Same variables and defaults as the Python guard. A value that cannot be honoured as written
    /// is an error: the daemon does not start with thresholds it does not understand.
    pub fn from_env(get: impl Fn(&str) -> Option<OsString>) -> Result<Self, String> {
        let text = |name: &str| -> Result<Option<String>, String> {
            get(name)
                .map(|raw| {
                    raw.into_string()
                        .map_err(|_| format!("{name} is not valid UTF-8"))
                })
                .transpose()
        };
        let number = |name: &str, default: f64, min: f64, max: f64| -> Result<f64, String> {
            let Some(raw) = text(name)? else {
                return Ok(default);
            };
            raw.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| (min..=max).contains(v))
                .ok_or_else(|| format!("invalid {name}={raw:?}: expected {min} to {max}"))
        };
        let kib = |name: &str, default: f64| -> Result<u64, String> {
            let value = number(name, default, 0.0, MAX_THRESHOLD_GIB)?;
            match (value * KIB_PER_GIB) as u64 {
                0 => Err(format!("invalid {name}: it truncates to 0 KiB")),
                kib => Ok(kib),
            }
        };
        let count = |name: &str, default: u32| -> Result<u32, String> {
            let value = number(name, f64::from(default), 1.0, MAX_STREAK)?;
            if value.fract() != 0.0 {
                return Err(format!("invalid {name}: expected a whole number"));
            }
            Ok(value as u32)
        };
        let cfg = Self {
            poll_s: number("BB_GUARDIA_POLL_S", 15.0, 1.0, SAMPLE_MAX_AGE_S)?,
            rate_kb: kib("BB_GUARDIA_RATE_GIB", 4.0)?,
            ceiling_kb: kib("BB_GUARDIA_CEILING_GIB", 16.0)?,
            warn: count("BB_GUARDIA_UMBRAL_AVISO", 2)?,
            term: count("BB_GUARDIA_UMBRAL_TERM", 3)?,
            kill: count("BB_GUARDIA_UMBRAL_KILL", 4)?,
            // Only absence or `0` arms the signals.
            dry_run: !matches!(text("BB_GUARDIA_DRY_RUN")?.as_deref(), None | Some("0")),
        };
        if !(cfg.warn < cfg.term && cfg.term < cfg.kill) {
            return Err(format!(
                "streak thresholds out of order: warn={} term={} kill={} must increase",
                cfg.warn, cfg.term, cfg.kill
            ));
        }
        Ok(cfg)
    }
}

/// `top_rss[0]` of a sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: i32,
    pub rss_kb: u64,
    pub comm: String,
    pub starttime: Option<u64>,
}

impl Process {
    pub fn from_json(top: &Value) -> Option<Self> {
        Some(Self {
            pid: i32::try_from(top["pid"].as_i64()?).ok()?,
            rss_kb: top["rss_kb"].as_u64()?,
            comm: top["comm"].as_str()?.to_string(),
            starttime: top["starttime_ticks"].as_u64(),
        })
    }

    /// A reused pid is a different process.
    fn same_as(&self, other: &Process) -> bool {
        self.pid == other.pid && self.starttime == other.starttime
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Quiet,
    Warned,
    TermSent,
    TermSimulated,
    KilledSent,
    KilledSimulated,
}

impl Stage {
    fn as_str(self) -> &'static str {
        match self {
            Stage::Quiet => "",
            Stage::Warned => "aviso",
            Stage::TermSent => "term_enviado",
            Stage::TermSimulated => "term_simulado",
            Stage::KilledSent => "matado_tras_term_enviado",
            Stage::KilledSimulated => "matado_tras_term_simulado",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Warn,
    Term,
    Kill,
}

#[derive(Debug, Default)]
pub struct Streak {
    prev: Option<Process>,
    count: u32,
    stage: Stage,
    suspect: Option<Process>,
}

impl Streak {
    /// Pure escalation over consecutive samples; returns the step due now, why, and the resident
    /// KiB the process must still hold for that reason to stand.
    pub fn observe(&mut self, p: &Process, cfg: &Config) -> Option<(Step, String, u64)> {
        let base = self
            .prev
            .as_ref()
            .filter(|prev| prev.same_as(p))
            .map(|prev| prev.rss_kb);
        let growth = base.map_or(0, |base| p.rss_kb.saturating_sub(base));
        let by_rate = growth >= cfg.rate_kb;
        let fires = by_rate || p.rss_kb >= cfg.ceiling_kb;
        let floor = base
            .filter(|_| by_rate)
            .map_or(cfg.ceiling_kb, |base| base.saturating_add(cfg.rate_kb))
            .min(if p.rss_kb >= cfg.ceiling_kb {
                cfg.ceiling_kb
            } else {
                u64::MAX
            });
        self.prev = Some(p.clone());
        if !fires {
            self.count = 0;
            self.stage = Stage::Quiet;
            self.suspect = None;
            return None;
        }
        if self.suspect.as_ref().is_some_and(|s| s.same_as(p)) {
            self.count += 1;
        } else {
            self.count = 1;
            self.stage = Stage::Quiet;
        }
        self.suspect = Some(p.clone());
        let motive = if by_rate {
            format!(
                "grew {:.1} GiB since the previous sample (>= {:.0} GiB), streak {}",
                growth as f64 / KIB_PER_GIB,
                cfg.rate_kb as f64 / KIB_PER_GIB,
                self.count
            )
        } else {
            format!(
                "{:.1} GiB >= ceiling of {:.0} GiB, streak {}",
                p.rss_kb as f64 / KIB_PER_GIB,
                cfg.ceiling_kb as f64 / KIB_PER_GIB,
                self.count
            )
        };
        let step = if self.count >= cfg.kill
            && matches!(
                (self.stage, cfg.dry_run),
                (Stage::TermSent, false) | (Stage::TermSimulated, true)
            ) {
            Step::Kill
        } else if self.count >= cfg.term && matches!(self.stage, Stage::Quiet | Stage::Warned) {
            Step::Term
        } else if self.count >= cfg.warn && self.stage == Stage::Quiet {
            self.stage = Stage::Warned;
            Step::Warn
        } else {
            return None;
        };
        Some((step, motive, floor))
    }

    fn to_json(&self, sample_ts: f64) -> Value {
        json!({
            "prev": self.prev.as_ref().map_or(json!({}), |p| json!({"pid": p.pid, "rss_kb": p.rss_kb})),
            "racha": self.count,
            "etapa": self.stage.as_str(),
            "pid_en_racha": self.suspect.as_ref().map(|p| p.pid),
            "last_sample_ts": sample_ts,
        })
    }
}

/// `bb sample` stamps `+hhmm`; the shared parser wants `+hh:mm`.
pub fn sample_epoch(raw: &str) -> Option<f64> {
    let bytes = raw.as_bytes();
    let split = raw.len().checked_sub(2)?;
    if raw.len() > 5
        && matches!(bytes[raw.len() - 5], b'+' | b'-')
        && bytes[raw.len() - 4..].iter().all(u8::is_ascii_digit)
    {
        return parse_rfc3339_epoch(&format!("{}:{}", &raw[..split], &raw[split..]));
    }
    parse_rfc3339_epoch(raw)
}

/// The last complete row within the `TAIL_BYTES` that end at `len`, however much is appended
/// while reading.
fn tail_line(source: &mut (impl Read + Seek), len: u64) -> Option<String> {
    let start = len.saturating_sub(TAIL_BYTES);
    source.seek(SeekFrom::Start(start)).ok()?;
    let mut raw = Vec::new();
    source.take(len - start).read_to_end(&mut raw).ok()?;
    // Only complete lines: the last row may still be half written.
    let end = raw.iter().rposition(|b| *b == b'\n')?;
    raw[..end]
        .split(|b| *b == b'\n')
        .rfind(|l| !l.is_empty())
        .map(|l| String::from_utf8_lossy(l).into_owned())
}

fn last_line(path: &Path) -> Option<String> {
    let mut fh = host::open_user_file(path).ok()?;
    let len = fh.metadata().ok()?.len();
    tail_line(&mut fh, len)
}

/// Sends a signal to the process that was pinned, never to a later owner of its pid.
type Deliver = Box<dyn FnOnce(i32) -> std::io::Result<()>>;
type Pin = Box<dyn FnMut(i32) -> std::io::Result<Deliver>>;

fn pin_process(pid: i32) -> std::io::Result<Deliver> {
    // SAFETY: plain syscall; it returns a new descriptor or -1.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the descriptor is new and nothing else owns it.
    let fd = unsafe { OwnedFd::from_raw_fd(raw as i32) };
    Ok(Box::new(move |signal| {
        let info = std::ptr::null::<libc::siginfo_t>();
        // SAFETY: `fd` is an open pidfd and a null `info` is allowed.
        let rc =
            unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, info, 0) };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }))
}

pub struct Guard {
    cfg: Config,
    pub host: Host,
    pub protected: Protected,
    pub streak: Streak,
    pin: Pin,
    /// Rows stamped at or before this are history and are never replayed.
    seen_ts: f64,
    processed_ts: Option<f64>,
    /// Stamp of the last usable sample, or the start of the guard.
    last_good: f64,
    lost: bool,
}

impl Guard {
    pub fn new(cfg: Config, host: Host, protected: Protected, started: f64) -> Self {
        let path = host
            .data_dir
            .join("samples")
            .join(format!("{}.jsonl", local_date_and_stamp(started).0));
        let seen_ts = last_line(&path)
            .and_then(|line| serde_json::from_str::<Value>(&line).ok())
            .and_then(|sample| sample["ts"].as_str().and_then(sample_epoch))
            .unwrap_or(started)
            .max(started);
        Self {
            cfg,
            host,
            protected,
            streak: Streak::default(),
            pin: Box::new(pin_process),
            seen_ts,
            processed_ts: None,
            last_good: started,
            lost: false,
        }
    }

    /// `None` if the process may be signalled, otherwise why not.
    pub fn untouchable(&self, pid: i32, comm: &str) -> Option<String> {
        if pid <= 1 || u32::try_from(pid) == Ok(std::process::id()) {
            return Some("PID 1 or the guard itself".into());
        }
        if self.protected.comm(comm) {
            return Some(format!("comm '{}' is protected", host::bounded(comm, 64)));
        }
        // SAFETY: `getuid` has no preconditions.
        let me = unsafe { libc::getuid() };
        match self
            .host
            .status_uid(pid)
            .or_else(|| self.host.owner_uid(pid))
        {
            None => Some("process owner unreadable; not signalling".into()),
            Some(0) => Some("runs as root (uid 0)".into()),
            Some(uid) if uid != me => Some(format!("owner uid {uid} differs from the guard user")),
            Some(_) => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &self,
        p: &Process,
        motive: &str,
        stage: &str,
        action: &str,
        now: f64,
        phase: Option<&str>,
    ) {
        let mut row = json!({"ts": local_date_and_stamp(now).1, "pid": p.pid, "comm": p.comm,
            "rss_kb": p.rss_kb, "motivo": motive, "etapa": stage, "accion": action,
            "dry_run": self.cfg.dry_run, "term_state": self.streak.stage.as_str()});
        if let Some(phase) = phase {
            row["phase"] = json!(phase);
        }
        let path = self.host.data_dir.join("guardia_proceso.jsonl");
        host::record(&path, "guardia-proceso", &row);
    }

    /// Why the pinned process may not be signalled, read from `/proc` now.
    fn refusal(&self, p: &Process, floor: u64) -> Option<String> {
        let live = self.host.proc_stat(p.pid);
        let Some(live) = live.filter(|live| Some(live.starttime) == p.starttime) else {
            return Some("PID identity changed since the sample".into());
        };
        self.untouchable(p.pid, &p.comm)
            // `exec` keeps pid and starttime but changes the name.
            .or_else(|| self.untouchable(p.pid, &live.comm))
            .or_else(|| match self.host.proc_rss_kib(p.pid) {
                None => Some("live RSS unreadable".into()),
                Some(rss) if rss < floor => Some("live RSS below the threshold".into()),
                Some(_) => None,
            })
    }

    /// Pins the process, then checks identity, protection and memory, then signals that pin.
    /// A dry run does everything but the last step.
    // ponytail: an `exec` between the checks and the signal keeps the pin; accepted, see the task.
    fn signal(&mut self, p: &Process, motive: &str, step: Step, floor: u64, now: f64) {
        let (stage, signal, name) = match step {
            Step::Warn => {
                log(&format!(
                    "WARNING pid={} comm={} rss={:.1} GiB -- {motive}. The next step is SIGTERM.",
                    p.pid,
                    host::bounded(&p.comm, 64),
                    p.rss_kb as f64 / KIB_PER_GIB
                ));
                return self.record(p, motive, "aviso", "ninguna", now, None);
            }
            Step::Term => ("term", libc::SIGTERM, "SIGTERM"),
            Step::Kill => ("kill", libc::SIGKILL, "SIGKILL"),
        };
        let kill_allowed = step != Step::Kill
            || (self.streak.suspect.as_ref().is_some_and(|s| s.same_as(p))
                && matches!(
                    (self.streak.stage, self.cfg.dry_run),
                    (Stage::TermSent, false) | (Stage::TermSimulated, true)
                ));
        let pinned = if !kill_allowed {
            Err("blocked: no preceding TERM for this mode".to_string())
        } else if p.pid <= 1 {
            Err("blocked: PID 1 or the guard itself".to_string())
        } else {
            (self.pin)(p.pid).map_err(|e| match e.raw_os_error() {
                Some(libc::ESRCH) => "already exited".to_string(),
                _ => format!("blocked: pidfd_open failed: {e}"),
            })
        };
        let mut phase = None;
        let action = match pinned {
            Err(action) => action,
            Ok(deliver) => {
                if !self.cfg.dry_run {
                    self.record(p, motive, stage, name, now, Some("intent"));
                    phase = Some("result");
                }
                match self.refusal(p, floor) {
                    Some(reason) => format!("blocked: {reason}"),
                    None if self.cfg.dry_run => format!("[dry-run] {name}"),
                    None => match deliver(signal) {
                        Ok(()) => name.to_string(),
                        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => "already exited".into(),
                        Err(e) => format!("blocked: kill failed: {e}"),
                    },
                }
            }
        };
        if action == "SIGTERM" {
            self.streak.stage = Stage::TermSent;
        } else if action == "[dry-run] SIGTERM" {
            self.streak.stage = Stage::TermSimulated;
        } else if action == "SIGKILL" || action == "[dry-run] SIGKILL" {
            self.streak.stage = if self.cfg.dry_run {
                Stage::KilledSimulated
            } else {
                Stage::KilledSent
            };
            self.streak.count = 0;
            self.streak.suspect = None;
        }
        log(&format!(
            "{action} pid={} comm={} -- {motive}",
            p.pid,
            host::bounded(&p.comm, 64)
        ));
        self.record(p, motive, stage, &action, now, phase);
    }

    /// Why a sample may not drive a decision, or the process it names.
    fn fresh(&self, sample: &Value, ts: f64, now: f64) -> Result<Process, String> {
        let boot = self.host.boot_id().ok_or("boot_id unreadable")?;
        if sample["boot_id"].as_str() != Some(boot.as_str()) {
            return Err("the sample is from another boot".into());
        }
        let age = now - ts;
        if !(-SAMPLE_FUTURE_S..=SAMPLE_MAX_AGE_S).contains(&age) {
            return Err(format!("age {age:.0}s out of range"));
        }
        let p = Process::from_json(&sample["top_rss"][0])
            .ok_or("top_rss without pid, rss_kb or comm")?;
        let started = p.starttime.ok_or("top_rss without starttime_ticks")?;
        if self.host.proc_stat(p.pid).map(|s| s.starttime) != Some(started) {
            return Err(format!("pid {} is no longer the sampled process", p.pid));
        }
        Ok(p)
    }

    /// Looks at the newest row of today's file; several rows between polls count as one.
    /// Returns the telemetry notice that is due: once when it is lost and once when it is back.
    pub fn poll(&mut self, now: f64) -> Option<String> {
        let notice = match self.consume(now) {
            Ok(()) => std::mem::take(&mut self.lost)
                .then(|| "telemetry recovered: samples are usable again".to_string()),
            Err(reason) => (!self.lost && now - self.last_good > SAMPLE_MAX_AGE_S).then(|| {
                self.lost = true;
                format!("telemetry lost: no usable sample for {SAMPLE_MAX_AGE_S:.0}s ({reason})")
            }),
        };
        if let Some(notice) = &notice {
            log(notice);
        }
        notice
    }

    fn consume(&mut self, now: f64) -> Result<(), String> {
        let path = self
            .host
            .data_dir
            .join("samples")
            .join(format!("{}.jsonl", local_date_and_stamp(now).0));
        let line = last_line(&path).ok_or("samples file missing, unreadable or empty")?;
        let sample: Value = serde_json::from_str(&line).map_err(|_| "last row is not JSON")?;
        let ts = sample["ts"]
            .as_str()
            .and_then(sample_epoch)
            .ok_or("last row has no valid ts")?;
        if ts <= self.seen_ts || ts > now + SAMPLE_FUTURE_S {
            return Err("no new row".into());
        }
        self.seen_ts = ts;
        if sample["top_rss"].as_array().is_none_or(Vec::is_empty) {
            return Err("last row has no top_rss".into());
        }
        if self
            .processed_ts
            .is_some_and(|last| ts - last < SAMPLE_MIN_INTERVAL_S)
        {
            return Err("row too close to the previous one".into());
        }
        let p = self.fresh(&sample, ts, now).inspect_err(|reason| {
            log(&format!("sample discarded: {reason}"));
        })?;
        // Nothing observed the gap, so neither the streak nor the growth baseline survives it.
        if self
            .processed_ts
            .is_some_and(|last| ts - last > SAMPLE_MAX_AGE_S)
        {
            self.streak = Streak::default();
        }
        if let Some((step, motive, floor)) = self.streak.observe(&p, &self.cfg) {
            self.signal(&p, &motive, step, floor, now);
        }
        self.processed_ts = Some(ts);
        self.last_good = ts;
        self.write_state(ts);
        Ok(())
    }

    fn write_state(&self, ts: f64) {
        let dir = &self.host.data_dir;
        // A new name opened exclusively: a planted link or a second writer is never followed.
        let tmp = dir.join(format!(
            ".guardia_proceso_estado.{}.{}.tmp",
            std::process::id(),
            (now_epoch_secs() * 1e9) as u128
        ));
        let destination = dir.join("guardia_proceso_estado.json");
        let destination_safe = match fs::symlink_metadata(&destination) {
            Ok(metadata) => metadata.is_file(),
            Err(err) => err.kind() == std::io::ErrorKind::NotFound,
        };
        if !destination_safe {
            log("state destination is not a regular file");
            return;
        }
        let written = fs::create_dir_all(dir)
            .and_then(|()| OpenOptions::new().write(true).create_new(true).open(&tmp))
            .and_then(|mut fh| {
                fh.write_all(self.streak.to_json(ts).to_string().as_bytes())
                    .and_then(|()| fs::rename(&tmp, dir.join("guardia_proceso_estado.json")))
                    .inspect_err(|_| {
                        let _ = fs::remove_file(&tmp);
                    })
            });
        if let Err(err) = written {
            log(&format!("state not written: {err}"));
        }
    }
}

fn log(message: &str) {
    eprintln!("[bb-guardia-proceso] {message}");
}

pub fn run(cfg: Config, host: Host, protected: Protected) -> ! {
    log(&format!(
        "armado: tasa >= {:.0} GiB/muestra, techo >= {:.0} GiB, escalada aviso={} term={} kill={} muestras, poll cada {:.0}s{}; {}",
        cfg.rate_kb as f64 / KIB_PER_GIB,
        cfg.ceiling_kb as f64 / KIB_PER_GIB,
        cfg.warn,
        cfg.term,
        cfg.kill,
        cfg.poll_s,
        if cfg.dry_run {
            " -- DRY-RUN, no mata nada de verdad"
        } else {
            ""
        },
        protected.describe()
    ));
    let pause = Duration::from_secs_f64(cfg.poll_s);
    // No streak survives a restart: nothing observed the gap.
    let mut guard = Guard::new(cfg, host, protected, now_epoch_secs());
    loop {
        guard.poll(now_epoch_secs());
        thread::sleep(pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::testing;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    const PID: i32 = 4242;
    const T0: f64 = 1_798_761_600.0;

    fn cfg() -> Config {
        Config::from_env(|_| None).expect("defaults")
    }

    fn gib(v: f64) -> u64 {
        (v * KIB_PER_GIB) as u64
    }

    fn process(pid: i32, rss: f64, comm: &str, starttime: u64) -> Process {
        Process {
            pid,
            rss_kb: gib(rss),
            comm: comm.into(),
            starttime: Some(starttime),
        }
    }

    fn steps(series: &[f64]) -> Vec<Step> {
        let mut streak = Streak::default();
        let mut steps = Vec::new();
        for rss in series {
            if let Some((step, ..)) = streak.observe(&process(PID, *rss, "python3", 9), &cfg()) {
                if step == Step::Term {
                    streak.stage = Stage::TermSent;
                }
                steps.push(step);
            }
        }
        steps
    }

    struct World {
        guard: Guard,
        dir: PathBuf,
        sent: Rc<RefCell<Vec<(i32, i32)>>>,
        now: f64,
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    type Sent = Rc<RefCell<Vec<(i32, i32)>>>;

    fn recording(sent: &Sent) -> Pin {
        let sent = Rc::clone(sent);
        Box::new(move |pid| {
            let sent = Rc::clone(&sent);
            let deliver: Deliver = Box::new(move |signal| {
                sent.borrow_mut().push((pid, signal));
                Ok(())
            });
            Ok(deliver)
        })
    }

    impl World {
        fn new(dry_run: bool) -> Self {
            let (dir, host) = testing::host("proceso");
            testing::write(
                &host.proc_root.join("sys/kernel/random/boot_id"),
                "boot-1\n",
            );
            let mut cfg = cfg();
            cfg.dry_run = dry_run;
            let protected = Protected::load(Path::new("/no/such/list"));
            let mut guard = Guard::new(cfg, host, protected, T0);
            let sent = Rc::new(RefCell::new(Vec::new()));
            guard.pin = recording(&sent);
            let mut world = Self {
                guard,
                dir,
                sent,
                now: T0,
            };
            world.live(PID, "python3", 9);
            world
        }

        fn resident(&self, pid: i32, gib_held: f64) {
            let pages = gib(gib_held) / host::page_kib().expect("page size");
            let path = self.guard.host.proc_root.join(pid.to_string());
            testing::write(&path.join("statm"), &format!("{pages} {pages} 0 0 0 0 0\n"));
        }

        /// A live process of the current user.
        fn live(&mut self, pid: i32, comm: &str, starttime: u64) {
            // SAFETY: `getuid` has no preconditions.
            let uid = unsafe { libc::getuid() };
            let base = self.guard.host.proc_root.join(pid.to_string());
            testing::write(
                &base.join("stat"),
                &testing::stat_line(pid, comm, 1, starttime),
            );
            testing::write(
                &base.join("status"),
                &format!("Name:\t{comm}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n"),
            );
            self.resident(pid, 40.0);
        }

        fn sample(&self, ts: f64, boot: &str, rss: f64, comm: &str, starttime: u64) {
            let path = self
                .guard
                .host
                .data_dir
                .join("samples")
                .join(format!("{}.jsonl", local_date_and_stamp(ts).0));
            let mut text = fs::read_to_string(&path).unwrap_or_default();
            text.push_str(
                &json!({"ts": local_date_and_stamp(ts).1, "boot_id": boot, "top_rss": [
                    {"pid": PID, "rss_kb": gib(rss), "comm": comm, "starttime_ticks": starttime}]})
                .to_string(),
            );
            text.push('\n');
            testing::write(&path, &text);
        }

        /// One fresh sample a minute later, then a poll.
        fn minute(&mut self, rss: f64, comm: &str) {
            self.now += 60.0;
            self.sample(self.now - 1.0, "boot-1", rss, comm, 9);
            self.guard.poll(self.now);
        }

        fn rows(&self) -> Vec<Value> {
            testing::rows(&self.guard.host.data_dir.join("guardia_proceso.jsonl"))
        }

        /// Outcomes, without the rows that announce an attempt.
        fn actions(&self) -> Vec<String> {
            self.rows()
                .iter()
                .filter(|r| r["phase"] != "intent")
                .map(|r| r["accion"].as_str().unwrap().to_string())
                .collect()
        }
    }

    #[test]
    fn escalation_needs_consecutive_samples_and_stops_when_growth_stops() {
        assert_eq!(steps(&[4.0, 9.0]), []);
        assert_eq!(steps(&[4.0, 9.0, 14.0]), [Step::Warn]);
        assert_eq!(steps(&[4.0, 9.0, 14.0, 19.0]), [Step::Warn, Step::Term]);
        assert_eq!(
            steps(&[4.0, 9.0, 14.0, 19.0, 24.0]),
            [Step::Warn, Step::Term, Step::Kill]
        );
        assert_eq!(steps(&[4.0, 9.0, 14.0, 14.1, 14.2]), [Step::Warn]);
        assert_eq!(steps(&[4.0, 5.5, 7.0, 8.5]), []);
        assert_eq!(steps(&[4.8, 13.7, 21.4, 31.0]), [Step::Warn, Step::Term]);
        assert_eq!(steps(&[30.4, 30.5, 30.6]), [Step::Warn, Step::Term]);
        assert_eq!(steps(&[30.4]), []);
        assert_eq!(steps(&[3.3, 4.1, 4.9, 5.9, 5.2, 4.8]), []);
    }

    #[test]
    fn a_new_pid_or_a_reused_pid_restarts_the_streak() {
        for other in [
            process(PID + 1, 31.0, "python3", 9),
            process(PID, 31.0, "python3", 10),
        ] {
            let mut streak = Streak::default();
            streak.observe(&process(PID, 30.0, "python3", 9), &cfg());
            assert!(
                streak
                    .observe(&process(PID, 30.5, "python3", 9), &cfg())
                    .is_some()
            );
            assert_eq!(streak.observe(&other, &cfg()), None);
            assert_eq!(streak.count, 1);
        }
    }

    #[test]
    fn real_path_warns_terms_and_kills_from_the_sample_stream() {
        let mut w = World::new(false);
        for _ in 0..4 {
            w.minute(20.0, "python3");
        }
        assert_eq!(
            *w.sent.borrow(),
            [(PID, libc::SIGTERM), (PID, libc::SIGKILL)]
        );
        assert_eq!(w.actions(), ["ninguna", "SIGTERM", "SIGKILL"]);
        let state: Value = serde_json::from_str(
            &fs::read_to_string(w.guard.host.data_dir.join("guardia_proceso_estado.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["etapa"], "matado_tras_term_enviado");
        assert_eq!(state["prev"]["pid"], PID);
        assert_eq!(state["last_sample_ts"], w.now - 1.0);
        let rows = w.rows();
        assert_eq!(rows[1]["phase"], "intent");
        assert_eq!(rows[2]["phase"], "result");
        assert_eq!(rows[2]["etapa"], "term");
        assert_eq!(rows[2]["dry_run"], false);
        assert_eq!(rows[2]["ts"].as_str().unwrap().len(), 24);
    }

    #[test]
    fn observe_mode_records_but_never_signals() {
        let mut w = World::new(true);
        for _ in 0..4 {
            w.minute(20.0, "python3");
        }
        assert!(w.sent.borrow().is_empty());
        assert_eq!(
            w.actions(),
            ["ninguna", "[dry-run] SIGTERM", "[dry-run] SIGKILL"]
        );
    }

    #[test]
    fn failed_real_term_never_enables_kill() {
        let mut w = World::new(false);
        w.minute(20.0, "python3");
        w.minute(20.0, "python3");
        fs::remove_file(w.guard.host.proc_root.join(PID.to_string()).join("statm")).unwrap();
        w.minute(20.0, "python3");
        assert!(w.sent.borrow().is_empty());
        w.resident(PID, 40.0);
        w.minute(20.0, "python3");
        assert_eq!(*w.sent.borrow(), [(PID, libc::SIGTERM)]);
        assert_eq!(w.guard.streak.stage, Stage::TermSent);
        assert_eq!(w.rows().last().unwrap()["term_state"], "term_enviado");
    }

    #[test]
    fn simulation_requires_checks_and_never_enables_real_kill_after_restart() {
        let mut w = World::new(true);
        w.minute(20.0, "python3");
        w.minute(20.0, "python3");
        fs::remove_file(w.guard.host.proc_root.join(PID.to_string()).join("statm")).unwrap();
        w.minute(20.0, "python3");
        assert_eq!(w.guard.streak.stage, Stage::Warned);
        w.resident(PID, 40.0);
        w.minute(20.0, "python3");
        assert_eq!(w.guard.streak.stage, Stage::TermSimulated);
        assert!(w.sent.borrow().is_empty());
        let state =
            fs::read_to_string(w.guard.host.data_dir.join("guardia_proceso_estado.json")).unwrap();
        assert!(state.contains("term_simulado"));
        assert_eq!(w.rows().last().unwrap()["term_state"], "term_simulado");
        let mut armed_cfg = cfg();
        armed_cfg.dry_run = false;
        let mut restarted = Guard::new(
            armed_cfg,
            w.guard.host.clone(),
            w.guard.protected.clone(),
            w.now,
        );
        restarted.pin = recording(&w.sent);
        let p = process(PID, 20.0, "python3", 9);
        restarted.signal(&p, "test", Step::Kill, 1, w.now);
        assert!(w.sent.borrow().is_empty());
        assert_eq!(restarted.streak.stage, Stage::Quiet);
        w.minute(20.0, "python3");
        assert_eq!(w.actions().last().unwrap(), "[dry-run] SIGKILL");
        assert!(w.sent.borrow().is_empty());
    }

    #[test]
    fn protected_names_are_never_signalled_even_after_exec() {
        for (sample_comm, live_comm) in [("claude", "claude"), ("python3", "VLLM::EngineCor")] {
            let mut w = World::new(false);
            w.live(PID, live_comm, 9);
            for _ in 0..4 {
                w.minute(20.0, sample_comm);
            }
            assert!(w.sent.borrow().is_empty(), "{live_comm}");
            assert!(w.actions()[1].starts_with("blocked: comm"));
        }
    }

    #[test]
    fn reused_identity_between_sample_and_signal_is_not_signalled() {
        let mut w = World::new(false);
        w.live(PID, "python3", 10);
        let p = process(PID, 20.0, "python3", 9);
        w.guard.signal(&p, "test", Step::Term, 1, T0);
        w.guard.streak.stage = Stage::TermSent;
        w.guard.streak.suspect = Some(p.clone());
        let no_start = Process {
            starttime: None,
            ..p.clone()
        };
        w.guard.signal(&no_start, "test", Step::Kill, 1, T0);
        fs::remove_dir_all(w.guard.host.proc_root.join(PID.to_string())).unwrap();
        w.guard.signal(&p, "test", Step::Kill, 1, T0);
        assert!(w.sent.borrow().is_empty());
        assert!(
            w.actions()
                .iter()
                .all(|a| a.contains("identity") || a.contains("no preceding TERM")),
            "{:?}",
            w.actions()
        );
        w.live(PID, "python3", 9);
        w.guard.signal(&p, "test", Step::Term, 1, T0);
        assert_eq!(*w.sent.borrow(), [(PID, libc::SIGTERM)]);
    }

    #[test]
    fn stale_foreign_historic_or_unverifiable_samples_are_ignored() {
        type Case = (&'static str, f64, &'static str, u64);
        let cases: [Case; 5] = [
            ("older than the guard", -30.0, "boot-1", 9),
            ("stale", 1000.0, "boot-1", 9),
            ("from the future", 2060.0, "boot-1", 9),
            ("other boot", 1990.0, "boot-0", 9),
            ("reused pid", 1990.0, "boot-1", 8),
        ];
        for (name, offset, boot, starttime) in cases {
            let mut w = World::new(false);
            w.sample(T0 + offset, boot, 20.0, "python3", starttime);
            w.guard.poll(T0 + 2000.0);
            assert_eq!(w.guard.streak.count, 0, "{name}");
        }
        let mut w = World::new(false);
        fs::remove_file(w.guard.host.proc_root.join("sys/kernel/random/boot_id")).unwrap();
        w.minute(20.0, "python3");
        assert_eq!(w.guard.streak.count, 0);
        let mut w = World::new(false);
        w.minute(20.0, "python3");
        assert_eq!(w.guard.streak.count, 1, "control: a good sample counts");
    }

    #[test]
    fn a_fresh_row_written_before_the_guard_started_is_not_replayed() {
        let mut w = World::new(false);
        w.sample(T0 - 30.0, "boot-1", 20.0, "python3", 9);
        w.guard.poll(T0 + 1.0);
        assert_eq!(w.guard.streak.count, 0);
        w.sample(T0 + 30.0, "boot-1", 20.0, "python3", 9);
        w.guard.poll(T0 + 31.0);
        assert_eq!(
            w.guard.streak.count, 1,
            "control: a later row of that file counts"
        );
    }

    #[test]
    fn future_stamped_row_present_before_start_is_not_replayed() {
        let mut w = World::new(false);
        w.sample(T0 + 4.0, "boot-1", 20.0, "python3", 9);
        w.guard = Guard::new(cfg(), w.guard.host.clone(), w.guard.protected.clone(), T0);
        w.guard.pin = recording(&w.sent);
        w.guard.poll(T0 + 1.0);
        assert_eq!(w.guard.streak.count, 0);
        w.sample(T0 + 60.0, "boot-1", 20.0, "python3", 9);
        w.guard.poll(T0 + 61.0);
        assert_eq!(w.guard.streak.count, 1);
    }

    #[test]
    fn a_row_counts_once_and_not_faster_than_the_minimum_interval() {
        let mut w = World::new(false);
        w.minute(20.0, "python3");
        w.guard.poll(w.now + 15.0);
        w.sample(w.now + 20.0, "boot-1", 20.0, "python3", 9);
        w.guard.poll(w.now + 21.0);
        assert_eq!(w.guard.streak.count, 1);
        w.minute(20.0, "python3");
        assert_eq!(w.guard.streak.count, 2);
    }

    #[test]
    fn sample_fifo_is_rejected_without_waiting_for_a_writer() {
        use std::os::unix::ffi::OsStrExt;
        let (dir, _) = testing::host("sample-fifo");
        let fifo = dir.join("sample");
        let path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        assert!(last_line(&fifo).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_half_written_row_waits_and_the_read_is_capped() {
        let w = World::new(false);
        let path = w.dir.join("rows");
        testing::write(&path, "{\"a\":1}\n{\"b\":2}\n{\"c\":");
        assert_eq!(last_line(&path).as_deref(), Some("{\"b\":2}"));
        testing::write(&path, "{\"c\":");
        assert_eq!(last_line(&path), None);
        // Rows appended after the size was taken are not read, however many there are.
        let known = "first\nsecond\n";
        let grown = format!("{known}{}", "later\n".repeat(100_000));
        let mut source = std::io::Cursor::new(grown.into_bytes());
        assert_eq!(
            tail_line(&mut source, known.len() as u64).as_deref(),
            Some("second")
        );
        assert_eq!(source.position(), known.len() as u64);
    }

    #[test]
    fn a_gap_restarts_the_streak_and_the_loss_is_said_once_each_way() {
        let mut w = World::new(false);
        let path = |w: &World| {
            let day = local_date_and_stamp(w.now).0;
            w.guard
                .host
                .data_dir
                .join("samples")
                .join(format!("{day}.jsonl"))
        };
        assert_eq!(w.guard.poll(T0 + 60.0), None, "not lost yet");
        w.minute(20.0, "python3");
        w.minute(20.0, "python3");
        assert_eq!(w.guard.streak.count, 2);
        fs::remove_file(path(&w)).unwrap();
        let lost = w.guard.poll(w.now + 300.0).expect("notice");
        assert!(lost.starts_with("telemetry lost"), "{lost}");
        testing::write(&path(&w), "{incomplete\n");
        assert_eq!(w.guard.poll(w.now + 360.0), None, "said once");
        w.now += 600.0;
        w.sample(w.now - 1.0, "boot-1", 20.0, "python3", 9);
        let back = w.guard.poll(w.now).expect("notice");
        assert!(back.starts_with("telemetry recovered"), "{back}");
        assert_eq!(w.guard.streak.count, 1, "the streak did not cross the gap");
        assert!(w.sent.borrow().is_empty());
        w.minute(20.0, "python3");
        assert_eq!(w.guard.streak.count, 2, "control: no gap, no reset");
    }

    #[test]
    fn the_checks_run_after_the_pin_and_cover_live_memory() {
        // The pid changes owner between the sample and the checks: the pin comes first, so the
        // checks see the new owner and nothing is sent.
        let mut w = World::new(false);
        let sent = Rc::clone(&w.sent);
        let stat = w.guard.host.proc_root.join(PID.to_string()).join("stat");
        let mut inner = recording(&sent);
        w.guard.pin = Box::new(move |pid| {
            testing::write(&stat, &testing::stat_line(PID, "python3", 1, 10));
            inner(pid)
        });
        let p = process(PID, 20.0, "python3", 9);
        w.guard.signal(&p, "test", Step::Term, 1, T0);
        assert!(w.sent.borrow().is_empty());
        assert!(w.actions()[0].contains("identity"));

        for dry_run in [false, true] {
            let mut w = World::new(dry_run);
            w.resident(PID, 15.9);
            w.guard.signal(&p, "test", Step::Term, gib(16.0), T0);
            fs::remove_file(w.guard.host.proc_root.join(PID.to_string()).join("statm")).unwrap();
            w.guard.signal(&p, "test", Step::Term, gib(16.0), T0);
            assert!(w.sent.borrow().is_empty());
            assert_eq!(
                w.actions(),
                [
                    "blocked: live RSS below the threshold",
                    "blocked: live RSS unreadable"
                ]
            );
        }
    }

    #[test]
    fn the_floor_is_the_threshold_that_fired() {
        let mut streak = Streak::default();
        let mut floors = Vec::new();
        for rss in [2.0, 7.0, 12.0, 30.0, 31.0] {
            let seen = streak.observe(&process(PID, rss, "python3", 9), &cfg());
            floors.extend(seen.map(|(.., floor)| floor));
        }
        // Rate only, then both (the lower one), then ceiling only.
        assert_eq!(floors, [gib(11.0), gib(16.0), gib(16.0)]);
    }

    #[test]
    fn the_state_file_never_follows_a_planted_link() {
        let mut w = World::new(false);
        let victim = w.dir.join("victim");
        testing::write(&victim, "untouched");
        fs::create_dir_all(&w.guard.host.data_dir).unwrap();
        std::os::unix::fs::symlink(
            &victim,
            w.guard.host.data_dir.join("guardia_proceso_estado.tmp"),
        )
        .unwrap();
        w.minute(20.0, "python3");
        assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
        let state = w.guard.host.data_dir.join("guardia_proceso_estado.json");
        assert!(fs::symlink_metadata(state).unwrap().is_file());
    }

    #[test]
    fn impossible_dates_are_refused_without_overflow() {
        for bad in [
            "2027-02-29T00:00:00+0000",
            "2027-04-31T00:00:00+0000",
            "9223372036854775807-01-01T00:00:00+0000",
            "-1-01-01T00:00:00+0000",
            "10000-01-01T00:00:00Z",
            "0-01-01T00:00:00Z",
        ] {
            assert_eq!(sample_epoch(bad), None, "{bad}");
        }
        assert!(sample_epoch("2028-02-29T00:00:00+0000").is_some());
        assert!(sample_epoch("9999-12-31T23:59:59Z").is_some());
    }

    #[test]
    fn owner_checks_protect_init_self_root_strangers_and_the_unknown() {
        let mut w = World::new(false);
        assert!(w.guard.untouchable(PID, "python3").is_none());
        // Each has a readable, own-user entry, so only the pid rule can refuse it.
        for pid in [-1, 0, 1, std::process::id() as i32] {
            w.live(pid, "python3", 9);
            assert_eq!(
                w.guard.untouchable(pid, "python3").as_deref(),
                Some("PID 1 or the guard itself"),
                "{pid}"
            );
        }
        assert!(
            w.guard
                .untouchable(99, "sshd")
                .unwrap()
                .contains("protected")
        );
        assert!(
            w.guard
                .untouchable(99, "x")
                .unwrap()
                .contains("owner unreadable")
        );
        let status = w.guard.host.proc_root.join(PID.to_string()).join("status");
        testing::write(&status, "Uid:\t0\t0\t0\t0\n");
        assert!(w.guard.untouchable(PID, "x").unwrap().contains("root"));
        testing::write(&status, "Uid:\t4000000000\t0\t0\t0\n");
        assert!(
            w.guard
                .untouchable(PID, "x")
                .unwrap()
                .contains("differs from the guard user")
        );
        // Unreadable status: the owner of /proc/<pid> decides (the fixture belongs to us).
        fs::remove_file(&status).unwrap();
        // SAFETY: `getuid` has no preconditions.
        if unsafe { libc::getuid() } != 0 {
            assert!(w.guard.untouchable(PID, "python3").is_none());
        }
        w.live(PID, "python3", 9);
    }

    #[test]
    fn a_vanished_or_forbidden_target_is_recorded() {
        for (errno, expected) in [
            (libc::ESRCH, "already exited"),
            (libc::EPERM, "blocked: kill failed"),
        ] {
            let mut w = World::new(false);
            w.guard.pin = Box::new(move |_| {
                let deliver: Deliver =
                    Box::new(move |_| Err(std::io::Error::from_raw_os_error(errno)));
                Ok(deliver)
            });
            w.guard
                .signal(&process(PID, 20.0, "python3", 9), "test", Step::Term, 1, T0);
            assert!(w.actions()[0].starts_with(expected));
        }
    }

    #[test]
    fn the_real_signal_reaches_only_our_own_child() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let (dir, mut host) = testing::host("real-signal");
        host.proc_root = PathBuf::from("/proc");
        let pid = child.id() as i32;
        let started = host.proc_stat(pid).expect("child stat").starttime;
        let protected = Protected::load(Path::new("/no/such/list"));
        let mut guard = Guard::new(cfg(), host, protected, T0);
        guard.signal(
            &process(pid, 20.0, "sleep", started),
            "test",
            Step::Term,
            1,
            T0,
        );
        let status = child.wait().expect("wait");
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(libc::SIGTERM)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sample_stamps_of_bb_and_iso_forms_parse_and_junk_does_not() {
        assert_eq!(sample_epoch("2027-01-01T00:00:00+0000"), Some(T0));
        assert_eq!(sample_epoch("2026-12-31T18:00:00-0600"), Some(T0));
        assert_eq!(sample_epoch("2026-12-31T18:00:00-06:00"), Some(T0));
        for bad in ["", "junk", "2027-01-01T00:00:00", "1798761600"] {
            assert_eq!(sample_epoch(bad), None, "{bad}");
        }
    }

    #[test]
    fn thresholds_come_from_the_environment_and_nonsense_refuses_to_start() {
        let c = cfg();
        assert_eq!((c.rate_kb, c.ceiling_kb), (gib(4.0), gib(16.0)));
        assert_eq!((c.warn, c.term, c.kill, c.dry_run), (2, 3, 4, false));
        let one = |name: &'static str, value: &'static str| {
            Config::from_env(move |n| (n == name).then(|| value.into()))
        };
        assert_eq!(
            one("BB_GUARDIA_CEILING_GIB", "8").unwrap().ceiling_kb,
            gib(8.0)
        );
        assert!(!one("BB_GUARDIA_DRY_RUN", "0").unwrap().dry_run);
        for value in ["1", "true", "", "no", " 0"] {
            assert!(
                one("BB_GUARDIA_DRY_RUN", value).unwrap().dry_run,
                "{value:?}"
            );
        }
        for (name, value) in [
            ("BB_GUARDIA_CEILING_GIB", "0"),
            ("BB_GUARDIA_CEILING_GIB", "0.0000001"),
            ("BB_GUARDIA_CEILING_GIB", "1e30"),
            ("BB_GUARDIA_RATE_GIB", "nan"),
            ("BB_GUARDIA_RATE_GIB", "-4"),
            ("BB_GUARDIA_UMBRAL_KILL", "-1"),
            ("BB_GUARDIA_UMBRAL_KILL", "4.5"),
            ("BB_GUARDIA_UMBRAL_KILL", "2"),
            ("BB_GUARDIA_UMBRAL_TERM", "2"),
            ("BB_GUARDIA_UMBRAL_AVISO", "5"),
            ("BB_GUARDIA_POLL_S", "x"),
            ("BB_GUARDIA_POLL_S", "1e300"),
            ("BB_GUARDIA_POLL_S", "0.001"),
        ] {
            let err = one(name, value).expect_err(value);
            assert!(err.contains("BB_GUARDIA") || err.contains("order"), "{err}");
        }
        for name in ["BB_GUARDIA_CEILING_GIB", "BB_GUARDIA_DRY_RUN"] {
            let raw = <OsString as std::os::unix::ffi::OsStringExt>::from_vec(vec![b'1', 0xff]);
            let err = Config::from_env(|n| (n == name).then(|| raw.clone())).expect_err(name);
            assert!(err.contains("UTF-8"), "{err}");
        }
    }
}
