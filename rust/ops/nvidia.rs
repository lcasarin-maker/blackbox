//! `modulo-nvidia-registro` and `aviso-gpu-reset` subcommands.

use crate::common::{
    append_jsonl_row, blackbox_data_dir, format_utc_rfc3339_now, modinfo_field, read_boot_id,
    read_trimmed, run_cmd, send_notification,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

const ESQUEMA_MODULO: &str = "bb-modulo-nvidia/1";
const GSP_TIMEOUT_MARKER: &str = "NVRM: _issueRpcAndWait: rpcRecvPoll timedout";
const FULLCHIP_ASSERT_MARKER: &str =
    "Assertion failed: (status == NV_OK) || (status == NV_ERR_GPU_IN_FULLCHIP_RESET)";
const RESET_REQUIRED_MARKER: &str = "Check failed: Reset required [NV_ERR_RESET_REQUIRED]";

fn nc(reason: &str) -> String {
    format!("NOT_COLLECTED: {reason}")
}

fn sha256_file(path: &str) -> String {
    match run_cmd("sha256sum", &[path]) {
        Some((0, stdout, _)) => stdout
            .split_whitespace()
            .next()
            .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_string)
            .unwrap_or_else(|| nc("invalid sha256sum output")),
        _ => nc(&format!("{path} ilegible")),
    }
}

fn recorded_boot_ids(path: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();
    let Ok(text) = fs::read_to_string(path) else {
        return ids;
    };
    for line in text.lines() {
        if let Ok(val) = serde_json::from_str::<Value>(line)
            && let Some(id) = val.get("boot_id").and_then(Value::as_str)
        {
            ids.insert(id.to_string());
        }
    }
    ids
}

pub fn run_modulo_nvidia_registro(args: &[String]) -> i32 {
    let mut escribe = false;
    for arg in args {
        match arg.as_str() {
            "--escribe" => escribe = true,
            other => {
                eprintln!("uso: bb-ops modulo-nvidia-registro [--escribe] (got {other})");
                return 2;
            }
        }
    }
    let Some(bid) = read_boot_id(true) else {
        eprintln!("COULD_NOT_RUN: /proc/sys/kernel/random/boot_id ilegible");
        return 2;
    };

    let sys_mod = Path::new("/sys/module/nvidia");
    let ruta = modinfo_field("nvidia", "-n").unwrap_or_else(|| nc("modinfo -n sin salida"));
    let legible = !ruta.starts_with("NOT_COLLECTED");
    let sha256 = if legible {
        sha256_file(&ruta)
    } else {
        nc("sin ruta del modulo")
    };
    let parchado = if legible {
        Value::Bool(ruta.contains("/updates/"))
    } else {
        Value::String(nc("sin ruta del modulo"))
    };
    let version = read_trimmed(&sys_mod.join("version"))
        .unwrap_or_else(|| nc("/sys/module/nvidia/version ilegible"));
    let srcversion = read_trimmed(&sys_mod.join("srcversion"))
        .unwrap_or_else(|| nc("/sys/module/nvidia/srcversion ilegible"));
    let srcversion_archivo =
        modinfo_field("nvidia", "srcversion").unwrap_or_else(|| nc("modinfo srcversion sin salida"));

    let row = json!({
        "esquema": ESQUEMA_MODULO,
        "ts": format_utc_rfc3339_now(),
        "boot_id": bid,
        "ruta": ruta,
        "sha256": sha256,
        "version": version,
        "srcversion": srcversion,
        "srcversion_archivo": srcversion_archivo,
        "parchado": parchado,
    });
    println!("{row}");

    if !escribe {
        return 0;
    }
    if !sys_mod.exists() {
        eprintln!("# nvidia aun no esta cargado: nada escrito");
        return 1;
    }
    let out_path = blackbox_data_dir().join("modulo_nvidia_por_arranque.jsonl");
    if recorded_boot_ids(&out_path).contains(&bid) {
        let short = &bid[..bid.len().min(8)];
        eprintln!("# {short} ya anotado");
        return 0;
    }
    if let Err(err) = append_jsonl_row(&out_path, &row) {
        eprintln!("COULD_NOT_RUN: {err}");
        return 2;
    }
    0
}

// --- aviso-gpu-reset ---

#[derive(Debug, Clone, PartialEq)]
pub struct GpuBootFacts {
    pub gsp_timeout: bool,
    pub gsp_timeout_monotonic_s: Option<f64>,
    pub xid154: bool,
    pub gpu_fullchip_reset_asserts: usize,
    pub gpu_reset_required_checks: usize,
    pub detectado: bool,
}

