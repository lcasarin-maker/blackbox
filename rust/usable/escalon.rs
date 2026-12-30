use super::confinado::{PSI_ACT_FULL_AVG10, append_jsonl, find_app_slices, format_time_iso_and_day};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const ESCALON_SOSTENIDO_S: f64 = 60.0;
pub const ESCALON_FRACCION_SLICE: f64 = 0.90;
pub const ESCALON_ENFRIAMIENTO_S: f64 = 300.0;
pub const ESCALON_SLICE_NAME: &str = "app.slice";

const PROTEGIDOS_FALLBACK: &[(&str, bool)] = &[
    ("claude", true),
    ("node", false),
    ("cowork-linux-he", false),
    ("electron", false),
    ("chrome_crashpad", false),
    ("Xorg", false),
    ("Xwayland", false),
    ("gnome-shell", true),
    ("gnome-session", true),
    ("gdm", true),
    ("systemd", true),
    ("init", false),
    ("sshd", true),
    ("tailscaled", false),
    ("NetworkManager", false),
    ("rustdesk", true),
    ("dbus", true),
    ("pipewire", true),
    ("wireplumber", false),
    ("xdg-", true),
    ("earlyoom", false),
    ("docker", true),
    ("containerd", true),
    ("vllm", true),
    ("VLLM", true),
    ("bb", false),
    ("bb-", true),
];

#[derive(Clone, Debug)]
pub struct ProtectedList {
    exact: HashSet<String>,
    prefixes: Vec<String>,
    pub origin_line: String,
}

impl ProtectedList {
    pub fn from_fallback(err: Option<&str>, path: &Path) -> Self {
        let mut exact = HashSet::new();
        let mut prefixes = Vec::new();
        for &(name, is_prefix) in PROTEGIDOS_FALLBACK {
            if is_prefix {
                prefixes.push(name.to_owned());
            } else {
                exact.insert(name.to_owned());
            }
        }
        let source = match err {
            Some(e) => format!("embedded fallback ({}: {e})", path.display()),
            None => path.display().to_string(),
        };
        let origin_line = format!(
            "protected processes: {} exact comm and {} prefixes, from {source}",
            exact.len(),
            prefixes.len()
        );
        Self {
            exact,
            prefixes,
            origin_line,
        }
    }

    pub fn load(path: &Path) -> Self {
        match Self::try_load(path) {
            Ok((exact, prefixes)) => {
                let origin_line = format!(
                    "protected processes: {} exact comm and {} prefixes, from {}",
                    exact.len(),
                    prefixes.len(),
                    path.display()
                );
                Self {
                    exact,
                    prefixes,
                    origin_line,
                }
            }
            Err(err) => Self::from_fallback(Some(&err), path),
        }
    }

    fn try_load(path: &Path) -> Result<(HashSet<String>, Vec<String>), String> {
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let val: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let arr = val
            .get("comm")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing 'comm' array".to_owned())?;
        if arr.is_empty() {
            return Err("empty 'comm' array".to_owned());
        }
        let mut exact = HashSet::new();
        let mut prefixes = Vec::new();
        for item in arr {
            let name = item
                .get("nombre")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "invalid 'nombre' entry".to_owned())?;
            let is_prefix = item
                .get("prefijo")
                .and_then(Value::as_bool)
                .ok_or_else(|| "invalid 'prefijo' entry".to_owned())?;
            if is_prefix {
                prefixes.push(name.to_owned());
            } else {
                exact.insert(name.to_owned());
            }
        }
        Ok((exact, prefixes))
    }

    pub fn is_protected(&self, comm: &str) -> bool {
        self.exact.contains(comm) || self.prefixes.iter().any(|p| comm.starts_with(p))
    }
}

pub fn default_protected_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(4) {
            let candidate = ancestor.join("data").join("procesos_protegidos.json");
            if candidate.exists() {
                return candidate;
            }
        }
    }
    PathBuf::from("data/procesos_protegidos.json")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SliceApp {
    pub ruta: String,
    pub actual: u64,
    pub techo: Option<u64>,
}

