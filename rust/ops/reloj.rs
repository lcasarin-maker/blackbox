//! `reloj --arranque`: envelope of the after-boot GPU clock probe (`tools/reloj_atascado.py --arranque`).
//!
//! The PyTorch load, the verdict, the firmware row and the incident capture stay in Python and run as a
//! bounded `--prueba` child. This side keeps the stuck-clock episodes, the switch, the alert and the
//! unit exit code.

use crate::common::{
    Bounded, Mode, append_jsonl_row, blackbox_data_dir, notify_desktop, read_boot_id,
    read_switch_mode, registra_switch, run_bounded, to_json_indent1,
};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

const NAME: &str = "reloj_arranque";
const STUCK_MHZ: f64 = 1000.0;
const HEALTHY_MHZ: f64 = 1500.0;
const LOADED_UTIL: f64 = 50.0;
const PROBE_ARGV: [&str; 4] = ["/usr/bin/python3", "-m", "tools.reloj_atascado", "--prueba"];
const PROBE_TIMEOUT: Duration = Duration::from_secs(200);
const PROBE_STDOUT_MAX: usize = 1 << 20;
/// Only the end of the telemetry is read: about twice its size measured on 2026-10-26.
const TELEMETRY_TAIL_MAX: u64 = 512 << 20;
const TELEMETRY_LINE_MAX: u64 = 64 << 10;
const EPISODE_KEYS: [&str; 3] = ["ultima_sana", "primera_atascada", "primera_recuperada"];

/// Stuck-clock episodes in the 5 s telemetry: closed ones first, then the open one.
pub fn find_episodes(telemetry: &Path, tail: u64) -> std::io::Result<Vec<Value>> {
    let mut file = File::open(telemetry)?;
    let len = file.metadata()?.len();
    if len > tail {
        file.seek(SeekFrom::Start(len - tail - 1))?;
        let mut preceding = [0];
        file.read_exact(&mut preceding)?;
        if preceding[0] != b'\n' {
            let mut reader = BufReader::new(file);
            let mut discarded = Vec::new();
            loop {
                discarded.clear();
                let n = (&mut reader)
                    .take(TELEMETRY_LINE_MAX)
                    .read_until(b'\n', &mut discarded)?;
                if n == 0 || discarded.last() == Some(&b'\n') {
                    break;
                }
            }
            let position = reader.stream_position()?;
            file = reader.into_inner();
            file.seek(SeekFrom::Start(position))?;
        }
    }
    let mut reader = BufReader::new(file.take(tail));
    let (mut healthy, mut stuck): (Option<String>, Option<String>) = (None, None);
    let mut episodes = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let mut bounded = (&mut reader).take(TELEMETRY_LINE_MAX);
        if bounded.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.len() == TELEMETRY_LINE_MAX as usize && line.last() != Some(&b'\n') {
            loop {
                line.clear();
                if (&mut reader)
                    .take(TELEMETRY_LINE_MAX)
                    .read_until(b'\n', &mut line)?
                    == 0
                    || line.last() == Some(&b'\n')
                {
                    break;
                }
            }
            continue;
        }
        let Ok(row) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let (Some(util), Some(clock), Some(ts)) = (
            row["gpu_util_pct"].as_f64(),
            row["sm_clk_mhz"].as_f64(),
            row["ts"].as_str(),
        ) else {
            continue;
        };
        if util < LOADED_UTIL {
            continue;
        }
        if clock >= HEALTHY_MHZ {
            if let Some(since) = stuck.take() {
                episodes.push(json!({"ultima_sana": healthy, "primera_atascada": since, "primera_recuperada": ts}));
            }
            healthy = Some(ts.to_string());
        } else if clock < STUCK_MHZ && stuck.is_none() && healthy.is_some() {
            stuck = Some(ts.to_string());
        }
    }
    if let Some(since) = stuck {
        episodes.push(
            json!({"ultima_sana": healthy, "primera_atascada": since, "primera_recuperada": null}),
        );
    }
    Ok(episodes)
}

fn episode_key(row: &Value) -> [Value; 3] {
    EPISODE_KEYS.map(|k| row.get(k).cloned().unwrap_or(Value::Null))
}

