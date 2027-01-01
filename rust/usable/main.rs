//! bb-usable: watches whether the machine is USABLE, not whether systemd is alive.
//!
//! Replaces the loop of `bin/bb-usable`. The unit carries `FailureAction=reboot-immediate`:
//! withholding `WATCHDOG=1` reboots the machine. Journal lines the Python daemon also wrote stay
//! byte-identical because `bin/bb status`, `tools/calibra_psi.py` and `tools/hitos_incidente.py`
//! parse them.
//!
//! The heartbeat thread reads PSI, probes memory, decides and notifies. Everything that can hang
//! (X latency, ladder, origin, map, JSONL) runs on auxiliary threads it never waits for; the one
//! exception is the confined-stall pet, which needs its record confirmed within a second.

pub mod confinement;
pub mod files;
pub mod identity;
pub mod ladder;
pub mod live;
pub mod memory_map;
pub mod origin;
pub mod process;
pub mod worker;

use confinement::{
    CONFINED_MAX_PROBES, ConfinementDecision, PSI_ACT_FULL_AVG10, parse_psi_full_avg10,
};
use identity::Access;
use live::Live;
use process::{Bounded, Failure};
use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub use worker::{Logger, stderr_logger};

pub const PROBE_INTERVAL_S: f64 = 30.0;
pub const PROBE_DEADLINE_S: f64 = 300.0;
pub const PROBE_BYTES: usize = 64 * 1024 * 1024;
pub const PAGE_BYTES: usize = 4096;
pub const PSI_ACT_SOSTENIDO_S: f64 = 300.0;
/// Consecutive high probes that make up `PSI_ACT_SOSTENIDO_S`.
pub const PSI_ACT_SONDAS: usize = 10;
/// Consecutive low probes needed to clear a streak: one dip does not absolve a collapse.
pub const BAJAS_PARA_CORTAR: usize = 2;
/// A notification that the manager does not take in this time counts as a missed pet.
pub const NOTIFY_TIMEOUT_S: f64 = 5.0;
pub const X_TIMEOUT_MAX_S: f64 = 5.0;
const SELF_CHECK_DEADLINE_S: u64 = 5;
const DEFAULT_NOTIFY_SOCKET: &str = "/run/systemd/notify";
const DEFAULT_XSET: &str = "/usr/bin/xset";

const USAGE: &str = "usage: bb-usable [--help | --self-check]\n\
Watchdog daemon run by bb-usable.service; without arguments it starts watching.\n\
It stops petting the systemd watchdog under sustained memory pressure.\n\
--self-check exits 0 if PSI is readable and the notify socket is reachable, 1 otherwise.";

/// Everything the loop reads from or does to the world. The loop itself holds every decision.
pub trait Host {
    /// Wait for the next probe. `false` ends the loop; production never does.
    fn sleep(&mut self) -> bool;
    fn psi(&mut self) -> Option<f64>;
    /// Seconds taken to allocate and touch the probe buffer.
    fn probe(&mut self) -> f64;
    /// Desktop latency and the ladder. Takes part in no pet decision and never blocks.
    fn observe(&mut self, psi: Option<f64>);
    fn notify(&mut self, state: &str) -> std::io::Result<()>;
    fn log(&mut self, line: &str);
    fn announce(&mut self);
    fn confined(&mut self, count: usize) -> (ConfinementDecision, usize);
    fn collapse_origin(&mut self, sustained: usize);
    fn collapse_map(&mut self, sustained: usize);
    fn streak_cleared(&mut self);
}

pub fn latency_line(latency: Option<f64>) -> String {
    let shown = latency.map_or_else(|| "sin DISPLAY".to_owned(), |ms| format!("{ms:.0} ms"));
    format!(
        "[bb-usable] latencia del escritorio: {shown} (observacion, no actua -- \
         DEBT-BB-USABLE-CIEGO-A-LA-LATENCIA)"
    )
}

