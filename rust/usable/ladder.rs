//! The ladder before the reboot: kill the largest unprotected process of a full `app.slice`.
//!
//! Every signal goes through a descriptor that names one process, taken before that process is
//! checked again. Journal lines and record keys are the Python daemon's.

use super::confinement::{PSI_ACT_FULL_AVG10, app_slices, parse_psi_full_avg10};
use super::files::{format_time_iso_and_day, read_bytes, read_text};
use super::identity::Access;
use super::memory_map::{self, MAP_DEADLINE_S, Mapper};
use super::origin::Origin;
use super::{Logger, Paths};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const LADDER_SUSTAINED_S: f64 = 60.0;
pub const LADDER_SLICE_FRACTION: f64 = 0.90;
pub const LADDER_COOLDOWN_S: f64 = 300.0;
pub const LADDER_SLICE_NAME: &str = "app.slice";

/// `(comm, is_prefix)`. Always in force: the checkout file can only add to it.
pub const PROTECTED_BUILTIN: &[(&str, bool)] = &[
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
    prefixes: HashSet<String>,
    pub origin_line: String,
}

impl ProtectedList {
    fn builtin() -> Self {
        let mut list = Self {
            exact: HashSet::new(),
            prefixes: HashSet::new(),
            origin_line: String::new(),
        };
        for &(name, is_prefix) in PROTECTED_BUILTIN {
            list.add(name, is_prefix);
        }
        list
    }

    fn add(&mut self, name: &str, is_prefix: bool) {
        if is_prefix {
            self.prefixes.insert(name.to_owned());
        } else {
            self.exact.insert(name.to_owned());
        }
    }

    pub fn load(path: &Path) -> Self {
        let mut list = Self::builtin();
        let source = match Self::entries(path) {
            Ok(entries) => {
                for (name, is_prefix) in entries {
                    list.add(&name, is_prefix);
                }
                path.display().to_string()
            }
            Err(err) => format!("la COPIA DE RESPALDO ({}: {err})", path.display()),
        };
        list.origin_line = format!(
            "procesos protegidos: {} comm exactos y {} prefijos, de {source}",
            list.exact.len(),
            list.prefixes.len()
        );
        list
    }