/// Appends the episodes not yet in `path`, so they outlive telemetry rotation. An unreadable file is
/// left alone rather than duplicated.
pub fn persist_episodes(episodes: &[Value], path: &Path) -> Result<(), String> {
    let mut seen = Vec::new();
    match fs::read_to_string(path) {
        Ok(text) => {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                match serde_json::from_str::<Value>(line) {
                    Ok(row) if row.is_object() => seen.push(episode_key(&row)),
                    _ => {
                        return Err(format!(
                            "{} unreadable; no episodes appended to avoid duplicates",
                            path.display()
                        ));
                    }
                }
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Err(format!(
                "{} unreadable ({err}); no episodes appended to avoid duplicates",
                path.display()
            ));
        }
    }
    for episode in episodes {
        if !seen.contains(&episode_key(episode)) {
            append_jsonl_row(path, episode)?;
        }
    }
    Ok(())
}

/// `Err` when the episode file cannot be trusted or written; absent telemetry is not an error.
fn record_episodes(data: &Path) -> Result<(), String> {
    let telemetry = data.join("atom_gpu_telemetry.jsonl");
    let episodes = match find_episodes(&telemetry, TELEMETRY_TAIL_MAX) {
        Ok(episodes) => episodes,
        Err(err) if err.kind() == ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(format!("telemetry not read: {err}")),
    };
    persist_episodes(&episodes, &data.join("episodios_reloj.jsonl"))
}

fn unknown(reason: String) -> Value {
    json!({"estado": "INDETERMINADO", "motivo": reason})
}

/// The `--prueba` contract: each state has its exit code and the evidence that supports it.
fn consistent(verdict: &Value, code: i32) -> bool {
    let measured = || {
        verdict["reloj_mediano_mhz"]
            .as_f64()
            .is_some_and(|v| v > 0.0)
            && verdict["muestras_con_carga"]
                .as_u64()
                .is_some_and(|n| n > 0)
            && verdict["tflops"].as_f64().is_some_and(|v| v >= 0.0)
            && verdict["tflops_valido"].is_boolean()
    };
    match (verdict["estado"].as_str(), code) {
        (Some("SANO"), 0) | (Some("ATASCADO"), 1) => measured(),
        (Some("INDETERMINADO"), 2) => verdict["motivo"].as_str().is_some_and(|m| !m.is_empty()),
        _ => false,
    }
}

/// Runs the active probe and accepts only a whole JSON verdict that honours the contract.
pub fn run_probe(argv: &[&str], timeout: Duration) -> Value {
    let mut spec = Bounded::new(argv, timeout, PROBE_STDOUT_MAX);
    spec.inherit_stderr = true; // the incident capture line belongs in the journal
    let ran = match run_bounded(spec) {
        Ok(ran) => ran,
        Err(err) => return unknown(format!("NOT_COLLECTED: clock probe failed ({err})")),
    };
    let verdict: Value = serde_json::from_str(&ran.stdout).unwrap_or(Value::Null);
    if !consistent(&verdict, ran.code) {
        return unknown(format!(
            "NOT_COLLECTED: invalid clock probe output (exit {})",
            ran.code
        ));
    }
    verdict
}

/// The row recorded after the boot probe.
pub fn boot_event(mode: Mode, result: &Value, boot_id: &str) -> Value {
    let mut event = json!({"modo": mode.as_str(), "boot_id": boot_id});
    for key in [
        "estado",
        "reloj_mediano_mhz",
        "tflops",
        "tflops_valido",
        "motivo",
        "ocupantes",
    ] {
        event[key] = result.get(key).cloned().unwrap_or(Value::Null);
    }
    if let Some(reason) = result.get("tflops_motivo") {
        event["tflops_motivo"] = reason.clone();
    }
    if let Some(capture) = result.get("captura_incidente") {
        let mut short = serde_json::Map::new();
        for key in ["carpeta", "completa", "could_not_run", "faltan", "motivo"] {
            if let Some(v) = capture.get(key) {
                short.insert(key.to_string(), v.clone());
            }
        }
        event["captura_incidente"] = Value::Object(short);
    }
    if let Some(firmware) = result.get("firmware") {
        event["firmware"] = firmware.clone();
    }
    if result["estado"] == "ATASCADO" {
        event["habria_actuado"] = json!(true);
    }
    event
}

/// Desktop alert: urgency, title, body; `Err` says why it was not delivered.
pub type Notify<'a> = dyn FnMut(&str, &str, &str) -> Result<(), String> + 'a;