#[derive(Default)]
struct Streak {
    sustained: usize,
    lows: usize,
    confined: usize,
}

impl Streak {
    /// Unreadable PSI neither counts nor absolves.
    fn unreadable(&self, host: &mut impl Host) -> bool {
        host.log(&format!(
            "[bb-usable] PSI ILEGIBLE -- no cuenta ni para actuar ni para \
             absolver (racha sigue en {}/{PSI_ACT_SONDAS})",
            self.sustained
        ));
        if self.sustained >= PSI_ACT_SONDAS {
            host.log(
                "[bb-usable] el colapso sigue declarado y PSI no permite \
                 confirmar recuperacion -- no se acaricia el watchdog",
            );
            return false;
        }
        true
    }

    fn high(&mut self, host: &mut impl Host, psi: f64, took: f64) -> bool {
        self.sustained += 1;
        self.lows = 0;
        let seconds = self.sustained as f64 * PROBE_INTERVAL_S;
        if self.sustained < PSI_ACT_SONDAS {
            host.log(&format!(
                "[bb-usable] PSI memory full avg10={psi:.1} >= {PSI_ACT_FULL_AVG10:.0} -- racha \
                 {}/{PSI_ACT_SONDAS} ({seconds:.0}s de {PSI_ACT_SOSTENIDO_S:.0}s), sonda {:.0} ms",
                self.sustained,
                took * 1000.0
            ));
            return true;
        }
        self.collapse(host, psi, took, seconds)
    }

    /// The streak reached the cut. Only a confined stall in `actuar` pets.
    fn collapse(&mut self, host: &mut impl Host, psi: f64, took: f64, seconds: f64) -> bool {
        let (decision, confined) = host.confined(self.confined);
        self.confined = confined;
        match decision {
            ConfinementDecision::Pet => {
                host.log(&format!(
                    "[bb-usable] ATASCO CONFINADO a app.slice: PSI memory full avg10={psi:.1} \
                     sostenido {seconds:.0}s, docker.slice y system.slice sin presion -- se \
                     acaricia el watchdog ({confined}/{CONFINED_MAX_PROBES} sondas del tope duro)"
                ));
                host.collapse_origin(self.sustained);
                return true;
            }
            ConfinementDecision::WouldPet => host.log(&format!(
                "[bb-usable] ATASCO CONFINADO a app.slice (observar): habria acariciado el \
                 watchdog ({confined}/{CONFINED_MAX_PROBES}); NO se acaricia"
            )),
            ConfinementDecision::Retain => {}
        }
        host.log(&format!(
            "[bb-usable] COLAPSO: PSI memory full avg10={psi:.1} >= {PSI_ACT_FULL_AVG10:.0} \
             sostenido {seconds:.0}s >= {PSI_ACT_SOSTENIDO_S:.0}s (sonda {:.0} ms, que es justo \
             por lo que la sonda sola no lo ve) -- NO se acaricia el watchdog, que reinicie",
            took * 1000.0
        ));
        host.collapse_map(self.sustained);
        host.collapse_origin(self.sustained);
        false
    }

    fn low(&mut self, host: &mut impl Host, psi: f64) -> bool {
        self.lows += 1;
        if self.lows >= BAJAS_PARA_CORTAR {
            if self.sustained > 0 {
                host.log(&format!(
                    "[bb-usable] PSI bajo a {psi:.1} en {} sondas seguidas ({:.0}s): la racha de \
                     {:.0}s se corta. Era un pico, no un colapso",
                    self.lows,
                    self.lows as f64 * PROBE_INTERVAL_S,
                    self.sustained as f64 * PROBE_INTERVAL_S
                ));
            }
            *self = Streak::default();
            host.streak_cleared();
        } else if self.sustained > 0 {
            host.log(&format!(
                "[bb-usable] PSI bajo a {psi:.1}, pero UNA sonda no absuelve: la racha sigue en \
                 {}/{PSI_ACT_SONDAS} (hacen falta {BAJAS_PARA_CORTAR} bajas seguidas)",
                self.sustained
            ));
        }
        self.sustained < PSI_ACT_SONDAS
    }
}

