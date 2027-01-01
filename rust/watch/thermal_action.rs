//! Reconcile the declared CPU slice with one durable freezer intention.

use super::{AlertState, CPU_SLICE, format_utc_rfc3339, now_epoch_secs, parse_rfc3339_epoch};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, atomic::{AtomicU64, Ordering}};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const CALL_LIMIT: Duration = Duration::from_secs(3);
const OUTPUT_LIMIT: usize = 16384;
const INPUT_LIMIT: u64 = 65536;
const INTENT: &str = "accion_termica_intencion";
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
/// Runs a child with bounded time and output; it is killed and reaped on every failure path.
fn terminate(child: &mut std::process::Child) {
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL); }
    let _ = child.wait();
}

pub(super) fn run_bounded(cmd: &mut Command, end: Instant) -> io::Result<(i32, String)> {
    let mut child = cmd.process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    for fd in [stdout.as_raw_fd(), stderr.as_raw_fd()] {
        // SAFETY: both descriptors are owned by the child pipes and remain open here.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
            let error = io::Error::last_os_error();
            terminate(&mut child); return Err(error);
        }
    }
    let mut output = Vec::new();
    let mut open = [true, true];
    let mut status = None;
    loop {
        for (index, pipe) in [&mut stdout as &mut dyn Read, &mut stderr as &mut dyn Read].into_iter().enumerate() {
            if !open[index] { continue; }
            let mut buf = [0; 4096];
            match pipe.read(&mut buf) {
                Ok(0) => open[index] = false,
                Ok(n) => {
                    if output.len() + n > OUTPUT_LIMIT {
                        terminate(&mut child);
                        return Err(io::Error::other("command output exceeded limit"));
                    }
                    output.extend_from_slice(&buf[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) => { terminate(&mut child); return Err(e); }
            }
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(s) => status = s,
                Err(e) => { terminate(&mut child); return Err(e); }
            }
        }
        if !open[0] && !open[1] && let Some(s) = status {
            return Ok((s.code().unwrap_or(128), String::from_utf8_lossy(&output).into_owned()));
        }
        if Instant::now() >= end {
            terminate(&mut child);
            return Err(io::Error::new(io::ErrorKind::TimedOut, "command timed out"));
        }
        thread::sleep(Duration::from_millis(5).min(end.saturating_duration_since(Instant::now())));
    }
}

pub(super) struct Systemctl { program: PathBuf, initial_args: Vec<PathBuf>, timeout: Duration }
impl Systemctl {
    pub(super) fn new() -> Self {
        Self { program: PathBuf::from("systemctl"), initial_args: Vec::new(), timeout: CALL_LIMIT }
    }
    pub(super) fn call(&self, args: &[&str], deadline: Instant) -> io::Result<(i32, String)> {
        let end = deadline.min(Instant::now() + self.timeout);
        if Instant::now() >= end { return Err(io::Error::new(io::ErrorKind::TimedOut, "pass deadline")); }
        run_bounded(Command::new(&self.program).args(&self.initial_args).arg("--user").args(args), end)
    }
}