    fn entries(path: &Path) -> Result<Vec<(String, bool)>, String> {
        let text = read_text(path).map_err(|e| e.to_string())?;
        let value: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let array = value
            .get("comm")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
            .ok_or_else(|| "missing or empty 'comm' array".to_owned())?;
        array
            .iter()
            .map(|item| {
                let name = item
                    .get("nombre")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "invalid 'nombre' entry".to_owned())?;
                let is_prefix = item
                    .get("prefijo")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| "invalid 'prefijo' entry".to_owned())?;
                Ok((name.to_owned(), is_prefix))
            })
            .collect()
    }

    pub fn is_protected(&self, comm: &str) -> bool {
        self.exact.contains(comm) || self.prefixes.iter().any(|p| comm.starts_with(p.as_str()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SliceApp {
    pub path: String,
    pub current: u64,
    pub ceiling: Option<u64>,
}

impl SliceApp {
    pub fn fraction(&self) -> Option<f64> {
        self.ceiling
            .filter(|&c| c > 0)
            .map(|c| self.current as f64 / c as f64)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: i32,
    pub pgid: i32,
    pub comm: String,
    /// Real, effective, saved and filesystem uid.
    pub uids: [u32; 4],
    pub rss_kb: u64,
    pub start: u64,
    pub scope: Option<String>,
    pub slice_path: Option<String>,
}

impl Proc {
    fn to_json(&self) -> Value {
        json!({
            "pid": self.pid,
            "pgid": self.pgid,
            "comm": self.comm,
            "uid": self.uids[0],
            "rss_kb": self.rss_kb,
            "inicio": self.start,
            "scope": self.scope,
            "slice_ruta": self.slice_path,
        })
    }
}

pub struct Sample<'a> {
    pub now: f64,
    pub psi: Option<f64>,
    pub slices: Option<&'a [SliceApp]>,
    pub candidates: Option<&'a [Proc]>,
    pub own_pid: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LadderState {
    pub high_since: Option<f64>,
    pub last_kill: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    Kill,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Nothing => "nada",
            Action::Kill => "matar",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Decision {
    pub action: Action,
    pub condition: bool,
    pub reason: String,
    pub state: LadderState,
    pub target: Option<Proc>,
}

pub fn protected(p: &Proc, own_pid: i32, list: &ProtectedList) -> Option<String> {
    if p.pid == 1 || p.pid == own_pid {
        return Some("PID 1 o el propio bb-usable".to_owned());
    }
    if p.uids.contains(&0) {
        return Some("corre como root".to_owned());
    }
    if list.is_protected(&p.comm) {
        return Some(format!("comm '{}' protegido", p.comm));
    }
    if p.scope.is_none() {
        return Some("fuera de app.slice".to_owned());
    }
    None
}

pub fn decide(m: &Sample<'_>, state: LadderState, list: &ProtectedList) -> Decision {
    let nothing = |condition: bool, reason: String, state: LadderState| Decision {
        action: Action::Nothing,
        condition,
        reason,
        state,
        target: None,
    };
    let calm = LadderState {
        high_since: None,
        last_kill: state.last_kill,
    };
    let Some(psi) = m.psi else {
        return nothing(false, "PSI ilegible: no se mata a ciegas".to_owned(), calm);
    };
    if psi < PSI_ACT_FULL_AVG10 {
        return nothing(
            false,
            format!("PSI {psi:.1} < {PSI_ACT_FULL_AVG10:.0}"),
            calm,
        );
    }

    let since = state.high_since.unwrap_or(m.now);
    let high = LadderState {
        high_since: Some(since),
        last_kill: state.last_kill,
    };
    let high_s = m.now - since;
    if high_s < LADDER_SUSTAINED_S {
        return nothing(
            false,
            format!("PSI {psi:.1} alto hace {high_s:.0}s < {LADDER_SUSTAINED_S:.0}s"),
            high,
        );
    }
    let Some(slices) = m.slices else {
        return nothing(
            false,
            "cgroup de app.slice ilegible: no se mata; el COLAPSO sigue de respaldo".to_owned(),
            high,
        );
    };
    let full: Vec<&SliceApp> = slices
        .iter()
        .filter(|s| s.fraction().is_some_and(|f| f >= LADDER_SLICE_FRACTION))
        .collect();
    if full.is_empty() {
        let seen = if slices.is_empty() {
            "ninguno".to_owned()
        } else {
            slices
                .iter()
                .map(|s| match s.fraction() {
                    None => "sin techo".to_owned(),
                    Some(f) => format!("{:.1}%", f * 100.0),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        return nothing(
            false,
            format!(
                "app.slice por debajo de {:.0}% de su tope ({seen})",
                LADDER_SLICE_FRACTION * 100.0
            ),
            high,
        );
    }
    if let Some(last) = state.last_kill
        && m.now - last < LADDER_COOLDOWN_S
    {
        return nothing(
            true,
            format!(
                "enfriamiento: la ultima muerte fue hace {:.0}s < {LADDER_COOLDOWN_S:.0}s",
                m.now - last
            ),
            high,
        );
    }
    let Some(candidates) = m.candidates else {
        return nothing(
            true,
            "/proc o cgroup.procs ilegible: no se mata".to_owned(),
            high,
        );
    };
    let routes: HashSet<&str> = full.iter().map(|s| s.path.as_str()).collect();
    let target = candidates
        .iter()
        .filter(|p| {
            p.slice_path.as_deref().is_some_and(|r| routes.contains(r))
                && protected(p, m.own_pid, list).is_none()
        })
        .max_by_key(|p| (p.rss_kb, std::cmp::Reverse(p.pid)));
    let Some(target) = target else {
        return nothing(
            true,
            format!(
                "solo procesos protegidos en app.slice ({} vistos)",
                candidates.len()
            ),
            high,
        );
    };
    let slice = full
        .iter()
        .find(|s| Some(s.path.as_str()) == target.slice_path.as_deref())
        .unwrap_or(&full[0]);
    Decision {
        action: Action::Kill,
        condition: true,
        reason: format!(
            "PSI {psi:.1} sostenido {high_s:.0}s y {} al {:.1}% de su tope: el mayor RSS no protegido",
            slice.path,
            slice.fraction().unwrap_or(0.0) * 100.0
        ),
        state: LadderState {
            high_since: Some(since),
            last_kill: Some(m.now),
        },
        target: Some(target.clone()),
    }
}

/// `(whole group, why)`. The group only when its list is complete and every member is killable
/// inside one of the user slices that were enumerated.
pub fn group_rule(
    target: &Proc,
    members: Option<&[Proc]>,
    slices: &[SliceApp],
    own_pid: i32,
    own_pgid: i32,
    list: &ProtectedList,
) -> (bool, String) {
    let Some(members) = members.filter(|m| m.iter().any(|p| p.pid == target.pid)) else {
        return (
            false,
            "miembros del grupo ilegibles: solo el pid".to_owned(),
        );
    };
    if target.pgid <= 1 || target.pgid == own_pgid {
        return (
            false,
            format!("pgid {} reservado: solo el pid", target.pgid),
        );
    }
    let strangers: Vec<String> = members
        .iter()
        .filter_map(|p| {
            let outside = || {
                (!slices
                    .iter()
                    .any(|s| Some(&s.path) == p.slice_path.as_ref()))
                .then(|| "fuera de app.slice".to_owned())
            };
            protected(p, own_pid, list)
                .or_else(outside)
                .map(|why| format!("{}:{} ({why})", p.pid, p.comm))
        })
        .collect();
    if !strangers.is_empty() {
        return (
            false,
            format!(
                "el grupo {} incluye {}: solo el pid",
                target.pgid,
                strangers.join(", ")
            ),
        );
    }
    (
        true,
        format!(
            "grupo {}: {} procesos, todos en app.slice y ninguno protegido",
            target.pgid,
            members.len()
        ),
    )
}

pub fn read_app_slices(cgroup_root: &Path) -> Option<Vec<SliceApp>> {
    let paths = app_slices(cgroup_root).filter(|p| !p.is_empty())?;
    paths
        .iter()
        .map(|path| {
            let current = read_text(&path.join("memory.current")).ok()?;
            let max = read_text(&path.join("memory.max")).ok()?;
            let ceiling = match max.trim() {
                "max" => None,
                number => Some(number.parse::<u64>().ok()?),
            };
            Some(SliceApp {
                path: path.to_string_lossy().into_owned(),
                current: current.trim().parse().ok()?,
                ceiling,
            })
        })
        .collect()
}

fn page_size_kb() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let ps = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if ps <= 0 { 4 } else { (ps as u64) / 1024 }
}

/// A process that vanished is an answer (`Ok(None)`); any other failure is ignorance.
/// A process table entry that exists and could not be read or understood.
#[derive(Debug)]
pub struct Unreadable;

fn proc_file(proc_root: &Path, pid: i32, name: &str) -> Result<Option<String>, Unreadable> {
    match read_bytes(&proc_root.join(pid.to_string()).join(name)) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH) => {
            Ok(None)
        }
        Err(_) => Err(Unreadable),
    }
}

/// `(comm, fields after it)` of `/proc/<pid>/stat`.
fn split_stat(stat: &str) -> Result<(&str, Vec<&str>), Unreadable> {
    let open = stat.find('(').ok_or(Unreadable)?;
    let close = stat.rfind(')').filter(|c| *c > open).ok_or(Unreadable)?;
    let rest = stat.get(close + 2..).ok_or(Unreadable)?;
    Ok((&stat[open + 1..close], rest.split_whitespace().collect()))
}

pub fn read_proc(
    proc_root: &Path,
    pid: i32,
    scope: Option<String>,
    slice_path: Option<String>,
) -> Result<Option<Proc>, Unreadable> {
    let (Some(stat), Some(status)) = (
        proc_file(proc_root, pid, "stat")?,
        proc_file(proc_root, pid, "status")?,
    ) else {
        return Ok(None);
    };
    let (comm, rest) = split_stat(&stat)?;
    let number = |i: usize| {
        rest.get(i)
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or(Unreadable)
    };
    let pgid = rest
        .get(2)
        .and_then(|v| v.parse::<i32>().ok())
        .ok_or(Unreadable)?;
    let uids: Vec<u32> = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .ok_or(Unreadable)?
        .split_whitespace()
        .map(|v| v.parse().map_err(|_| Unreadable))
        .collect::<Result<_, _>>()?;
    Ok(Some(Proc {
        pid,
        pgid,
        comm: comm.to_owned(),
        uids: uids.try_into().map_err(|_| Unreadable)?,
        rss_kb: number(21)?.saturating_mul(page_size_kb()),
        start: number(19)?,
        scope,
        slice_path,
    }))
}

fn subdirectories(dir: &Path) -> Option<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_dir() {
            out.push(entry.path());
        }
    }
    out.sort();
    Some(out)
}

/// Every process inside each `app.slice`. `None` if the inventory is incomplete in any way other
/// than a process having exited: a partial list must not choose a victim.
pub fn read_candidates(slices: &[SliceApp], proc_root: &Path) -> Option<Vec<Proc>> {
    let mut out = Vec::new();
    let mut listed = 0usize;
    for slice in slices {
        let root = PathBuf::from(&slice.path);
        let mut stack: Vec<(PathBuf, String)> = subdirectories(&root)?
            .into_iter()
            .map(|child| {
                let scope = child.file_name().unwrap_or_default().to_string_lossy();
                let scope = scope.into_owned();
                (child, scope)
            })
            .collect();
        stack.push((root.clone(), LADDER_SLICE_NAME.to_owned()));
        while let Some((dir, scope)) = stack.pop() {
            let text = match read_text(&dir.join("cgroup.procs")) {
                Ok(text) => text,
                Err(_) => return None,
            };
            for token in text.split_whitespace() {
                let pid = token.parse::<i32>().ok().filter(|p| *p > 0)?;
                listed += 1;
                let found = read_proc(
                    proc_root,
                    pid,
                    Some(scope.clone()),
                    Some(slice.path.clone()),
                );
                out.extend(found.ok()?);
            }
            if dir != root {
                stack.extend(
                    subdirectories(&dir)?
                        .into_iter()
                        .map(|sub| (sub, scope.clone())),
                );
            }
        }
    }
    (listed == 0 || !out.is_empty()).then_some(out)
}

type Membership = (Option<String>, Option<String>);

pub fn scope_of(proc_root: &Path, cgroup_root: &Path, pid: i32) -> Result<Membership, Unreadable> {
    let Some(text) = proc_file(proc_root, pid, "cgroup")? else {
        return Ok((None, None));
    };
    let Some(route) = text.lines().find_map(|line| line.strip_prefix("0::")) else {
        return Ok((None, None));
    };
    let parts: Vec<&str> = route.trim_matches('/').split('/').collect();
    let Some(at) = parts.iter().position(|p| *p == LADDER_SLICE_NAME) else {
        return Ok((None, None));
    };
    let scope = parts.get(at + 1).copied().unwrap_or(LADDER_SLICE_NAME);
    let mut slice = cgroup_root.to_path_buf();
    slice.extend(&parts[..=at]);
    Ok((
        Some(scope.to_owned()),
        Some(slice.to_string_lossy().into_owned()),
    ))
}

/// Every process of the system in `pgid`. `None` if any of them could not be told apart.
pub fn read_group(proc_root: &Path, cgroup_root: &Path, pgid: i32) -> Option<Vec<Proc>> {
    let mut members = Vec::new();
    for entry in fs::read_dir(proc_root).ok()? {
        let name = entry.ok()?.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<i32>().ok()) else {
            continue;
        };
        let Some(stat) = proc_file(proc_root, pid, "stat").ok()? else {
            continue;
        };
        let (_, rest) = split_stat(&stat).ok()?;
        if rest.get(2)?.parse::<i32>().ok()? != pgid {
            continue;
        }
        let (scope, slice) = scope_of(proc_root, cgroup_root, pid).ok()?;
        members.extend(read_proc(proc_root, pid, scope, slice).ok()?);
    }
    members.sort_by_key(|p| p.pid);
    Some(members)
}

/// A process held by a descriptor: calling it sends `SIGKILL` to that process and no other.
pub type Held = Box<dyn FnOnce() -> io::Result<()>>;
/// Takes hold of a pid.
pub type Pin = fn(i32) -> io::Result<Held>;

/// The only place where this daemon sends a signal to a process it did not start.
pub fn pin_process(pid: i32) -> io::Result<Held> {
    // SAFETY: plain system call; it returns a new descriptor or -1.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor that nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(raw as i32) };
    Ok(Box::new(move || {
        let info = std::ptr::null::<libc::siginfo_t>();
        // SAFETY: `fd` is an open pidfd and a null `info` is allowed.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                libc::SIGKILL,
                info,
                0,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Miss {
    /// Exited, or its pid, credentials, name or cgroup are no longer the ones chosen.
    Changed,
    Protected,
    AlreadyExited,
    Failed(String),
}

impl Miss {
    fn effect(&self) -> String {
        match self {
            Miss::Changed => {
                "no se mato: el objetivo ya no existe o su pid cambio de identidad".to_owned()
            }
            Miss::Protected => "no se mato: el objetivo ahora esta protegido".to_owned(),
            Miss::AlreadyExited => "ya habia terminado".to_owned(),
            Miss::Failed(why) => format!("no se mato: {why}"),
        }
    }
}

pub struct Killer<'a> {
    pub proc_root: &'a Path,
    pub cgroup_root: &'a Path,
    pub own_pid: i32,
    pub list: &'a ProtectedList,
    pub pin: Pin,
}

impl Killer<'_> {
    /// Takes hold of the process first and only then reads it again, so what is checked is what
    /// the signal reaches.
    pub fn signal(&self, chosen: &Proc) -> Result<(), Miss> {
        let held = (self.pin)(chosen.pid).map_err(|e| match e.raw_os_error() {
            Some(libc::ESRCH) => Miss::Changed,
            _ => Miss::Failed(e.to_string()),
        })?;
        let unreadable = |_: Unreadable| Miss::Failed("no se pudo revalidar el proceso".to_owned());
        let (scope, slice) =
            scope_of(self.proc_root, self.cgroup_root, chosen.pid).map_err(unreadable)?;
        let now = read_proc(self.proc_root, chosen.pid, scope, slice)
            .map_err(unreadable)?
            .ok_or(Miss::Changed)?;
        if protected(&now, self.own_pid, self.list).is_some() {
            return Err(Miss::Protected);
        }
        // The inventory names a process by the scope that contains it; so does `scope_of`.
        if (
            now.start,
            now.pgid,
            now.uids,
            &now.comm,
            &now.scope,
            &now.slice_path,
        ) != (
            chosen.start,
            chosen.pgid,
            chosen.uids,
            &chosen.comm,
            &chosen.scope,
            &chosen.slice_path,
        ) {
            return Err(Miss::Changed);
        }
        held().map_err(|e| match e.raw_os_error() {
            Some(libc::ESRCH) => Miss::AlreadyExited,
            _ => Miss::Failed(e.to_string()),
        })
    }

    /// The target first; only if it was signalled, the rest of its group one by one.
    pub fn execute(&self, target: &Proc, group: Option<&[Proc]>) -> String {
        if let Err(miss) = self.signal(target) {
            return miss.effect();
        }
        let Some(members) = group else {
            return format!("SIGKILL al pid {}", target.pid);
        };
        let spared: Vec<String> = members
            .iter()
            .filter(|p| p.pid != target.pid)
            .filter_map(|p| {
                let miss = self.signal(p).err()?;
                Some(format!("{} {miss:?}", p.pid))
            })
            .collect();
        if spared.is_empty() {
            format!("SIGKILL al grupo {}", target.pgid)
        } else {
            format!(
                "SIGKILL al grupo {} (sin señal: {})",
                target.pgid,
                spared.join(", ")
            )
        }
    }
}

/// What one turn of the ladder needs besides the sample.
pub struct Ladder<'a> {
    pub paths: &'a Paths,
    pub protected: &'a ProtectedList,
    pub origin: &'a mut Origin,
    pub mapper: &'a Mapper,
    pub access: &'a Access,
    pub logger: &'a Logger,
    pub pin: Pin,
}

impl Ladder<'_> {
    /// One turn. Never panics out, and the cooldown decided before acting survives a failure.
    pub fn step(&mut self, psi: Option<f64>, state: LadderState, now: f64) -> LadderState {
        let mut next = state;
        let logger = self.logger.clone();
        let turn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.turn(psi, state, now, &mut next)
        }));
        let failure = match turn {
            Ok(Ok(())) => return next,
            Ok(Err(err)) => err.to_string(),
            Err(_) => "panic".to_owned(),
        };
        logger(&format!(
            "[bb-usable] ESCALON FALLO ({failure}): no actua; el COLAPSO sigue de respaldo"
        ));
        next
    }

    fn turn(
        &mut self,
        psi: Option<f64>,
        state: LadderState,
        now: f64,
        next: &mut LadderState,
    ) -> io::Result<()> {
        let (cgroup_root, proc_root) = (&self.paths.cgroup_root, &self.paths.proc_root);
        let slices = read_app_slices(cgroup_root);
        let candidates = slices
            .as_deref()
            .and_then(|s| read_candidates(s, proc_root));
        // SAFETY: both calls only return the caller's ids.
        let (own_pid, own_pgid) = unsafe { (libc::getpid(), libc::getpgrp()) };
        let sample = Sample {
            now,
            psi,
            slices: slices.as_deref(),
            candidates: candidates.as_deref(),
            own_pid,
        };
        let d = decide(&sample, state, self.protected);
        *next = d.state; // before acting: a later failure cannot erase the cooldown

        let (ts, day) = format_time_iso_and_day();
        let slices_json = match &slices {
            None => Value::Null,
            Some(list) => Value::Array(
                list.iter()
                    .map(|s| json!({"ruta": s.path, "actual": s.current, "techo": s.ceiling}))
                    .collect(),
            ),
        };
        let mut event = serde_json::Map::new();
        for (key, value) in [
            ("ts", json!(ts)),
            ("psi_full_avg10", json!(psi)),
            ("accion", json!(d.action.as_str())),
            ("condicion", json!(d.condition)),
            ("motivo", json!(d.reason)),
            ("slices", slices_json),
        ] {
            event.insert(key.to_owned(), value);
        }
        let log_path = self.paths.data.join("escalon").join(format!("{day}.jsonl"));

        if d.condition {
            let pids: Vec<i32> = d.target.iter().map(|p| p.pid).collect();
            let record = self
                .origin
                .capture("escalon", &pids, &self.paths.data, self.access);
            // Any failure before the signal means no action: the turn is recorded and abandoned.
            if let Some(reason) = record.get("motivo_fallo_escritura") {
                self.access.append(&log_path, &Value::Object(event))?;
                return Err(io::Error::other(reason.to_string()));
            }
            event.insert(
                "origen_registro".to_owned(),
                record.get("ts").unwrap_or(&record).clone(),
            );
            if let Some(target) = &d.target {
                let found = record["procesos"]
                    .as_array()
                    .and_then(|list| list.iter().find(|p| p["pid"] == json!(target.pid)));
                event.insert(
                    "origen_objetivo".to_owned(),
                    found.cloned().unwrap_or_else(|| {
                        json!({"estado": "NOT_COLLECTED",
                               "motivo": record.get("motivo").cloned()
                                   .unwrap_or_else(|| json!("sin registro"))})
                    }),
                );
            }
        }

        let (Some(target), Some(slices)) = (&d.target, &slices) else {
            if d.condition {
                (self.logger)(&format!("[bb-usable] ESCALON no actua: {}", d.reason));
            }
            return self.access.append(&log_path, &Value::Object(event));
        };

        let members = read_group(proc_root, cgroup_root, target.pgid);
        let (whole, why) = group_rule(
            target,
            members.as_deref(),
            slices,
            own_pid,
            own_pgid,
            self.protected,
        );
        let map = self.map_for_kill(slices, target);
        let fresh_psi = parse_psi_full_avg10(&self.paths.psi);
        let fresh_slices = read_app_slices(cgroup_root);
        let target_full = fresh_slices.as_ref().is_some_and(|list| {
            list.iter().any(|slice| {
                Some(slice.path.as_str()) == target.slice_path.as_deref()
                    && slice.fraction().is_some_and(|f| f >= LADDER_SLICE_FRACTION)
            })
        });
        if !fresh_psi.is_some_and(|p| p >= PSI_ACT_FULL_AVG10) || !target_full {
            next.last_kill = state.last_kill;
            event.insert("accion".to_owned(), json!("nada"));
            event.insert(
                "efecto".to_owned(),
                json!("pressure subsided or became unreadable"),
            );
            (self.logger)("[bb-usable] ladder pressure subsided or became unreadable; no signal");
            return self.access.append(&log_path, &Value::Object(event));
        }
        let killer = Killer {
            proc_root,
            cgroup_root,
            own_pid,
            list: self.protected,
            pin: self.pin,
        };
        let effect = killer.execute(target, members.as_deref().filter(|_| whole));
        (self.logger)(&format!(
            "[bb-usable] ESCALON: {} -- pid={} comm={} rss={:.1} GiB, {why} -> {effect}",
            d.reason,
            target.pid,
            target.comm,
            target.rss_kb as f64 / 1_048_576.0
        ));
        for (key, value) in [
            ("objetivo", target.to_json()),
            ("en_grupo", json!(whole)),
            ("grupo", json!(why)),
            ("mapa_memoria", map),
            ("efecto", json!(effect)),
        ] {
            event.insert(key.to_owned(), value);
        }
        // The signal is already sent: a failed record must not be reported as "did not act".
        if let Err(err) = self.access.append(&log_path, &Value::Object(event)) {
            (self.logger)(&format!(
                "[bb-usable] ladder event not recorded after the signal: {err}"
            ));
        }
        Ok(())
    }

    /// The signal is already decided: a map that does not arrive in time is left out.
    fn map_for_kill(&self, slices: &[SliceApp], target: &Proc) -> Value {
        let units: Vec<PathBuf> = slices.iter().map(|s| PathBuf::from(&s.path)).collect();
        let forced: Vec<PathBuf> = target
            .scope
            .as_ref()
            .zip(target.slice_path.as_ref())
            .map(|(scope, slice)| Path::new(slice).join(scope))
            .into_iter()
            .collect();
        let classes = self.paths.repo.join("data/rangos_memoria.json");
        self.mapper
            .bounded(Duration::from_secs_f64(MAP_DEADLINE_S), move || {
                memory_map::for_kill(&units, &forced, &classes)
            })
    }
}
