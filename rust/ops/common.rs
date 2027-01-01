//! Shared helpers for `bb-ops` subcommands.

use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_BOOT_ID_PATH: &str = "/proc/sys/kernel/random/boot_id";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Observar,
    Actuar,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Observar => "observar",
            Mode::Actuar => "actuar",
        }
    }
}

pub fn blackbox_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BLACKBOX_DATA")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".local/share/blackbox")
}

pub fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string()))
}

pub fn switches_path() -> PathBuf {
    blackbox_data_dir().join("interruptores.json")
}

pub fn switch_log_path(name: &str) -> PathBuf {
    blackbox_data_dir()
        .join("interruptores")
        .join(format!("{name}.jsonl"))
}

pub fn parse_switch_mode(text: &str, name: &str) -> Mode {
    let Ok(val) = serde_json::from_str::<Value>(text) else {
        return Mode::Off;
    };
    match val
        .get("modos")
        .and_then(|m| m.get(name))
        .and_then(Value::as_str)
    {
        Some("observar") => Mode::Observar,
        Some("actuar") => Mode::Actuar,
        _ => Mode::Off,
    }
}

pub fn read_switch_mode(name: &str) -> Mode {
    let Ok(text) = fs::read_to_string(switches_path()) else {
        return Mode::Off;
    };
    parse_switch_mode(&text, name)
}

pub fn now_epoch_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn format_utc_rfc3339(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let sod = epoch_secs % 86_400;
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

pub fn format_utc_rfc3339_now() -> String {
    format_utc_rfc3339(now_epoch_secs().max(0.0) as u64)
}

pub fn parse_rfc3339_epoch(raw: &str) -> Option<f64> {
    let s = raw.trim();
    let (date_part, rest) = s.split_once('T')?;
    let mut dp = date_part.split('-');
    let year: i64 = dp.next()?.parse().ok()?;
    let month: u32 = dp.next()?.parse().ok()?;
    let day: u32 = dp.next()?.parse().ok()?;
    if dp.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (time_part, offset_secs) = if let Some(t) = rest.strip_suffix('Z') {
        (t, 0i64)
    } else if let Some(pos) = rest.rfind('+') {
        let (t, off) = rest.split_at(pos);
        (t, parse_tz_offset(&off[1..], 1)?)
    } else if let Some(pos) = rest.rfind('-') {
        let (t, off) = rest.split_at(pos);
        (t, parse_tz_offset(&off[1..], -1)?)
    } else {
        return None;
    };
    let (hms, frac) = match time_part.split_once('.') {
        Some((a, b)) => (a, b),
        None => (time_part, ""),
    };
    let mut tp = hms.split(':');
    let hour: i64 = tp.next()?.parse().ok()?;
    let minute: i64 = tp.next()?.parse().ok()?;
    let second: i64 = tp.next()?.parse().ok()?;
    if tp.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let frac_secs = if frac.is_empty() {
        0.0
    } else if frac.bytes().all(|b| b.is_ascii_digit()) {
        format!("0.{frac}").parse::<f64>().ok()?
    } else {
        return None;
    };
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let total = days * 86_400 + hour * 3_600 + minute * 60 + second - offset_secs;
    Some(total as f64 + frac_secs)
}

fn parse_tz_offset(raw: &str, sign: i64) -> Option<i64> {
    let (hh, mm) = raw.split_once(':')?;
    let h: i64 = hh.parse().ok()?;
    let m: i64 = mm.parse().ok()?;
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return None;
    }
    Some(sign * (h * 3_600 + m * 60))
}

pub fn append_jsonl_row(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create_dir_all({}): {e}", parent.display()))?;
    }
    let mut fh = OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("open({}): {e}", path.display()))?;
    let line = serde_json::to_string(value).map_err(|e| format!("serialize: {e}"))?;
    // One write so that two appenders never interleave inside a row.
    fh.write_all(format!("{line}\n").as_bytes())
        .map_err(|e| format!("write({}): {e}", path.display()))
}

