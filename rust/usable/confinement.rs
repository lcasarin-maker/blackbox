//! Confined stall: is the pressure only inside `app.slice`? Ported from `bin/bb-usable`.

use super::Logger;
use super::files::{format_time_iso_and_day, read_text};
use super::identity::Access;
use serde_json::{Value, json};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const PSI_ACT_FULL_AVG10: f64 = 10.0;
pub const OTHER_SLICES_MAX: f64 = 1.0;
pub const CONFINED_MAX_PROBES: usize = 40;
pub const CONFINED_DIAG_EVERY: usize = 10;
pub const CONFINED_SWITCH: &str = "atasco_confinado";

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
        && [docker, system, llmlocal, orca]
            .iter()
            .all(|other| *other <= OTHER_SLICES_MAX)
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
    Pet,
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
        ConfinementDecision::Pet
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

/// System-wide `full avg10`, as the Python daemon reads it: the first field of the first line.
pub fn parse_psi_full_avg10(path: &Path) -> Option<f64> {
    let text = read_text(path).ok()?;
    let value: f64 = text
        .lines()
        .filter_map(|line| line.strip_prefix("full "))
        .find_map(|line| {
            line.split_whitespace()
                .find_map(|field| field.strip_prefix("avg10="))
        })?
        .parse()
        .ok()?;
    value.is_finite().then_some(value)
}

/// `full avg10` of a slice's `memory.pressure`. Strict: one `full` line, every field `key=value`
/// with a finite non-negative number and no key twice. Anything else is unreadable, never zero.
pub fn parse_slice_pressure(text: &str) -> Option<f64> {
    let mut full = text.lines().filter_map(|line| line.strip_prefix("full "));
    let (line, None) = (full.next()?, full.next()) else {
        return None;
    };
    let mut seen = Vec::new();
    let mut avg10 = None;
    for field in line.split_whitespace() {
        let (key, value) = field.split_once('=')?;
        let value: f64 = value.parse().ok()?;
        if !value.is_finite() || value < 0.0 || seen.contains(&key) {
            return None;
        }
        seen.push(key);
        if key == "avg10" {
            avg10 = Some(value);
        }
    }
    avg10
}

fn slice_pressure(cgroup: &Path) -> Option<f64> {
    parse_slice_pressure(&read_text(&cgroup.join("memory.pressure")).ok()?)
}

/// `Some(true)` a directory, `Some(false)` proven absent (or not a directory), `None` unknown.
fn is_directory(path: &Path) -> Option<bool> {
    match fs::metadata(path) {
        Ok(meta) => Some(meta.is_dir()),
        Err(err) if err.kind() == ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// Child directories named `prefix*suffix`. A missing parent is an empty answer; anything that
/// cannot be listed or inspected is `None`, which is never "absent".
fn children(parent: &Path, prefix: &str, suffix: &str) -> Option<Vec<PathBuf>> {
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(err) if err.kind() == ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry.ok()?.path();
        let name = path.file_name()?.to_string_lossy().into_owned();
        if name.starts_with(prefix) && name.ends_with(suffix) && is_directory(&path)? {
            out.push(path);
        }
    }
    out.sort();
    Some(out)
}

fn user_services(cgroup_root: &Path) -> Option<Vec<PathBuf>> {
    let mut services = Vec::new();
    for user in children(&cgroup_root.join("user.slice"), "user-", ".slice")? {
        services.extend(children(&user, "user@", ".service")?);
    }
    Some(services)
}

/// Every user's `app.slice`; `None` if the hierarchy cannot be enumerated completely.
pub fn app_slices(cgroup_root: &Path) -> Option<Vec<PathBuf>> {
    let mut apps = Vec::new();
    for service in user_services(cgroup_root)? {
        let app = service.join("app.slice");
        if is_directory(&app)? {
            apps.push(app);
        }
    }
    Some(apps)
}

/// Largest pressure among Orca's slices; zero only when it is proven that there are none.
fn orca_pressure(cgroup_root: &Path) -> Option<f64> {
    let mut worst: f64 = 0.0;
    for service in user_services(cgroup_root)? {
        for slice in children(&service, "orca_ptys_orca_daemon_", ".slice")? {
            worst = worst.max(slice_pressure(&slice)?);
        }
    }
    Some(worst)
}

pub fn read_slice_pressures(cgroup_root: &Path) -> SlicePressures {
    let model = cgroup_root.join("bbllmlocal.slice");
    SlicePressures {
        app: app_slices(cgroup_root)
            .and_then(|apps| apps.first().and_then(|app| slice_pressure(app))),
        docker: slice_pressure(&cgroup_root.join("docker.slice")),
        system: slice_pressure(&cgroup_root.join("system.slice")),
        llmlocal: match is_directory(&model) {
            Some(true) => slice_pressure(&model),
            Some(false) => Some(0.0),
            None => None,
        },
        orca: orca_pressure(cgroup_root),
    }
}

pub fn read_confinement_mode(data: &Path) -> ConfinementMode {
    let mode = read_text(&data.join("interruptores.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    match mode
        .as_ref()
        .and_then(|v| v.get("modos")?.get(CONFINED_SWITCH)?.as_str())
    {
        Some("observar") => ConfinementMode::Observe,
        Some("actuar") => ConfinementMode::Act,
        _ => ConfinementMode::Off,
    }
}

fn some_avg10(path: &Path) -> Option<f64> {
    let text = read_text(path).ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("some "))?;
    let value: f64 = line
        .split_whitespace()
        .find_map(|f| f.strip_prefix("avg10="))?
        .parse()
        .ok()?;
    value.is_finite().then_some(value)
}

/// What separates contention from reclaim in a confined stall. Keys are read by people.
pub fn diagnostics(cgroup_root: &Path, proc_root: &Path) -> Value {
    let mut out = serde_json::Map::new();
    let stat =
        app_slices(cgroup_root).and_then(|apps| read_text(&apps.first()?.join("memory.stat")).ok());
    if let Some(stat) = stat {
        for key in [
            "anon",
            "file",
            "shmem",
            "pgscan",
            "pgsteal",
            "workingset_refault_file",
            "workingset_refault_anon",
        ] {
            let value = stat
                .lines()
                .filter_map(|line| line.split_once(' '))
                .find(|(k, _)| *k == key)
                .and_then(|(_, v)| v.trim().parse::<u64>().ok());
            out.insert(key.to_owned(), json!(value));
        }
    } else {
        out.insert("memory_stat".to_owned(), Value::Null);
    }

    let meminfo = read_text(&proc_root.join("meminfo")).unwrap_or_default();
    let field = |key: &str| {
        meminfo
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|rest| rest.split_whitespace().next()?.parse::<i64>().ok())
    };
    let swap_used = field("SwapTotal")
        .zip(field("SwapFree"))
        .map(|(total, free)| total - free);
    out.insert("swap_usado_kb".to_owned(), json!(swap_used));

    for name in ["io", "cpu"] {
        out.insert(
            format!("{name}_some_avg10"),
            json!(some_avg10(&proc_root.join("pressure").join(name))),
        );
    }
    Value::Object(out)
}

pub struct Confinement<'a> {
    pub data: &'a Path,
    pub cgroup_root: &'a Path,
    pub proc_root: &'a Path,
    pub access: &'a Access,
    pub logger: &'a Logger,
}

