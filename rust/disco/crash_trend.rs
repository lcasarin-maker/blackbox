//! Crash streak / accelerating degradation detector over blackbox's append-only `reboots.jsonl`.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const EXPECTED_SCHEMA: &str = "bb-reboot/1";
const ACCEL_RATIO: f64 = 2.0;
const MIN_STREAK_CRASHES: usize = 3;

/// Days since 1970-01-01 (Unix epoch) for a validated Gregorian calendar date.
pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day > max_day {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn parse_digits(s: &str, len: usize) -> Option<u64> {
    if s.len() != len || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u64>().ok()
}

/// Parse an ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SS[.frac](Z|±HH:MM)`) into Unix seconds.
fn parse_iso_utc(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.len() < 20 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let year = parse_digits(&s[0..4], 4)? as i64;
    let month = parse_digits(&s[5..7], 2)? as u32;
    let day = parse_digits(&s[8..10], 2)? as u32;
    let days = days_from_civil(year, month, day)?;

    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let hour = parse_digits(&s[11..13], 2)?;
    let min = parse_digits(&s[14..16], 2)?;
    let sec = parse_digits(&s[17..19], 2)?;
    if hour > 23 || min > 59 || sec > 60 {
        return None;
    }

    let rest = &s[19..];
    let (frac, tz) = if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let frac_str = format!("0.{}", &after_dot[..digits]);
        (frac_str.parse::<f64>().ok()?, &after_dot[digits..])
    } else {
        (0.0, rest)
    };

    let offset_secs: i64 = if tz.eq_ignore_ascii_case("Z") {
        0
    } else if tz.starts_with('+') || tz.starts_with('-') {
        let sign = if tz.starts_with('+') { 1 } else { -1 };
        let body = &tz[1..];
        let (oh, om) = if body.len() == 5 && body.as_bytes()[2] == b':' {
            (parse_digits(&body[0..2], 2)?, parse_digits(&body[3..5], 2)?)
        } else if body.len() == 4 {
            (parse_digits(&body[0..2], 2)?, parse_digits(&body[2..4], 2)?)
        } else {
            return None;
        };
        if oh > 23 || om > 59 {
            return None;
        }
        sign * (oh as i64 * 3600 + om as i64 * 60)
    } else {
        return None;
    };

    Some((days * 86_400 + hour as i64 * 3600 + min as i64 * 60 + sec as i64 - offset_secs) as f64 + frac)
}

fn normalize_boot_id(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    let norm: String = raw.trim().chars().filter(|&c| c != '-').flat_map(char::to_lowercase).collect();
    (!norm.is_empty()).then_some(norm)
}

fn json_truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Null) | None => false,
    }
}

fn round_to(value: f64, decimals: u32) -> f64 {
    let factor = 10_f64.powi(decimals as i32);
    (value * factor).round() / factor
}

/// Apply the append-only ledger rules (`anula: true` + `corrige_linea`) and return surviving rows in line order.
pub fn active_verdicts(content: &str) -> Result<Vec<Value>, String> {
    let mut active: HashMap<String, (u64, Value)> = HashMap::new();
    for (idx, line) in content.lines().enumerate() {
        let lineno = (idx + 1) as u64;
        if line.trim().is_empty() {
            continue;
        }
        let row: Value = serde_json::from_str(line)
            .map_err(|e| format!("line {lineno}: invalid JSON: {e}"))?;
        let Some(obj) = row.as_object() else {
            return Err(format!("line {lineno}: row is not a JSON object"));
        };
        let Some(boot_id) = normalize_boot_id(obj.get("boot_id")) else {
            continue;
        };
        if obj.get("anula").and_then(Value::as_bool) == Some(true) {
            let valid = obj
                .get("corrige_linea")
                .and_then(Value::as_u64)
                .is_some_and(|target| {
                    target >= 1
                        && target < lineno
                        && active.get(&boot_id).is_some_and(|(prev_line, _)| *prev_line == target)
                });
            if valid {
                active.remove(&boot_id);
            }
            continue;
        }
        if obj.get("anula").is_some_and(|v| !v.is_boolean()) || obj.contains_key("corrige_linea") {
            continue;
        }
        active.insert(boot_id, (lineno, row));
    }
    let mut rows: Vec<(u64, Value)> = active.into_values().collect();
    rows.sort_by_key(|(lineno, _)| *lineno);
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}

fn classify_crash(row: &Value) -> Option<&'static str> {
    if let Some(schema) = row.get("esquema")
        && schema.as_str() != Some(EXPECTED_SCHEMA)
    {
        return None;
    }
    if json_truthy(row.get("journal_danado")) {
        return Some("journal_danado");
    }
    if json_truthy(row.get("panic_linea")) {
        return Some("panic");
    }
    if row.get("crash_confirmado").and_then(Value::as_bool) == Some(true) {
        return Some("crash");
    }
    if row.get("cierre_pid1").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    if row.get("cierre_pid1").and_then(Value::as_bool) == Some(false) {
        return Some("sin_senal");
    }
    if let Some(label) = row.get("etiqueta").and_then(Value::as_str)
        && (label.starts_with("CORTE_") || label.starts_with("PANIC") || label == "CONGELAMIENTO")
    {
        return Some("unclean");
    }
    None
}

