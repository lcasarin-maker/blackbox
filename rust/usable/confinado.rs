use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const PSI_ACT_FULL_AVG10: f64 = 10.0;
pub const ATASCO_OTRAS_MAX: f64 = 1.0;
pub const CONFINADO_MAX_SONDAS: usize = 40;
pub const CONFINADO_DIAG_CADA: usize = 10;
pub const INTERRUPTOR_CONFINADO: &str = "atasco_confinado";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfinementMode {
    Off,
    Observe,
    Act,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfinementClass {
    General,
    Confined,
    Unknown,
}

#[derive(Clone, Copy, Debug)]
pub struct SlicePressures {
    pub app: Option<f64>,
    pub docker: Option<f64>,
    pub system: Option<f64>,
    pub llmlocal: Option<f64>,
    pub orca: Option<f64>,
}

pub fn classify_pressures(pressures: SlicePressures) -> ConfinementClass {
    let (Some(app), Some(docker), Some(system), Some(llmlocal), Some(orca)) = (
        pressures.app,
        pressures.docker,
        pressures.system,
        pressures.llmlocal,
        pressures.orca,
    ) else {
        return ConfinementClass::Unknown;
    };
    if app >= PSI_ACT_FULL_AVG10
        && docker <= ATASCO_OTRAS_MAX
        && system <= ATASCO_OTRAS_MAX
        && llmlocal <= ATASCO_OTRAS_MAX
        && orca <= ATASCO_OTRAS_MAX
    {
        ConfinementClass::Confined
    } else {
        ConfinementClass::General
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfinementDecision {
    Retain,
    WouldPet,
    PetInSimulation,
}

pub fn confinement_decision(
    mode: ConfinementMode,
    class: ConfinementClass,
    consecutive: usize,
    maximum: usize,
) -> ConfinementDecision {
    if mode == ConfinementMode::Off || class != ConfinementClass::Confined || consecutive > maximum
    {
        ConfinementDecision::Retain
    } else if mode == ConfinementMode::Observe {
        ConfinementDecision::WouldPet
    } else {
        ConfinementDecision::PetInSimulation
    }
}

pub fn step_confinement(
    mode: ConfinementMode,
    pressures: SlicePressures,
    previous: usize,
    maximum: usize,
) -> (ConfinementDecision, usize, ConfinementClass) {
    if mode == ConfinementMode::Off {
        return (ConfinementDecision::Retain, 0, ConfinementClass::Unknown);
    }
    let class = classify_pressures(pressures);
    let consecutive = if class == ConfinementClass::Confined {
        previous + 1
    } else {
        0
    };
    (
        confinement_decision(mode, class, consecutive, maximum),
        consecutive,
        class,
    )
}

pub fn parse_psi_full_avg10(path: &Path) -> Option<f64> {
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        if line.starts_with("full ") {
            for field in line.split_whitespace().skip(1) {
                if let Some(val) = field.strip_prefix("avg10=") {
                    let parsed = val.parse::<f64>().ok()?;
                    return parsed.is_finite().then_some(parsed);
                }
            }
        }
    }
    None
}

fn full_avg10_of_slice(cg: &Path) -> Option<f64> {
    parse_psi_full_avg10(&cg.join("memory.pressure"))
}

pub fn find_app_slices(cgroup_root: &Path) -> Vec<PathBuf> {
    let mut apps = Vec::new();
    let user_slice = cgroup_root.join("user.slice");
    let Ok(user_entries) = fs::read_dir(&user_slice) else {
        return apps;
    };
    for user_entry in user_entries.flatten() {
        let user_name = user_entry.file_name();
        let user_str = user_name.to_string_lossy();
        if !user_str.starts_with("user-") || !user_str.ends_with(".slice") {
            continue;
        }
        let Ok(svc_entries) = fs::read_dir(user_entry.path()) else {
            continue;
        };
        for svc_entry in svc_entries.flatten() {
            let svc_name = svc_entry.file_name();
            let svc_str = svc_name.to_string_lossy();
            if !svc_str.starts_with("user@") || !svc_str.ends_with(".service") {
                continue;
            }
            let app = svc_entry.path().join("app.slice");
            if app.is_dir() {
                apps.push(app);
            }
        }
    }
    apps.sort();
    apps
}

fn find_orca_slices(cgroup_root: &Path) -> Vec<PathBuf> {
    let mut orcas = Vec::new();
    let user_slice = cgroup_root.join("user.slice");
    let Ok(user_entries) = fs::read_dir(&user_slice) else {
        return orcas;
    };
    for user_entry in user_entries.flatten() {
        let user_name = user_entry.file_name();
        let user_str = user_name.to_string_lossy();
        if !user_str.starts_with("user-") || !user_str.ends_with(".slice") {
            continue;
        }
        let Ok(svc_entries) = fs::read_dir(user_entry.path()) else {
            continue;
        };
        for svc_entry in svc_entries.flatten() {
            let svc_name = svc_entry.file_name();
            let svc_str = svc_name.to_string_lossy();
            if !svc_str.starts_with("user@") || !svc_str.ends_with(".service") {
                continue;
            }
            let Ok(unit_entries) = fs::read_dir(svc_entry.path()) else {
                continue;
            };
            for unit_entry in unit_entries.flatten() {
                let unit_name = unit_entry.file_name();
                let unit_str = unit_name.to_string_lossy();
                if unit_str.starts_with("orca_ptys_orca_daemon_") && unit_str.ends_with(".slice") {
                    orcas.push(unit_entry.path());
                }
            }
        }
    }
    orcas.sort();
    orcas
}

pub fn read_slice_pressures(cgroup_root: &Path) -> SlicePressures {
    let apps = find_app_slices(cgroup_root);
    let model_slice = cgroup_root.join("bbllmlocal.slice");
    let orca_slices = find_orca_slices(cgroup_root);
    let orca = if orca_slices.is_empty() {
        Some(0.0)
    } else {
        let mut max_val: Option<f64> = None;
        let mut any_none = false;
        for slice in &orca_slices {
            match full_avg10_of_slice(slice) {
                Some(v) => {
                    max_val = Some(match max_val {
                        Some(cur) if cur >= v => cur,
                        _ => v,
                    });
                }
                None => {
                    any_none = true;
                    break;
                }
            }
        }
        if any_none { None } else { max_val }
    };
    SlicePressures {
        app: apps.first().and_then(|p| full_avg10_of_slice(p)),
        docker: full_avg10_of_slice(&cgroup_root.join("docker.slice")),
        system: full_avg10_of_slice(&cgroup_root.join("system.slice")),
        llmlocal: if model_slice.exists() {
            full_avg10_of_slice(&model_slice)
        } else {
            Some(0.0)
        },
        orca,
    }
}

pub fn read_confinement_mode(data_dir: &Path) -> ConfinementMode {
    let path = data_dir.join("interruptores.json");
    let Ok(text) = fs::read_to_string(path) else {
        return ConfinementMode::Off;
    };
    let Ok(val) = serde_json::from_str::<Value>(&text) else {
        return ConfinementMode::Off;
    };
    match val
        .get("modos")
        .and_then(|m| m.get(INTERRUPTOR_CONFINADO))
        .and_then(Value::as_str)
    {
        Some("observar") => ConfinementMode::Observe,
        Some("actuar") => ConfinementMode::Act,
        _ => ConfinementMode::Off,
    }
}

fn read_some_avg10(path: &Path) -> Option<f64> {
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        if line.starts_with("some ") {
            for field in line.split_whitespace().skip(1) {
                if let Some(val) = field.strip_prefix("avg10=") {
                    let parsed = val.parse::<f64>().ok()?;
                    return parsed.is_finite().then_some(parsed);
                }
            }
        }
    }
    None
}

pub fn diagnostico_atasco(cgroup_root: &Path, proc_root: &Path) -> Value {
    let mut out = serde_json::Map::new();
    let apps = find_app_slices(cgroup_root);
    let stat_res = apps
        .first()
        .and_then(|app| fs::read_to_string(app.join("memory.stat")).ok());
    if let Some(stat_text) = stat_res {
        let mut map = std::collections::HashMap::new();
        for line in stat_text.lines() {
            let mut parts = line.split_whitespace();
            if let (Some(k), Some(v)) = (parts.next(), parts.next())
                && let Ok(num) = v.parse::<u64>()
            {
                map.insert(k.to_owned(), num);
            }
        }
        for k in [
            "anon",
            "file",
            "shmem",
            "pgscan",
            "pgsteal",
            "workingset_refault_file",
            "workingset_refault_anon",
        ] {
            match map.get(k) {
                Some(&v) => out.insert(k.to_owned(), json!(v)),
                None => out.insert(k.to_owned(), Value::Null),
            };
        }
    } else {
        out.insert("memory_stat".to_owned(), Value::Null);
    }

    let swap_used = fs::read_to_string(proc_root.join("meminfo"))
        .ok()
        .and_then(|text| {
            let mut total = None;
            let mut free = None;
            for line in text.lines() {
                let cleaned = line.replace(':', "");
                let mut parts = cleaned.split_whitespace();
                if let (Some(k), Some(v)) = (parts.next(), parts.next())
                    && let Ok(num) = v.parse::<i64>()
                {
                    if k == "SwapTotal" {
                        total = Some(num);
                    } else if k == "SwapFree" {
                        free = Some(num);
                    }
                }
            }
            match (total, free) {
                (Some(t), Some(f)) => Some(t - f),
                _ => None,
            }
        });
    out.insert(
        "swap_usado_kb".to_owned(),
        swap_used.map_or(Value::Null, |v| json!(v)),
    );

    for name in ["io", "cpu"] {
        let val = read_some_avg10(&proc_root.join("pressure").join(name));
        out.insert(
            format!("{name}_some_avg10"),
            val.map_or(Value::Null, |v| json!(v)),
        );
    }

    Value::Object(out)
}

pub fn format_time_iso_and_day() -> (String, String) {
    unsafe {
        let mut now: libc::time_t = 0;
        libc::time(&mut now);
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        let mut ts_buf = [0u8; 32];
        let ts_fmt = c"%Y-%m-%dT%H:%M:%S%z";
        let ts_len = libc::strftime(
            ts_buf.as_mut_ptr().cast(),
            ts_buf.len(),
            ts_fmt.as_ptr(),
            &tm,
        );
        let ts = if ts_len > 0 {
            String::from_utf8_lossy(&ts_buf[..ts_len]).into_owned()
        } else {
            "1970-01-01T00:00:00+0000".to_owned()
        };
        let day = ts.get(..10).unwrap_or("1970-01-01").to_owned();
        (ts, day)
    }
}

pub fn append_jsonl(path: &Path, obj: &Value) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "missing parent directory",
        ));
    };
    let data_dir = parent.parent();
    let new_dir = !parent.exists();
    fs::create_dir_all(parent)?;
    let mut line = serde_json::to_string(obj)?;
    line.push('\n');
    let mut file = OpenOptions::new()
        .write(true)
        .append(true)
        .create(true)
        .mode(0o644)
        .open(path)?;
    let was_empty = file.metadata()?.len() == 0;
    file.write_all(line.as_bytes())?;
    drop(file);

    if unsafe { libc::geteuid() } == 0
        && let Some(data_root) = data_dir
        && let Ok(owner_meta) = fs::metadata(data_root)
    {
        let uid = owner_meta.uid();
        let gid = owner_meta.gid();
        if new_dir {
            chown_path(parent, uid, gid);
        }
        if was_empty {
            chown_path(path, uid, gid);
        }
    }
    Ok(())
}