impl Confinement<'_> {
    /// One step with the collapse already declared: `(decision, new counter)`. A pet needs the
    /// record on disk before `deadline`; anything less retains.
    pub fn step(&self, previous: usize, deadline: Instant) -> (ConfinementDecision, usize) {
        let mode = read_confinement_mode(self.data);
        if mode == ConfinementMode::Off {
            return (ConfinementDecision::Retain, 0);
        }
        let pressures = read_slice_pressures(self.cgroup_root);
        let (mut decision, confined, class) =
            step_confinement(mode, pressures, previous, CONFINED_MAX_PROBES);
        if Instant::now() >= deadline {
            decision = ConfinementDecision::Retain;
        }

        let mode_name = match mode {
            ConfinementMode::Off => "off",
            ConfinementMode::Observe => "observar",
            ConfinementMode::Act => "actuar",
        };
        let class_name = match class {
            ConfinementClass::Confined => "confinado",
            ConfinementClass::General => "general",
            ConfinementClass::Unknown => "sin_dato",
        };
        let action = match decision {
            ConfinementDecision::Retain => "retiene",
            ConfinementDecision::WouldPet => "habria_acariciado",
            ConfinementDecision::Pet => "acaricia",
        };
        let (ts, _) = format_time_iso_and_day();
        let mut row = json!({
            "ts": ts,
            "modo": mode_name,
            "clase": class_name,
            "presiones": {
                "app": pressures.app,
                "docker": pressures.docker,
                "system": pressures.system,
                "llmlocal": pressures.llmlocal,
                "orca": pressures.orca,
            },
            "sondas_confinadas": confined,
            "max_sondas": CONFINED_MAX_PROBES,
            "accion": action,
        });
        if class == ConfinementClass::Confined
            && confined > 0
            && (confined - 1) % CONFINED_DIAG_EVERY == 0
            && let Some(obj) = row.as_object_mut()
        {
            obj.insert(
                "diagnostico".to_owned(),
                diagnostics(self.cgroup_root, self.proc_root),
            );
        }
        let path = self
            .data
            .join("interruptores")
            .join(format!("{CONFINED_SWITCH}.jsonl"));
        if let Err(why) = self.access.append(&path, &row) {
            (self.logger)(&format!(
                "[bb-usable] ATASCO CONFINADO fallo ({why}): se retiene como siempre"
            ));
            return (ConfinementDecision::Retain, 0);
        }
        (decision, confined)
    }
}
