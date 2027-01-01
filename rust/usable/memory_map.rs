//! Forensic memory map per unit (`mapa_memoria/1`), ported from `tools/mapa_memoria.py`.
//!
//! The guard has already decided when it asks for the map: nothing here can change a decision,
//! and what cannot be read says `NOT_COLLECTED`, never zero.

use super::confinement::app_slices;
use super::files::read_text;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::ffi::{CString, c_char, c_int};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const NOT_COLLECTED: &str = "NOT_COLLECTED";
const SCHEMA: &str = "mapa_memoria/1";
pub const MAX_UNITS: usize = 10;
pub const MAP_DEADLINE_S: f64 = 1.0;

type Classes = Vec<(String, i64, Vec<String>)>;

unsafe extern "C" {
    fn fnmatch(pattern: *const c_char, name: *const c_char, flags: c_int) -> c_int;
}

/// Shell glob with the semantics of Python's `fnmatchcase`, which has no escape character.
fn glob(pattern: &str, name: &str) -> bool {
    let (Ok(pattern), Ok(name)) = (CString::new(pattern), CString::new(name)) else {
        return false;
    };
    // SAFETY: both are NUL-terminated and live across the call.
    unsafe { fnmatch(pattern.as_ptr(), name.as_ptr(), libc::FNM_NOESCAPE) == 0 }
}

/// Classes of `data/rangos_memoria.json`; `None` if unreadable or malformed.
pub fn read_classes(path: &Path) -> Option<Classes> {
    let value: Value = serde_json::from_str(&read_text(path).ok()?).ok()?;
    let classes = value
        .get("clases")?
        .as_array()?
        .iter()
        .map(|entry| {
            let patterns = entry
                .get("patrones")?
                .as_array()?
                .iter()
                .map(|p| p.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?;
            Some((
                entry.get("clase")?.as_str()?.to_owned(),
                entry.get("rango")?.as_i64()?,
                patterns,
            ))
        })
        .collect::<Option<Classes>>()?;
    (!classes.is_empty()).then_some(classes)
}

fn class_of(name: &str, classes: Option<&Classes>) -> (Value, Value) {
    let Some(classes) = classes else {
        return (json!(NOT_COLLECTED), json!(NOT_COLLECTED));
    };
    let name = name.to_lowercase();
    let matched = classes
        .iter()
        .filter(|(_, _, patterns)| patterns.iter().any(|p| glob(&p.to_lowercase(), &name)))
        .map(|(class, rank, _)| (*rank, class.as_str()))
        .min();
    match matched {
        Some((rank, class)) => (json!(class), json!(rank)),
        None => (json!("sin_clase"), json!(classes.iter().map(|c| c.1).min())),
    }
}

/// Direct children of a slice that are units; `None` if the slice cannot be listed.
fn units_of(root: &Path) -> Option<Vec<PathBuf>> {
    let mut units = Vec::new();
    for entry in fs::read_dir(root).ok()? {
        let path = entry.ok()?.path();
        let name = path.file_name()?.to_string_lossy();
        let is_unit = [".scope", ".service", ".slice"]
            .iter()
            .any(|suffix| name.ends_with(suffix));
        if is_unit && path.is_dir() {
            units.push(path);
        }
    }
    units.sort();
    Some(units)
}

fn units_of_all(slices: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let mut all = Vec::new();
    for slice in slices {
        all.extend(units_of(slice)?);
    }
    Some(all)
}

fn integer(path: &Path) -> Option<u64> {
    let text = read_text(path).ok()?;
    let text = text.trim();
    text.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    text.parse().ok()
}

fn or_not_collected(value: Option<u64>) -> Value {
    value.map_or_else(|| json!(NOT_COLLECTED), |v| json!(v))
}

fn gpu_dmem(cgroup: &Path) -> Value {
    let Ok(text) = read_text(&cgroup.join("dmem.current")) else {
        return json!(NOT_COLLECTED);
    };
    let regions: Map<String, Value> = text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            match (parts.next(), parts.next(), parts.next()) {
                (Some(region), Some(bytes), None) => {
                    Some((region.to_owned(), json!(bytes.parse::<u64>().ok()?)))
                }
                _ => None,
            }
        })
        .collect();
    if regions.is_empty() {
        json!("SIN_REGION")
    } else {
        Value::Object(regions)
    }
}