fn chown_path(path: &Path, uid: libc::uid_t, gid: libc::gid_t) {
    if let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) {
        unsafe {
            libc::chown(c_path.as_ptr(), uid, gid);
        }
    }
}

pub fn paso_confinado(
    previous_confined: usize,
    data_dir: &Path,
    cgroup_root: &Path,
    proc_root: &Path,
) -> (ConfinementDecision, usize) {
    let mode = read_confinement_mode(data_dir);
    if mode == ConfinementMode::Off {
        return (ConfinementDecision::Retain, 0);
    }
    let pressures = read_slice_pressures(cgroup_root);
    let (decision, confined, class) =
        step_confinement(mode, pressures, previous_confined, CONFINADO_MAX_SONDAS);

    let mode_str = match mode {
        ConfinementMode::Off => "off",
        ConfinementMode::Observe => "observar",
        ConfinementMode::Act => "actuar",
    };
    let class_str = match class {
        ConfinementClass::Confined => "confinado",
        ConfinementClass::General => "general",
        ConfinementClass::Unknown => "sin_dato",
    };
    let decision_str = match decision {
        ConfinementDecision::Retain => "retiene",
        ConfinementDecision::WouldPet => "habria_acariciado",
        ConfinementDecision::PetInSimulation => "acaricia",
    };
    let (ts, _) = format_time_iso_and_day();
    let mut row = json!({
        "ts": ts,
        "modo": mode_str,
        "clase": class_str,
        "presiones": {
            "app": pressures.app,
            "docker": pressures.docker,
            "system": pressures.system,
            "llmlocal": pressures.llmlocal,
            "orca": pressures.orca,
        },
        "sondas_confinadas": confined,
        "max_sondas": CONFINADO_MAX_SONDAS,
        "accion": decision_str,
    });
    if class == ConfinementClass::Confined
        && confined > 0
        && (confined - 1) % CONFINADO_DIAG_CADA == 0
        && let Some(obj) = row.as_object_mut()
    {
        obj.insert(
            "diagnostico".to_owned(),
            diagnostico_atasco(cgroup_root, proc_root),
        );
    }
    let log_path = data_dir
        .join("interruptores")
        .join(format!("{INTERRUPTOR_CONFINADO}.jsonl"));
    if let Err(err) = append_jsonl(&log_path, &row) {
        eprintln!(
            "[bb-usable] ATASCO CONFINADO fallo ({err}): se retiene como siempre"
        );
        return (ConfinementDecision::Retain, 0);
    }
    (decision, confined)
}
