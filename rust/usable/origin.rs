//! Process origin records, collected by the existing `tools/origen_proceso.py`.
//!
//! That module owns the `bb-origen/1` format and the secret masking that `bb origen` relies on,
//! so it is reused through its CLI instead of being reimplemented. It is checkout code: it runs
//! as the owner of the data directory, and what that user cannot read it records as not collected.
//! ponytail: needs /usr/bin/python3 and the checkout at run time; port it when `bb origen` moves.

use super::Paths;
use super::files::format_time_iso_and_day;
use super::identity::Access;
use super::process::{Bounded, Failure};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const ORIGIN_TOP_N: usize = 10;
pub const ORIGIN_DEADLINE_S: f64 = 5.0;
const ORIGIN_OUTPUT_CAP: usize = 4 * 1024 * 1024;
const SCHEMA: &str = "bb-origen/1";

pub struct Origin {
    /// Program and leading arguments; `capturar ...` is appended.
    pub command: Vec<OsString>,
    pub deadline: Duration,
    runner: Bounded,
}

impl Origin {
    pub fn new(command: Vec<OsString>) -> Self {
        Self {
            command,
            deadline: Duration::from_secs_f64(ORIGIN_DEADLINE_S),
            runner: Bounded::default(),
        }
    }

    pub fn python(paths: &Paths) -> Self {
        Self::new(vec![
            "/usr/bin/python3".into(),
            "-I".into(),
            "-B".into(),
            paths.repo.join("tools/origen_proceso.py").into_os_string(),
        ])
    }

    /// Why no capture can work, checked once at start.
    pub fn unavailable(&self) -> Option<String> {
        self.command
            .iter()
            .filter(|part| !part.to_string_lossy().starts_with('-'))
            .find(|part| !Path::new(part).exists())
            .map(|part| format!("no existe {}", part.to_string_lossy()))
    }

    /// Record of the largest processes plus `pids`, appended to `<data>/origen/<day>.jsonl`.
    /// Never fails: what cannot be collected says `NOT_COLLECTED`.
    pub fn capture(&mut self, reason: &str, pids: &[i32], data: &Path, access: &Access) -> Value {
        let mut record = match self.collect(reason, pids, access) {
            Ok(record) => record,
            Err(why) => return json!({"estado": "NOT_COLLECTED", "motivo": why}),
        };
        let (_, day) = format_time_iso_and_day();
        let path = data.join("origen").join(format!("{day}.jsonl"));
        if let Err(err) = access.append(&path, &record)
            && let Some(map) = record.as_object_mut()
        {
            map.insert("motivo_fallo_escritura".to_owned(), json!(err.to_string()));
        }
        record
    }

    fn collect(&mut self, reason: &str, pids: &[i32], access: &Access) -> Result<Value, String> {
        let (program, args) = self
            .command
            .split_first()
            .ok_or_else(|| "sin comando de origen".to_owned())?;
        let mut command = Command::new(program);
        command
            .args(args)
            .args(["capturar", "--sin-guardar", "--motivo", reason, "--top"])
            .arg(ORIGIN_TOP_N.to_string())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .stdout(Stdio::piped());
        for pid in pids {
            command.arg("--pid").arg(pid.to_string());
        }
        access.apply(&mut command)?;
        let (status, out) = self
            .runner
            .run(&mut command, self.deadline, ORIGIN_OUTPUT_CAP)
            .map_err(|failure| match failure {
                Failure::Stuck => "la captura anterior sigue atascada".to_owned(),
                Failure::Timeout => {
                    format!("plazo de {:.0}s agotado", self.deadline.as_secs_f64())
                }
                Failure::OverCap => format!("salida de mas de {ORIGIN_OUTPUT_CAP} bytes"),
                Failure::Io(why) => why,
            })?;
        if !status.success() {
            return Err(format!("origen_proceso.py termino con {status}"));
        }
        let record: Value =
            serde_json::from_slice(&out).map_err(|e| format!("salida ilegible: {e}"))?;
        validate(&record, reason, pids.len()).map_err(|why| format!("salida invalida: {why}"))?;
        Ok(record)
    }
}

/// The record is written by code the daemon does not control: check its shape before keeping it.
fn validate(record: &Value, reason: &str, extra_pids: usize) -> Result<(), &'static str> {
    if record["esquema"] != SCHEMA {
        return Err("esquema");
    }
    if record["motivo"] != reason {
        return Err("motivo");
    }
    if !record["ts"].as_str().is_some_and(|ts| {
        ts.len() >= 19 && ts.len() <= 32 && ts.as_bytes()[..4].iter().all(u8::is_ascii_digit)
    }) {
        return Err("ts");
    }
    let processes = record["procesos"].as_array().ok_or("procesos")?;
    if processes.len() > ORIGIN_TOP_N + extra_pids
        || !processes.iter().all(|p| p["pid"].as_i64().is_some())
    {
        return Err("procesos");
    }
    Ok(())
}