impl SliceApp {
    pub fn fraccion(&self) -> Option<f64> {
        self.techo
            .filter(|&t| t > 0)
            .map(|t| self.actual as f64 / t as f64)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: i32,
    pub pgid: i32,
    pub comm: String,
    pub uid: u32,
    pub rss_kb: u64,
    pub inicio: u64,
    pub scope: Option<String>,
    pub slice_ruta: Option<String>,
}

impl Proc {
    fn to_json(&self) -> Value {
        json!({
            "pid": self.pid,
            "pgid": self.pgid,
            "comm": self.comm,
            "uid": self.uid,
            "rss_kb": self.rss_kb,
            "inicio": self.inicio,
            "scope": self.scope,
            "slice_ruta": self.slice_ruta,
        })
    }
}

pub struct MuestraEscalon<'a> {
    pub ahora: f64,
    pub psi: Option<f64>,
    pub slices: Option<&'a [SliceApp]>,
    pub candidatos: Option<&'a [Proc]>,
    pub propio_pid: i32,
    #[allow(dead_code)]
    pub propio_pgid: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EstadoEscalon {
    pub alto_desde: Option<f64>,
    pub ultima_muerte: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionAccion {
    Nada,
    Matar,
}

impl DecisionAccion {
    pub fn as_str(self) -> &'static str {
        match self {
            DecisionAccion::Nada => "nada",
            DecisionAccion::Matar => "matar",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Decision {
    pub accion: DecisionAccion,
    pub condicion: bool,
    pub motivo: String,
    pub estado: EstadoEscalon,
    pub objetivo: Option<Proc>,
    #[allow(dead_code)]
    pub slice: Option<SliceApp>,
}

pub fn protegido(p: &Proc, propio_pid: i32, protected: &ProtectedList) -> Option<String> {
    if p.pid == 1 || p.pid == propio_pid {
        return Some("PID 1 or bb-usable itself".to_owned());
    }
    if p.uid == 0 {
        return Some("running as root".to_owned());
    }
    if protected.is_protected(&p.comm) {
        return Some(format!("comm '{}' protected", p.comm));
    }
    if p.scope.is_none() {
        return Some("outside app.slice".to_owned());
    }
    None
}

pub fn decidir_escalon(
    m: &MuestraEscalon<'_>,
    e: EstadoEscalon,
    protected: &ProtectedList,
) -> Decision {
    let Some(psi) = m.psi else {
        return Decision {
            accion: DecisionAccion::Nada,
            condicion: false,
            motivo: "PSI unreadable: will not kill blindly".to_owned(),
            estado: EstadoEscalon {
                alto_desde: None,
                ultima_muerte: e.ultima_muerte,
            },
            objetivo: None,
            slice: None,
        };
    };
    if psi < PSI_ACT_FULL_AVG10 {
        return Decision {
            accion: DecisionAccion::Nada,
            condicion: false,
            motivo: format!("PSI {psi:.1} < {PSI_ACT_FULL_AVG10:.0}"),
            estado: EstadoEscalon {
                alto_desde: None,
                ultima_muerte: e.ultima_muerte,
            },
            objetivo: None,
            slice: None,
        };
    }

    let desde = e.alto_desde.unwrap_or(m.ahora);
    let estado = EstadoEscalon {
        alto_desde: Some(desde),
        ultima_muerte: e.ultima_muerte,
    };
    let alto_s = m.ahora - desde;
    if alto_s < ESCALON_SOSTENIDO_S {
        return Decision {
            accion: DecisionAccion::Nada,
            condicion: false,
            motivo: format!(
                "PSI {psi:.1} high for {alto_s:.0}s < {ESCALON_SOSTENIDO_S:.0}s"
            ),
            estado,
            objetivo: None,
            slice: None,
        };
    }

    let Some(slices) = m.slices else {
        return Decision {
            accion: DecisionAccion::Nada,
            condicion: false,
            motivo: "app.slice cgroup unreadable: will not kill; COLLAPSE remains as backup"
                .to_owned(),
            estado,
            objetivo: None,
            slice: None,
        };
    };

    let llenos: Vec<&SliceApp> = slices
        .iter()
        .filter(|s| s.fraccion().is_some_and(|f| f >= ESCALON_FRACCION_SLICE))
        .collect();
    if llenos.is_empty() {
        let seen = if slices.is_empty() {
            "none".to_owned()
        } else {
            slices
                .iter()
                .map(|s| match s.fraccion() {
                    None => "no limit".to_owned(),
                    Some(f) => format!("{:.1}%", f * 100.0),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        return Decision {
            accion: DecisionAccion::Nada,
            condicion: false,
            motivo: format!(
                "app.slice below {:.0}% of its limit ({seen})",
                ESCALON_FRACCION_SLICE * 100.0
            ),
            estado,
            objetivo: None,
            slice: None,
        };
    }

    let lleno = llenos[0].clone();
    if let Some(last_kill) = e.ultima_muerte
        && m.ahora - last_kill < ESCALON_ENFRIAMIENTO_S
    {
        return Decision {
            accion: DecisionAccion::Nada,
            condicion: true,
            motivo: format!(
                "cooldown: last kill was {:.0}s ago < {ESCALON_ENFRIAMIENTO_S:.0}s",
                m.ahora - last_kill
            ),
            estado,
            objetivo: None,
            slice: Some(lleno),
        };
    }

    let Some(candidatos) = m.candidatos else {
        return Decision {
            accion: DecisionAccion::Nada,
            condicion: true,
            motivo: "/proc or cgroup.procs unreadable: will not kill".to_owned(),
            estado,
            objetivo: None,
            slice: Some(lleno),
        };
    };

    let full_routes: HashSet<&str> = llenos.iter().map(|s| s.ruta.as_str()).collect();
    let elegibles: Vec<&Proc> = candidatos
        .iter()
        .filter(|p| {
            p.slice_ruta
                .as_deref()
                .is_some_and(|r| full_routes.contains(r))
                && protegido(p, m.propio_pid, protected).is_none()
        })
        .collect();

    if elegibles.is_empty() {
        return Decision {
            accion: DecisionAccion::Nada,
            condicion: true,
            motivo: format!(
                "only protected processes in app.slice ({} seen)",
                candidatos.len()
            ),
            estado,
            objetivo: None,
            slice: Some(lleno),
        };
    }

    let objetivo = elegibles
        .into_iter()
        .max_by_key(|p| (p.rss_kb, std::cmp::Reverse(p.pid)))
        .expect("non-empty elegibles")
        .clone();
    let matched_slice = llenos
        .into_iter()
        .find(|s| Some(s.ruta.as_str()) == objetivo.slice_ruta.as_deref())
        .cloned()
        .unwrap_or(lleno);
    let frac_pct = matched_slice.fraccion().unwrap_or(0.0) * 100.0;
    Decision {
        accion: DecisionAccion::Matar,
        condicion: true,
        motivo: format!(
            "PSI {psi:.1} sustained {alto_s:.0}s and {} at {frac_pct:.1}% of its limit: largest unprotected RSS",
            matched_slice.ruta
        ),
        estado: EstadoEscalon {
            alto_desde: Some(desde),
            ultima_muerte: Some(m.ahora),
        },
        objetivo: Some(objetivo),
        slice: Some(matched_slice),
    }
}

pub fn matar_en_grupo(
    objetivo: &Proc,
    miembros: Option<&[Proc]>,
    propio_pid: i32,
    propio_pgid: i32,
    protected: &ProtectedList,
) -> (bool, String) {
    let Some(miembros) = miembros else {
        return (false, "group members unreadable: pid only".to_owned());
    };
    if objetivo.pgid <= 1 || objetivo.pgid == propio_pgid {
        return (
            false,
            format!("pgid {} reserved: pid only", objetivo.pgid),
        );
    }
    let ajenos: Vec<String> = miembros
        .iter()
        .filter_map(|p| {
            protegido(p, propio_pid, protected)
                .map(|reason| format!("{}:{} ({reason})", p.pid, p.comm))
        })
        .collect();
    if !ajenos.is_empty() {
        return (
            false,
            format!(
                "group {} includes {}: pid only",
                objetivo.pgid,
                ajenos.join(", ")
            ),
        );
    }
    (
        true,
        format!(
            "group {}: {} processes, all in app.slice and none protected",
            objetivo.pgid,
            miembros.len()
        ),
    )
}

pub fn leer_slices_app(cgroup_root: &Path) -> Option<Vec<SliceApp>> {
    let rutas = find_app_slices(cgroup_root);
    if rutas.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(rutas.len());
    for r in rutas {
        let current_str = fs::read_to_string(r.join("memory.current")).ok()?;
        let actual = current_str.trim().parse::<u64>().ok()?;
        let max_str = fs::read_to_string(r.join("memory.max")).ok()?;
        let max_trimmed = max_str.trim();
        let techo = if max_trimmed == "max" {
            None
        } else {
            Some(max_trimmed.parse::<u64>().ok()?)
        };
        out.push(SliceApp {
            ruta: r.to_string_lossy().into_owned(),
            actual,
            techo,
        });
    }
    Some(out)
}

fn page_size_kb() -> u64 {
    let ps = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if ps <= 0 { 4 } else { (ps as u64) / 1024 }
}

pub fn leer_proc(
    proc_root: &Path,
    pid: i32,
    scope: Option<String>,
    slice_ruta: Option<String>,
) -> Option<Proc> {
    let base = proc_root.join(pid.to_string());
    let stat = fs::read_to_string(base.join("stat")).ok()?;
    let status = fs::read_to_string(base.join("status")).ok()?;
    let open_paren = stat.find('(')?;
    let close_paren = stat.rfind(')')?;
    if close_paren <= open_paren {
        return None;
    }
    let comm = stat[open_paren + 1..close_paren].to_owned();
    let rest_str = stat.get(close_paren + 2..)?;
    let rest: Vec<&str> = rest_str.split_whitespace().collect();
    let pgid = rest.get(2)?.parse::<i32>().ok()?;
    let inicio = rest.get(19)?.parse::<u64>().ok()?;
    let rss_pages = rest.get(21)?.parse::<u64>().ok()?;
    let uid = status
        .lines()
        .find(|line| line.starts_with("Uid:"))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|v| v.parse::<u32>().ok())?;
    Some(Proc {
        pid,
        pgid,
        comm,
        uid,
        rss_kb: rss_pages.saturating_mul(page_size_kb()),
        inicio,
        scope,
        slice_ruta,
    })
}

pub fn leer_candidatos(slices: &[SliceApp], proc_root: &Path) -> Option<Vec<Proc>> {
    let mut out = Vec::new();
    let mut pids_seen = 0usize;
    for s in slices {
        let slice_path = Path::new(&s.ruta);
        let direct_procs = slice_path.join("cgroup.procs");
        if direct_procs.exists() {
            let text = fs::read_to_string(&direct_procs).ok()?;
            let scope_name = slice_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            for tok in text.split_whitespace() {
                pids_seen += 1;
                if let Ok(pid) = tok.parse::<i32>()
                    && let Some(p) = leer_proc(proc_root, pid, scope_name.clone(), Some(s.ruta.clone()))
                {
                    out.push(p);
                }
            }
        }
        let entries = fs::read_dir(slice_path).ok()?;
        let mut children: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_dir())
            .collect();
        children.sort();

        for child in children {
            let child_scope = child
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            let mut stack = vec![child];
            while let Some(dir) = stack.pop() {
                let procs_file = dir.join("cgroup.procs");
                let text = fs::read_to_string(&procs_file).ok()?;
                for tok in text.split_whitespace() {
                    pids_seen += 1;
                    if let Ok(pid) = tok.parse::<i32>()
                        && let Some(p) =
                            leer_proc(proc_root, pid, child_scope.clone(), Some(s.ruta.clone()))
                    {
                        out.push(p);
                    }
                }
                let sub_entries = fs::read_dir(&dir).ok()?;
                let mut subdirs: Vec<PathBuf> = sub_entries
                    .filter_map(|e| e.ok().map(|x| x.path()))
                    .filter(|p| p.is_dir())
                    .collect();
                subdirs.sort();
                subdirs.reverse();
                stack.extend(subdirs);
            }
        }
    }
    if pids_seen > 0 && out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub fn scope_de(proc_root: &Path, cgroup_root: &Path, pid: i32) -> (Option<String>, Option<String>) {
    let Ok(text) = fs::read_to_string(proc_root.join(pid.to_string()).join("cgroup")) else {
        return (None, None);
    };
    let Some(ruta) = text.lines().find_map(|line| line.strip_prefix("0::")) else {
        return (None, None);
    };
    let parts: Vec<&str> = ruta.trim_matches('/').split('/').collect();
    for (i, &part) in parts.iter().enumerate() {
        if part == ESCALON_SLICE_NAME {
            let scope = parts
                .get(i + 1)
                .copied()
                .unwrap_or(ESCALON_SLICE_NAME)
                .to_owned();
            let mut slice_path = cgroup_root.to_path_buf();
            for p in &parts[..=i] {
                slice_path.push(p);
            }
            return (Some(scope), Some(slice_path.to_string_lossy().into_owned()));
        }
    }
    (None, None)
}

fn pgid_of_proc_dir(entry: &Path) -> Option<i32> {
    let stat = fs::read_to_string(entry.join("stat")).ok()?;
    let close_paren = stat.rfind(')')?;
    let rest_str = stat.get(close_paren + 2..)?;
    rest_str.split_whitespace().nth(2)?.parse::<i32>().ok()
}

pub fn leer_grupo(proc_root: &Path, cgroup_root: &Path, pgid: i32) -> Option<Vec<Proc>> {
    let entries = fs::read_dir(proc_root).ok()?;
    let mut members = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.is_empty() || !name_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let path = entry.path();
        if pgid_of_proc_dir(&path) != Some(pgid) {
            continue;
        }
        if let Ok(pid) = name_str.parse::<i32>() {
            let (scope, slice_ruta) = scope_de(proc_root, cgroup_root, pid);
            if let Some(p) = leer_proc(proc_root, pid, scope, slice_ruta) {
                members.push(p);
            }
        }
    }
    Some(members)
}

pub fn ejecutar_muerte(proc_root: &Path, objetivo: &Proc, en_grupo: bool) -> String {
    let actual = leer_proc(
        proc_root,
        objetivo.pid,
        objetivo.scope.clone(),
        objetivo.slice_ruta.clone(),
    );
    if actual.is_none_or(|a| a.inicio != objetivo.inicio) {
        return "not killed: target no longer exists or pid identity changed".to_owned();
    }
    let rc = unsafe {
        if en_grupo {
            libc::killpg(objetivo.pgid, libc::SIGKILL)
        } else {
            libc::kill(objetivo.pid, libc::SIGKILL)
        }
    };
    if rc == 0 {
        if en_grupo {
            format!("SIGKILL to group {}", objetivo.pgid)
        } else {
            format!("SIGKILL to pid {}", objetivo.pid)
        }
    } else {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            "already exited".to_owned()
        } else {
            format!("not killed: {err}")
        }
    }
}

pub fn paso_escalon(
    psi: Option<f64>,
    estado: EstadoEscalon,
    ahora: f64,
    protected: &ProtectedList,
    cgroup_root: &Path,
    proc_root: &Path,
    data_dir: &Path,
) -> EstadoEscalon {
    let slices = leer_slices_app(cgroup_root);
    let candidatos = slices
        .as_deref()
        .and_then(|s| leer_candidatos(s, proc_root));
    let own_pid = unsafe { libc::getpid() };
    let own_pgid = unsafe { libc::getpgrp() };
    let m = MuestraEscalon {
        ahora,
        psi,
        slices: slices.as_deref(),
        candidatos: candidatos.as_deref(),
        propio_pid: own_pid,
        propio_pgid: own_pgid,
    };
    let d = decidir_escalon(&m, estado, protected);
    let next_estado = d.estado;

    let (ts, day) = format_time_iso_and_day();
    let slices_json = match &slices {
        None => Value::Null,
        Some(list) => Value::Array(
            list.iter()
                .map(|s| json!({"ruta": s.ruta, "actual": s.actual, "techo": s.techo}))
                .collect(),
        ),
    };
    let mut event = json!({
        "ts": ts,
        "psi_full_avg10": psi,
        "accion": d.accion.as_str(),
        "condicion": d.condicion,
        "motivo": d.motivo,
        "slices": slices_json,
    });

    if let Some(ref obj) = d.objetivo {
        let members = leer_grupo(proc_root, cgroup_root, obj.pgid);
        let (en_grupo, por_que) = matar_en_grupo(
            obj,
            members.as_deref(),
            own_pid,
            own_pgid,
            protected,
        );
        let effect = ejecutar_muerte(proc_root, obj, en_grupo);
        if let Some(map) = event.as_object_mut() {
            map.insert("objetivo".to_owned(), obj.to_json());
            map.insert("en_grupo".to_owned(), json!(en_grupo));
            map.insert("grupo".to_owned(), json!(por_que));
            map.insert("efecto".to_owned(), json!(effect));
        }
        eprintln!(
            "[bb-usable] ESCALON: {} -- pid={} comm={} rss={:.1} GiB, {por_que} -> {effect}",
            d.motivo,
            obj.pid,
            obj.comm,
            obj.rss_kb as f64 / 1_048_576.0
        );
    } else if d.condicion {
        eprintln!("[bb-usable] ESCALON did not act: {}", d.motivo);
    }

    let log_path = data_dir.join("escalon").join(format!("{day}.jsonl"));
    if let Err(err) = append_jsonl(&log_path, &event) {
        eprintln!("[bb-usable] ESCALON log write failed ({err})");
    }

    next_estado
}