/// A send that times out is a missed pet, which the watchdog already knows how to judge.
fn pet(host: &mut impl Host) -> std::io::Result<()> {
    match host.notify("WATCHDOG=1") {
        Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            host.log(&format!(
                "[bb-usable] sd_notify timed out, pet skipped: {err}"
            ));
            Ok(())
        }
        sent => sent,
    }
}

/// The daemon loop. Returns only when a notify fails or the host ends the loop.
pub fn run(host: &mut impl Host) -> std::io::Result<()> {
    host.notify("READY=1")?;
    let first = host.probe();
    host.log(&format!(
        "[bb-usable] sonda sana de referencia: {:.0} ms para {} MiB -- plazo {PROBE_DEADLINE_S:.0}s \
         ({:.0}x ese valor)",
        first * 1000.0,
        PROBE_BYTES / (1024 * 1024),
        PROBE_DEADLINE_S / first.max(1e-6)
    ));
    pet(host)?;
    host.announce();

    let mut streak = Streak::default();
    while host.sleep() {
        let psi = host.psi();
        let took = host.probe();
        host.observe(psi);

        if took > PROBE_DEADLINE_S {
            let shown = psi.map_or_else(|| "None".to_owned(), |v| format!("{v:?}"));
            host.log(&format!(
                "[bb-usable] SONDA FUERA DE PLAZO: {took:.1}s > {PROBE_DEADLINE_S:.0}s (PSI memory \
                 full avg10={shown}) -- no se acaricia el watchdog"
            ));
            continue;
        }

        let earned = match psi {
            None => streak.unreadable(host),
            Some(value) if value >= PSI_ACT_FULL_AVG10 => streak.high(host, value, took),
            Some(value) => streak.low(host, value),
        };
        if earned {
            pet(host)?;
        }
    }
    Ok(())
}

fn notify_socket(addr: &OsStr) -> std::io::Result<UnixDatagram> {
    let sock = UnixDatagram::unbound()?;
    sock.set_nonblocking(true)?;
    if let Some(name) = addr.as_bytes().strip_prefix(b"@") {
        sock.connect_addr(&SocketAddr::from_abstract_name(name)?)?;
    } else {
        sock.connect(Path::new(addr))?;
    }
    Ok(sock)
}

fn notify_queue_full(err: &std::io::Error) -> bool {
    err.kind() == ErrorKind::WouldBlock || err.raw_os_error() == Some(libc::ENOBUFS)
}

/// One nonblocking connection and send.
pub fn notify_once(addr: &OsStr, state: &str) -> std::io::Result<()> {
    notify_socket(addr)?.send(state.as_bytes())?;
    Ok(())
}

/// A full queue cannot end startup; the caller supplies a monotonic clock and pause.
pub fn ready_with_retry(
    mut send: impl FnMut() -> std::io::Result<()>,
    mut elapsed: impl FnMut() -> Duration,
    mut pause: impl FnMut(),
    mut warn: impl FnMut(),
) -> std::io::Result<()> {
    let mut last_warning: Option<Duration> = None;
    loop {
        match send() {
            Ok(()) => return Ok(()),
            Err(err) if notify_queue_full(&err) => {
                let now = elapsed();
                if last_warning
                    .is_none_or(|last| now.saturating_sub(last) >= Duration::from_secs(60))
                {
                    warn();
                    last_warning = Some(now);
                }
                pause();
            }
            Err(err) => return Err(err),
        }
    }
}