fn duration_secs(row: &Value) -> Option<f64> {
    if let Some(secs) = row.get("duracion_s").and_then(Value::as_f64)
        && secs.is_finite()
        && secs > 0.0
    {
        return Some(secs);
    }
    if let (Some(start), Some(end)) = (
        row.get("hora_inicio").and_then(Value::as_str).and_then(parse_iso_utc),
        row.get("hora_fin_registrada").and_then(Value::as_str).and_then(parse_iso_utc),
    ) {
        let diff = end - start;
        if diff.is_finite() && diff > 0.0 {
            return Some(diff);
        }
    }
    if let Some(hours) = row.get("duracion_h").and_then(Value::as_f64)
        && hours.is_finite()
        && hours > 0.0
    {
        return Some(hours * 3600.0);
    }
    None
}

/// Detect a trailing streak of >= 3 intervals each shrinking by >= 2.0x.
pub fn degradation_trend(intervals_secs: &[f64]) -> Option<Value> {
    if intervals_secs.len() < MIN_STREAK_CRASHES {
        return None;
    }
    let mut i = intervals_secs.len() - 1;
    let mut ratios = Vec::new();
    while i > 0 {
        let (prev, curr) = (intervals_secs[i - 1], intervals_secs[i]);
        if !curr.is_finite() || !prev.is_finite() || curr <= 0.0 || prev / curr < ACCEL_RATIO {
            break;
        }
        ratios.push(prev / curr);
        i -= 1;
    }
    if ratios.len() < MIN_STREAK_CRASHES - 1 {
        return None;
    }
    ratios.reverse();
    let streak: Vec<f64> = intervals_secs[i..].iter().map(|&v| round_to(v, 1)).collect();
    let rounded_ratios: Vec<f64> = ratios.iter().map(|&r| round_to(r, 3)).collect();
    let min_ratio = ratios.iter().copied().fold(f64::INFINITY, f64::min);
    Some(json!({
        "event": "degradacion_acelerada",
        "streak_len": streak.len(),
        "intervals_secs": streak,
        "ratios": rounded_ratios,
        "min_ratio": round_to(min_ratio, 3),
        "threshold_ratio": ACCEL_RATIO,
    }))
}

pub fn analyze(reboots_path: &Path) -> Result<Value, Value> {
    let content = fs::read_to_string(reboots_path).map_err(|e| {
        json!({
            "status": "could_not_run",
            "error": format!("failed to read {}: {e}", reboots_path.display()),
            "degradation_trend": Value::Null,
            "recent_crashes": [],
            "intervals_secs": [],
        })
    })?;
    let active = active_verdicts(&content).map_err(|e| {
        json!({
            "status": "could_not_run",
            "error": format!("{}: {e}", reboots_path.display()),
            "degradation_trend": Value::Null,
            "recent_crashes": [],
            "intervals_secs": [],
        })
    })?;

    let mut recent_crashes = Vec::new();
    let mut intervals_secs = Vec::new();
    for row in active {
        let Some(diag) = classify_crash(&row) else {
            continue;
        };
        let dur = duration_secs(&row);
        if let Some(secs) = dur {
            intervals_secs.push(round_to(secs, 1));
        }
        recent_crashes.push(json!({
            "boot_id": row.get("boot_id").cloned().unwrap_or(Value::Null),
            "diagnostico": diag,
            "duracion_s": dur.map(|s| round_to(s, 1)),
            "etiqueta": row.get("etiqueta").cloned().unwrap_or(Value::Null),
        }));
    }

    let trend = degradation_trend(&intervals_secs);
    let status = if trend.is_some() { "alert" } else { "ok" };
    Ok(json!({
        "status": status,
        "degradation_trend": trend,
        "recent_crashes": recent_crashes,
        "intervals_secs": intervals_secs,
    }))
}

pub fn cli(mut args: impl Iterator<Item = OsString>, data_dir: &Path) -> ExitCode {
    let mut reboots_path = data_dir.join("reboots.jsonl");
    let mut as_json = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => as_json = true,
            Some("--reboots") => match args.next() {
                Some(value) => reboots_path = PathBuf::from(value),
                None => return super::usage(),
            },
            _ => return super::usage(),
        }
    }
    match analyze(&reboots_path) {
        Ok(report) => {
            if as_json {
                println!("{report}");
            } else {
                let status = report["status"].as_str().unwrap_or("ok");
                let count = report["recent_crashes"].as_array().map_or(0, Vec::len);
                let trend = if let Some(t) = report["degradation_trend"].as_object() {
                    format!(
                        "streak={} min_ratio={}",
                        t["streak_len"].as_u64().unwrap_or(0),
                        t["min_ratio"].as_f64().unwrap_or(0.0)
                    )
                } else {
                    "none".to_string()
                };
                println!("status={status} crashes={count} trend={trend}");
            }
            ExitCode::SUCCESS
        }
        Err(report) => {
            if as_json {
                println!("{report}");
            } else {
                eprintln!("bb-disco crash-trend: {}", report["error"].as_str().unwrap_or("error"));
            }
            ExitCode::from(2)
        }
    }
}
