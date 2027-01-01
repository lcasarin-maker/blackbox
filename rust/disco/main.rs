//! Disk watcher: measure, decide the alert level, run a read-only cleanup review, send one notice per level change.
//! The only files it writes are its own state and reports, inside its state directory.
pub mod attrib;
pub mod crash_trend;
pub mod indice;
mod review;
pub mod wd_ttl;

use serde_json::{Value, json};
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Thresholds voted in DECISIONS.md (2026-11-26); index is the alert level.
const THRESHOLDS: [f64; 4] = [0.0, 85.0, 92.0, 96.0];
const LEVEL_NAMES: [&str; 4] = ["normal", "aviso", "urgente", "critico"];
const HYSTERESIS_PCT: f64 = 2.0;
const DAYS_LIMIT: f64 = 7.0;
const DAYS_HYSTERESIS: f64 = 1.0;
/// Shorter windows turn one download into a "disk full this week" estimate.
const MIN_TREND_S: u64 = 6 * 3600;
const TREND_WINDOW_S: u64 = 24 * 3600;
const SCHEMA: &str = "bb-estado-disco/2";

pub struct Config {
    pub root: PathBuf,
    pub scan_roots: Vec<PathBuf>,
    pub state_dir: PathBuf,
    pub review_budget: Duration,
    /// A dry run keeps the state untouched so it cannot swallow a later real notice.
    pub dry_run: bool,
}

#[derive(Clone, Copy)]
pub struct Sample {
    pub used: u64,
    pub avail: u64,
}

impl Sample {
    /// Same ratio `df` prints: blocks reserved for root do not count as free space.
    pub fn pct(&self) -> f64 {
        self.used as f64 * 100.0 / (self.used + self.avail) as f64
    }
}

pub fn measure(root: &Path) -> Result<Sample, String> {
    let path = CString::new(root.as_os_str().as_bytes()).map_err(|_| "path contains NUL".to_string())?;
    // SAFETY: `path` is NUL terminated and `st` is a plain struct the call fills.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut st) } != 0 {
        return Err(format!("statvfs {}: {}", root.display(), std::io::Error::last_os_error()));
    }
    let used = st.f_blocks.saturating_sub(st.f_bfree) * st.f_frsize;
    let avail = st.f_bavail * st.f_frsize;
    if st.f_blocks == 0 || used + avail == 0 {
        return Err(format!("statvfs {}: zero-sized filesystem", root.display()));
    }
    Ok(Sample { used, avail })
}

/// A level is entered at its threshold and left only `HYSTERESIS_PCT` below it.
pub fn capacity_level(pct: f64, previous: usize) -> usize {
    let raw = (1..THRESHOLDS.len()).rev().find(|&l| pct >= THRESHOLDS[l]).unwrap_or(0);
    let held = (1..=previous.min(THRESHOLDS.len() - 1))
        .rev()
        .find(|&l| pct > THRESHOLDS[l] - HYSTERESIS_PCT)
        .unwrap_or(0);
    raw.max(held)
}

/// Days left at the growth rate of the trend window; infinite when not growing, `None` when the window is too short.
pub fn days_left(samples: &[(u64, u64)], avail: u64) -> Option<f64> {
    let (first, last) = (samples.first()?, samples.last()?);
    let span = last.0.checked_sub(first.0)?;
    if span < MIN_TREND_S {
        return None;
    }
    if last.1 <= first.1 {
        return Some(f64::INFINITY);
    }
    Some(avail as f64 / ((last.1 - first.1) as f64 / span as f64) / 86400.0)
}

fn days_alarm(days: Option<f64>, previous: bool) -> bool {
    match days {
        Some(d) => d < DAYS_LIMIT || (previous && d < DAYS_LIMIT + DAYS_HYSTERESIS),
        None => previous,
    }
}

pub struct Outcome {
    pub level: usize,
    pub notice: Option<String>,
    pub report: Option<PathBuf>,
    pub future_samples: usize,
}

fn is_own_temporary_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".tmp-") else {
        return false;
    };
    let Some((pid, stamp)) = rest.split_once('-') else {
        return false;
    };
    !pid.is_empty()
        && !stamp.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && stamp.bytes().all(|b| b.is_ascii_digit())
}