/// sd_notify over the socket named by `addr`; no address means no systemd and nothing to send.
pub fn notify_to(addr: Option<&OsStr>, state: &str) -> std::io::Result<()> {
    let Some(addr) = addr.filter(|a| !a.is_empty()) else {
        return if state == "READY=1" {
            Err(std::io::Error::from(ErrorKind::NotConnected))
        } else {
            Ok(())
        };
    };
    if state == "READY=1" {
        let start = Instant::now();
        return ready_with_retry(
            || notify_once(addr, state),
            || start.elapsed(),
            || thread::sleep(Duration::from_millis(50)),
            || eprintln!("[bb-usable] notify queue full; waiting to send READY"),
        );
    }
    // Bound connection and send; self-check must finish before its own five-second guard.
    let timeout = if state == "X_BB_USABLE_SELF_CHECK=1" {
        4.0
    } else {
        NOTIFY_TIMEOUT_S
    };
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    loop {
        match notify_once(addr, state) {
            Ok(()) => return Ok(()),
            Err(err) if notify_queue_full(&err) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(std::io::Error::from(ErrorKind::WouldBlock));
                }
                thread::sleep(remaining.min(Duration::from_millis(50)));
            }
            Err(err) => return Err(err),
        }
    }
}

/// What `ExecCondition` asks before the watchdog is armed.
pub fn self_check(psi: &Path, notify: Option<&OsStr>) -> Result<String, String> {
    parse_psi_full_avg10(psi)
        .ok_or_else(|| format!("self-check failed: PSI unreadable at {}", psi.display()))?;
    // ExecCondition does not receive NOTIFY_SOCKET under NotifyAccess=main.
    let addr = notify
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| OsStr::new(DEFAULT_NOTIFY_SOCKET));
    notify_to(Some(addr), "X_BB_USABLE_SELF_CHECK=1").map_err(|err| {
        format!(
            "self-check failed: notify socket {}: {err}",
            addr.to_string_lossy()
        )
    })?;
    Ok(format!(
        "self-check ok: PSI readable, notify socket {} reachable",
        addr.to_string_lossy()
    ))
}

/// Allocate and TOUCH every page. An allocation failure is an error: the daemon exits and
/// `FailureAction` acts, which is right for a machine that cannot serve 64 MiB.
pub fn probe(bytes: usize) -> Result<f64, std::collections::TryReserveError> {
    let start = Instant::now();
    let mut buf: Vec<u8> = Vec::new();
    buf.try_reserve_exact(bytes)?;
    buf.resize(bytes, 0);
    for off in (0..bytes).step_by(PAGE_BYTES) {
        buf[off] = 1;
    }
    std::hint::black_box(&buf);
    drop(buf);
    Ok(start.elapsed().as_secs_f64())
}

/// `BB_USABLE_X_TIMEOUT_S`, never above `X_TIMEOUT_MAX_S`; anything unusable is the maximum.
pub fn x_timeout(raw: Option<&str>) -> f64 {
    raw.and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .map_or(X_TIMEOUT_MAX_S, |v| v.min(X_TIMEOUT_MAX_S))
}

/// What `xset` is run with; only these two variables reach it.
pub struct Desktop {
    pub display: Option<OsString>,
    pub xauthority: Option<OsString>,
    pub xset: OsString,
    pub timeout_s: f64,
}

impl Desktop {
    pub fn from_env() -> Self {
        Self {
            display: env::var_os("DISPLAY"),
            xauthority: env::var_os("XAUTHORITY"),
            xset: env::var_os("BB_USABLE_XSET")
                .filter(|x| Path::new(x).is_absolute())
                .unwrap_or_else(|| OsString::from(DEFAULT_XSET)),
            timeout_s: x_timeout(env::var("BB_USABLE_X_TIMEOUT_S").ok().as_deref()),
        }
    }

