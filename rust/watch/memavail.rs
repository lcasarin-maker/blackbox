//! `bb-watch memavail`: port of `tools/vigilante_memavail.py` (switch `memavail`).
//!
//! Below the MemAvailable line it names one unit of the user manager, and only in `actuar` stops it.

use crate::gpuoom::Mode;
use crate::host::{self, Host, Switch, bounded, read_in};
use crate::protected::{Protected, glob};
use serde_json::{Map, Value, json};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

pub const DEFAULT_RANKS_PATH: &str = "data/rangos_memoria.json";

const SWITCH: &str = "memavail";
const LINE_GIB: f64 = 8.0;
const PSI_COLLAPSE: f64 = 10.0;
const ELIGIBLE: &[&str] = &["bb-lab-*.scope", "bb-portero-suite-*.scope"];
const ORIGIN_MAX_PIDS: usize = 5;
const ANCESTOR_DEPTH: usize = 32;
const MAP_TOP: usize = 10;
const NOT_COLLECTED: &str = "NOT_COLLECTED";
/// Wait before the same unit is tried again after a stop that failed.
const FAILED_STOP_RETRY_S: f64 = 30.0;
const OUTPUT_CHARS: usize = 500;

type RankClass = (&'static str, i64, &'static [&'static str]);
/// A test keeps it equal to `data/rangos_memoria.json`.
const FALLBACK_RANKS: &[RankClass] = &[
    ("laboratorio", 0, &["bb-lab-*.scope"]),
    ("suites", 1, &["bb-portero-suite-*.scope"]),
    ("carga_externa", 2, &[]),
    ("sesion", 3, &["app-*.scope", "session-*.scope"]),
    ("motor", 4, &["*vllm*", "*docker*", "*containerd*"]),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranks {
    classes: Vec<(String, i64, Vec<String>)>,
    pub error: Option<String>,
}

impl Ranks {
    fn fallback(error: Option<String>) -> Self {
        let classes = FALLBACK_RANKS
            .iter()
            .map(|(c, r, p)| (c.to_string(), *r, p.iter().map(|s| s.to_string()).collect()))
            .collect();
        Self { classes, error }
    }

    fn parse(text: &str) -> Result<Self, String> {
        let data: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let mut classes = Vec::new();
        let mut skipped = Vec::new();
        for entry in data["clases"].as_array().ok_or("missing 'clases' array")? {
            let name = entry["clase"].as_str().filter(|s| !s.is_empty());
            let rank = entry["rango"].as_i64();
            let patterns = entry["patrones"].as_array();
            let (Some(name), Some(rank), Some(list)) = (name, rank, patterns) else {
                return Err("malformed class".into());
            };
            let mut patterns = Vec::new();
            for pattern in list {
                match pattern.as_str().filter(|s| !s.is_empty()) {
                    Some(text) => patterns.push(text.to_string()),
                    None => skipped.push(format!("unusable pattern {pattern} in {name:?}")),
                }
            }
            classes.push((name.to_string(), rank, patterns));
        }
        if classes.is_empty() {
            return Err("empty class list".into());
        }
        let error = (!skipped.is_empty()).then(|| skipped.join("; "));
        Ok(Self { classes, error })
    }

    /// Never fails: an unreadable or malformed file yields the fallback and says why. One unusable
    /// pattern is skipped and reported, and leaves the rest of the file in force.
    pub fn load(path: &Path) -> Self {
        host::read_user_file(path)
            .map_err(|e| e.to_string())
            .and_then(|text| Self::parse(&text))
            .unwrap_or_else(|err| Self::fallback(Some(format!("{}: {err}", path.display()))))
    }

    /// The lowest matching rank wins; an unmatched unit gets the lowest declared rank.
    fn class_of(&self, name: &str) -> (&str, i64) {
        let lower = name.to_lowercase();
        let matching = self
            .classes
            .iter()
            .filter(|(_, _, pats)| pats.iter().any(|p| glob(&p.to_lowercase(), &lower)))
            .map(|(c, r, _)| (*r, c.as_str()))
            .min();
        match matching {
            Some((rank, class)) => (class, rank),
            None => (
                "sin_clase",
                self.classes.iter().map(|c| c.1).min().unwrap_or(0),
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub name: String,
    pub cgroup: PathBuf,
    /// `None`: `memory.current` unreadable.
    pub memory: Option<u64>,
}

impl Unit {
    fn to_json(&self) -> Value {
        json!({"nombre": self.name, "cgroup": self.cgroup.display().to_string(), "memoria_bytes": self.memory})
    }
}

fn user_root(host: &Host) -> PathBuf {
    // SAFETY: `getuid` has no preconditions.
    let uid = unsafe { libc::getuid() };
    host.cgroup_root
        .join(format!("user.slice/user-{uid}.slice/user@{uid}.service"))
}

fn counter(dir: &Path, name: &str) -> Option<u64> {
    let text = read_in(dir, name)?;
    let digits = text.trim();
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
}

/// Every `.scope`/`.service` below the user manager, plus the directories that could not be read;
/// `None` if not even its root could be.
fn list_units(root: &Path) -> Option<(Vec<Unit>, Vec<String>)> {
    fs::read_dir(root).ok()?;
    let mut units = Vec::new();
    let mut unread = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let mut lost = |err: std::io::Error| {
            // A unit that ended while we walked is not a gap in the inventory.
            if err.kind() != ErrorKind::NotFound {
                unread.push(format!("{}: {}", dir.display(), err.kind()));
            }
        };
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) => {
                lost(err);
                continue;
            }
        };
        for entry in entries {
            let kind = entry.and_then(|e| e.file_type().map(|t| (e, t)));
            let (entry, kind) = match kind {
                Ok(found) => found,
                Err(err) => {
                    lost(err);
                    continue;
                }
            };
            if !kind.is_dir() {
                continue;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".scope") || name.ends_with(".service") {
                units.push(Unit {
                    memory: counter(&path, "memory.current"),
                    cgroup: path.clone(),
                    name,
                });
            }
            pending.push(path);
        }
    }
    units.sort_by(|a, b| a.cgroup.cmp(&b.cgroup));
    Some((units, unread))
}

/// The eligible unit of lowest rank and, within it, most memory. Returns the row entry and the
/// unit to stop, which is `None` for a protected choice or when nothing readable is eligible.
fn choose<'a>(
    units: Option<&'a [Unit]>,
    eligible: &[&str],
    protected: &Protected,
    ranks: &Ranks,
    waiting: &[&str],
) -> (Value, Option<&'a Unit>) {
    let Some(units) = units else {
        return (
            json!({"veredicto": NOT_COLLECTED, "motivo": "cgroup del gestor de usuario ilegible"}),
            None,
        );
    };
    let matching = units.iter().filter(|u| {
        eligible.iter().any(|g| glob(g, &u.name)) && !waiting.contains(&u.name.as_str())
    });
    let (readable, unreadable): (Vec<&Unit>, Vec<&Unit>) =
        matching.partition(|u| u.memory.is_some());
    let unreadable: Vec<&str> = unreadable.iter().map(|u| u.name.as_str()).collect();
    let best = readable
        .into_iter()
        .map(|u| (ranks.class_of(&u.name).1, u))
        .max_by_key(|(rank, u)| (Reverse(*rank), u.memory, u.name.as_str()));
    let Some((rank, unit)) = best else {
        return (
            json!({"veredicto": NOT_COLLECTED,
                "motivo": format!("no readable unit matches {eligible:?}"),
                "unidades_vistas": units.len(), "elegibles_ilegibles": unreadable}),
            None,
        );
    };
    let mut entry = json!({"veredicto": "DETENER", "unidad": unit.to_json(), "rango": rank,
        "elegibles_ilegibles": unreadable});
    if protected.unit(&unit.name) {
        entry["veredicto"] = json!("REFUSED");
        entry["motivo"] = json!(format!("{} es protegida", unit.name));
        return (entry, None);
    }
    (entry, Some(unit))
}

// ------------------------------------------------------------------ forensic memory map

fn count_or_missing(dir: &Path, name: &str) -> Value {
    counter(dir, name).map_or(json!(NOT_COLLECTED), |v| json!(v))
}

fn map_entry(unit: &Unit, ranks: &Ranks) -> Value {
    let (class, rank) = ranks.class_of(&unit.name);
    let mut row = json!({"unidad": unit.name, "cgroup": unit.cgroup.display().to_string(),
        "clase": class, "rango": rank,
        "memory.current": unit.memory.map_or(json!(NOT_COLLECTED), |v| json!(v)),
        "memory.swap.current": count_or_missing(&unit.cgroup, "memory.swap.current")});
    let stat = read_in(&unit.cgroup, "memory.stat").unwrap_or_default();
    for key in ["anon", "file", "shmem"] {
        row[key] = stat
            .lines()
            .filter_map(|l| l.split_once(' '))
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.trim().parse::<u64>().ok())
            .map_or(json!(NOT_COLLECTED), |v| json!(v));
    }
    row["gpu_dmem"] = match read_in(&unit.cgroup, "dmem.current") {
        None => json!(NOT_COLLECTED),
        Some(text) => {
            let regions: Map<String, Value> = text
                .lines()
                .filter_map(|l| {
                    let mut f = l.split_whitespace();
                    let (region, value, None) = (f.next()?, f.next()?, f.next()) else {
                        return None;
                    };
                    Some((region.to_string(), json!(value.parse::<u64>().ok()?)))
                })
                .collect();
            if regions.is_empty() {
                json!("SIN_REGION")
            } else {
                Value::Object(regions)
            }
        }
    };
    row
}

/// Schema `mapa_memoria/1`: the ten largest units plus the chosen one. It never decides anything.
fn memory_map(units: Option<&[Unit]>, chosen: Option<&Unit>, ranks: &Ranks) -> Value {
    let Some(units) = units else {
        return json!({"esquema": "mapa_memoria/1", "estado": NOT_COLLECTED,
            "motivo": "lista de unidades ilegible"});
    };
    let mut order: Vec<&Unit> = units.iter().collect();
    order.sort_by_key(|u| Reverse(u.memory));
    let mut picked: Vec<&Unit> = order.iter().copied().take(MAP_TOP).collect();
    if let Some(unit) = chosen
        && !picked.contains(&unit)
    {
        picked.push(unit);
    }
    let rest: Vec<&&Unit> = order.iter().filter(|u| !picked.contains(u)).collect();
    json!({"esquema": "mapa_memoria/1", "tope": MAP_TOP, "vistas": units.len(),
        "unidades": picked.iter().map(|u| map_entry(u, ranks)).collect::<Vec<_>>(),
        "omitidas": rest.len(),
        "omitidas_bytes_legibles": rest.iter().filter_map(|u| u.memory).sum::<u64>(),
        "omitidas_ilegibles": rest.iter().filter(|u| u.memory.is_none()).count()})
}

// ------------------------------------------------------------------ process origin

/// Name, executable, pid and unit; argv and the working directory are never read.
fn describe_process(host: &Host, pid: i32) -> Value {
    let missing = || json!(NOT_COLLECTED);
    let exe = fs::read_link(host.proc_root.join(pid.to_string()).join("exe"))
        .ok()
        .and_then(|p| {
            p.file_name()
                .map(|n| bounded(&n.to_string_lossy(), OUTPUT_CHARS))
        });
    let unit = host.proc_cgroup(pid).and_then(|t| {
        t.lines()
            .find_map(|l| l.strip_prefix("0::"))
            .and_then(|c| c.rsplit('/').next())
            .map(str::to_string)
    });
    json!({
        "pid": pid,
        "comm": host.proc_stat(pid).map_or_else(missing, |s| json!(s.comm)),
        "exe": exe.map_or_else(missing, |v| json!(v)),
        "unit": unit.map_or_else(missing, |v| json!(v)),
    })
}

/// Up to five processes of the unit with their parent chain, read before stopping it.
fn origin(host: &Host, cgroup: &Path) -> Value {
    let pids = read_in(cgroup, "cgroup.procs").and_then(|text| {
        text.split_whitespace()
            .map(|p| p.parse::<i32>().ok())
            .collect::<Option<Vec<_>>>()
    });
    let Some(pids) = pids else {
        return json!("NOT_COLLECTED: cgroup.procs ilegible");
    };
    pids.into_iter()
        .take(ORIGIN_MAX_PIDS)
        .map(|pid| {
            let mut row = describe_process(host, pid);
            let mut chain = Vec::new();
            let mut seen = HashSet::from([pid]);
            let mut next = host.proc_stat(pid).map(|s| s.ppid);
            while let Some(parent) = next
                && parent > 0
                && chain.len() < ANCESTOR_DEPTH
                && seen.insert(parent)
            {
                chain.push(describe_process(host, parent));
                next = host.proc_stat(parent).map(|s| s.ppid);
            }
            row["ancestros"] = Value::Array(chain);
            row
        })
        .collect()
}

// ------------------------------------------------------------------ one pass and the daemon

/// The action entry of the row and whether the unit is known to be stopped.
fn stop_unit(host: &Host, name: &str) -> (Value, bool) {
    match host::run(
        &host.systemctl,
        &["--user", "stop", name],
        None,
        Duration::from_secs(30),
    ) {
        Ok(out) => {
            let text = format!("{}{}", out.stdout, out.stderr);
            let text: String = text.trim().chars().take(OUTPUT_CHARS).collect();
            (
                json!({"detenida": name, "rc": out.code, "salida": text}),
                out.code == Some(0),
            )
        }
        Err(err) => (
            json!({"detenida": name, "rc": null, "salida": format!("COULD_NOT_RUN: {err}")}),
            false,
        ),
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub struct Guard {
    pub host: Host,
    pub protected: Protected,
    pub ranks: Ranks,
    switch: Switch,
    blind: bool,
    /// Units whose stop failed, with the monotonic second from which they may be tried again.
    retry_after: HashMap<String, f64>,
    last_decision: Option<(String, f64)>,
}

impl Guard {
    pub fn new(host: Host, protected: Protected, ranks: Ranks) -> Self {
        Self {
            host,
            protected,
            ranks,
            switch: Switch::default(),
            blind: false,
            retry_after: HashMap::new(),
            last_decision: None,
        }
    }

    /// One reading at monotonic second `now`. Returns what was recorded, or `None` when there was
    /// nothing to decide.
    pub fn pass(&mut self, now: f64) -> Option<Value> {
        let pass_start = Instant::now();
        let (mode, warning) = self.switch.read(&self.host, SWITCH);
        if let Some(warning) = warning {
            eprintln!("bb-watch memavail: {warning}");
        }
        let Ok(mode) = mode else {
            self.last_decision = None;
            return None;
        };
        if mode == Mode::Off {
            self.last_decision = None;
            return None;
        }
        let Some(kib) = self.host.meminfo_available_kib() else {
            self.last_decision = None;
            if !std::mem::replace(&mut self.blind, true) {
                eprintln!("bb-watch memavail: NOT_COLLECTED: MemAvailable; not acting");
            }
            return None;
        };
        self.blind = false;
        let gib = kib as f64 / 1_048_576.0;
        if gib >= LINE_GIB {
            self.last_decision = None;
            return None;
        }
        let psi = self.host.psi_full_avg10();
        let (units, unread) = match list_units(&user_root(&self.host)) {
            Some((units, unread)) => (Some(units), unread),
            None => (None, Vec::new()),
        };
        self.retry_after.retain(|_, until| now < *until);
        let mut waiting: Vec<&str> = self.retry_after.keys().map(String::as_str).collect();
        waiting.sort_unstable();
        let (culprit, target) = choose(
            units.as_deref(),
            ELIGIBLE,
            &self.protected,
            &self.ranks,
            &waiting,
        );
        let mut row = json!({
            "modo": mode.as_str(), "habria_actuado": true, "dispara": true,
            "mem_avail_gib": round2(gib), "linea_gib": LINE_GIB, "psi_full": psi,
            "confirmado_por_psi": psi.is_some_and(|p| p >= PSI_COLLAPSE),
            // After deciding and before stopping, while the chosen unit still exists.
            "mapa_memoria": memory_map(units.as_deref(), target, &self.ranks),
        });
        if !unread.is_empty() {
            row["no_colectado"] = json!(unread);
        }
        if !waiting.is_empty() {
            row["waiting_retry"] = json!(waiting);
        }
        let verdict = culprit["veredicto"]
            .as_str()
            .unwrap_or(NOT_COLLECTED)
            .to_string();
        row["culpable"] = culprit;
        if let Some(unit) = target {
            row["origen"] = origin(&self.host, &unit.cgroup);
        }
        match target {
            Some(unit) if mode == Mode::Actuar => {
                let name = unit.name.clone();
                self.act(&name, now, pass_start, &mut row);
                self.last_decision = None;
            }
            other => {
                if other.is_none() && mode == Mode::Actuar {
                    row["accion"] = json!(format!("{verdict}: no unit stopped"));
                }
                let decision = format!(
                    "{}:{}:{}",
                    mode.as_str(),
                    verdict,
                    target.map(|u| u.name.as_str()).unwrap_or("")
                );
                if self
                    .last_decision
                    .as_ref()
                    .is_none_or(|(last, time)| *last != decision || now - time >= 30.0)
                {
                    self.host.record_switch(SWITCH, row.clone());
                    self.last_decision = Some((decision, now));
                }
            }
        }
        Some(row)
    }

    /// One row before the effect and one with its outcome.
    fn act(&mut self, name: &str, now: f64, pass_start: Instant, row: &mut Value) {
        let mut intent = row.clone();
        intent["phase"] = json!("intent");
        self.host.record_switch(SWITCH, intent);
        let (switch, warning) = self.switch.read(&self.host, SWITCH);
        if let Some(warning) = warning {
            eprintln!("bb-watch memavail: {warning}");
        }
        let action = if switch == Ok(Mode::Actuar) {
            let (action, stopped) = stop_unit(&self.host, name);
            if !stopped {
                let until = now + pass_start.elapsed().as_secs_f64() + FAILED_STOP_RETRY_S;
                self.retry_after.insert(name.to_string(), until);
            }
            action
        } else {
            json!(if switch.is_err() {
                "SKIPPED: invalid switch"
            } else {
                "SKIPPED: the switch is no longer actuar"
            })
        };
        self.host.record_switch(
            SWITCH,
            json!({"modo": row["modo"], "phase": "result", "unidad": name, "accion": action}),
        );
        row["accion"] = action;
    }

    fn armed_line(&self) -> String {
        let mode = match self.host.switch_mode(SWITCH) {
            Ok(mode) => mode.as_str().to_string(),
            Err(why) => format!("invalid ({why})"),
        };
        let inventory = list_units(&user_root(&self.host));
        let eligible_readable = inventory.as_ref().map(|(units, _)| {
            units
                .iter()
                .filter(|u| ELIGIBLE.iter().any(|g| glob(g, &u.name)) && u.memory.is_some())
                .count()
        });
        let eligible = inventory.as_ref().map(|(units, _)| {
            units
                .iter()
                .filter(|u| ELIGIBLE.iter().any(|g| glob(g, &u.name)))
                .count()
        });
        format!(
            "armed: mode={mode} line={LINE_GIB}GiB mem_avail_kib={:?} psi_full={:?} units={:?} eligible={eligible:?} eligible_readable={eligible_readable:?} unread={:?}; {}; ranks: {}",
            self.host.meminfo_available_kib(),
            self.host.psi_full_avg10(),
            inventory.as_ref().map(|(units, _)| units.len()),
            inventory.as_ref().map(|(_, unread)| unread.len()),
            self.protected.describe(),
            self.ranks.error.as_deref().unwrap_or("the data file")
        )
    }
}

pub fn run(mut guard: Guard) -> ! {
    eprintln!("bb-watch memavail: {}", guard.armed_line());
    let start = Instant::now();
    loop {
        guard.pass(start.elapsed().as_secs_f64());
        thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::testing;

    const GIB: u64 = 1 << 30;
    const LAB: &str = "bb-lab-hog-1.scope";
    const CLAUDE: &str = "app-com.anthropic.Claude-1.scope";

    struct World {
        guard: Guard,
        dir: PathBuf,
    }

    impl World {
        fn new(mode: &str, units: &[(&str, u64)]) -> Self {
            let (dir, mut host) = testing::host("memavail");
            host.systemctl = testing::script(&dir, "systemctl", "echo stopped; echo note >&2");
            testing::switch(&host, SWITCH, mode);
            testing::write(
                &host.proc_root.join("meminfo"),
                "MemAvailable: 1048576 kB\n",
            );
            testing::write(
                &host.proc_root.join("pressure/memory"),
                "some avg10=1.00\nfull avg10=40.00 avg60=0\n",
            );
            let root = user_root(&host);
            fs::create_dir_all(&root).unwrap();
            for (name, bytes) in units {
                testing::write(
                    &root.join("app.slice").join(name).join("memory.current"),
                    &format!("{bytes}\n"),
                );
            }
            let protected = Protected::load(Path::new("/no/such/list"));
            let ranks = Ranks::fallback(None);
            Self {
                guard: Guard::new(host, protected, ranks),
                dir,
            }
        }

        fn unit(&self, name: &str) -> PathBuf {
            user_root(&self.guard.host).join("app.slice").join(name)
        }

        fn stops(&self) -> Vec<String> {
            testing::calls(&self.guard.host.systemctl)
        }

        fn log(&self) -> Vec<Value> {
            testing::rows(
                &self
                    .guard
                    .host
                    .data_dir
                    .join("interruptores/memavail.jsonl"),
            )
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn act_stops_only_the_eligible_culprit_and_records_its_origin_and_map() {
        let mut w = World::new(
            "actuar",
            &[
                (CLAUDE, 40 * GIB),
                ("bb-lab-small-2.scope", GIB),
                (LAB, 3 * GIB),
            ],
        );
        testing::write(&w.unit(LAB).join("cgroup.procs"), "700\n");
        testing::write(
            &w.unit(LAB).join("memory.stat"),
            "anon 100\nfile 200\nshmem 30\n",
        );
        testing::write(&w.unit(LAB).join("memory.swap.current"), "40\n");
        testing::write(&w.unit(LAB).join("dmem.current"), "drm 50\n");
        let proc = w.guard.host.proc_root.clone();
        testing::write(
            &proc.join("700/stat"),
            &testing::stat_line(700, "python3", 1, 5),
        );
        testing::write(
            &proc.join("700/cmdline"),
            "python3\0--user\0fixture-user:fixture-value\0Bearer\tfixture-value\0",
        );
        std::os::unix::fs::symlink("/fixture-dir", proc.join("700/cwd")).unwrap();
        std::os::unix::fs::symlink("/usr/bin/python3.12", proc.join("700/exe")).unwrap();
        testing::write(
            &proc.join("700/cgroup"),
            "0::/user.slice/app.slice/bb-lab-hog-1.scope\n",
        );
        testing::write(
            &proc.join("1/stat"),
            &testing::stat_line(1, "systemd", 0, 1),
        );

        let row = w.guard.pass(0.0).expect("row");
        assert_eq!(w.stops(), [format!("--user stop {LAB}")]);
        assert_eq!(row["accion"]["detenida"], LAB);
        assert_eq!(row["accion"]["rc"], 0);
        assert_eq!(row["accion"]["salida"], "stopped\nnote");
        assert_eq!(row["culpable"]["veredicto"], "DETENER");
        assert_eq!(row["culpable"]["unidad"]["memoria_bytes"], 3 * GIB);
        assert_eq!(row["confirmado_por_psi"], true);
        assert_eq!(row["mem_avail_gib"], 1.0);
        assert_eq!(row["origen"][0]["comm"], "python3");
        assert_eq!(
            row["origen"][0],
            json!({"pid": 700, "comm": "python3", "exe": "python3.12", "unit": LAB,
                "ancestros": [{"pid": 1, "comm": "systemd", "exe": NOT_COLLECTED,
                    "unit": NOT_COLLECTED}]}),
            "no argv, no working directory"
        );
        assert_eq!(row["origen"][0]["ancestros"][0]["comm"], "systemd");
        let map = &row["mapa_memoria"];
        assert_eq!(map["esquema"], "mapa_memoria/1");
        assert_eq!(map["vistas"], 3);
        let lab = map["unidades"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["unidad"] == LAB)
            .expect("lab in map");
        for (key, value) in [
            ("anon", json!(100)),
            ("file", json!(200)),
            ("shmem", json!(30)),
            ("memory.swap.current", json!(40)),
            ("gpu_dmem", json!({"drm": 50})),
            ("clase", json!("laboratorio")),
            ("rango", json!(0)),
        ] {
            assert_eq!(lab[key], value, "{key}");
        }
        assert_eq!(map["unidades"][0]["unidad"], CLAUDE);
        assert_eq!(map["unidades"][0]["anon"], NOT_COLLECTED);
        assert_eq!(map["unidades"][0]["gpu_dmem"], NOT_COLLECTED);
        let log = w.log();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0]["phase"], "intent");
        assert_eq!(log[0]["culpable"]["unidad"]["nombre"], LAB);
        assert!(log[0].get("accion").is_none());
        assert_eq!(log[1]["phase"], "result");
        assert_eq!(log[1]["accion"]["detenida"], LAB);
        assert!(log[1]["ts"].as_str().unwrap().ends_with("+00:00"));
        for row in &log {
            assert!(!row.to_string().contains("fixture"), "{row}");
        }
    }

    #[test]
    fn observe_names_the_target_and_never_stops_it() {
        let mut w = World::new("observar", &[(LAB, 3 * GIB)]);
        let row = w.guard.pass(0.0).expect("row");
        assert_eq!(row["culpable"]["veredicto"], "DETENER");
        assert_eq!(row["modo"], "observar");
        assert!(row.get("accion").is_none());
        assert!(w.stops().is_empty());
        assert_eq!(w.log().len(), 1);
    }

    #[test]
    fn off_unknown_or_missing_switch_does_nothing() {
        for mode in ["off", "bogus"] {
            let mut w = World::new(mode, &[(LAB, 3 * GIB)]);
            assert_eq!(w.guard.pass(0.0), None);
            assert!(w.stops().is_empty() && w.log().is_empty());
        }
        let mut w = World::new("actuar", &[(LAB, 3 * GIB)]);
        fs::remove_file(w.guard.host.data_dir.join("interruptores.json")).unwrap();
        assert_eq!(w.guard.pass(0.0), None);
        assert!(w.stops().is_empty());
    }

    #[test]
    fn healthy_or_unreadable_memory_does_not_fire() {
        for meminfo in [
            Some("MemAvailable: 8388608 kB\n"),
            Some("MemTotal: 1 kB\n"),
            Some("MemAvailable: junk kB\n"),
            None,
        ] {
            let mut w = World::new("actuar", &[(LAB, 3 * GIB)]);
            let path = w.guard.host.proc_root.join("meminfo");
            match meminfo {
                Some(text) => testing::write(&path, text),
                None => fs::remove_file(&path).unwrap(),
            }
            assert_eq!(w.guard.pass(0.0), None, "{meminfo:?}");
            assert!(w.stops().is_empty() && w.log().is_empty());
            assert_eq!(w.guard.blind, meminfo != Some("MemAvailable: 8388608 kB\n"));
        }
    }

    #[test]
    fn missing_psi_is_recorded_as_null_and_not_confirmed() {
        let mut w = World::new("observar", &[(LAB, GIB)]);
        fs::remove_file(w.guard.host.proc_root.join("pressure/memory")).unwrap();
        let row = w.guard.pass(0.0).expect("row");
        assert_eq!(row["psi_full"], Value::Null);
        assert_eq!(row["confirmado_por_psi"], false);
    }

    #[test]
    fn protected_or_unknown_culprit_is_never_stopped() {
        let cases: [(&[(&str, u64)], &str); 3] = [
            (
                &[("bb-lab-vllm-engine.scope", 50 * GIB), (LAB, GIB)],
                "REFUSED",
            ),
            (
                &[(CLAUDE, 40 * GIB), ("docker-abc.scope", GIB)],
                NOT_COLLECTED,
            ),
            (&[], NOT_COLLECTED),
        ];
        for (units, verdict) in cases {
            let mut w = World::new("actuar", units);
            let row = w.guard.pass(0.0).expect("row");
            assert_eq!(row["accion"], format!("{verdict}: no unit stopped"));
            assert!(w.stops().is_empty(), "{units:?}");
            assert!(row.get("origen").is_none());
        }
        let mut w = World::new("actuar", &[]);
        fs::remove_dir_all(user_root(&w.guard.host)).unwrap();
        let row = w.guard.pass(0.0).expect("row");
        assert_eq!(row["culpable"]["veredicto"], NOT_COLLECTED);
        assert_eq!(row["mapa_memoria"]["estado"], NOT_COLLECTED);
        assert!(w.stops().is_empty());
    }

    #[test]
    fn unreadable_memory_current_is_declared_and_never_chosen() {
        let mut w = World::new("actuar", &[]);
        fs::create_dir_all(w.unit("bb-lab-gone-3.scope")).unwrap();
        let row = w.guard.pass(0.0).expect("row");
        assert_eq!(
            row["culpable"]["elegibles_ilegibles"],
            json!(["bb-lab-gone-3.scope"])
        );
        assert_eq!(row["culpable"]["veredicto"], NOT_COLLECTED);
        assert!(w.stops().is_empty());
    }

    #[test]
    fn lowest_rank_wins_over_more_memory_and_protected_units_are_refused() {
        let unit = |name: &str, gib: u64| Unit {
            name: name.to_string(),
            cgroup: PathBuf::from("/cg").join(name),
            memory: Some(gib * GIB),
        };
        let protected = Protected::load(Path::new("/no/such/list"));
        let ranks = Ranks::fallback(None);
        let pick = |units: &[Unit], eligible: &[&str]| {
            choose(Some(units), eligible, &protected, &ranks, &[])
                .1
                .map(|u| u.name.clone())
        };
        let lab = unit(LAB, 1);
        let suite = unit("bb-portero-suite-4242.scope", 9);
        let app = unit("app-firefox-9.scope", 40);
        let all = [app.clone(), suite.clone(), lab.clone()];
        assert_eq!(pick(&all, &["*"]), Some(lab.name.clone()));
        assert_eq!(pick(&all[..2], &["*"]), Some(suite.name.clone()));
        assert_eq!(pick(&all[..1], ELIGIBLE), None);
        let big = unit("bb-lab-big-2.scope", 3);
        assert_eq!(pick(&[lab.clone(), big.clone()], ELIGIBLE), Some(big.name));
        for name in [
            "bb-portero-container-7.scope",
            "bb-usable.service",
            "bb-guardia-proceso.service",
            CLAUDE,
            "docker-abc.scope",
            "containerd.service",
            "vllm-engine.service",
        ] {
            assert_eq!(pick(&[unit(name, 50)], &["*"]), None, "{name}");
        }
        assert_eq!(ranks.class_of("liberation_job.scope"), ("sin_clase", 0));
    }

    #[test]
    fn rank_file_falls_back_when_broken_and_the_fallback_equals_it() {
        let file = Ranks::parse(include_str!("../../data/rangos_memoria.json")).expect("file");
        assert_eq!(file, Ranks::fallback(None));
        let (dir, _) = testing::host("ranks");
        let path = dir.join("r.json");
        for bad in [
            "{broken",
            "[]",
            "{}",
            r#"{"clases":[]}"#,
            r#"{"clases":[{"clase":"x","rango":"0","patrones":["*"]}]}"#,
            r#"{"clases":[{"clase":"x","rango":true,"patrones":["*"]}]}"#,
            r#"{"clases":[{"clase":"x","rango":0,"patrones":"*"}]}"#,
            r#"{"clases":[{"clase":"","rango":0,"patrones":["*"]}]}"#,
        ] {
            testing::write(&path, bad);
            let ranks = Ranks::load(&path);
            assert!(ranks.error.is_some(), "{bad}");
            assert_eq!(ranks.classes, Ranks::fallback(None).classes);
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn systemctl_that_cannot_run_is_reported() {
        let mut w = World::new("actuar", &[(LAB, GIB)]);
        w.guard.host.systemctl = vec!["/no/such/systemctl".into()];
        let row = w.guard.pass(0.0).expect("row");
        assert_eq!(row["accion"]["rc"], Value::Null);
        assert!(
            row["accion"]["salida"]
                .as_str()
                .unwrap()
                .starts_with("COULD_NOT_RUN: ")
        );
    }

    #[test]
    fn a_partial_inventory_stops_the_largest_verified_unit_and_says_what_is_missing() {
        let mut w = World::new("actuar", &[("bb-lab-readable.scope", GIB)]);
        fs::create_dir_all(w.unit("bb-lab-unreadable.scope")).unwrap();
        fs::remove_file(w.guard.host.proc_root.join("pressure/memory")).unwrap();
        let locked = user_root(&w.guard.host).join("locked.slice");
        fs::create_dir_all(&locked).unwrap();
        let mode = |m| std::os::unix::fs::PermissionsExt::from_mode(m);
        fs::set_permissions(&locked, mode(0o000)).unwrap();
        let row = w.guard.pass(0.0).expect("row");
        fs::set_permissions(&locked, mode(0o755)).unwrap();
        assert_eq!(w.stops(), ["--user stop bb-lab-readable.scope"]);
        assert_eq!(
            row["culpable"]["elegibles_ilegibles"],
            json!(["bb-lab-unreadable.scope"])
        );
        assert_eq!(row["psi_full"], Value::Null);
        assert_eq!(row["origen"], "NOT_COLLECTED: cgroup.procs ilegible");
        // SAFETY: `getuid` has no preconditions.
        if unsafe { libc::getuid() } != 0 {
            assert!(
                row["no_colectado"][0]
                    .as_str()
                    .unwrap()
                    .contains("locked.slice")
            );
        }
    }

    #[test]
    fn a_switch_revoked_during_collection_stops_nothing() {
        for revoked in [r#"{"modos":{"memavail":"off"}}"#, "{broken"] {
            let mut w = World::new("actuar", &[(LAB, GIB)]);
            // `cgroup.procs` is read after the mode and before the stop; a FIFO holds the guard there.
            let procs = w.unit(LAB).join("cgroup.procs");
            let path = std::ffi::CString::new(procs.display().to_string()).unwrap();
            // SAFETY: `path` is a valid C string.
            assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
            let switches = w.guard.host.data_dir.join("interruptores.json");
            let writer = thread::spawn(move || {
                let mut fifo = fs::OpenOptions::new().write(true).open(&procs).unwrap();
                testing::write(&switches, revoked);
                std::io::Write::write_all(&mut fifo, b"700\n").unwrap();
            });
            let row = w.guard.pass(0.0).expect("row");
            writer.join().unwrap();
            assert!(w.stops().is_empty(), "{revoked}");
            assert!(row["accion"].as_str().unwrap().starts_with("SKIPPED"));
            assert_eq!(w.log()[1]["accion"], row["accion"]);
        }
    }

    #[test]
    fn retry_clock_starts_after_preparation_and_failure() {
        let mut w = World::new("actuar", &[(LAB, 3 * GIB)]);
        w.guard.host.systemctl = testing::script(&w.dir, "retry-fail", "exit 1");
        let mut row = json!({"modo":"actuar"});
        w.guard.act(
            LAB,
            100.0,
            Instant::now() - Duration::from_secs(10),
            &mut row,
        );
        assert!(w.guard.retry_after[LAB] >= 140.0);
        assert!(
            w.guard.pass(139.0).unwrap()["waiting_retry"]
                .as_array()
                .unwrap()
                .iter()
                .any(|u| u == LAB)
        );
    }

    #[test]
    fn unchanged_no_stop_decisions_are_recorded_at_most_every_thirty_seconds() {
        let mut w = World::new("observar", &[(LAB, GIB)]);
        w.guard.pass(0.0);
        w.guard.pass(1.0);
        w.guard.pass(30.0);
        assert_eq!(w.log().len(), 2);
        testing::write(
            &w.guard.host.proc_root.join("meminfo"),
            "MemAvailable: 99999999 kB\n",
        );
        assert!(w.guard.pass(31.0).is_none());
        testing::write(
            &w.guard.host.proc_root.join("meminfo"),
            "MemAvailable: 1048576 kB\n",
        );
        w.guard.pass(32.0);
        assert_eq!(w.log().len(), 3);
    }

    #[test]
    fn a_failed_stop_waits_thirty_seconds_before_the_same_unit() {
        let mut w = World::new("actuar", &[(LAB, 3 * GIB)]);
        w.guard.host.systemctl = testing::script(&w.dir, "fail", "exit 1");
        assert_eq!(w.guard.pass(0.0).unwrap()["accion"]["rc"], 1);
        let row = w.guard.pass(1.0).unwrap();
        assert_eq!(row["waiting_retry"], json!([LAB]));
        assert_eq!(w.stops().len(), 1);
        // Another eligible unit does not have to wait.
        let other = "bb-lab-other-9.scope";
        testing::write(&w.unit(other).join("memory.current"), "1\n");
        assert_eq!(w.guard.pass(2.0).unwrap()["accion"]["detenida"], other);
        assert_eq!(w.guard.pass(40.0).unwrap()["accion"]["detenida"], LAB);
        assert_eq!(w.stops().len(), 3);
    }

    #[test]
    fn a_log_that_refuses_the_row_does_not_stop_the_intervention() {
        let mut w = World::new("actuar", &[(LAB, GIB)]);
        let blocker = w.guard.host.data_dir.join("interruptores");
        testing::write(&blocker, "a file where the directory should be");
        assert!(w.guard.pass(0.0).is_some());
        assert_eq!(w.stops(), [format!("--user stop {LAB}")]);
    }

    #[test]
    fn rank_patterns_take_classes_and_one_unusable_pattern_spares_the_rest() {
        let ranks = Ranks::parse(
            r#"{"clases":[{"clase":"low","rango":0,"patrones":["bb-lab-*.scope"]},
                {"clase":"high","rango":3,"patrones":[7,"", "bb-lab-keep[0-9].scope", "app-*.scope"]},
                {"clase":"mid","rango":1,"patrones":["bb-portero-suite-[!0]*.scope"]}]}"#,
        )
        .expect("ranks");
        assert!(
            ranks
                .error
                .as_deref()
                .unwrap()
                .contains("unusable pattern 7")
        );
        assert_eq!(ranks.class_of("app-x.scope"), ("high", 3));
        assert_eq!(ranks.class_of("bb-portero-suite-4.scope"), ("mid", 1));
        assert_eq!(ranks.class_of("bb-portero-suite-0.scope"), ("sin_clase", 0));
        assert_eq!(ranks.class_of("bb-lab-keep1.scope"), ("low", 0));
    }
}