pub fn registra_switch(name: &str, mut event: Value, dir: Option<&Path>) -> Result<(), String> {
    let path = match dir {
        Some(d) => d.join(format!("{name}.jsonl")),
        None => switch_log_path(name),
    };
    if let Some(obj) = event.as_object_mut() {
        obj.entry("ts".to_string())
            .or_insert_with(|| json!(format_utc_rfc3339_now()));
    }
    append_jsonl_row(&path, &event)
}

pub fn read_trimmed(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn read_boot_id(strip_dashes: bool) -> Option<String> {
    let raw = read_trimmed(Path::new(DEFAULT_BOOT_ID_PATH))?;
    if strip_dashes {
        Some(raw.replace('-', ""))
    } else {
        Some(raw)
    }
}

pub fn kernel_release() -> String {
    let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: `uts` is properly initialized and writable.
    if unsafe { libc::uname(&mut uts) } != 0 {
        return String::new();
    }
    let bytes: Vec<u8> = uts
        .release
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn run_cmd(program: &str, args: &[&str]) -> Option<(i32, String, String)> {
    let out = Command::new(program).args(args).output().ok()?;
    let code = out.status.code().unwrap_or(-1);
    Some((
        code,
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

pub fn modinfo_field(target: &str, field: &str) -> Option<String> {
    let (code, stdout, _) = if field == "-n" {
        run_cmd("modinfo", &["-n", target])?
    } else {
        run_cmd("modinfo", &["-F", field, target])?
    };
    if code != 0 {
        return None;
    }
    let line = stdout.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.to_string())
}

const NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs `program` with the `notify-send` arguments under a deadline; its stderr reaches the journal.
pub fn notify(
    program: &[&str],
    timeout: Duration,
    urgency: &str,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let mut argv = program.to_vec();
    argv.extend(["-u", urgency, "-a", "blackbox", title, body]);
    let mut spec = Bounded::new(&argv, timeout, 4096);
    spec.inherit_stderr = true;
    match run_bounded(spec) {
        Ok(ran) if ran.code == 0 => Ok(()),
        Ok(ran) => Err(format!("notify-send exit {}", ran.code)),
        Err(err) => Err(format!("notify-send {err}")),
    }
}

pub fn notify_desktop(urgency: &str, title: &str, body: &str) -> Result<(), String> {
    notify(&["notify-send"], NOTIFY_TIMEOUT, urgency, title, body)
}

pub fn send_notification(urgency: &str, title: &str, body: &str) -> bool {
    notify_desktop(urgency, title, body)
        .inspect_err(|err| eprintln!("COULD_NOT_NOTIFY: {err}"))
        .is_ok()
}

/// A child process with a deadline, a stdout cap and, optionally, a file size cap.
pub struct Bounded<'a> {
    pub argv: &'a [&'a str],
    pub timeout: Duration,
    pub max_stdout: usize,
    pub env: &'a [(&'a str, &'a str)],
    pub stdin: Option<&'a [u8]>,
    pub inherit_stderr: bool,
    pub max_file_size: Option<u64>,
}

impl<'a> Bounded<'a> {
    pub fn new(argv: &'a [&'a str], timeout: Duration, max_stdout: usize) -> Self {
        Bounded {
            argv,
            timeout,
            max_stdout,
            env: &[],
            stdin: None,
            inherit_stderr: false,
            max_file_size: None,
        }
    }
}

#[derive(Debug)]
pub struct Ran {
    /// Exit code, or -1 when a signal ended the child.
    pub code: i32,
    pub stdout: String,
}

#[derive(Debug)]
pub enum RunError {
    Spawn(std::io::Error),
    Timeout,
    /// The child wrote more than `max_stdout`: a cut answer is never handed over.
    Truncated,
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Spawn(err) => write!(f, "spawn: {err}"),
            RunError::Timeout => write!(f, "timeout"),
            RunError::Truncated => write!(f, "output over the cap"),
        }
    }
}

