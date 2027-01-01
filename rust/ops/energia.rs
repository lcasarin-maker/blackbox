//! `medidor-energia` subcommand (mirrors `tools/medidor_energia.py`).

use crate::common::{
    Mode, append_jsonl_row, blackbox_data_dir, format_utc_rfc3339_now, now_epoch_secs,
    read_switch_mode,
};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

const SWITCH_NAME: &str = "medidor_energia";
const MAX_CRED_BYTES: u64 = 4096;

fn load_credentials(path: &str) -> Result<(String, String), String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("auth_file open failed: {e}"))?;
    let meta = file.metadata().map_err(|e| format!("auth_file stat: {e}"))?;
    if !meta.file_type().is_file() {
        return Err("auth_file is not a regular file".to_string());
    }
    if meta.mode() & 0o077 != 0 {
        return Err("auth_file permissions too open".to_string());
    }
    if meta.len() > MAX_CRED_BYTES {
        return Err("auth_file exceeds 4096 bytes".to_string());
    }
    let mut buf = String::new();
    file.take(MAX_CRED_BYTES + 1)
        .read_to_string(&mut buf)
        .map_err(|e| format!("auth_file read: {e}"))?;
    let val: Value = serde_json::from_str(&buf).map_err(|e| format!("auth_file json: {e}"))?;
    let user = val
        .get("usuario")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing usuario".to_string())?;
    let pass = val
        .get("contrasena")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing contrasena".to_string())?;
    Ok((user.to_string(), pass.to_string()))
}

fn curl_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn fetch_http(url: &str, creds: Option<(&str, &str)>) -> Result<String, String> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "--noproxy",
        "*",
        "--max-time",
        "2",
        "--silent",
        "--show-error",
        "--fail",
        "--config",
        "-",
    ]);
    if creds.is_some() {
        cmd.arg("--digest");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl spawn: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        writeln!(stdin, "url = \"{}\"", curl_escape(url))
            .map_err(|e| format!("curl cfg url: {e}"))?;
        if let Some((user, pass)) = creds {
            writeln!(
                stdin,
                "user = \"{}\"",
                curl_escape(&format!("{user}:{pass}"))
            )
            .map_err(|e| format!("curl cfg user: {e}"))?;
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("curl wait: {e}"))?;
    if !out.status.success() {
        return Err(format!("curl rc={:?}", out.status.code()));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("invalid utf8: {e}"))
}

fn json_num<'a>(val: &'a Value, path: &[&str]) -> Option<f64> {
    let mut cur = val;
    for key in path {
        cur = cur.get(*key)?;
    }
    cur.as_f64().filter(|x| x.is_finite())
}

pub fn parse_meter_payload(tipo: &str, body: &str) -> Value {
    let Ok(val) = serde_json::from_str::<Value>(body) else {
        return json!({"ok": false, "error": "ValueError"});
    };
    let (v_path, w_path, a_path): (&[&str], &[&str], &[&str]) = match tipo {
        "shelly" => (&["voltage"], &["apower"], &["current"]),
        "tasmota" => (
            &["StatusSNS", "ENERGY", "Voltage"],
            &["StatusSNS", "ENERGY", "Power"],
            &["StatusSNS", "ENERGY", "Current"],
        ),
        other => {
            return json!({"ok": false, "error": format!("NOT_COLLECTED: tipo '{other}' sin lector")});
        }
    };
    let v = json_num(&val, v_path);
    let w = json_num(&val, w_path);
    let a = json_num(&val, a_path);
    match (v, w) {
        (Some(volt), Some(watts)) => json!({
            "ok": true,
            "voltaje_v": volt,
            "potencia_w": watts,
            "corriente_a": a,
        }),
        _ => json!({"ok": false, "error": "NOT_COLLECTED: respuesta sin voltaje o potencia"}),
    }
}

pub fn run_medidor_energia(args: &[String]) -> i32 {
    if args != ["--paso"] {
        eprintln!("uso: bb-ops medidor-energia --paso");
        return 2;
    }
    let ext_dir = blackbox_data_dir().join("externo");
    let cfg_path = ext_dir.join("medidor.json");
    let Ok(cfg_raw) = fs::read_to_string(&cfg_path) else {
        eprintln!("NOT_COLLECTED: falta $BLACKBOX_DATA/externo/medidor.json con {{tipo, url}}");
        return 1;
    };
    let Ok(cfg) = serde_json::from_str::<Value>(&cfg_raw) else {
        eprintln!("NOT_COLLECTED: medidor.json invalido");
        return 1;
    };
    let mode = read_switch_mode(SWITCH_NAME);
    if mode == Mode::Off {
        println!("null");
        return 0;
    }

    let tipo = cfg.get("tipo").and_then(Value::as_str).unwrap_or("");
    let base_url = cfg
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/');
    let endpoint = match tipo {
        "shelly" => Some("/rpc/Switch.GetStatus?id=0"),
        "tasmota" => Some("/cm?cmnd=Status%208"),
        _ => None,
    };
    let reading = match endpoint {
        None => json!({"ok": false, "error": format!("NOT_COLLECTED: tipo '{tipo}' sin lector")}),
        Some(ep) => {
            let full_url = format!("{base_url}{ep}");
            let creds_res = match cfg.get("auth_file").and_then(Value::as_str) {
                Some(af) if !af.is_empty() => load_credentials(af).map(Some),
                _ => Ok(None),
            };
            match creds_res {
                Err(err) => json!({"ok": false, "error": err}),
                Ok(creds) => {
                    let pair = creds.as_ref().map(|(u, p)| (u.as_str(), p.as_str()));
                    match fetch_http(&full_url, pair) {
                        Ok(body) => parse_meter_payload(tipo, &body),
                        Err(err) => json!({"ok": false, "error": err}),
                    }
                }
            }
        }
    };

    let epoch = now_epoch_secs();
    let mut row = json!({
        "ts": format_utc_rfc3339_now(),
        "epoch": epoch,
    });
    if let (Some(dst), Some(src)) = (row.as_object_mut(), reading.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    let out_path = Path::new(&ext_dir).join("energia.jsonl");
    if let Err(err) = append_jsonl_row(&out_path, &row) {
        eprintln!("medidor-energia: failed to append row: {err}");
        return 1;
    }
    println!("{row}");
    0
}