fn remove_own_temporary(path: &Path) {
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
        && path.file_name().and_then(|n| n.to_str()).is_some_and(is_own_temporary_name)
    {
        let _ = fs::remove_file(path);
    }
}

fn clean_orphan_temporaries(state_dir: &Path) {
    let Ok(entries) = fs::read_dir(state_dir) else {
        return;
    };
    for entry in entries.flatten() {
        remove_own_temporary(&entry.path());
    }
}

/// Atomic replace of one of our own files (state or report) through our own temporary file.
fn write_own(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let temporary = path.with_file_name(format!(".tmp-{}-{stamp}", std::process::id()));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all()).and_then(|_| fs::rename(&temporary, path));
    if result.is_err() { remove_own_temporary(&temporary); }
    result
}

fn validate_state(v: &Value) -> Result<(), String> {
    if v.get("capacity_level").and_then(Value::as_u64).is_none() {
        return Err("state malformed: missing or invalid capacity_level".into());
    }
    if v.get("days_alarm").and_then(Value::as_bool).is_none() {
        return Err("state malformed: missing or invalid days_alarm".into());
    }
    if v.get("level").and_then(Value::as_u64).is_none() {
        return Err("state malformed: missing or invalid level".into());
    }
    if v.get("reviewed_level").and_then(Value::as_u64).is_none() {
        return Err("state malformed: missing or invalid reviewed_level".into());
    }
    let Some(samples) = v.get("samples").and_then(Value::as_array) else {
        return Err("state malformed: missing or invalid samples".into());
    };
    if !samples.iter().all(|s| {
        s.as_array()
            .is_some_and(|a| a.len() == 2 && a[0].as_u64().is_some() && a[1].as_u64().is_some())
    }) {
        return Err("state malformed: invalid sample entry".into());
    }
    if v.get("report").is_some_and(|r| !r.is_null() && !r.is_string()) {
        return Err("state malformed: invalid report".into());
    }
    if v.get("last_notice_ts").is_some_and(|t| !t.is_null() && t.as_u64().is_none()) {
        return Err("state malformed: invalid last_notice_ts".into());
    }
    if v.get("announced_days").is_some_and(|a| !a.is_null() && a.as_bool().is_none()) {
        return Err("state malformed: invalid announced_days".into());
    }
    Ok(())
}