fn parse_monotonic_prefix(line: &str) -> Option<f64> {
    let rest = line.strip_prefix('[')?;
    let inside = rest.split_once(']')?.0.trim();
    if !inside.contains('.') {
        return None;
    }
    inside.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn line_has_xid(line: &str, target: u32) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b"Xid" {
            let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if prev_ok {
                let mut j = i + 3;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'(' {
                    if let Some(close) = line[j..].find(')') {
                        j += close + 1;
                    } else {
                        i += 3;
                        continue;
                    }
                }
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b':' {
                    j += 1;
                }
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > start
                    && let Ok(num) = line[start..j].parse::<u32>()
                    && num == target
                {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

pub fn parse_gpu_boot_facts(lines: &[&str]) -> GpuBootFacts {
    let mut first_gsp: Option<&str> = None;
    let mut xid154 = false;
    let mut fullchip = 0usize;
    let mut reset_req = 0usize;
    for line in lines {
        if first_gsp.is_none() && line.contains(GSP_TIMEOUT_MARKER) {
            first_gsp = Some(line);
        }
        if !xid154 && line_has_xid(line, 154) {
            xid154 = true;
        }
        if line.contains(FULLCHIP_ASSERT_MARKER) {
            fullchip += 1;
        }
        if line.contains(RESET_REQUIRED_MARKER) {
            reset_req += 1;
        }
    }
    let gsp_timeout = first_gsp.is_some();
    let gsp_timeout_monotonic_s = first_gsp.and_then(parse_monotonic_prefix);
    GpuBootFacts {
        gsp_timeout,
        gsp_timeout_monotonic_s,
        xid154,
        gpu_fullchip_reset_asserts: fullchip,
        gpu_reset_required_checks: reset_req,
        detectado: gsp_timeout || xid154,
    }
}

pub fn run_aviso_gpu_reset(args: &[String]) -> i32 {
    let mut boot_arg: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--boot" => {
                if i + 1 >= args.len() {
                    eprintln!("missing value for --boot");
                    return 2;
                }
                boot_arg = Some(args[i + 1].clone());
                i += 2;
            }
            other => {
                eprintln!("uso: bb-ops aviso-gpu-reset [--boot BOOT_ID] (got {other})");
                return 2;
            }
        }
    }

    let is_probe = boot_arg.is_some();
    let boot_id = match boot_arg {
        Some(b) => b,
        None => match read_boot_id(true) {
            Some(b) => b,
            None => {
                eprintln!("COULD_NOT_RUN: /proc/sys/kernel/random/boot_id ilegible");
                return 2;
            }
        },
    };
    let Some((0, stdout, _)) = run_cmd("journalctl", &["-k", "-b", &boot_id, "-o", "short-monotonic"])
    else {
        eprintln!("COULD_NOT_RUN: journalctl fallo");
        return 2;
    };
    let lines: Vec<&str> = stdout.lines().collect();
    let facts = parse_gpu_boot_facts(&lines);
    let summary = json!({
        "boot_id": boot_id,
        "lineas": lines.len(),
        "gsp_timeout": facts.gsp_timeout,
        "gsp_timeout_monotonic_s": facts.gsp_timeout_monotonic_s,
        "xid154": facts.xid154,
        "gpu_fullchip_reset_asserts": facts.gpu_fullchip_reset_asserts,
        "gpu_reset_required_checks": facts.gpu_reset_required_checks,
        "detectado": facts.detectado,
    });
    println!("{summary}");

    let out_path = blackbox_data_dir().join("aviso_gpu_reset.jsonl");
    if is_probe || !facts.detectado || recorded_boot_ids(&out_path).contains(&boot_id) {
        return 0;
    }

    let t_str = facts
        .gsp_timeout_monotonic_s
        .map(|v| format!("{v}"))
        .unwrap_or_else(|| "None".to_string());
    let body = format!(
        "Este arranque registro timeout del GSP (a {t_str} s) / Xid 154 y {} asserts de reset: la GPU esta en 'Reset Required' y el motor sigue sirviendo sobre ella. Guarda el trabajo y reinicia.",
        facts.gpu_fullchip_reset_asserts
    );
    if !send_notification("critical", "GPU: el controlador pide reinicio", &body) {
        return 1;
    }

    let row = json!({
        "boot_id": boot_id,
        "visto_en": format_utc_rfc3339_now(),
        "gsp_timeout": facts.gsp_timeout,
        "gsp_timeout_monotonic_s": facts.gsp_timeout_monotonic_s,
        "xid154": facts.xid154,
        "gpu_fullchip_reset_asserts": facts.gpu_fullchip_reset_asserts,
        "gpu_reset_required_checks": facts.gpu_reset_required_checks,
        "detectado": facts.detectado,
    });
    if let Err(err) = append_jsonl_row(&out_path, &row) {
        eprintln!("COULD_NOT_RUN: {err}");
        return 2;
    }
    0
}
