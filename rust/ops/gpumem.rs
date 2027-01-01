//! `gpumem-historial` subcommand (mirrors `tools/gpumem_historial.py` and `tools/gpumem.py::informe`).

use crate::common::{
    Mode, append_jsonl_row, blackbox_data_dir, format_utc_rfc3339, now_epoch_secs,
    parse_rfc3339_epoch, read_boot_id, read_switch_mode, run_cmd,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const SWITCH_NAME: &str = "gpumem_historial";
const UMBRAL_GIB: f64 = 0.25;
const LATIDO_SECS: f64 = 600.0;
const GIB: f64 = (1u64 << 30) as f64;

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn parse_dmem_pairs(text: &str) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(k), Some(v), None) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if v.bytes().all(|b| b.is_ascii_digit())
            && let Ok(num) = v.parse::<u64>()
        {
            out.insert(k.to_string(), num);
        }
    }
    out
}

fn scan_leaves(root: &Path, region: &str, max_depth: usize) -> Vec<(String, u64)> {
    let mut loads: BTreeMap<String, u64> = BTreeMap::new();
    fn walk(dir: &Path, rel: &str, depth: usize, max_depth: usize, region: &str, loads: &mut BTreeMap<String, u64>) {
        if let Ok(txt) = fs::read_to_string(dir.join("dmem.current"))
            && let Some(&val) = parse_dmem_pairs(&txt).get(region)
            && val > 0
        {
            loads.insert(rel.to_string(), val);
        }
        if depth >= max_depth {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        subdirs.sort();
        for sub in subdirs {
            let name = sub.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let next_rel = if rel.is_empty() {
                name.to_string()
            } else {
                format!("{rel}/{name}")
            };
            walk(&sub, &next_rel, depth + 1, max_depth, region, loads);
        }
    }
    walk(root, "", 0, max_depth, region, &mut loads);

    let keys: Vec<String> = loads.keys().cloned().collect();
    let is_parent = |r: &str, other: &str| {
        other != r && (r.is_empty() || other.starts_with(&format!("{r}/")))
    };
    loads
        .into_iter()
        .filter(|(r, _)| !keys.iter().any(|o| is_parent(r, o)))
        .collect()
}

fn docker_names() -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some((0, stdout, _)) =
        run_cmd("docker", &["ps", "--no-trunc", "--format", "{{.ID}} {{.Names}}"])
    else {
        return out;
    };
    for line in stdout.lines() {
        if let Some((id, name)) = line.split_once(' ') {
            out.insert(id.to_string(), name.to_string());
        }
    }
    out
}

fn label_cgroup(rel: &str, docker: &BTreeMap<String, String>) -> String {
    let last = rel.rsplit('/').next().unwrap_or(rel);
    if let Some(hex) = last.strip_prefix("docker-").and_then(|s| s.strip_suffix(".scope"))
        && hex.len() == 64
        && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        let name = docker.get(hex).map(String::as_str).unwrap_or(&hex[..12]);
        return format!("contenedor {name}");
    }
    if rel.is_empty() {
        "(raiz)".to_string()
    } else {
        rel.to_string()
    }
}

pub fn gpumem_report(root: &Path, docker: &BTreeMap<String, String>) -> Value {
    let cap_txt = fs::read_to_string(root.join("dmem.capacity")).unwrap_or_default();
    let cap = parse_dmem_pairs(&cap_txt);
    let Some((region, &cap_bytes)) = cap.iter().next() else {
        return json!({
            "estado": "SIN_REGION",
            "motivo": "dmem.capacity vacio: corre el modulo de Canonical o el parche no dio region",
        });
    };
    let total_bytes = fs::read_to_string(root.join("dmem.current"))
        .ok()
        .and_then(|t| parse_dmem_pairs(&t).get(region).copied())
        .unwrap_or(0);
    let mut leaves = scan_leaves(root, region, 5);
    leaves.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let hojas: Vec<Value> = leaves
        .iter()
        .map(|(rel, bytes)| {
            json!({
                "quien": label_cgroup(rel, docker),
                "ruta": rel,
                "gib": round2(*bytes as f64 / GIB),
            })
        })
        .collect();
    let attributed_bytes: f64 = hojas
        .iter()
        .filter_map(|h| h.get("gib").and_then(Value::as_f64))
        .map(|g| g * GIB)
        .sum();
    json!({
        "estado": "OK",
        "region": region,
        "capacidad_gib": round1(cap_bytes as f64 / GIB),
        "cobrado_total_gib": round2(total_bytes as f64 / GIB),
        "hojas": hojas,
        "sin_atribuir_gib": round2((total_bytes as f64 - attributed_bytes).max(0.0) / GIB),
    })
}

fn row_leaves(row: &Value) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    if let Some(arr) = row.get("hojas").and_then(Value::as_array) {
        for h in arr {
            if let (Some(q), Some(g)) = (
                h.get("quien").and_then(Value::as_str),
                h.get("gib").and_then(Value::as_f64),
            ) {
                out.insert(q.to_string(), g);
            }
        }
    }
    out
}