pub fn run(
    cfg: &Config,
    sample: Result<Sample, String>,
    now: u64,
    send: &mut dyn FnMut(&str) -> Result<(), String>,
) -> Result<Outcome, String> {
    if cfg.state_dir.to_str().is_none() {
        return Err("state directory path is not valid UTF-8".to_string());
    }
    let sample = sample.map_err(|e| format!("measurement impossible: {e}"))?;
    if !cfg.dry_run {
        fs::create_dir_all(&cfg.state_dir).map_err(|e| format!("state directory: {e}"))?;
        clean_orphan_temporaries(&cfg.state_dir);
    }
    let state_file = cfg.state_dir.join("estado_disco.json");
    let mut state_error = None;
    let previous: Value = match fs::read(&state_file) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) if v["esquema"] == SCHEMA => {
                if let Err(e) = validate_state(&v) {
                    state_error = Some(e);
                }
                v
            }
            Ok(_) => { state_error = Some("state schema mismatch".to_string()); Value::Null },
            Err(e) => { state_error = Some(format!("state corrupt: {e}")); Value::Null },
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(e) => { state_error = Some(format!("state unreadable: {e}")); Value::Null },
    };
    let number = |key: &str| previous[key].as_u64().unwrap_or(0) as usize;

    let future_samples = previous["samples"].as_array().into_iter().flatten()
        .filter(|s| s[0].as_u64().is_some_and(|ts| ts > now)).count();
    if future_samples > 0 { eprintln!("bb-disco: discarded {future_samples} future sample(s)"); }
    let mut samples: Vec<(u64, u64)> = previous["samples"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some((s[0].as_u64()?, s[1].as_u64()?)))
        .filter(|s| s.0 < now && now - s.0 <= TREND_WINDOW_S)
        .collect();
    samples.push((now, sample.used));
    let days = days_left(&samples, sample.avail);

    let pct = sample.pct();
    let capacity = capacity_level(pct, number("capacity_level"));
    let short = days_alarm(days, previous["days_alarm"].as_bool().unwrap_or(false));
    let level = capacity.max(usize::from(short));
    let notified = number("level");

    let mut reviewed = number("reviewed_level").min(level);
    let review_due = level > reviewed;
    let mut report = previous["report"].as_str().map(PathBuf::from)
        .filter(|path| path.parent() == Some(cfg.state_dir.as_path()) && path.file_name().is_some());
    // A review that failed or was interrupted keeps its path, so the notice already sent stays true.
    if !cfg.dry_run && review_due && report.as_ref().is_none_or(|path| path.exists()) {
        report = Some(cfg.state_dir.join(format!("revision-{now}.txt")));
    }

    // The notice goes first: a review takes minutes and an alert must not wait for it.
    let mut notice = None;
    let mut send_error = None;
    let mut announced = notified;
    let mut notice_ts = previous["last_notice_ts"].as_u64();
    let mut announced_days = previous["announced_days"].as_bool().unwrap_or_else(|| previous["days_alarm"].as_bool().unwrap_or(false));
    if !short { announced_days = false; }
    if level != notified || (short && !announced_days) {
        let eta = days.filter(|d| d.is_finite()).map(|d| format!(", ~{d:.1} días restantes")).unwrap_or_default();
        let mut text = format!(
            "ATOM disco {} (antes {}): {pct:.1} % usado, {:.0} GB libres{eta}.",
            LEVEL_NAMES[level].to_uppercase(),
            LEVEL_NAMES[notified.min(3)],
            sample.avail as f64 / 1e9,
        );
        if let Some(path) = report.as_ref().filter(|_| level > notified) {
            let lead = if review_due { "Revisión de limpieza en curso; el informe quedará en" } else { "Revisión de limpieza:" };
            text.push_str(&format!(" {lead} {}", path.display()));
        }
        match send(&text) {
            Ok(()) => {
                announced = level;
                announced_days = short;
                notice_ts = Some(now);
            }
            Err(e) => send_error = Some(format!("notice not delivered: {e}")),
        }
        notice = Some(text);
    }

    let save = |reviewed: usize| {
        if cfg.dry_run {
            return Ok(());
        }
        let state = json!({
            "esquema": SCHEMA, "ts": now, "pct_usado": pct, "libre_bytes": sample.avail,
            "usado_bytes": sample.used, "days_left": days.filter(|d| d.is_finite()),
            "capacity_level": capacity, "days_alarm": short, "announced_days": announced_days, "level": announced,
            "reviewed_level": reviewed, "report": report, "last_notice_ts": notice_ts, "samples": samples,
        });
        write_own(&state_file, state.to_string().as_bytes()).map_err(|e| format!("state not saved: {e}"))
    };
    // Saved before the review so that an interruption does not repeat the notice.
    if let Err(e) = save(reviewed) {
        let errors: Vec<String> = [state_error, send_error, Some(e)].into_iter().flatten().collect();
        return Err(errors.join("; "));
    }

    let mut review_error = None;
    if let Some(path) = report.as_ref().filter(|_| review_due && !cfg.dry_run) {
        let written = review::build_report(&cfg.root, &cfg.scan_roots, sample.used, cfg.review_budget, now)
            .and_then(|text| write_own(path, text.as_bytes()));
        match written {
            Ok(()) => {
                reviewed = level;
                save(reviewed)?;
            }
            Err(e) => review_error = Some(format!("cleanup review failed: {e}")),
        }
    }
    if !cfg.dry_run
        && let Err(e) = attrib::record_growth(&cfg.state_dir, &attrib::AttribConfig::default_for(&cfg.root), now)
    {
        eprintln!("bb-disco: {e}");
    }
    let errors: Vec<String> = [state_error, send_error, review_error].into_iter().flatten().collect();
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(Outcome { level, notice, report, future_samples })
}

