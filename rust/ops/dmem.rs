//! `dmem-monitor` and `dmem-tope` subcommands (mirrors `tools/dmem_monitor.py` and `tools/dmem_tope.py`).

use crate::common::{
    Mode, append_jsonl_row, blackbox_data_dir, format_utc_rfc3339_now, kernel_release,
    modinfo_field, read_switch_mode, read_trimmed, registra_switch, run_cmd,
};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

pub const TOPE_MOTOR_GIB: u64 = 40;
pub const TOPE_USER_GIB: u64 = 8;
pub const GIB: u64 = 1 << 30;
const COMM_MOTOR: &str = "VLLM::EngineCor";
const SWITCH_TOPE: &str = "dmem_tope";

// --- dmem-monitor ---

#[derive(Debug, Clone)]
pub struct DmemState {
    pub kernel: String,
    pub driver_stock: Option<String>,
    pub parche_version: Option<String>,
    pub parche_vermagic: Option<String>,
    pub parche_srcversion: Option<String>,
    pub cargado_srcversion: Option<String>,
    pub dmem_con_region: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub codigo: &'static str,
    pub gravedad: &'static str,
    pub motivo: String,
    pub accion: Option<String>,
}

pub fn evaluate_dmem_monitor(e: &DmemState) -> Vec<Finding> {
    let reparar = format!("bash tools/dmem_reconstruye.sh {}", e.kernel);
    let Some(driver_stock) = &e.driver_stock else {
        return vec![Finding {
            codigo: "NOT_COLLECTED",
            gravedad: "alta",
            motivo: "no se pudo leer la version del modulo de Canonical".to_string(),
            accion: None,
        }];
    };
    let Some(parche_version) = &e.parche_version else {
        return vec![Finding {
            codigo: "sin_parche",
            gravedad: "info",
            motivo: "no hay modulo parcheado en updates/ para este kernel".to_string(),
            accion: None,
        }];
    };
    let mut findings = Vec::new();
    if let Some(vermagic) = &e.parche_vermagic
        && !vermagic.starts_with(&e.kernel)
    {
        let first = vermagic.split_whitespace().next().unwrap_or(vermagic);
        findings.push(Finding {
            codigo: "kernel_nuevo",
            gravedad: "alta",
            motivo: format!(
                "el parche se hizo para '{first}' y corre {}: el kernel no lo cargara",
                e.kernel
            ),
            accion: Some(reparar.clone()),
        });
    }
    if parche_version != driver_stock {
        findings.push(Finding {
            codigo: "driver_nuevo",
            gravedad: "alta",
            motivo: format!(
                "parche de driver {parche_version}, Canonical ofrece {driver_stock}"
            ),
            accion: Some(format!("{reparar} {driver_stock}")),
        });
    }
    if let (Some(cargado), Some(parche)) = (&e.cargado_srcversion, &e.parche_srcversion)
        && cargado != parche
    {
        findings.push(Finding {
            codigo: "cargado_no_es_el_parche",
            gravedad: "media",
            motivo: "el modulo cargado no es el de updates/ (arranque anterior o retroceso)"
                .to_string(),
            accion: Some("reiniciar o revisar dmem_modulo.sh estado".to_string()),
        });
    }
    if findings.is_empty() {
        let region_str = match e.dmem_con_region {
            Some(true) => "True",
            Some(false) => "False",
            None => "None",
        };
        findings.push(Finding {
            codigo: "vigente",
            gravedad: "info",
            motivo: format!(
                "parche {parche_version} para {} y cargado; dmem con region: {region_str}",
                e.kernel
            ),
            accion: None,
        });
    }
    findings
}