/// Runs `spec` in its own process group. The deadline covers stdin and stdout, and nothing of the group
/// outlives the call.
pub fn run_bounded(spec: Bounded<'_>) -> Result<Ran, RunError> {
    let deadline = Instant::now() + spec.timeout;
    let mut cmd = Command::new(spec.argv[0]);
    cmd.args(&spec.argv[1..])
        .envs(spec.env.iter().copied())
        .process_group(0)
        .stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(if spec.inherit_stderr {
            Stdio::inherit()
        } else {
            Stdio::null()
        });
    let file_cap = spec.max_file_size;
    // SAFETY: only async-signal-safe calls run between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            if let Some(cap) = file_cap {
                let limit = libc::rlimit {
                    rlim_cur: cap,
                    rlim_max: cap,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(RunError::Spawn)?;
    let group = child.id() as i32;
    if let (Some(data), Some(mut pipe)) = (spec.stdin, child.stdin.take()) {
        let data = data.to_vec();
        // Written aside so that a child that never reads cannot outlive the deadline.
        std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        });
    }
    let mut out = child.stdout.take().expect("stdout is piped");
    let cap = spec.max_stdout;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut truncated = false;
        let mut buf = [0u8; 8192];
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
            let room = cap - kept.len();
            truncated |= n > room;
            kept.extend_from_slice(&buf[..n.min(room)]);
        }
        let _ = tx.send((kept, truncated));
    });
    let kill_group = || {
        // SAFETY: plain syscall on the group created above.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                kill_group();
                let _ = child.wait();
                return Err(RunError::Timeout);
            }
        }
    };
    let received = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    // Also after a good exit: a descendant left behind, or one still holding the pipe, dies here.
    kill_group();
    let Ok((kept, truncated)) = received else {
        return Err(RunError::Timeout);
    };
    if truncated {
        return Err(RunError::Truncated);
    }
    Ok(Ran {
        code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&kept).into_owned(),
    })
}

fn temp_beside(path: &Path) -> std::io::Result<PathBuf> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    Ok(parent.join(format!(".tmp-{name}-{}", unique_suffix())))
}

/// Fills a synced temporary file and hands it to `install`. Only a temporary created here is removed.
fn through_temp(
    tmp: &Path,
    data: &[u8],
    mode: u32,
    install: impl FnOnce(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut fh = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(tmp)?;
    let done = fh
        .set_permissions(fs::Permissions::from_mode(mode))
        .and_then(|()| fh.write_all(data))
        .and_then(|()| fh.sync_all())
        .and_then(|()| install(tmp));
    if done.is_err() {
        let _ = fs::remove_file(tmp);
    }
    done
}

/// Replaces `path` atomically, keeping the permissions it already has (0644 when new).
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mode = match fs::metadata(path) {
        Ok(meta) => meta.permissions().mode() & 0o7777,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => 0o644,
        Err(err) => return Err(err),
    };
    through_temp(&temp_beside(path)?, data, mode, |tmp| fs::rename(tmp, path))
}

/// Publishes `path` complete or not at all, and never over an existing file (`AlreadyExists`).
pub fn write_exclusive(path: &Path, data: &[u8]) -> std::io::Result<()> {
    through_temp(&temp_beside(path)?, data, 0o644, |tmp| {
        fs::hard_link(tmp, path)?;
        fs::remove_file(tmp)
    })
}

pub fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

/// JSON with one-space indentation, the layout of the Python state files.
pub fn to_json_indent1(value: &Value) -> String {
    // Strings never hold a raw newline, so leading spaces are only indentation.
    let pretty = format!("{value:#}");
    let lines: Vec<String> = pretty
        .lines()
        .map(|line| {
            let text = line.trim_start_matches(' ');
            format!("{}{text}", " ".repeat((line.len() - text.len()) / 2))
        })
        .collect();
    lines.join("\n")
}