fn leaves_changed(prev: &Value, hojas: &BTreeMap<String, f64>, total: f64) -> bool {
    let prev_leaves = row_leaves(prev);
    let prev_keys: BTreeSet<&String> = prev_leaves.keys().collect();
    let cur_keys: BTreeSet<&String> = hojas.keys().collect();
    if prev_keys != cur_keys {
        return true;
    }
    let prev_total = prev
        .get("cobrado_total_gib")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if (total - prev_total).abs() >= UMBRAL_GIB {
        return true;
    }
    hojas.iter().any(|(q, &g)| {
        prev_leaves
            .get(q)
            .map(|&old| (g - old).abs() >= UMBRAL_GIB)
            .unwrap_or(true)
    })
}

pub fn decide_history_row(
    prev: Option<&Value>,
    report: &Value,
    now_epoch: f64,
    boot_id: &str,
) -> Option<Value> {
    let estado = report
        .get("estado")
        .and_then(Value::as_str)
        .unwrap_or("SIN_REGION");
    let same_boot = prev
        .and_then(|p| p.get("boot_id"))
        .and_then(Value::as_str)
        == Some(boot_id);
    let mut peaks: BTreeMap<String, f64> = BTreeMap::new();
    if same_boot
        && let Some(obj) = prev
            .and_then(|p| p.get("pico_por_quien"))
            .and_then(Value::as_object)
    {
        for (k, v) in obj {
            if let Some(g) = v.as_f64() {
                peaks.insert(k.clone(), g);
            }
        }
    }

    let mut hojas: BTreeMap<String, f64> = BTreeMap::new();
    let mut total: Option<f64> = None;
    if estado == "OK" {
        hojas = row_leaves(report);
        total = Some(
            report
                .get("cobrado_total_gib")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
        );
        for (q, &g) in &hojas {
            let entry = peaks.entry(q.clone()).or_insert(g);
            if g > *entry {
                *entry = g;
            }
        }
    }

    let prev_leaves = if same_boot {
        prev.map(row_leaves).unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    let end_reason = if estado == "SIN_REGION" {
        "SIN_REGION"
    } else {
        "desconocido"
    };
    let termino: Vec<Value> = prev_leaves
        .iter()
        .filter(|(q, _)| !hojas.contains_key(*q))
        .map(|(q, &last_gib)| {
            json!({
                "quien": q,
                "ultimo_gib": last_gib,
                "pico_gib": peaks.get(q).copied().unwrap_or(last_gib),
                "motivo": end_reason,
            })
        })
        .collect();

    if let Some(p) = prev {
        let quiet = p
            .get("ts")
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_epoch)
            .map(|t| now_epoch - t < LATIDO_SECS)
            .unwrap_or(false);
        let same_state = p.get("estado").and_then(Value::as_str) == Some(estado);
        if quiet && termino.is_empty() && same_state {
            if estado != "OK" || !leaves_changed(p, &hojas, total.unwrap_or(0.0)) {
                return None;
            }
        }
    }

    let mut row = json!({
        "ts": format_utc_rfc3339(now_epoch.max(0.0) as u64),
        "boot_id": boot_id,
        "estado": estado,
    });
    if estado == "OK" {
        row["cobrado_total_gib"] = json!(total.unwrap_or(0.0));
        row["hojas"] = json!(
            hojas
                .iter()
                .map(|(q, g)| json!({"quien": q, "gib": g}))
                .collect::<Vec<_>>()
        );
    } else if let Some(m) = report.get("motivo") {
        row["motivo"] = m.clone();
    }
    row["pico_por_quien"] = json!(peaks);
    if !termino.is_empty() {
        row["termino"] = json!(termino);
    }
    Some(row)
}

fn read_rows(path: &Path) -> Vec<Value> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(Value::is_object)
        .collect()
}

pub fn run_gpumem_historial(args: &[String]) -> i32 {
    let paso = match args {
        [] => false,
        [a] if a == "--paso" => true,
        _ => {
            eprintln!("uso: bb-ops gpumem-historial [--paso]");
            return 2;
        }
    };
    let path = blackbox_data_dir().join("gpumem_historial.jsonl");
    if !paso {
        let rows = read_rows(&path);
        let last = rows.last();
        let summary = json!({
            "filas": rows.len(),
            "picos_por_quien": last.and_then(|r| r.get("pico_por_quien")).cloned().unwrap_or_else(|| json!({})),
            "ultimo_estado": last.and_then(|r| r.get("estado")).cloned().unwrap_or(Value::Null),
        });
        println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
        return 0;
    }

    let mode = read_switch_mode(SWITCH_NAME);
    match mode {
        Mode::Off => {
            println!("null");
            0
        }
        Mode::Actuar => {
            println!(
                "{}",
                json!({"estado": "UNSUPPORTED", "motivo": "gpumem_historial no tiene accion: solo observa"})
            );
            0
        }
        Mode::Observar => {
            let Some(boot_id) = read_boot_id(false) else {
                eprintln!("COULD_NOT_RUN: boot_id ilegible");
                return 2;
            };
            let rows = read_rows(&path);
            let docker = docker_names();
            let report = gpumem_report(Path::new("/sys/fs/cgroup"), &docker);
            let maybe_row = decide_history_row(rows.last(), &report, now_epoch_secs(), &boot_id);
            if let Some(row) = &maybe_row
                && let Err(err) = append_jsonl_row(&path, row)
            {
                eprintln!("gpumem-historial: failed to append row: {err}");
                return 1;
            }
            println!(
                "{}",
                maybe_row.map(|r| r.to_string()).unwrap_or_else(|| "null".to_string())
            );
            0
        }
    }
}