pub fn run_dmem_monitor() -> i32 {
    let kernel = kernel_release();
    let base = Path::new("/lib/modules").join(&kernel);
    let stock_path = base.join("kernel/nvidia-580-open/nvidia.ko");
    let upd_path = base.join("updates/nvidia.ko");
    let upd_exists = upd_path.is_file();
    let sys_nvidia = Path::new("/sys/module/nvidia");
    let cap_raw = fs::read_to_string("/sys/fs/cgroup/dmem.capacity").ok();
    let dmem_con_region = cap_raw.map(|s| !s.trim().is_empty());

    let state = DmemState {
        kernel: kernel.clone(),
        driver_stock: modinfo_field(&stock_path.to_string_lossy(), "version"),
        parche_version: if upd_exists {
            modinfo_field(&upd_path.to_string_lossy(), "version")
        } else {
            None
        },
        parche_vermagic: if upd_exists {
            modinfo_field(&upd_path.to_string_lossy(), "vermagic")
        } else {
            None
        },
        parche_srcversion: if upd_exists {
            modinfo_field(&upd_path.to_string_lossy(), "srcversion")
        } else {
            None
        },
        cargado_srcversion: read_trimmed(&sys_nvidia.join("srcversion")),
        dmem_con_region,
    };

    let findings = evaluate_dmem_monitor(&state);
    let log_path = blackbox_data_dir().join("dmem_parche.jsonl");
    let ts = format_utc_rfc3339_now();
    for f in &findings {
        let row = json!({
            "ts": ts,
            "kernel": state.kernel,
            "codigo": f.codigo,
            "gravedad": f.gravedad,
            "motivo": f.motivo,
            "accion": f.accion,
        });
        if let Err(err) = append_jsonl_row(&log_path, &row) {
            eprintln!("[dmem-monitor] failed to write log: {err}");
        }
        let suffix = f
            .accion
            .as_deref()
            .map(|a| format!("  -> {a}"))
            .unwrap_or_default();
        println!(
            "[dmem-monitor] {:5} {}: {}{}",
            f.gravedad, f.codigo, f.motivo, suffix
        );
    }
    if findings.iter().any(|f| f.gravedad == "alta") {
        1
    } else {
        0
    }
}

// --- dmem-tope ---

fn parse_decimal(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u64>().ok()
}

pub fn parse_region(text: &str) -> Option<(String, u64)> {
    let lines: Vec<Vec<&str>> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.split_whitespace().collect())
        .collect();
    if lines.len() != 1 || lines[0].len() != 2 {
        return None;
    }
    let val = parse_decimal(lines[0][1])?;
    Some((lines[0][0].to_string(), val))
}

pub fn parse_consumo(text: &str, region: &str) -> Option<u64> {
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() == 2 && parts[0] == region {
            if let Some(val) = parse_decimal(parts[1]) {
                return Some(val);
            }
        }
    }
    None
}

pub fn evaluate_dmem_tope(
    capacidad: Option<u64>,
    motor_used: Option<u64>,
    user_used: Option<u64>,
) -> (bool, Vec<String>) {
    let motor_cap = TOPE_MOTOR_GIB * GIB;
    let user_cap = TOPE_USER_GIB * GIB;
    let mut motivos = Vec::new();
    match capacidad {
        None => motivos.push("NOT_COLLECTED: sin region dmem".to_string()),
        Some(cap) if motor_cap + user_cap > cap => motivos.push(format!(
            "los topes suman {} B y la capacidad es {cap} B",
            motor_cap + user_cap
        )),
        Some(_) => {}
    }
    for (who, used, limit) in [
        ("motor", motor_used, motor_cap),
        ("user", user_used, user_cap),
    ] {
        match used {
            None => motivos.push(format!("NOT_COLLECTED: consumo de {who}")),
            Some(u) if u > limit => {
                motivos.push(format!("{who} usa {u} B, por encima del tope {limit} B"))
            }
            Some(_) => {}
        }
    }
    (motivos.is_empty(), motivos)
}

pub fn memory_max_warnings(motor: Option<&str>, user: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for (who, val) in [("motor", motor), ("user", user)] {
        if val.is_none() || val == Some("max") {
            let shown = val.unwrap_or("ilegible");
            out.push(format!(
                "{who}: memory.max={shown}; managed y pinned no tienen tope"
            ));
        }
    }
    out
}

fn is_valid_motor_scope(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    let Some((slice, scope)) = rest.split_once('/') else {
        return false;
    };
    if scope.contains('/') {
        return false;
    }
    slice.ends_with(".slice")
        && scope.ends_with(".scope")
        && slice
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && scope
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

pub fn cgroup_motor(proc_root: &Path) -> Option<String> {
    let entries = fs::read_dir(proc_root).ok()?;
    let mut found: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        if !name_s.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(comm) = fs::read_to_string(entry.path().join("comm")) else {
            continue;
        };
        if comm.trim() != COMM_MOTOR {
            continue;
        }
        let cg = fs::read_to_string(entry.path().join("cgroup")).unwrap_or_default();
        let path = cg
            .lines()
            .find_map(|l| l.strip_prefix("0::"))
            .unwrap_or("")
            .trim()
            .to_string();
        if !found.contains(&path) {
            found.push(path);
        }
    }
    if found.len() == 1 && is_valid_motor_scope(&found[0]) {
        found.into_iter().next()
    } else {
        None
    }
}

fn effective_memory_max(paths: &[std::path::PathBuf]) -> Option<String> {
    let vals: Vec<String> = paths.iter().filter_map(|p| read_trimmed(p)).collect();
    if vals.is_empty() {
        return None;
    }
    let nums: Vec<u64> = vals.iter().filter_map(|v| parse_decimal(v)).collect();
    if let Some(min) = nums.into_iter().min() {
        return Some(min.to_string());
    }
    if vals.iter().any(|v| v == "max") {
        Some("max".to_string())
    } else {
        vals.into_iter().next()
    }
}