/// `off` does nothing. Otherwise the verdict is recorded first and then a stuck clock raises a desktop
/// alert (it survives reboots and only a power cycle clears it). A failed alert gets its own row.
pub fn register_boot(
    mode: Mode,
    result: &Value,
    boot_id: &str,
    log_dir: Option<&Path>,
    notify: &mut Notify<'_>,
) -> Result<(), String> {
    if mode == Mode::Off {
        return Ok(());
    }
    let recorded = registra_switch(NAME, boot_event(mode, result, boot_id), log_dir);
    if result["estado"] == "ATASCADO" {
        let body = format!(
            "{} MHz y {} TFLOPS tras el arranque: apagar, desconectar el adaptador de la pared y esperar (hilos 376039/370304). `bb reloj --prueba` para repetir.",
            result["reloj_mediano_mhz"], result["tflops"]
        );
        if let Err(err) = notify("critical", "GPU con el reloj atascado", &body) {
            eprintln!("COULD_NOT_NOTIFY: {err}");
            let row = json!({"modo": mode.as_str(), "boot_id": boot_id, "aviso": format!("COULD_NOT_NOTIFY: {err}")});
            registra_switch(NAME, row, log_dir)?;
        }
    }
    recorded
}

/// 0 healthy, 1 stuck, 2 unknown. A load that could not run because other processes hold the GPU
/// exits 0: that is the environment, not a broken instrument.
pub fn exit_code(result: &Value) -> u8 {
    match result["estado"].as_str() {
        Some("SANO") => 0,
        Some("ATASCADO") => 1,
        Some("INDETERMINADO")
            if result["motivo"]
                .as_str()
                .is_some_and(|m| m.starts_with("CARGA_NO_PUDO_CORRER"))
                && result["ocupantes"]
                    .as_array()
                    .is_some_and(|o| o.iter().any(|v| v.is_object())) =>
        {
            0
        }
        _ => 2,
    }
}

pub struct Boot<'a> {
    pub probe_argv: &'a [&'a str],
    pub timeout: Duration,
    pub data: &'a Path,
    pub mode: Mode,
    pub boot_id: &'a str,
}

/// The probe runs whatever the switch says, as the Python one does; `off` only skips the record.
pub fn run_boot(boot: &Boot<'_>, notify: &mut Notify<'_>) -> (Value, u8) {
    let result = run_probe(boot.probe_argv, boot.timeout);
    let mut code = exit_code(&result);
    let log_dir = boot.data.join("interruptores");
    if let Err(err) = register_boot(boot.mode, &result, boot.boot_id, Some(&log_dir), notify) {
        eprintln!("reloj: {err}");
        code = 2;
    }
    // Even when healthy: copy closed episodes before the telemetry rotates away. After the row and the
    // alert, so that a long walk cannot cost them.
    if let Err(err) = record_episodes(boot.data) {
        eprintln!("reloj: {err}");
        code = if code == 0 { 2 } else { code };
    }
    (result, code)
}

