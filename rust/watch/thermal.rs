//! Consolidated thermal monitor: telemetry/sysfs reader, desktop alerts, and CPU slice quota governor.

#[path = "thermal_action.rs"]
mod thermal_action;

use crate::gpuoom::{Mode, append_jsonl_row, read_switch_mode};
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_THERMAL_ROOT: &str = "/sys/class/thermal";
pub const DEFAULT_WARN_C: f64 = 85.0;
pub const DEFAULT_CRIT_C: f64 = 92.0;
pub const CLEAR_HYSTERESIS_C: f64 = 5.0;
pub const TRIP_C: f64 = 104.8;
pub const STATE_STALE_SECS: f64 = 60.0;
pub const REMINDER_INTERVAL_SECS: f64 = 600.0;
pub const QUOTA_STEP_INTERVAL_SECS: f64 = 30.0;
pub const MISSING_TELEMETRY_LIMIT_SECS: f64 = 120.0;
pub const CPU_SLICE: &str = "app-bb-trabajo.slice";
pub const CPU_QUOTA_STEPS: &[u32] = &[400, 200, 100];
pub const FULL_CPU_QUOTA: u32 = CPU_QUOTA_STEPS[0];

// Predictive thermal guard constants (absorbed from tools/guardia_termico_predictivo.py).
pub const PREDICTIVE_SWITCH_NAME: &str = "termico_predictivo";
pub const PREDICTIVE_TOPE_C: f64 = 96.0;
pub const PREDICTIVE_HORIZONTE_S: f64 = 30.0;
pub const PREDICTIVE_VENTANA: usize = 8;
pub const PREDICTIVE_ZONA_ALTA_C: f64 = 94.0;
pub const PREDICTIVE_SUBIDA_C_MIN: f64 = 3.0;
pub const PREDICTIVE_FRESCURA_S: f64 = 30.0;
pub const PREDICTIVE_ACUM_VENTANA: usize = 120;
pub const PREDICTIVE_ACUM_ZONA_C: f64 = 85.0;
pub const PREDICTIVE_ACUM_SUBIDA_C_MIN: f64 = 0.8;
pub const PREDICTIVE_GPU_OCIOSA_W: f64 = 25.0;

const TAIL_BYTES: u64 = 256 * 1024;
const PREDICTIVE_TAIL_BYTES: u64 = 512 * 1024;
const POLL_INTERVAL_SECS: u64 = 5;
const HEARTBEAT_TICKS: u64 = 60;

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_stop(_sig: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::Relaxed);
}

fn blackbox_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BLACKBOX_DATA")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".local/share/blackbox")
}

pub fn default_telemetry_path() -> PathBuf {
    blackbox_data_dir().join("atom_gpu_telemetry.jsonl")
}

pub fn default_state_path() -> PathBuf {
    blackbox_data_dir().join("estado_termico.json")
}

pub fn default_governor_log_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".local/state/blackbox/thermal-governor.jsonl")
}

pub fn default_switches_path() -> PathBuf {
    crate::gpuoom::default_switches_path()
}