    /// Round trip to the X server in ms. `None` means it could not be asked, which is not "fast".
    pub fn latency_ms(&self, runner: &mut Bounded, access: &Access) -> Option<f64> {
        let display = self.display.as_ref().filter(|d| !d.is_empty())?;
        let mut command = Command::new(&self.xset);
        command
            .arg("q")
            .env_clear()
            .env("DISPLAY", display)
            .stdout(Stdio::null());
        if let Some(xauthority) = &self.xauthority {
            command.env("XAUTHORITY", xauthority);
        }
        access.apply(&mut command).ok()?;
        let start = Instant::now();
        match runner.run(&mut command, Duration::from_secs_f64(self.timeout_s), 0) {
            Ok((status, _)) => status
                .success()
                .then(|| start.elapsed().as_secs_f64() * 1000.0),
            Err(Failure::Timeout) => Some(self.timeout_s * 1000.0),
            Err(_) => None,
        }
    }
}

/// Where the daemon reads and writes. Fixed in production; synthetic in tests.
#[derive(Clone, Debug)]
pub struct Paths {
    pub psi: PathBuf,
    pub cgroup_root: PathBuf,
    pub proc_root: PathBuf,
    pub data: PathBuf,
    /// Checkout with `data/*.json` and `tools/origen_proceso.py`.
    pub repo: PathBuf,
}

impl Paths {
    pub fn from_env() -> Self {
        let var = |name: &str| env::var_os(name).filter(|v| !v.is_empty());
        let data = var("BLACKBOX_DATA").map_or_else(
            || {
                PathBuf::from(var("HOME").unwrap_or_else(|| OsString::from("/root")))
                    .join(".local/share/blackbox")
            },
            PathBuf::from,
        );
        Self {
            psi: var("BB_USABLE_PSI_PATH")
                .map_or_else(|| PathBuf::from("/proc/pressure/memory"), PathBuf::from),
            cgroup_root: PathBuf::from("/sys/fs/cgroup"),
            proc_root: PathBuf::from("/proc"),
            data,
            repo: var("BB_USABLE_REPO").map_or_else(repo_near_executable, PathBuf::from),
        }
    }
}

fn repo_near_executable() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.ancestors()
                .skip(1)
                .take(4)
                .find(|dir| dir.join("data/procesos_protegidos.json").exists())
                .map(Path::to_path_buf)
        })
        .unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
enum Start {
    Watch,
    SelfCheck,
    Exit(i32),
}

fn handle_args(args: &[OsString]) -> Start {
    if args.is_empty() {
        return Start::Watch;
    }
    if args.len() == 1 && args[0] == "--self-check" {
        return Start::SelfCheck;
    }
    if args.iter().all(|a| a == "--help" || a == "-h") {
        let _ = writeln!(std::io::stdout(), "{USAGE}");
        return Start::Exit(0);
    }
    let _ = writeln!(std::io::stderr(), "bb-usable: unknown argument\n{USAGE}");
    Start::Exit(2)
}

/// Bounded on its own: a condition that systemd has to kill leaves the unit failed.
fn run_self_check() -> i32 {
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(SELF_CHECK_DEADLINE_S));
        std::process::exit(1);
    });
    let notify = env::var_os("NOTIFY_SOCKET");
    match self_check(&Paths::from_env().psi, notify.as_deref()) {
        Ok(report) => {
            let _ = writeln!(std::io::stderr(), "[bb-usable] {report}");
            0
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr(), "[bb-usable] {why}");
            1
        }
    }
}

#[allow(dead_code)]
fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    match handle_args(&args) {
        Start::Exit(code) => std::process::exit(code),
        Start::SelfCheck => std::process::exit(run_self_check()),
        Start::Watch => {}
    }
    let mut host = Live::new(
        Paths::from_env(),
        env::var_os("NOTIFY_SOCKET"),
        stderr_logger(),
    );
    if let Err(err) = run(&mut host) {
        host.log(&format!("[bb-usable] sd_notify failed: {err}"));
        worker::flush_journal(Duration::from_secs(1));
        std::process::exit(1);
    }
}