fn unit(cgroup: &Path, current: Option<u64>, classes: Option<&Classes>) -> Value {
    let name = cgroup
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let (class, rank) = class_of(&name, classes);
    let stat = read_text(&cgroup.join("memory.stat")).unwrap_or_default();
    let field = |key: &str| {
        or_not_collected(
            stat.lines()
                .filter_map(|line| line.split_once(' '))
                .filter(|(k, _)| *k == key)
                .filter_map(|(_, v)| v.trim().parse::<u64>().ok())
                .next_back(),
        )
    };
    json!({
        "unidad": name,
        "cgroup": cgroup.to_string_lossy(),
        "clase": class,
        "rango": rank,
        "memory.current": or_not_collected(current),
        "anon": field("anon"),
        "file": field("file"),
        "shmem": field("shmem"),
        "memory.swap.current": or_not_collected(integer(&cgroup.join("memory.swap.current"))),
        "gpu_dmem": gpu_dmem(cgroup),
    })
}

/// The `MAX_UNITS` largest units plus the forced ones, and a summary of the rest.
/// `units == None` (the guard could not list them) is `NOT_COLLECTED`, not an empty map.
fn capture(units: Option<&[PathBuf]>, classes: Option<&Classes>, forced: &[PathBuf]) -> Value {
    let Some(units) = units else {
        return json!({"esquema": SCHEMA, "estado": NOT_COLLECTED,
                      "motivo": "lista de unidades ilegible"});
    };
    let mut seen = HashSet::new();
    let mut ordered: Vec<(&PathBuf, Option<u64>)> = units
        .iter()
        .filter(|cg| seen.insert(cg.as_path()))
        .map(|cg| (cg, integer(&cg.join("memory.current"))))
        .collect();
    // Stable, largest first, unreadable last.
    ordered.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    let mut chosen: Vec<(&PathBuf, Option<u64>)> =
        ordered.iter().take(MAX_UNITS).copied().collect();
    for cg in forced {
        if !chosen.iter().any(|(c, _)| *c == cg) {
            chosen.push((cg, integer(&cg.join("memory.current"))));
        }
    }
    let kept: HashSet<&Path> = chosen.iter().map(|(cg, _)| cg.as_path()).collect();
    let rest: Vec<Option<u64>> = ordered
        .iter()
        .filter(|(cg, _)| !kept.contains(cg.as_path()))
        .map(|(_, current)| *current)
        .collect();
    json!({
        "esquema": SCHEMA,
        "tope": MAX_UNITS,
        "vistas": ordered.len(),
        "unidades": chosen.iter().map(|(cg, cur)| unit(cg, *cur, classes)).collect::<Vec<_>>(),
        "omitidas": rest.len(),
        "omitidas_bytes_legibles": rest.iter().flatten().sum::<u64>(),
        "omitidas_ilegibles": rest.iter().filter(|c| c.is_none()).count(),
    })
}

/// Map taken with the kill already decided and before the signal.
pub fn for_kill(slices: &[PathBuf], forced: &[PathBuf], classes: &Path) -> Value {
    capture(
        units_of_all(slices).as_deref(),
        read_classes(classes).as_ref(),
        forced,
    )
}

/// Map of every user's units when a collapse is declared.
pub fn for_collapse(cgroup_root: &Path, classes: &Path) -> Value {
    let units = app_slices(cgroup_root).and_then(|apps| units_of_all(&apps));
    capture(units.as_deref(), read_classes(classes).as_ref(), &[])
}

pub fn not_collected(reason: &str) -> Value {
    json!({"estado": NOT_COLLECTED, "motivo": reason})
}

/// Runs a capture on its own thread with a deadline. A read that never returns leaves one thread
/// behind, and no second one is started while it lives.
#[derive(Default)]
pub struct Mapper {
    busy: Arc<AtomicBool>,
}

impl Mapper {
    pub fn bounded(
        &self,
        deadline: Duration,
        work: impl FnOnce() -> Value + Send + 'static,
    ) -> Value {
        if deadline.is_zero() {
            return not_collected("captura no disponible dentro del plazo");
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            return not_collected("captura contemporánea no disponible por worker anterior");
        }
        // Released on return and on panic alike: a dead worker must not occupy the slot.
        struct Release(Arc<AtomicBool>);
        impl Drop for Release {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let release = Release(self.busy.clone());
        let (send, receive) = mpsc::sync_channel(1);
        let spawned = thread::Builder::new().spawn(move || {
            let release = release;
            let map = work();
            drop(release);
            let _ = send.send(map);
        });
        if let Err(err) = spawned {
            self.busy.store(false, Ordering::SeqCst);
            return not_collected(&format!("no inició worker ({err})"));
        }
        receive
            .recv_timeout(deadline)
            .unwrap_or_else(|_| not_collected("captura no disponible dentro del plazo"))
    }
}