// All accesses after opening the data directory are relative to its pinned descriptor.
fn open_at(dir: &File, name: &str, flags: i32, mode: u32) -> io::Result<File> {
    let name = CString::new(name).map_err(|_| io::Error::other("invalid filename"))?;
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK, mode) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    let file = unsafe { File::from_raw_fd(fd) };
    if !file.metadata()?.is_file() { return Err(io::Error::other("not a regular file")); }
    Ok(file)
}
fn read_at(dir: &File, name: &str) -> io::Result<String> {
    let file = open_at(dir, name, libc::O_RDONLY, 0)?;
    let mut bytes = Vec::new();
    file.take(INPUT_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > INPUT_LIMIT { return Err(io::Error::other("file exceeds size limit")); }
    String::from_utf8(bytes).map_err(|_| io::Error::other("invalid UTF-8"))
}
fn remove_at(dir: &File, name: &str) -> io::Result<()> {
    let name = CString::new(name).unwrap();
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } != 0 { return Err(io::Error::last_os_error()); }
    dir.sync_all()
}
fn save_intent(dir: &File, id: &str) -> io::Result<()> {
    // Refuse an existing nonregular destination, including a symbolic link.
    match read_at(dir, INTENT) { Ok(_) => (), Err(e) if e.kind() == io::ErrorKind::NotFound => (), Err(e) => return Err(e) }
    let tmp = format!(".thermal-{}-{}", std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::Relaxed));
    let mut file = open_at(dir, &tmp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)?;
    let result = (|| {
        file.write_all(id.as_bytes())?;
        file.sync_all()?;
        let old = CString::new(tmp.as_str()).unwrap();
        let new = CString::new(INTENT).unwrap();
        if unsafe { libc::renameat(dir.as_raw_fd(), old.as_ptr(), dir.as_raw_fd(), new.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        dir.sync_all()
    })();
    if result.is_err() { let _ = remove_at(dir, &tmp); }
    result
}
fn inside_slice(cgroup: &Path) -> bool {
    fs::read_to_string(cgroup).map_or(true, |text| text.lines().any(|line| line.split('/').any(|part| part == CPU_SLICE)))
}
struct UnitState { invocation: String, freezer: String }
enum Query { Missing, Present(UnitState) }
fn query(sys: &Systemctl) -> io::Result<Query> {
    let (rc, out) = sys.call(&["show", "--property=LoadState", "--property=FreezerState", "--property=ActiveState", "--property=InvocationID", "--", CPU_SLICE], Instant::now() + CALL_LIMIT)?;
    if rc != 0 { return Err(io::Error::other("systemctl show failed")); }
    let fields: BTreeMap<_, _> = out.lines().filter_map(|s| s.split_once('=')).collect();
    if fields.get("LoadState") == Some(&"not-found") { return Ok(Query::Missing); }
    let freezer = fields.get("FreezerState").filter(|s| matches!(**s, "running" | "frozen" | "freezing" | "thawing"))
        .ok_or_else(|| io::Error::other("unknown FreezerState"))?;
    if fields.get("ActiveState") == Some(&"inactive") && *freezer == "running" && fields.get("InvocationID") == Some(&"") { return Ok(Query::Missing); }
    let invocation = fields.get("InvocationID").filter(|s| !s.is_empty()).ok_or_else(|| io::Error::other("missing InvocationID"))?;
    Ok(Query::Present(UnitState { invocation: (*invocation).into(), freezer: (*freezer).into() }))
}

#[derive(Default)]
struct Journal { last: BTreeSet<String>, current: BTreeSet<String> }
pub struct Actions { root: PathBuf, directory: Mutex<Option<File>>, journal: Mutex<Journal>, sys: Systemctl, self_in_slice: bool }
impl Actions {
    pub fn new(root: PathBuf) -> Self {
        Self { root, directory: Mutex::new(None), journal: Mutex::default(), sys: Systemctl::new(), self_in_slice: inside_slice(Path::new("/proc/self/cgroup")) }
    }
    fn directory(&self) -> io::Result<File> {
        let mut directory = self.directory.lock().map_err(|_| io::Error::other("data directory lock poisoned"))?;
        if directory.is_none() {
            fs::create_dir_all(&self.root)?;
            *directory = Some(OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&self.root)?);
        }
        directory.as_ref().unwrap().try_clone()
    }
    fn event(&self, dir: &File, mut row: Value) {
        let signature = row.to_string();
        let Ok(mut journal) = self.journal.lock() else { eprintln!("thermal_action: log state unavailable"); return };
        if journal.last.contains(&signature) || journal.current.contains(&signature) {
            journal.current.insert(signature);
            return;
        }
        row["ts"] = json!(format_utc_rfc3339(now_epoch_secs().max(0.0) as u64));
        let result = open_at(dir, "acciones_termicas.jsonl", libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT, 0o600)
            .and_then(|mut f| writeln!(f, "{row}"));
        match result {
            Ok(()) => { journal.current.insert(signature); },
            Err(e) => eprintln!("thermal_action: cannot write log: {e}"),
        }
    }
    fn declared(&self, dir: &File, state: AlertState, now: f64) -> bool {
        let parsed = read_at(dir, "carga_pausable.json").ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
        let Some(doc) = parsed.filter(|v| v.get("esquema").and_then(Value::as_str) == Some("carga-pausable/1")) else { return false };
        let stale = match (doc.get("latido_s").and_then(Value::as_i64), doc.get("actualizado").and_then(Value::as_str).and_then(parse_rfc3339_epoch)) {
            (Some(d), Some(t)) if d > 0 && now - t > d as f64 => "latido viejo",
            _ => "",
        };
        if !stale.is_empty() { self.event(dir, json!({"accion":"aviso", "estado":state.as_str(), "latido":stale})); }
        let mut found = false;
        if let Some(items) = doc.get("unidades").and_then(Value::as_array) {
            for item in items {
                let name = item.get("unidad").and_then(Value::as_str).unwrap_or("");
                if name == CPU_SLICE && item.get("pausable") == Some(&Value::Bool(true)) { found = true; }
                else if !name.is_empty() && name != CPU_SLICE {
                    self.event(dir, json!({"accion":"no_actua", "unidad":name, "estado":state.as_str(), "motivo":"unit ignored"}));
                }
            }
        }
        found
    }
    fn reconcile(&self, state: AlertState, now: f64) -> io::Result<()> {
        let result = self.reconcile_inner(state, now);
        if let Ok(mut journal) = self.journal.lock() {
            journal.last = std::mem::take(&mut journal.current);
        }
        result
    }
    fn reconcile_inner(&self, state: AlertState, now: f64) -> io::Result<()> {
        if state == AlertState::Unknown { return Ok(()); }
        let dir = self.directory()?;
        if state == AlertState::Normal {
            let id = match read_at(&dir, INTENT) {
                Ok(id) if !id.is_empty() => id,
                Ok(_) => return Err(io::Error::other("empty intention")),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e),
            };
            match query(&self.sys)? {
                Query::Missing => (),
                Query::Present(current) if current.freezer == "running" => (),
                Query::Present(current) => {
                    if current.invocation != id && let Err(e) = save_intent(&dir, &current.invocation) {
                        eprintln!("thermal_action: cannot update intention: {e}");
                    }
                    let (rc, _) = self.sys.call(&["thaw", "--", CPU_SLICE], Instant::now() + CALL_LIMIT)?;
                    self.event(&dir, json!({"accion":"thaw", "unidad":CPU_SLICE, "rc":rc}));
                    if rc != 0 { return Err(io::Error::other("thaw failed")); }
                    match query(&self.sys)? {
                        Query::Missing => (),
                        Query::Present(after) if after.freezer == "running" && after.invocation == current.invocation => (),
                        _ => return Err(io::Error::other("thaw not confirmed")),
                    }
                }
            }
            remove_at(&dir, INTENT)?;
            self.event(&dir, json!({"accion":"cierre", "unidad":CPU_SLICE}));
        } else {
            if !self.declared(&dir, state, now) { return Ok(()); }
            if self.self_in_slice {
                self.event(&dir, json!({"accion":"no_actua", "unidad":CPU_SLICE, "motivo":"watcher inside slice or cgroup unavailable"}));
                return Ok(());
            }
            let (rc, _) = self.sys.call(&["is-active", "--", CPU_SLICE], Instant::now() + CALL_LIMIT)?;
            if rc != 0 { return Ok(()); }
            let Query::Present(current) = query(&self.sys)? else { return Ok(()) };
            if current.freezer != "running" { return Ok(()); }
            save_intent(&dir, &current.invocation)?;
            let result = self.sys.call(&["freeze", "--", CPU_SLICE], Instant::now() + CALL_LIMIT);
            let after = query(&self.sys);
            if let Ok(Query::Present(ref observed)) = after && observed.invocation != current.invocation {
                save_intent(&dir, &observed.invocation)?;
            }
            self.event(&dir, json!({"accion":"freeze", "unidad":CPU_SLICE, "instancia":current.invocation, "rc":result.as_ref().map(|v| v.0).unwrap_or(127)}));
            result?;
            after?;
        }
        Ok(())
    }
    pub fn recover(&self) -> bool {
        match self.reconcile(AlertState::Normal, now_epoch_secs()) {
            Ok(()) => true,
            Err(e) => { eprintln!("thermal_action: recovery failed: {e}"); false }
        }
    }
    pub fn apply(&self, state: AlertState, now: f64) {
        if let Err(e) = self.reconcile(state, now) { eprintln!("COULD_NOT_ACT: {e}"); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const NOW: f64 = 1_798_761_600.0;
    const FAKE: &str = r#"cd "$(dirname "$0")" || exit 1
shift
op="$1"
printf '%s\n' "$op" >> calls
case "$op" in
 is-active) exit 0;;
 show) printf 'LoadState=loaded\nActiveState=%s\nInvocationID=%s\nFreezerState=%s\n' "$(cat active 2>/dev/null || printf active)" "$(cat id)" "$(cat freezer)";;
 freeze) cat accion_termica_intencion > at_freeze; test ! -f replace || printf instance-2 > id; printf frozen > freezer; test ! -f fail_freeze || exit 1;;
 thaw) test -f fail_thaw && exit 1; printf running > freezer;;