pub fn run_dmem_tope(args: &[String]) -> i32 {
    let cg_root = Path::new("/sys/fs/cgroup");
    let proc_root = Path::new("/proc");
    let cap_text = fs::read_to_string(cg_root.join("dmem.capacity")).unwrap_or_default();
    let region = parse_region(&cap_text);
    let motor_cg = cgroup_motor(proc_root);

    if args == ["--estado"] {
        let motor_limit = match (&region, &motor_cg) {
            (Some((reg, _)), Some(cg)) => {
                let txt = fs::read_to_string(cg_root.join(cg.trim_start_matches('/')).join("dmem.max"))
                    .unwrap_or_default();
                parse_consumo(&txt, reg)
            }
            _ => None,
        };
        let user_limit = region.as_ref().and_then(|(reg, _)| {
            let txt = fs::read_to_string(cg_root.join("user.slice/dmem.max")).unwrap_or_default();
            parse_consumo(&txt, reg)
        });
        let fmt = |v: Option<u64>| match v {
            None => "sin tope".to_string(),
            Some(bytes) => format!("{:.0}GiB", bytes as f64 / GIB as f64),
        };
        println!("motor={} user={}", fmt(motor_limit), fmt(user_limit));
        return if motor_limit.is_some() && user_limit.is_some() {
            0
        } else {
            1
        };
    }

    if !args.is_empty() {
        eprintln!("uso: bb-ops dmem-tope [--estado]");
        return 2;
    }

    let mode = read_switch_mode(SWITCH_TOPE);
    if mode == Mode::Off {
        println!("dmem-tope: interruptor off; no hago nada");
        return 0;
    }

    let motor_used = match (&region, &motor_cg) {
        (Some((reg, _)), Some(cg)) => {
            let txt =
                fs::read_to_string(cg_root.join(cg.trim_start_matches('/')).join("dmem.current"))
                    .unwrap_or_default();
            parse_consumo(&txt, reg)
        }
        _ => None,
    };
    let user_used = region.as_ref().and_then(|(reg, _)| {
        let txt = fs::read_to_string(cg_root.join("user.slice/dmem.current")).unwrap_or_default();
        parse_consumo(&txt, reg)
    });
    let motor_mmax = motor_cg
        .as_deref()
        .and_then(|cg| read_trimmed(&cg_root.join(cg.trim_start_matches('/')).join("memory.max")));
    // SAFETY: `getuid` has no preconditions.
    let uid = unsafe { libc::getuid() };
    let user_mmax = effective_memory_max(&[
        cg_root.join(format!("user.slice/user-{uid}.slice/memory.max")),
        cg_root.join("user.slice/memory.max"),
    ]);

    let capacidad = region.as_ref().map(|(_, cap)| *cap);
    let (cabe, mut motivos) = evaluate_dmem_tope(capacidad, motor_used, user_used);
    let avisos = memory_max_warnings(motor_mmax.as_deref(), user_mmax.as_deref());
    let mut accion = if cabe { "aplicaria" } else { "rechaza" };
    if mode == Mode::Actuar && cabe {
        match run_cmd("sudo", &["-n", "bb-root-run", "dmem-tope-aplicar"]) {
            Some((0, _, _)) => {
                accion = "aplicado";
                motivos.clear();
            }
            Some((_, out, err)) => {
                accion = "fallo_al_aplicar";
                let combined = format!("{out}{err}");
                let trimmed = combined.trim();
                let tail: String = trimmed
                    .chars()
                    .rev()
                    .take(300)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                motivos = vec![tail];
            }
            None => {
                accion = "fallo_al_aplicar";
                motivos = vec!["failed to execute sudo".to_string()];
            }
        }
    }

    let ev: Value = json!({
        "modo": mode.as_str(),
        "accion": accion,
        "motivos": motivos,
        "avisos": avisos,
        "capacidad": capacidad,
        "consumo": {"motor": motor_used, "user": user_used},
        "memory_max": {"motor": motor_mmax, "user": user_mmax},
    });
    if let Err(err) = registra_switch(SWITCH_TOPE, ev, None) {
        eprintln!("dmem-tope: failed to write log: {err}");
    }
    print!("dmem-tope: {accion}");
    for m in &motivos {
        print!("\n  - {m}");
    }
    for a in &avisos {
        print!("\n  ! {a}");
    }
    println!();
    if matches!(accion, "aplicaria" | "aplicado") {
        0
    } else {
        3
    }
}