/// Posts to the shared ntfy channel. The address travels on curl's stdin: never in argv, output or errors.
pub fn send_ntfy(channel_file: &Path, curl: &Path, message: &str) -> Result<(), String> {
    let url = fs::read_to_string(channel_file).map_err(|e| format!("channel file: {}", e.kind()))?;
    let url = url.trim();
    if !url.starts_with("https://") || url.contains(['"', '\\', '\n']) {
        return Err("channel file does not hold an https address".into());
    }
    let body = message.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    let config = format!(
        "url = \"{url}\"\nheader = \"Title: bb-disco\"\nheader = \"Priority: high\"\ndata-binary = \"{body}\"\n"
    );
    let mut child = Command::new(curl)
        .args(["-q", "--silent", "--fail", "--max-time", "10", "--output", "/dev/null", "--write-out", "%{http_code}", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("curl: {}", e.kind()))?;
    child
        .stdin
        .take()
        .ok_or("curl: no stdin")?
        .write_all(config.as_bytes())
        .map_err(|e| format!("curl: {}", e.kind()))?;
    let output = child.wait_with_output().map_err(|e| format!("curl: {}", e.kind()))?;
    if output.status.success() && output.stdout.len() == 3 && output.stdout[0] == b'2' && output.stdout[1..].iter().all(u8::is_ascii_digit) {
        Ok(())
    } else { Err("curl failed or returned a non-2xx response".into()) }
}

const USAGE: &str = "usage: bb-disco [--dry-run] [--root DIR] [--state-dir DIR]\n       bb-disco crash-trend [--reboots PATH] [--json]\n       bb-disco wd-ttl [--wd-root PATH] [--ttl-days N] [--json]\n       bb-disco indice scan [--db PATH] [--root LABEL=PATH ...] [--import-manifest LABEL=PATH ...] [--json]\n       bb-disco indice query <PATTERN> [--db PATH] [--device LABEL] [--limit N] [--json]\n       bb-disco indice stats [--db PATH] [--json]";

#[cfg_attr(test, allow(dead_code))]
fn main() -> ExitCode {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let data = std::env::var_os("BLACKBOX_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share/blackbox"));
    let mut args = std::env::args_os().skip(1).peekable();
    match args.peek().and_then(|a| a.to_str()) {
        Some("crash-trend") => {
            args.next();
            return crash_trend::cli(args, &data);
        }
        Some("wd-ttl") => {
            args.next();
            return wd_ttl::cli(args);
        }
        Some("indice") => {
            args.next();
            return indice::cli(args);
        }
        _ => {}
    }
    let mut cfg = Config {
        root: PathBuf::from("/"),
        scan_roots: Vec::new(),
        state_dir: data.join("disco"),
        review_budget: Duration::from_secs(1800),
        dry_run: false,
    };
    while let Some(arg) = args.next() {
        match (arg.to_str(), arg.to_str() == Some("--dry-run")) {
            (_, true) => cfg.dry_run = true,
            (Some("--root"), _) => match args.next() {
                Some(value) => cfg.root = value.into(),
                None => return usage(),
            },
            (Some("--state-dir"), _) => match args.next() {
                Some(value) => cfg.state_dir = value.into(),
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    // The likeliest places go first so that a review cut by its time budget still covers them.
    cfg.scan_roots = if cfg.root == Path::new("/") {
        vec![home.clone(), "/srv".into(), "/var".into(), "/".into()]
    } else {
        vec![cfg.root.clone()]
    };
    let channel = home.join(".config/blackbox/ntfy_url");
    let dry_run = cfg.dry_run;
    let mut send = |message: &str| {
        if dry_run { println!("notice (not sent): {message}"); Ok(()) } else { send_ntfy(&channel, Path::new("curl"), message) }
    };
    let now = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs(),
        Err(_) => { eprintln!("bb-disco: clock before Unix epoch"); return ExitCode::from(2); }
    };
    match run(&cfg, measure(&cfg.root), now, &mut send) {
        Ok(outcome) => {
            println!("level={}", LEVEL_NAMES[outcome.level]);
            if let Some(notice) = outcome.notice.filter(|_| !dry_run) {
                println!("notice sent: {notice}");
            }
            if let Some(report) = outcome.report.filter(|_| !dry_run) {
                println!("report={}", report.display());
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("bb-disco: {e}");
            ExitCode::from(2)
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(64)
}