pub fn run_reloj_arranque() -> i32 {
    let data = blackbox_data_dir();
    let Some(boot_id) = read_boot_id(false) else {
        eprintln!("COULD_NOT_RUN: /proc/sys/kernel/random/boot_id unreadable");
        return 2;
    };
    let boot = Boot {
        probe_argv: &PROBE_ARGV,
        timeout: PROBE_TIMEOUT,
        data: &data,
        mode: read_switch_mode(NAME),
        boot_id: &boot_id,
    };
    let (result, code) = run_boot(&boot, &mut notify_desktop);
    println!("{}", to_json_indent1(&result));
    i32::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::test_dir;

    fn row(util: f64, clock: f64, ts: &str) -> String {
        json!({"ts": ts, "gpu_util_pct": util, "sm_clk_mhz": clock}).to_string()
    }

    const HEALTHY: &str = r#"{"estado":"SANO","reloj_mediano_mhz":2400.0,"muestras_con_carga":13,"tflops":77.4,"tflops_valido":true}"#;
    const STUCK: &str = r#"{"estado":"ATASCADO","reloj_mediano_mhz":663.0,"muestras_con_carga":13,"tflops":23.5,"tflops_valido":true,"firmware":{"pd0":"x"},
        "captura_incidente":{"carpeta":"/x/reloj-b","completa":false,"could_not_run":1,"faltan":["nvidia_bug_report"],"piezas":{}}}"#;

    #[test]
    fn episodes_are_kept_once_and_survive_rotation() {
        let dir = test_dir("reloj-ep");
        let telemetry = dir.join("atom_gpu_telemetry.jsonl");
        let episodes = dir.join("episodios_reloj.jsonl");
        let series = [
            row(96.0, 2400.0, "t1"),
            row(10.0, 600.0, "idle"),
            row(96.0, 663.0, "t2"),
            row(96.0, 660.0, "t3"),
            row(96.0, 2080.0, "t4"),
            "garbage".to_string(),
            row(96.0, 650.0, "t5"),
        ];
        fs::write(&telemetry, series.join("\n")).unwrap();
        record_episodes(&dir).unwrap();
        record_episodes(&dir).unwrap();
        let rows: Vec<Value> = fs::read_to_string(&episodes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                json!({"ultima_sana": "t1", "primera_atascada": "t2", "primera_recuperada": "t4"}),
                json!({"ultima_sana": "t4", "primera_atascada": "t5", "primera_recuperada": null}),
            ]
        );
        fs::remove_file(&telemetry).unwrap();
        record_episodes(&dir).unwrap();
        assert_eq!(fs::read_to_string(&episodes).unwrap().lines().count(), 2);

        fs::write(&episodes, "{broken\n").unwrap();
        assert!(persist_episodes(&rows, &episodes).is_err());
        assert_eq!(fs::read_to_string(&episodes).unwrap(), "{broken\n");

        // Without a healthy sample first there is no transition, hence no file.
        fs::remove_file(&episodes).unwrap();
        fs::write(&telemetry, row(96.0, 600.0, "t1")).unwrap();
        record_episodes(&dir).unwrap();
        assert!(!episodes.exists());

        // The tail cap: only the end of the file is read.
        let series = [
            row(96.0, 2400.0, "t1"),
            row(96.0, 600.0, "t2"),
            row(96.0, 2400.0, "t3"),
            row(96.0, 600.0, "t4"),
        ];
        fs::write(&telemetry, series.join("\n")).unwrap();
        let tail = series[2..].join("\n").len() as u64;
        assert_eq!(find_episodes(&telemetry, u64::MAX).unwrap().len(), 2);
        let end = find_episodes(&telemetry, tail).unwrap();
        assert_eq!(end.len(), 1);
        assert_eq!(end[0]["primera_atascada"], "t4");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn truncated_lines_impossible_metrics_and_corrupt_journal_are_rejected() {
        let dir = test_dir("reloj-corrupt");
        let telemetry = dir.join("atom_gpu_telemetry.jsonl");
        let corrupt = format!(
            "{}{}\n{}\n",
            "x".repeat(TELEMETRY_LINE_MAX as usize),
            row(99.0, 2200.0, "fake"),
            row(99.0, 600.0, "stuck")
        );
        fs::write(&telemetry, corrupt).unwrap();
        assert!(find_episodes(&telemetry, u64::MAX).unwrap().is_empty());
        fs::remove_file(&telemetry).unwrap();
        fs::write(dir.join("episodios_reloj.jsonl"), "broken").unwrap();
        assert!(record_episodes(&dir).is_err());
        let bad = json!({"estado":"SANO", "reloj_mediano_mhz":-20, "muestras_con_carga":1, "tflops":-1, "tflops_valido":true});
        assert!(!consistent(&bad, 0));
        assert_eq!(
            exit_code(
                &json!({"estado":"INDETERMINADO", "motivo":"CARGA_NO_PUDO_CORRER", "ocupantes":[null]})
            ),
            2
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn exit_code_forgives_only_a_load_blocked_by_other_processes() {
        let load = json!({"estado": "INDETERMINADO", "motivo": "CARGA_NO_PUDO_CORRER: OOM", "ocupantes": [{"pid": 1}]});
        assert_eq!(exit_code(&load), 0);
        let mut free = load.clone();
        free["ocupantes"] = json!([]);
        assert_eq!(exit_code(&free), 2);
        let mut band = load.clone();
        band["motivo"] = json!("RELOJ_EN_BANDA: x");
        assert_eq!(exit_code(&band), 2);
        assert_eq!(exit_code(&json!({"estado": "SANO"})), 0);
        assert_eq!(exit_code(&json!({"estado": "ATASCADO"})), 1);
    }

    #[test]
    fn probe_rejects_anything_but_a_whole_verdict_with_its_evidence_and_code() {
        let run = |script: &str, secs| run_probe(&["sh", "-c", script], Duration::from_secs(secs));
        let say = |verdict: &str, tail: &str| run(&format!("printf '%s' '{verdict}'{tail}"), 10);
        let unknown =
            r#"{"estado":"INDETERMINADO","motivo":"CARGA_NO_PUDO_CORRER: x","ocupantes":[{}]}"#;
        assert_eq!(say(HEALTHY, "")["estado"], "SANO");
        let stuck = STUCK.replace('\n', " ");
        assert_eq!(say(&stuck, "; exit 1")["estado"], "ATASCADO");
        assert_eq!(exit_code(&say(unknown, "; exit 2")), 0);

        let no_evidence = HEALTHY.replace(",\"tflops\":77.4", "");
        let no_samples = HEALTHY.replace(":13,", ":0,");
        let padded = "; head -c 1048576 /dev/zero | tr '\\000' ' '; printf X";
        for (verdict, tail) in [
            (r#"{"estado":"SANO"}"#, ""),
            (no_evidence.as_str(), ""),
            (no_samples.as_str(), ""),
            (HEALTHY, "; exit 1"),
            (HEALTHY, padded),
            (HEALTHY, "; printf X"),
            (stuck.as_str(), ""),
            (stuck.as_str(), "; exit 42"),
            (unknown, ""),
            (unknown, "; kill -KILL $$"),
            (r#"{"estado":"INDETERMINADO","ocupantes":[{}]}"#, "; exit 2"),
            (r#"{"estado":"OTHER"}"#, ""),
            ("[1]", ""),
            ("", "; exit 1"),
        ] {
            let got = say(verdict, tail);
            assert_eq!(exit_code(&got), 2, "{verdict} {tail}: {got}");
            assert!(
                got["motivo"].as_str().unwrap().starts_with("NOT_COLLECTED"),
                "{verdict} {tail}"
            );
        }
        assert_eq!(run("sleep 30", 1)["estado"], "INDETERMINADO");
        assert_eq!(
            run_probe(&["/nonexistent-bb"], PROBE_TIMEOUT)["estado"],
            "INDETERMINADO"
        );
    }

    #[test]
    fn boot_records_by_switch_and_alerts_only_when_stuck() {
        let dir = test_dir("reloj-boot");
        let log = dir.join("interruptores").join("reloj_arranque.jsonl");
        let telemetry = [row(96.0, 2400.0, "t1"), row(96.0, 600.0, "t2")].join("\n");
        fs::write(dir.join("atom_gpu_telemetry.jsonl"), telemetry).unwrap();
        let mut alerts: Vec<(String, String)> = Vec::new();
        let mut go = |verdict: &str, code: u8, mode| {
            let script = format!("echo '{}'; exit {code}", verdict.replace('\n', " "));
            let argv = ["sh", "-c", script.as_str()];
            let boot = Boot {
                probe_argv: &argv,
                timeout: Duration::from_secs(10),
                data: &dir,
                mode,
                boot_id: "b2",
            };
            let (_, rc) = run_boot(&boot, &mut |urgency, _, body| {
                // The row is already on disk when the alert goes out.
                let logged = fs::read_to_string(&log).unwrap_or_default();
                assert!(logged.contains("ATASCADO"), "{logged}");
                alerts.push((urgency.to_string(), body.to_string()));
                if alerts.len() > 1 {
                    return Err("notify-send exit 1".to_string());
                }
                Ok(())
            });
            rc
        };

        assert_eq!(go(STUCK, 1, Mode::Off), 1);
        assert!(!log.exists());
        // The episodes are copied even with the switch off and even for a healthy verdict.
        assert!(dir.join("episodios_reloj.jsonl").exists());
        assert_eq!(go(HEALTHY, 0, Mode::Observar), 0);
        assert_eq!(go(STUCK, 1, Mode::Observar), 1);
        assert_eq!(go(STUCK, 1, Mode::Actuar), 1);
        fs::write(dir.join("episodios_reloj.jsonl"), "{broken\n").unwrap();
        assert_eq!(go(HEALTHY, 0, Mode::Observar), 2);
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0].0, "critical");
        assert!(
            alerts[0].1.starts_with("663.0 MHz y 23.5 TFLOPS"),
            "{}",
            alerts[0].1
        );

        let rows: Vec<Value> = fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows[0]["estado"], "SANO");
        assert!(rows[0].get("habria_actuado").is_none() && rows[0].get("firmware").is_none());
        assert_eq!(rows[0]["motivo"], Value::Null);
        assert_eq!(rows[3]["aviso"], "COULD_NOT_NOTIFY: notify-send exit 1");
        assert!(rows[3].get("habria_actuado").is_none() && rows[2]["estado"] == "ATASCADO");
        assert_eq!(rows[1]["habria_actuado"], true);
        assert_eq!(rows[1]["boot_id"], "b2");
        assert_eq!(rows[1]["modo"], "observar");
        assert_eq!(rows[1]["firmware"], json!({"pd0": "x"}));
        assert_eq!(
            rows[1]["captura_incidente"],
            json!({"carpeta": "/x/reloj-b", "completa": false, "could_not_run": 1, "faltan": ["nvidia_bug_report"]})
        );
        let _ = fs::remove_dir_all(dir);
    }
}
