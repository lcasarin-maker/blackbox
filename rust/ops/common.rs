//! Shared helpers for `bb-ops` subcommands.

use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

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
        .open(path)
        .map_err(|e| format!("open({}): {e}", path.display()))?;
    let line = serde_json::to_string(value).map_err(|e| format!("serialize: {e}"))?;
    writeln!(fh, "{line}").map_err(|e| format!("write({}): {e}", path.display()))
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

pub fn send_notification(urgency: &str, title: &str, body: &str) -> bool {
    let mut cmd = Command::new("notify-send");
    cmd.args(["-u", urgency, "-a", "blackbox", title, body]);
    if let Ok(bus) = std::env::var("DBUS_SESSION_BUS_ADDRESS")
        && !bus.is_empty()
    {
        cmd.env("DBUS_SESSION_BUS_ADDRESS", bus);
    }
    match cmd.output() {
        Ok(out) => out.status.success(),
        Err(err) => {
            eprintln!("COULD_NOT_NOTIFY: {err}");
            false
        }
    }
}