pub fn default_predictive_log_path() -> PathBuf {
    blackbox_data_dir()
        .join("interruptores")
        .join(format!("{PREDICTIVE_SWITCH_NAME}.jsonl"))
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Maximum zone temperature from a telemetry JSON row (`zonas` as array or object of `{temp_c}`).
pub fn zona_max_from_value(row: &Value) -> Option<f64> {
    let zones = row.get("zonas")?;
    let mut best: Option<f64> = None;
    let mut consider = |v: &Value| {
        if let Some(t) = v.get("temp_c").and_then(Value::as_f64).filter(|x| x.is_finite()) {
            best = Some(match best {
                None => t,
                Some(cur) => cur.max(t),
            });
        }
    };
    match zones {
        Value::Array(arr) => {
            for item in arr {
                consider(item);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                consider(item);
            }
        }
        _ => return None,
    }
    best
}

/// Ordinary least-squares slope of `(timestamp_s, temp_c)` in degrees C per minute.
/// Returns `None` with fewer than 4 points or zero time variance.
pub fn pendiente_c_min(series: &[(f64, f64)]) -> Option<f64> {
    if series.len() < 4 {
        return None;
    }
    let n = series.len() as f64;
    let mt = series.iter().map(|(t, _)| *t).sum::<f64>() / n;
    let mv = series.iter().map(|(_, v)| *v).sum::<f64>() / n;
    let den = series.iter().map(|(t, _)| (t - mt) * (t - mt)).sum::<f64>();
    if den == 0.0 || !den.is_finite() {
        return None;
    }
    let num = series.iter().map(|(t, v)| (t - mt) * (v - mv)).sum::<f64>();
    Some(60.0 * num / den)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShortDecision {
    pub dispara: bool,
    pub regla: Option<&'static str>,
    pub motivo: Option<String>,
    pub zona_c: Option<f64>,
    pub pendiente_c_min: Option<f64>,
    pub prediccion_c: Option<f64>,
    pub causa_probable: Option<&'static str>,
}

/// Short-window predictive rule (~40 s trend projected 30 s ahead).
pub fn decide_predictive(series: &[(f64, f64)], gpu_w: Option<f64>) -> ShortDecision {
    if series.len() < 4 {
        return ShortDecision {
            dispara: false,
            regla: None,
            motivo: Some("NOT_COLLECTED: menos de 4 muestras de zona".to_string()),
            zona_c: None,
            pendiente_c_min: None,
            prediccion_c: None,
            causa_probable: None,
        };
    }
    let zona = series[series.len() - 1].1;
    let Some(pend) = pendiente_c_min(series) else {
        return ShortDecision {
            dispara: false,
            regla: None,
            motivo: Some("NOT_COLLECTED: pendiente sin tiempo".to_string()),
            zona_c: None,
            pendiente_c_min: None,
            prediccion_c: None,
            causa_probable: None,
        };
    };
    let pred = zona + pend * PREDICTIVE_HORIZONTE_S / 60.0;
    let regla = if pred >= PREDICTIVE_TOPE_C {
        Some("prediccion>=tope")
    } else if zona >= PREDICTIVE_ZONA_ALTA_C && pend >= PREDICTIVE_SUBIDA_C_MIN {
        Some("alta_y_subiendo")
    } else {
        None
    };
    let causa_probable = gpu_w.map(|w| {
        if w >= PREDICTIVE_GPU_OCIOSA_W {
            "gpu"
        } else {
            "cpu_o_soc (GPU casi ociosa)"
        }
    });
    ShortDecision {
        dispara: regla.is_some(),
        regla,
        motivo: None,
        zona_c: Some(round1(zona)),
        pendiente_c_min: Some(round2(pend)),
        prediccion_c: Some(round1(pred)),
        causa_probable,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AccumDecision {
    pub dispara: bool,
    pub regla: Option<&'static str>,
    pub motivo: Option<String>,
    pub zona_c: Option<f64>,
    pub pendiente10_c_min: Option<f64>,
}

/// Slow heat-accumulation rule (~10 min window).
pub fn decide_accumulation(series: &[(f64, f64)]) -> AccumDecision {
    if series.len() < PREDICTIVE_ACUM_VENTANA {
        return AccumDecision {
            dispara: false,
            regla: None,
            motivo: Some(format!(
                "NOT_COLLECTED: menos de {PREDICTIVE_ACUM_VENTANA} muestras"
            )),
            zona_c: None,
            pendiente10_c_min: None,
        };
    }
    let window = &series[series.len() - PREDICTIVE_ACUM_VENTANA..];
    let Some(pend) = pendiente_c_min(window) else {
        return AccumDecision {
            dispara: false,
            regla: None,
            motivo: Some("NOT_COLLECTED: pendiente sin tiempo".to_string()),
            zona_c: None,
            pendiente10_c_min: None,
        };
    };
    let last_temp = window[window.len() - 1].1;
    let dispara = last_temp >= PREDICTIVE_ACUM_ZONA_C && pend >= PREDICTIVE_ACUM_SUBIDA_C_MIN;
    AccumDecision {
        dispara,
        regla: if dispara {
            Some("acumulacion_de_calor")
        } else {
            None
        },
        motivo: None,
        zona_c: Some(round1(last_temp)),
        pendiente10_c_min: Some(round2(pend)),
    }
}

/// Extracts `(timestamp_epoch, max_zone_temp_c)` samples and the last row's `gpu_power_w`.
pub fn parse_telemetry_series(text: &str, max_rows: usize) -> (Vec<(f64, f64)>, Option<f64>) {
    let mut series: Vec<(f64, f64)> = Vec::new();
    let mut last_gpu_w: Option<f64> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(z) = zona_max_from_value(&val) else {
            continue;
        };
        let Some(ts_str) = val.get("ts").and_then(Value::as_str) else {
            continue;
        };
        let Some(t) = parse_rfc3339_epoch(ts_str) else {
            continue;
        };
        series.push((t, z));
        last_gpu_w = val
            .get("gpu_power_w")
            .and_then(Value::as_f64)
            .filter(|w| w.is_finite());
    }
    if series.len() > max_rows {
        let start = series.len() - max_rows;
        series.drain(0..start);
    }
    (series, last_gpu_w)
}

pub fn read_telemetry_series(path: &Path, max_rows: usize) -> (Vec<(f64, f64)>, Option<f64>) {
    let Ok(mut file) = File::open(path) else {
        return (Vec::new(), None);
    };
    let Ok(meta) = file.metadata() else {
        return (Vec::new(), None);
    };
    let start = meta.len().saturating_sub(PREDICTIVE_TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return (Vec::new(), None);
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return (Vec::new(), None);
    }
    let text = String::from_utf8_lossy(&buf);
    parse_telemetry_series(&text, max_rows)
}

pub fn read_load1(path: &Path) -> Option<f64> {
    let text = fs::read_to_string(path).ok()?;
    text.split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

/// Evaluates the predictive thermal guard for one tick.
/// - `Mode::Off`: returns `None` and writes nothing.
/// - `Mode::Observar`: logs `"habria_actuado": true` without taking action.
/// - `Mode::Actuar`: fails closed (`"accion": "UNSUPPORTED: ..."`) and takes no action.
pub fn predictive_step(
    mode: Mode,
    series: &[(f64, f64)],
    gpu_w: Option<f64>,
    load1: Option<f64>,
    now_epoch: f64,
    log_path: &Path,
) -> Option<Value> {
    if mode == Mode::Off {
        return None;
    }
    let last_t = series.last()?.0;
    if now_epoch - last_t > PREDICTIVE_FRESCURA_S {
        return None;
    }
    let short_slice = if series.len() > PREDICTIVE_VENTANA {
        &series[series.len() - PREDICTIVE_VENTANA..]
    } else {
        series
    };
    let short = decide_predictive(short_slice, gpu_w);
    let long = decide_accumulation(series);
    if !short.dispara && !long.dispara {
        return None;
    }
    let mut reglas: Vec<&'static str> = Vec::new();
    if let Some(r) = short.regla
        && short.dispara
    {
        reglas.push(r);
    }
    if let Some(r) = long.regla
        && long.dispara
    {
        reglas.push(r);
    }
    let mode_str = match mode {
        Mode::Off => "off",
        Mode::Observar => "observar",
        Mode::Actuar => "actuar",
    };
    let mut ev = json!({
        "ts": format_utc_rfc3339(now_epoch.max(0.0) as u64),
        "modo": mode_str,
        "habria_actuado": true,
        "load1": load1,
        "reglas": reglas,
        "dispara": short.dispara,
        "regla": short.regla,
        "zona_c": short.zona_c,
        "pendiente_c_min": short.pendiente_c_min,
        "prediccion_c": short.prediccion_c,
        "causa_probable": short.causa_probable,
        "pendiente10_c_min": long.pendiente10_c_min,
    });
    if let Some(m) = short.motivo {
        ev["motivo"] = json!(m);
    }
    if mode == Mode::Actuar {
        ev["accion"] = json!(
            "UNSUPPORTED: no action wired (fail closed); see FEATURE-COSECHA-FORO-ENERGIA-Y-DGXTOP-01"
        );
    }
    if let Err(err) = append_jsonl_row(log_path, &ev) {
        eprintln!("thermal_predictive: failed to write {}: {err}", log_path.display());
    }
    Some(ev)
}

pub fn now_epoch_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Formats a UTC Unix timestamp (whole seconds) as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn format_utc_rfc3339(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let sod = epoch_secs % 86_400;
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;
    // Howard Hinnant's civil_from_days algorithm.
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

/// Parses an ISO-8601 / RFC 3339 timestamp with `Z` or `±HH:MM` offset into UTC epoch seconds.
pub fn parse_rfc3339_epoch(raw: &str) -> Option<f64> {
    let s = raw.trim();
    let (date_part, rest) = s.split_once('T')?;
    let mut dp = date_part.split('-');
    let year: i64 = dp.next()?.parse().ok()?;
    let month: u32 = dp.next()?.parse().ok()?;
    let day: u32 = dp.next()?.parse().ok()?;
    // Bounding the year keeps the arithmetic below from overflowing; the day must exist.
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last_day = match month {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if dp.next().is_some()
        || !(1..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=last_day).contains(&day)
    {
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
    if tp.next().is_some() || !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }
    let frac_secs = if frac.is_empty() {
        0.0
    } else if frac.bytes().all(|b| b.is_ascii_digit()) {
        format!("0.{frac}").parse::<f64>().ok()?
    } else {
        return None;
    };

    // Howard Hinnant's days_from_civil algorithm.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermalLevel {
    Normal,
    Warn,
    Crit,
}

impl ThermalLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            ThermalLevel::Normal => "normal",
            ThermalLevel::Warn => "warn",
            ThermalLevel::Crit => "crit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertState {
    Unknown,
    Normal,
    Sustained,
    Over100,
}

impl AlertState {
    pub fn as_str(self) -> &'static str {
        match self {
            AlertState::Unknown => "desconocido",
            AlertState::Normal => "normal",
            AlertState::Sustained => "sostenida",
            AlertState::Over100 => "sobre_100",
        }
    }

    fn from_schema_str(raw: &str) -> Option<Self> {
        match raw {
            "normal" => Some(AlertState::Normal),
            "sostenida" => Some(AlertState::Sustained),
            "sobre_100" => Some(AlertState::Over100),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopAlert {
    pub urgency: &'static str,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone)]
pub struct ThermalState {
    pub state: AlertState,
    pub temp_c: Option<f64>,
    pub hottest_zone: String,
    pub since: Option<String>,
    pub zones_sustained: Vec<String>,
    pub schema_valid: bool,
}

#[derive(Debug, Clone)]
pub struct ThermalReading {
    pub max_temp_c: f64,
    pub zone: String,
    pub source: &'static str,
}

#[derive(Debug, Clone)]
pub struct ThermalDecision {
    pub status: &'static str,
    pub max_temp_c: Option<f64>,
    pub zone: Option<String>,
    pub level: &'static str,
    pub action: &'static str,
    pub source: &'static str,
}

impl ThermalDecision {
    pub fn to_json(&self) -> Value {
        json!({
            "status": self.status,
            "max_temp_c": self.max_temp_c.map(|v| (v * 10.0).round() / 10.0),
            "zone": self.zone,
            "level": self.level,
            "action": self.action,
            "source": self.source,
        })
    }

    pub fn format_text(&self) -> String {
        let temp = self
            .max_temp_c
            .map(|v| format!("{v:.1}C"))
            .unwrap_or_else(|| "n/a".to_string());
        let zone = self.zone.as_deref().unwrap_or("none");
        format!(
            "status={} max_temp={} zone={} level={} action={} source={}",
            self.status, temp, zone, self.level, self.action, self.source
        )
    }
}

/// Parses `estado_termico.json` (used for both alert transitions and quota governance).
pub fn parse_thermal_state(text: &str, now_epoch: f64) -> Option<ThermalState> {
    let val: Value = serde_json::from_str(text).ok()?;
    let obj = val.as_object()?;
    let updated_raw = obj.get("actualizado")?.as_str()?;
    let updated_epoch = parse_rfc3339_epoch(updated_raw)?;
    let age = now_epoch - updated_epoch;
    if age > STATE_STALE_SECS || now_epoch < updated_epoch - 5.0 {
        return None;
    }
    let state = AlertState::from_schema_str(obj.get("estado")?.as_str()?)?;
    let temp_c = obj
        .get("temp_c")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite());
    let hottest_zone = obj
        .get("zona_mas_caliente")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string();
    let since = obj.get("desde").and_then(Value::as_str).map(str::to_string);
    let zones_sustained = match obj.get("zonas_en_sostenida").and_then(Value::as_array) {
        Some(arr) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    };
    let schema_valid = obj.get("esquema").and_then(Value::as_str) == Some("bb-estado-termico/2")
        && temp_c.is_some()
        && obj.get("zonas_en_sostenida").is_none_or(Value::is_array);
    Some(ThermalState {
        state,
        temp_c,
        hottest_zone,
        since,
        zones_sustained,
        schema_valid,
    })
}

pub fn read_thermal_state(path: &Path, now_epoch: f64) -> Option<ThermalState> {
    let text = fs::read_to_string(path).ok()?;
    parse_thermal_state(&text, now_epoch)
}

fn read_last_thermal_update_epoch(path: &Path) -> Option<f64> {
    let text = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    let raw = val.get("actualizado")?.as_str()?;
    parse_rfc3339_epoch(raw)
}

/// Pure alert state machine matching `tools/aviso_termico.py` semantics:
/// notify only on state transitions (never for initial Normal/Unknown), plus a 10 min reminder on Over100.
pub fn decide_alerts(
    prev: Option<AlertState>,
    state: Option<&ThermalState>,
    last_reminder_mono: Option<f64>,
    now_mono: f64,
) -> (Vec<DesktopAlert>, AlertState, Option<f64>) {
    let current = state.map(|s| s.state).unwrap_or(AlertState::Unknown);
    let mut alerts = Vec::new();
    let mut reminder = last_reminder_mono;

    let temp_str = state
        .and_then(|s| s.temp_c)
        .map(|t| format!("{t:.1}"))
        .unwrap_or_else(|| "?".to_string());
    let zone = state
        .map(|s| s.hottest_zone.as_str())
        .unwrap_or("?");
    let since = state
        .and_then(|s| s.since.as_deref())
        .unwrap_or("?");

    if Some(current) != prev {
        match (prev, current) {
            (_, AlertState::Sustained) => {
                alerts.push(DesktopAlert {
                    urgency: "normal",
                    title: "ATOM: calor sostenido".to_string(),
                    body: format!(
                        "Zona {zone} a {temp_str} C (desde {since}). Corre `bb who` y detén lo que no sea esencial."
                    ),
                });
            }
            (_, AlertState::Over100) => {
                let margin = state
                    .and_then(|s| s.temp_c)
                    .map(|t| format!("{:.1}", TRIP_C - t))
                    .unwrap_or_else(|| "menos de 5".to_string());
                alerts.push(DesktopAlert {
                    urgency: "critical",
                    title: "ATOM: zona sobre 100 C".to_string(),
                    body: format!(
                        "{zone} a {temp_str} C, a {margin} C del apagado automático ({TRIP_C} C). Baja la carga ahora (`bb who`); si no hay nada que quitar, detén vLLM."
                    ),
                });
                reminder = Some(now_mono);
            }
            (Some(AlertState::Sustained | AlertState::Over100), AlertState::Normal) => {
                alerts.push(DesktopAlert {
                    urgency: "low",
                    title: "ATOM: calor normalizado".to_string(),
                    body: "La zona salió del calor sostenido.".to_string(),
                });
                reminder = None;
            }
            (Some(AlertState::Normal | AlertState::Sustained | AlertState::Over100), AlertState::Unknown) => {
                alerts.push(DesktopAlert {
                    urgency: "normal",
                    title: "ATOM: sin datos térmicos".to_string(),
                    body: format!(
                        "El estado térmico no se actualiza hace más de {} s: ¿se paró atom-gpu-telemetry?",
                        STATE_STALE_SECS as u64
                    ),
                });
            }
            (Some(AlertState::Unknown), AlertState::Normal) => {
                alerts.push(DesktopAlert {
                    urgency: "low",
                    title: "ATOM: datos térmicos de vuelta".to_string(),
                    body: "El estado térmico se actualiza otra vez.".to_string(),
                });
            }
            _ => {}
        }
    } else if current == AlertState::Over100
        && let Some(last) = last_reminder_mono
        && now_mono - last >= REMINDER_INTERVAL_SECS
    {
        alerts.push(DesktopAlert {
            urgency: "critical",
            title: "ATOM: sigue sobre 100 C".to_string(),
            body: format!("{zone} a {temp_str} C. Baja la carga: `bb who`."),
        });
        reminder = Some(now_mono);
    }

    (alerts, current, reminder)
}

pub fn send_notification(alert: &DesktopAlert) -> bool {
    let mut cmd = Command::new("notify-send");
    cmd.args(["-u", alert.urgency, "-a", "blackbox", &alert.title, &alert.body]);
    if let Ok(bus) = std::env::var("DBUS_SESSION_BUS_ADDRESS")
        && !bus.is_empty()
    {
        cmd.env("DBUS_SESSION_BUS_ADDRESS", bus);
    }
    match thermal_action::run_bounded(&mut cmd, Instant::now() + thermal_action::CALL_LIMIT) {
        Ok((0, _)) => true,
        Ok((rc, output)) => {
            let snippet: String = output.trim().chars().take(200).collect();
            eprintln!("COULD_NOT_NOTIFY: notify-send rc={rc}: {snippet}");
            false
        }
        Err(err) => {
            eprintln!("COULD_NOT_NOTIFY: {err}");
            false
        }
    }
}

/// Computes the next `app-bb-trabajo.slice` CPUQuota step from fresh thermal state.
pub fn next_quota(
    current_quota: u32,
    thermal: Option<&ThermalState>,
    last_adjustment_epoch: Option<f64>,
    missing_since_epoch: Option<f64>,
    now_epoch: f64,
) -> (Option<u32>, &'static str) {
    let Some(state) = thermal.filter(|s| s.schema_valid) else {
        if let Some(since) = missing_since_epoch
            && now_epoch - since > MISSING_TELEMETRY_LIMIT_SECS
            && current_quota != FULL_CPU_QUOTA
        {
            return (Some(FULL_CPU_QUOTA), "telemetry_missing_restore");
        }
        return (None, "telemetry_missing");
    };

    if let Some(last) = last_adjustment_epoch
        && now_epoch - last < QUOTA_STEP_INTERVAL_SECS
    {
        return (None, "step_interval");
    }

    let hot = state.state == AlertState::Over100
        || (state.state == AlertState::Sustained && !state.zones_sustained.is_empty());
    let cur_idx = CPU_QUOTA_STEPS
        .iter()
        .position(|&q| q == current_quota)
        .unwrap_or(0);

    if hot && cur_idx + 1 < CPU_QUOTA_STEPS.len() {
        return (Some(CPU_QUOTA_STEPS[cur_idx + 1]), "thermal_step_down");
    }
    if state.state == AlertState::Normal && cur_idx > 0 {
        return (Some(CPU_QUOTA_STEPS[cur_idx - 1]), "thermal_step_up");
    }
    (None, "hold")
}

pub struct QuotaController {
    pub current_quota: u32,
    pub last_adjustment_epoch: Option<f64>,
    pub telemetry_missing_since: Option<f64>,
    pub log_path: PathBuf,
    sys: thermal_action::Systemctl,
}

impl QuotaController {
    pub fn new(log_path: PathBuf) -> Self {
        Self {
            current_quota: FULL_CPU_QUOTA,
            last_adjustment_epoch: None,
            telemetry_missing_since: None,
            log_path,
            sys: thermal_action::Systemctl::new(),
        }
    }

    fn log_quota(&self, action: &str, quota: u32, temp_c: Option<f64>) {
        if let Some(parent) = self.log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let ts = format_utc_rfc3339(now_epoch_secs().max(0.0) as u64);
        let record = json!({
            "ts": ts,
            "action": action,
            "slice": CPU_SLICE,
            "cpu_quota_percent": quota,
            "temp_c": temp_c,
        });
        let result = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new().create(true).append(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(&self.log_path)?;
            if !file.metadata()?.is_file() {
                return Err(std::io::Error::other("not a regular file"));
            }
            writeln!(file, "{record}")
        })();
        if let Err(err) = result {
            eprintln!("thermal_governor: could not write quota log: {err}");
        }
    }

    pub fn set_quota(&mut self, quota: u32, action: &str, temp_c: Option<f64>, force: bool, now_epoch: f64) -> bool {
        if !force && quota == self.current_quota {
            return true;
        }
        let prop = format!("CPUQuota={quota}%");
        let res = self.sys.call(
            &["set-property", "--runtime", CPU_SLICE, &prop],
            Instant::now() + thermal_action::CALL_LIMIT,
        );
        match res {
            Ok((0, _)) => {
                self.current_quota = quota;
                self.last_adjustment_epoch = Some(now_epoch);
                self.log_quota(action, quota, temp_c);
                true
            }
            Ok((rc, output)) => {
                eprintln!(
                    "thermal_governor: could not set {CPU_SLICE} {prop} (rc={rc}): {}",
                    output.trim()
                );
                false
            }
            Err(err) => {
                eprintln!("thermal_governor: could not set {CPU_SLICE} {prop}: {err}");
                false
            }
        }
    }

    pub fn restore_full(&mut self, action: &str, now_epoch: f64) -> bool {
        self.set_quota(FULL_CPU_QUOTA, action, None, true, now_epoch)
    }

    pub fn step(&mut self, thermal: Option<&ThermalState>, state_path: &Path, now_epoch: f64) {
        let valid_thermal = thermal.filter(|s| s.schema_valid);
        let mut missing_since = self.telemetry_missing_since;
        if valid_thermal.is_none() && missing_since.is_none() {
            let last_update = read_last_thermal_update_epoch(state_path);
            missing_since = Some(last_update.filter(|&u| u <= now_epoch).unwrap_or(now_epoch));
        }

        let (target, reason) = next_quota(
            self.current_quota,
            valid_thermal,
            self.last_adjustment_epoch,
            missing_since,
            now_epoch,
        );

        if valid_thermal.is_none() {
            if self.telemetry_missing_since.is_none() {
                self.telemetry_missing_since = missing_since;
            }
            if let Some(q) = target {
                self.set_quota(q, reason, None, false, now_epoch);
            }
            return;
        }

        self.telemetry_missing_since = None;
        if let Some(q) = target {
            self.set_quota(q, reason, valid_thermal.and_then(|s| s.temp_c), false, now_epoch);
        }
    }
}

/// Applies enter thresholds (`warn_c`, `crit_c`) and clear hysteresis (`hysteresis_c`).
pub fn step_level(
    prev: ThermalLevel,
    temp_c: f64,
    warn_c: f64,
    crit_c: f64,
    hysteresis_c: f64,
) -> ThermalLevel {
    if temp_c >= crit_c {
        return ThermalLevel::Crit;
    }
    match prev {
        ThermalLevel::Crit => {
            if temp_c >= crit_c - hysteresis_c {
                ThermalLevel::Crit
            } else if temp_c >= warn_c - hysteresis_c {
                ThermalLevel::Warn
            } else {
                ThermalLevel::Normal
            }
        }
        ThermalLevel::Warn => {
            if temp_c >= warn_c - hysteresis_c {
                ThermalLevel::Warn
            } else {
                ThermalLevel::Normal
            }
        }
        ThermalLevel::Normal => {
            if temp_c >= warn_c {
                ThermalLevel::Warn
            } else {
                ThermalLevel::Normal
            }
        }
    }
}

pub fn evaluate(
    prev: ThermalLevel,
    reading: Option<&ThermalReading>,
    warn_c: f64,
    crit_c: f64,
    hysteresis_c: f64,
) -> (ThermalLevel, ThermalDecision) {
    let Some(sample) = reading else {
        return (
            prev,
            ThermalDecision {
                status: "NOT_COLLECTED",
                max_temp_c: None,
                zone: None,
                level: "unknown",
                action: "none",
                source: "none",
            },
        );
    };
    let next = step_level(prev, sample.max_temp_c, warn_c, crit_c, hysteresis_c);
    let action = match (prev, next) {
        (_, ThermalLevel::Crit) => "throttle_critical",
        (_, ThermalLevel::Warn) => "warn",
        (ThermalLevel::Normal, ThermalLevel::Normal) => "none",
        (_, ThermalLevel::Normal) => "restore",
    };
    (
        next,
        ThermalDecision {
            status: "OK",
            max_temp_c: Some(sample.max_temp_c),
            zone: Some(sample.zone.clone()),
            level: next.as_str(),
            action,
            source: sample.source,
        },
    )
}

/// Parses the newest thermal sample from a JSONL tail fragment.
pub fn parse_telemetry_tail(text: &str) -> Option<(f64, String)> {
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(obj) = value.as_object() else {
            continue;
        };
        let is_sample = obj.get("evento").and_then(Value::as_str) == Some("muestra")
            || obj.contains_key("zonas")
            || obj.contains_key("gpu_temp_c");
        if !is_sample {
            continue;
        }

        let mut best: Option<(f64, String)> = None;
        if let Some(gpu_temp) = obj
            .get("gpu_temp_c")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
        {
            update_max(&mut best, gpu_temp, "gpu");
        }
        if let Some(zones) = obj.get("zonas").and_then(Value::as_array) {
            for z in zones {
                let Some(temp) = z
                    .get("temp_c")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite())
                else {
                    continue;
                };
                let name = z
                    .get("zona")
                    .and_then(Value::as_str)
                    .or_else(|| z.get("type").and_then(Value::as_str))
                    .unwrap_or("zone");
                update_max(&mut best, temp, name);
            }
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

fn update_max(best: &mut Option<(f64, String)>, temp_c: f64, zone: &str) {
    let replace = match best {
        None => true,
        Some((cur, cur_zone)) => temp_c > *cur || (temp_c == *cur && zone < cur_zone.as_str()),
    };
    if replace {
        *best = Some((temp_c, zone.to_string()));
    }
}

pub fn read_telemetry_file(path: &Path) -> Option<ThermalReading> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let (max_temp_c, zone) = parse_telemetry_tail(&text)?;
    Some(ThermalReading {
        max_temp_c,
        zone,
        source: "telemetry",
    })
}

pub fn read_sysfs_thermal(root: &Path) -> Option<ThermalReading> {
    let entries = fs::read_dir(root).ok()?;
    let mut best: Option<(f64, String)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("thermal_zone") {
            continue;
        }
        let temp_path = entry.path().join("temp");
        let Ok(raw) = fs::read_to_string(&temp_path) else {
            continue;
        };
        let Ok(millideg) = raw.trim().parse::<i64>() else {
            continue;
        };
        let temp_c = millideg as f64 / 1000.0;
        if !temp_c.is_finite() {
            continue;
        }
        update_max(&mut best, temp_c, &name);
    }
    let (max_temp_c, zone) = best?;
    Some(ThermalReading {
        max_temp_c,
        zone,
        source: "sysfs",
    })
}

pub fn read_thermal(telemetry_path: &Path, thermal_root: &Path) -> Option<ThermalReading> {
    read_telemetry_file(telemetry_path).or_else(|| read_sysfs_thermal(thermal_root))
}

pub fn run_recover(dry_run: bool, json_out: bool) -> i32 {
    if dry_run {
        let payload = json!({
            "mode": "dry-run",
            "slice": CPU_SLICE,
            "would_set_cpu_quota_percent": FULL_CPU_QUOTA,
            "reason": "recovery",
        });
        if json_out {
            println!("{payload}");
        } else {
            println!("dry-run: would set {CPU_SLICE} CPUQuota={FULL_CPU_QUOTA}%");
        }
        return 0;
    }
    let mut ctrl = QuotaController::new(default_governor_log_path());
    let thawed = thermal_action::Actions::new(blackbox_data_dir()).recover();
    let quota_restored = ctrl.restore_full("recovery", now_epoch_secs());
    if thawed && quota_restored {
        if json_out {
            println!(
                "{}",
                json!({"status": "OK", "slice": CPU_SLICE, "cpu_quota_percent": FULL_CPU_QUOTA, "action": "recovery"})
            );
        } else {
            println!("restored {CPU_SLICE} CPUQuota={FULL_CPU_QUOTA}%");
        }
        0
    } else {
        1
    }
}

pub struct ThermalRunConfig {
    pub telemetry_path: PathBuf,
    pub state_path: PathBuf,
    pub thermal_root: PathBuf,
    pub switches_path: PathBuf,
    pub predictive_log_path: PathBuf,
    pub warn_c: f64,
    pub crit_c: f64,
    pub once: bool,
    pub daemon: bool,
    pub json_out: bool,
    pub recover: bool,
    pub dry_run: bool,
}

fn apply_thermal_actions(actions: &thermal_action::Actions, state: Option<&ThermalState>, now_epoch: f64) {
    let current = state.filter(|s| s.schema_valid).map(|s| s.state).unwrap_or(AlertState::Unknown);
    actions.apply(current, now_epoch);
}

pub fn run(cfg: &ThermalRunConfig) -> i32 {
    if cfg.recover {
        return run_recover(cfg.dry_run, cfg.json_out);
    }

    if !cfg.warn_c.is_finite()
        || !cfg.crit_c.is_finite()
        || cfg.warn_c <= 0.0
        || cfg.crit_c <= cfg.warn_c
    {
        eprintln!(
            "invalid thermal thresholds: require 0 < warn-c ({}) < crit-c ({})",
            cfg.warn_c, cfg.crit_c
        );
        return 2;
    }

    if cfg.once || !cfg.daemon {
        let reading = read_thermal(&cfg.telemetry_path, &cfg.thermal_root);
        let (_, decision) = evaluate(
            ThermalLevel::Normal,
            reading.as_ref(),
            cfg.warn_c,
            cfg.crit_c,
            CLEAR_HYSTERESIS_C,
        );
        print_decision(&decision, cfg.json_out);
        if cfg.once {
            return if decision.status == "OK" { 0 } else { 1 };
        }
    }

    STOP_REQUESTED.store(false, Ordering::Relaxed);
    // SAFETY: `handle_stop` only performs a relaxed atomic store.
    unsafe {
        libc::signal(libc::SIGTERM, handle_stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, handle_stop as *const () as libc::sighandler_t);
    }

    let start = Instant::now();
    let mut ctrl = QuotaController::new(default_governor_log_path());
    if !cfg.dry_run {
        let _ = ctrl.restore_full("startup", now_epoch_secs());
    }

    let mut level = ThermalLevel::Normal;
    let mut alert_state: Option<AlertState> = None;
    let mut last_reminder: Option<f64> = None;
    let mut tick: u64 = 0;
    let actions = thermal_action::Actions::new(blackbox_data_dir());
    let mut recovering = !cfg.dry_run && !actions.recover();

    while !STOP_REQUESTED.load(Ordering::Relaxed) {
        let now_epoch = now_epoch_secs();
        let now_mono = start.elapsed().as_secs_f64();

        let state = read_thermal_state(&cfg.state_path, now_epoch);
        let (alerts, next_alert, next_reminder) =
            decide_alerts(alert_state, state.as_ref(), last_reminder, now_mono);
        let alert_changed = alert_state != Some(next_alert);
        alert_state = Some(next_alert);
        last_reminder = next_reminder;

        if !cfg.dry_run {
            for alert in &alerts {
                let _ = send_notification(alert);
            }
            let prev_quota = ctrl.current_quota;
            ctrl.step(state.as_ref(), &cfg.state_path, now_epoch);
            if recovering { recovering = !actions.recover(); }
            if !recovering { apply_thermal_actions(&actions, state.as_ref(), now_epoch); }
            if ctrl.current_quota != prev_quota {
                println!(
                    "quota_change slice={CPU_SLICE} cpu_quota_percent={} state={}",
                    ctrl.current_quota,
                    next_alert.as_str()
                );
            }
        }

        let reading = read_thermal(&cfg.telemetry_path, &cfg.thermal_root);
        let prev_level = level;
        let (next_level, decision) = evaluate(
            level,
            reading.as_ref(),
            cfg.warn_c,
            cfg.crit_c,
            CLEAR_HYSTERESIS_C,
        );
        level = next_level;

        if !cfg.dry_run {
            let pred_mode = read_switch_mode(&cfg.switches_path, PREDICTIVE_SWITCH_NAME);
            if pred_mode != Mode::Off {
                let (series, gpu_w) =
                    read_telemetry_series(&cfg.telemetry_path, PREDICTIVE_ACUM_VENTANA);
                let load1 = read_load1(Path::new("/proc/loadavg"));
                let _ = predictive_step(
                    pred_mode,
                    &series,
                    gpu_w,
                    load1,
                    now_epoch,
                    &cfg.predictive_log_path,
                );
            }
        }

        if tick == 0 || alert_changed || next_level != prev_level || tick % HEARTBEAT_TICKS == 0 {
            if cfg.json_out {
                let mut payload = decision.to_json();
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("alert_state".to_string(), json!(next_alert.as_str()));
                    obj.insert("cpu_quota_percent".to_string(), json!(ctrl.current_quota));
                }
                println!("{payload}");
            } else {
                println!(
                    "{} alert_state={} cpu_quota={}%",
                    decision.format_text(),
                    next_alert.as_str(),
                    ctrl.current_quota
                );
            }
        }

        tick += 1;
        thread::sleep(Duration::from_secs(POLL_INTERVAL_SECS));
    }

    if !cfg.dry_run {
        let thawed = actions.recover();
        let quota_restored = ctrl.restore_full("shutdown", now_epoch_secs());
        return if thawed && quota_restored { 0 } else { 1 };
    }
    0
}

fn print_decision(decision: &ThermalDecision, json_out: bool) {
    if json_out {
        println!("{}", decision.to_json());
    } else {
        println!("{}", decision.format_text());
    }
}