esac
exit 0
"#;
    struct Lab { root: PathBuf, actions: Actions }
    impl Drop for Lab { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.root); } }
    impl Lab {
        fn new() -> Self {
            let root = loop {
                let p = std::env::temp_dir().join(format!("thermal-test-{}-{}", std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::Relaxed)));
                match fs::create_dir(&p) { Ok(()) => break p, Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue, Err(e) => panic!("{e}") }
            };
            fs::write(root.join("systemctl"), FAKE).unwrap();
            fs::write(root.join("id"), "instance-1").unwrap();
            fs::write(root.join("freezer"), "running").unwrap();
            let mut actions = Actions::new(root.clone());
            actions.sys = Systemctl { program: "/bin/sh".into(), initial_args: vec![root.join("systemctl")], timeout: CALL_LIMIT };
            actions.self_in_slice = false;
            let lab = Self { root, actions };
            lab.declare(json!([{"unidad":CPU_SLICE,"pausable":true}]));
            lab
        }
        fn write(&self, name: &str, content: &str) { fs::write(self.root.join(name), content).unwrap(); }
        fn read(&self, name: &str) -> String { fs::read_to_string(self.root.join(name)).unwrap_or_default() }
        fn declare(&self, items: Value) {
            self.write("carga_pausable.json", &json!({"esquema":"carga-pausable/1", "actualizado":"2027-01-01T00:00:00Z", "latido_s":10, "unidades":items}).to_string());
        }
        fn hot(&self) { self.actions.reconcile(AlertState::Sustained, NOW).unwrap(); }
        fn normal(&self) -> io::Result<()> { self.actions.reconcile(AlertState::Normal, NOW) }
    }
    #[test]
    fn recovery_thaws_even_if_replacement_intent_cannot_be_written() {
        use std::os::unix::fs::PermissionsExt;
        let lab = Lab::new();
        lab.write(INTENT, "old-instance"); lab.write("freezer", "frozen");
        fs::set_permissions(&lab.root, fs::Permissions::from_mode(0o500)).unwrap();
        let result = lab.normal();
        fs::set_permissions(&lab.root, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(lab.read("freezer"), "running");
        assert!(result.is_err() || !lab.root.join(INTENT).exists());
    }
    #[test]
    fn recovery_clears_inactive_running_slice_without_invocation() {
        let lab = Lab::new();
        lab.write(INTENT, "old-instance"); lab.write("active", "inactive"); lab.write("id", "");
        lab.normal().unwrap();
        assert!(!lab.root.join(INTENT).exists());
    }
    #[test]
    fn declaration_requires_exact_slice_literal_true_regular_and_bounded() {
        for units in [json!([{"unidad":"other.scope","pausable":true}]), json!([{"unidad":CPU_SLICE,"pausable":"true"}]), json!([{"unidad":CPU_SLICE,"pausable":false}])] {
            let lab = Lab::new(); lab.declare(units); lab.hot(); assert_eq!(lab.read("calls"), "");
        }
        let lab = Lab::new();
        lab.write("target", &lab.read("carga_pausable.json"));
        fs::remove_file(lab.root.join("carga_pausable.json")).unwrap();
        symlink(lab.root.join("target"), lab.root.join("carga_pausable.json")).unwrap();
        lab.hot(); assert_eq!(lab.read("calls"), "");
        fs::remove_file(lab.root.join("carga_pausable.json")).unwrap();
        lab.write("carga_pausable.json", &" ".repeat(65537)); lab.hot(); assert_eq!(lab.read("calls"), "");
        lab.declare(json!([{"unidad":"other.scope","pausable":true}, {"unidad":CPU_SLICE,"pausable":true}]));
        lab.actions.reconcile(AlertState::Sustained, NOW + 100.0).unwrap();
        assert_eq!(lab.read("freezer"), "frozen");
        assert!(lab.read("acciones_termicas.jsonl").contains("latido viejo"));
        assert!(lab.read("acciones_termicas.jsonl").contains("other.scope"));
    }
    #[test]
    fn intention_precedes_freeze_and_unowned_frozen_is_not_adopted() {
        let lab = Lab::new(); lab.hot();
        assert_eq!(lab.read("at_freeze"), "instance-1");
        assert_eq!(lab.read(INTENT), "instance-1");
        lab.normal().unwrap();
        assert_eq!(lab.read("freezer"), "running"); assert!(!lab.root.join(INTENT).exists());
        lab.write("freezer", "frozen"); lab.hot(); assert!(!lab.root.join(INTENT).exists());
        lab.normal().unwrap(); assert_eq!(lab.read("freezer"), "frozen");
        lab.write("freezer", "running"); fs::create_dir(lab.root.join(INTENT)).unwrap();
        assert!(lab.actions.reconcile(AlertState::Sustained, NOW).is_err());
        assert_eq!(lab.read("freezer"), "running");
    }
    #[test]
    fn unknown_state_and_failed_recovery_leave_intention() {
        let lab = Lab::new(); lab.hot();
        lab.actions.reconcile(AlertState::Unknown, NOW).unwrap();
        assert_eq!(lab.read("freezer"), "frozen");
        lab.write("fail_thaw", ""); assert!(!lab.actions.recover());
        assert!(lab.root.join(INTENT).exists());
        fs::remove_file(lab.root.join("fail_thaw")).unwrap(); assert!(lab.actions.recover());
        assert_eq!(lab.read("freezer"), "running"); assert!(!lab.root.join(INTENT).exists());
    }
    #[test]
    fn replacement_after_failed_freeze_is_recorded_and_recovered() {
        let lab = Lab::new(); lab.write("replace", ""); lab.write("fail_freeze", "");
        lab.hot(); assert_eq!(lab.read(INTENT), "instance-2"); assert_eq!(lab.read("freezer"), "frozen");
        lab.normal().unwrap(); assert_eq!(lab.read("freezer"), "running"); assert!(!lab.root.join(INTENT).exists());
    }
    #[test]
    fn declaration_fifo_and_bad_schema_are_ignored() {
        let lab = Lab::new();
        lab.write("carga_pausable.json", &json!({"esquema":"wrong", "unidades":[{"unidad":CPU_SLICE,"pausable":true}]}).to_string());
        lab.hot(); assert_eq!(lab.read("calls"), "");
        let path = lab.root.join("carga_pausable.json"); fs::remove_file(&path).unwrap();
        let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        lab.hot(); assert_eq!(lab.read("calls"), "");
    }
    #[test]
    fn unsafe_governor_log_does_not_block_reconciliation() {
        let lab = Lab::new();
        let path = lab.root.join("governor-log");
        let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let mut governor = super::super::QuotaController::new(path);
        governor.sys = Systemctl { program: "/bin/sh".into(), initial_args: vec![lab.root.join("systemctl")], timeout: CALL_LIMIT };
        assert!(governor.restore_full("test", NOW));
        lab.hot(); lab.normal().unwrap(); assert_eq!(lab.read("freezer"), "running");
    }
    #[test]
    fn output_limit_kills_the_command() {
        let mut cmd = Command::new("/usr/bin/head"); cmd.args(["-c", "40000", "/dev/zero"]);
        let error = run_bounded(&mut cmd, Instant::now() + CALL_LIMIT).unwrap_err();
        assert!(error.to_string().contains("output exceeded limit"));
    }
    #[test]
    fn data_directory_is_pinned_across_passes() {
        let mut lab = Lab::new();
        lab.hot();
        let moved = lab.root.with_extension("moved");
        fs::rename(&lab.root, &moved).unwrap(); fs::create_dir(&lab.root).unwrap();
        lab.actions.sys.initial_args = vec![moved.join("systemctl")];
        assert!(lab.actions.recover());
        assert_eq!(fs::read_to_string(moved.join("freezer")).unwrap(), "running");
        assert!(!moved.join(INTENT).exists()); assert!(!lab.root.join(INTENT).exists());
        fs::remove_dir_all(moved).unwrap();
    }
    #[test]
    fn repeated_decisions_are_written_once() {
        let mut lab = Lab::new();
        lab.actions.self_in_slice = true;
        lab.declare(json!([{"unidad":"other.scope","pausable":true}, {"unidad":CPU_SLICE,"pausable":true}]));
        for _ in 0..5 { lab.hot(); }
        let log = lab.read("acciones_termicas.jsonl");
        assert_eq!(log.matches("unit ignored").count(), 1, "{log}");
        assert_eq!(log.matches("watcher inside slice").count(), 1, "{log}");
    }
    #[test]
    fn stale_heartbeat_freezes_and_its_age_does_not_grow_the_log() {
        let lab = Lab::new();
        for offset in [20.0, 25.0, 30.0] {
            lab.actions.reconcile(AlertState::Sustained, NOW + offset).unwrap();
        }
        let log = lab.read("acciones_termicas.jsonl");
        assert_eq!(lab.read("freezer"), "frozen");
        assert_eq!(log.matches("latido viejo").count(), 1, "{log}");
    }
    #[test]
    fn own_cgroup_fails_closed() {
        let mut lab = Lab::new(); lab.actions.self_in_slice = true; lab.hot(); assert_eq!(lab.read("calls"), "");
        assert!(inside_slice(&lab.root.join("missing")));
        lab.write("cgroup", "0::/user.slice/app-bb-trabajo.slice/test.scope\n"); assert!(inside_slice(&lab.root.join("cgroup")));
        lab.write("cgroup", "0::/user.slice/other.slice/test.scope\n"); assert!(!inside_slice(&lab.root.join("cgroup")));
    }
    #[test]
    fn unsafe_log_never_blocks_freeze_or_recovery() {
        for fifo in [false, true] {
            let lab = Lab::new();
            let path = lab.root.join("acciones_termicas.jsonl");
            if fifo {
                let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            } else { lab.write("victim", "untouched"); symlink(lab.root.join("victim"), &path).unwrap(); }
            lab.hot(); lab.normal().unwrap();
            assert_eq!(lab.read("freezer"), "running");
            if !fifo { assert_eq!(lab.read("victim"), "untouched"); }
        }
    }
    #[test]
    fn symlink_intention_is_never_followed() {
        let lab = Lab::new(); lab.write("victim", "untouched");
        symlink(lab.root.join("victim"), lab.root.join(INTENT)).unwrap();
        assert!(lab.actions.reconcile(AlertState::Sustained, NOW).is_err());
        assert!(lab.normal().is_err()); assert_eq!(lab.read("victim"), "untouched"); assert_eq!(lab.read("freezer"), "running");
    }
    #[test]
    fn bounded_runner_kills_process_group_and_reaps_child() {
        let lab = Lab::new();
        let mut cmd = Command::new("/bin/sh");
        cmd.current_dir(&lab.root).args(["-c", "echo $$ > pid; sleep 30 & echo $! > descendant; wait"]);
        assert_eq!(run_bounded(&mut cmd, Instant::now() + Duration::from_millis(300)).unwrap_err().kind(), io::ErrorKind::TimedOut);
        let parent: i32 = lab.read("pid").trim().parse().unwrap();
        let descendant: i32 = lab.read("descendant").trim().parse().unwrap();
        assert_eq!(unsafe { libc::kill(parent, 0) }, -1);
        let end = Instant::now() + Duration::from_secs(1);
        loop {
            let stat = fs::read_to_string(format!("/proc/{descendant}/stat")).unwrap_or_default();
            if stat.is_empty() || matches!(stat.split_whitespace().nth(2), Some("Z" | "X" | "x")) { break; }
            assert!(Instant::now() < end, "{stat}");
            thread::yield_now();
        }
    }
    #[test]
    fn recovery_consumer_thaws_and_restores_quota_even_after_failure() {
        if let Some(root) = std::env::var_os("THERMAL_RECOVERY_CHILD") {
            let rc = super::super::run_recover(false, false);
            let fail = Path::new(&root).join("fail_thaw").exists();
            assert_eq!(rc, if fail { 1 } else { 0 });
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let lab = Lab::new();
        let bin = lab.root.join("bin"); fs::create_dir(&bin).unwrap();
        let script = r#"#!/bin/sh
shift
op=$1
printf '%s\n' "$op" >> "$BLACKBOX_DATA/recovery-calls"
case "$op" in
 show) printf 'LoadState=loaded\nInvocationID=instance-1\nFreezerState=%s\n' "$(cat "$BLACKBOX_DATA/freezer")";;
 thaw) test -e "$BLACKBOX_DATA/fail_thaw" && exit 1; printf running > "$BLACKBOX_DATA/freezer";;
 set-property) :;;