#[cfg(test)]
pub fn test_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bb-ops-test-{label}-{}", unique_suffix()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_bounded_enforces_deadline_output_cap_and_file_cap() {
        let slow = ["sh", "-c", "sleep 30 & sleep 30"];
        let start = Instant::now();
        let res = run_bounded(Bounded::new(&slow, Duration::from_millis(200), 64));
        assert!(matches!(res, Err(RunError::Timeout)), "{res:?}");
        assert!(start.elapsed() < Duration::from_secs(5));

        let loud = ["head", "-c", "100000", "/dev/zero"];
        let res = run_bounded(Bounded::new(&loud, Duration::from_secs(10), 10));
        assert!(matches!(res, Err(RunError::Truncated)), "{res:?}");
        let exact = run_bounded(Bounded::new(&loud, Duration::from_secs(10), 100_000)).unwrap();
        assert_eq!((exact.code, exact.stdout.len()), (0, 100_000));

        let dir = test_dir("fsize");
        let target = dir.join("big");
        let script = format!("head -c 5000 /dev/zero > {}", target.display());
        let argv = ["sh", "-c", script.as_str()];
        let mut spec = Bounded::new(&argv, Duration::from_secs(10), 10);
        spec.max_file_size = Some(1000);
        assert_ne!(run_bounded(spec).unwrap().code, 0);
        assert!(fs::metadata(&target).unwrap().len() <= 1000);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_deadline_covers_a_child_that_never_reads_stdin() {
        let input = vec![b'a'; 1 << 20];
        let argv = ["sh", "-c", "sleep 5"];
        let mut spec = Bounded::new(&argv, Duration::from_millis(100), 64);
        spec.stdin = Some(&input);
        let start = Instant::now();
        let res = run_bounded(spec);
        assert!(matches!(res, Err(RunError::Timeout)), "{res:?}");
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn nothing_of_the_process_group_outlives_the_call() {
        let dir = test_dir("group");
        // A descendant that closed the pipe (the child ends well) and one that holds it (timeout).
        for (label, redirect, timeout_ms) in
            [("closed", ">/dev/null 2>&1", 5000), ("held", "", 100)]
        {
            let marker = dir.join(label);
            let script = format!("(sleep 0.4; echo late > \"$1\") {redirect} & exit 0");
            let argv = ["sh", "-c", script.as_str(), "sh", marker.to_str().unwrap()];
            let res = run_bounded(Bounded::new(&argv, Duration::from_millis(timeout_ms), 64));
            assert_eq!(res.is_ok(), label == "closed", "{label}: {res:?}");
            std::thread::sleep(Duration::from_millis(700));
            assert!(!marker.exists(), "{label}: a descendant survived");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_keep_permissions_never_follow_and_clean_only_their_own() {
        let dir = test_dir("writes");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let private = dir.join("private");
        fs::write(&private, "old").unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&private, b"new").unwrap();
        assert_eq!(
            (
                mode(&private),
                fs::read_to_string(&private).unwrap().as_str()
            ),
            (0o600, "new")
        );
        let fresh = dir.join("fresh");
        write_atomic(&fresh, b"x").unwrap();
        assert_eq!(mode(&fresh), 0o644);

        let err = write_exclusive(&fresh, b"y").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&fresh).unwrap(), "x");
        write_exclusive(&dir.join("once"), b"y").unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);

        let foreign = dir.join("foreign-temporary");
        fs::write(&foreign, "theirs").unwrap();
        assert!(through_temp(&foreign, b"mine", 0o644, |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(&foreign).unwrap(), "theirs");

        let link = dir.join("log.jsonl");
        std::os::unix::fs::symlink(&private, &link).unwrap();
        assert!(append_jsonl_row(&link, &json!({"a": 1})).is_err());
        assert_eq!(fs::read_to_string(&private).unwrap(), "new");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_notification_is_bounded_and_its_failure_is_returned() {
        let send = |script: &str| {
            let program = ["sh", "-c", script];
            notify(&program, Duration::from_millis(300), "low", "t", "b")
        };
        assert_eq!(send("exit 0"), Ok(()));
        assert_eq!(send("exit 3"), Err("notify-send exit 3".to_string()));
        let start = Instant::now();
        assert_eq!(send("sleep 5"), Err("notify-send timeout".to_string()));
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