esac
exit 0
"#;
        fs::write(bin.join("systemctl"), script).unwrap();
        fs::set_permissions(bin.join("systemctl"), fs::Permissions::from_mode(0o700)).unwrap();
        lab.write("freezer", "frozen"); lab.write(INTENT, "instance-1"); lab.write("fail_thaw", "");
        for fail in [true, false] {
            if !fail { fs::remove_file(lab.root.join("fail_thaw")).unwrap(); }
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "thermal::thermal_action::tests::recovery_consumer_thaws_and_restores_quota_even_after_failure"])
                .env("THERMAL_RECOVERY_CHILD", &lab.root).env("BLACKBOX_DATA", &lab.root)
                .env("HOME", &lab.root).env("XDG_STATE_HOME", &lab.root).env("XDG_RUNTIME_DIR", &lab.root)
                .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display())).status().unwrap();
            assert!(status.success());
            assert_eq!(lab.root.join(INTENT).exists(), fail);
        }
        let calls = lab.read("recovery-calls");
        assert_eq!(calls.matches("thaw").count(), 2);
        assert_eq!(calls.matches("set-property").count(), 2);
        assert_eq!(lab.read("freezer"), "running");
    }
    #[test]
    fn consumer_ignores_expired_and_invalid_thermal_state() {
        let lab = Lab::new(); lab.hot();
        let expired = json!({"esquema":"bb-estado-termico/2", "actualizado":"2027-01-01T00:00:00Z", "estado":"normal", "temp_c":70}).to_string();
        let state = super::super::parse_thermal_state(&expired, NOW + 86400.0);
        assert!(state.is_none());
        super::super::apply_thermal_actions(&lab.actions, state.as_ref(), NOW + 86400.0);
        assert_eq!(lab.read("freezer"), "frozen");
        let invalid = expired.replace("bb-estado-termico/2", "invalid");
        let state = super::super::parse_thermal_state(&invalid, NOW).unwrap();
        super::super::apply_thermal_actions(&lab.actions, Some(&state), NOW);
        assert_eq!(lab.read("freezer"), "frozen"); assert!(lab.root.join(INTENT).exists());
    }
    #[test]
    fn timeout_stop_covers_both_passes_and_quota_restores() {
        let service = include_str!("../../systemd/bb-watch-thermal.service");
        let timeout: u64 = service.lines().find_map(|l| l.strip_prefix("TimeoutStopSec=")).unwrap().trim_end_matches('s').parse().unwrap();
        // Notification, quota, four hot calls, wait, shutdown recovery and quota, stop-post recovery and quota.
        assert!(timeout > 14 * CALL_LIMIT.as_secs() + super::super::POLL_INTERVAL_SECS);
    }
}
