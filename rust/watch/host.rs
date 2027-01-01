//! Single implementation of the `/proc`, GPU and subprocess reads shared by the `bb-watch` guards.

use crate::gpuoom::{self, Mode};
use crate::thermal::format_utc_rfc3339;
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Bytes kept per output stream; a longer output is an error, never a shortened answer.
const OUTPUT_CAP: usize = 64 * 1024;

/// Bounded reads of user-controlled regular files without following the final symlink.
pub fn read_user_file(path: &Path) -> std::io::Result<String> {
    let file = open_user_file(path)?;
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 1024 * 1024 {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "file exceeds size limit",
        ));
    }
    String::from_utf8(bytes).map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))
}

pub fn open_user_file(path: &Path) -> std::io::Result<File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "not a regular file",
        ));
    }
    Ok(file)
}

/// Program plus leading arguments, so that tests can run a script without a direct `exec`.
pub type Program = Vec<String>;

/// Every root and external program a guard touches. Tests replace all of them.
#[derive(Debug, Clone)]
pub struct Host {
    pub proc_root: PathBuf,
    pub cgroup_root: PathBuf,
    pub data_dir: PathBuf,
    pub home: PathBuf,
    pub systemctl: Program,
    pub docker: Program,
    pub nvidia_smi: Program,
    pub curl: Program,
}

impl Host {
    pub fn from_env() -> Self {
        Self {
            proc_root: PathBuf::from("/proc"),
            cgroup_root: PathBuf::from("/sys/fs/cgroup"),
            data_dir: gpuoom::blackbox_data_dir(),
            home: PathBuf::from(std::env::var_os("HOME").unwrap_or_default()),
            systemctl: vec!["systemctl".into()],
            docker: vec!["docker".into()],
            nvidia_smi: vec!["nvidia-smi".into()],
            curl: vec!["curl".into()],
        }
    }

    /// Mode of one switch. `Err` when the file cannot be read or does not say a known mode, which
    /// is not the same as an explicit `off`. A switch the file does not list is off by default.
    pub fn switch_mode(&self, name: &str) -> Result<Mode, String> {
        let text = read_user_file(&self.data_dir.join("interruptores.json"))
            .map_err(|e| format!("unreadable: {e}"))?;
        let value: Value = serde_json::from_str(&text).map_err(|e| format!("not JSON: {e}"))?;
        let modes = value
            .get("modos")
            .and_then(Value::as_object)
            .ok_or("no 'modos' object")?;
        match modes.get(name) {
            None => Ok(Mode::Off),
            Some(raw) => raw
                .as_str()
                .and_then(|s| Mode::parse(s).ok())
                .ok_or_else(|| "unknown mode".to_string()),
        }
    }

    /// Appends `interruptores/<name>.jsonl` with the timestamp shape of `tools/interruptores.py`.
    /// Returns the journal line used instead when the file did not take the row.
    pub fn record_switch(&self, name: &str, mut event: Value) -> Option<String> {
        if let Some(obj) = event.as_object_mut() {
            obj.insert("ts".to_string(), json!(utc_timestamp_micros()));
        }
        let path = self
            .data_dir
            .join("interruptores")
            .join(format!("{name}.jsonl"));
        record(&path, name, &event)
    }

    pub fn meminfo_available_kib(&self) -> Option<u64> {
        let text = fs::read_to_string(self.proc_root.join("meminfo")).ok()?;
        meminfo_kib(&text, "MemAvailable:")
    }

    pub fn psi_full_avg10(&self) -> Option<f64> {
        let text = fs::read_to_string(self.proc_root.join("pressure/memory")).ok()?;
        psi_avg10(&text, "full")
    }

    pub fn boot_id(&self) -> Option<String> {
        let text = fs::read_to_string(self.proc_root.join("sys/kernel/random/boot_id")).ok()?;
        Some(text.trim().to_string()).filter(|id| !id.is_empty())
    }

    pub fn proc_stat(&self, pid: i32) -> Option<ProcStat> {
        let raw = fs::read(self.proc_root.join(pid.to_string()).join("stat")).ok()?;
        parse_proc_stat(&String::from_utf8_lossy(&raw))
    }

    /// Real uid from `status`.
    pub fn status_uid(&self, pid: i32) -> Option<u32> {
        let raw = fs::read(self.proc_root.join(pid.to_string()).join("status")).ok()?;
        String::from_utf8_lossy(&raw)
            .lines()
            .find_map(|l| l.strip_prefix("Uid:"))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|v| v.parse().ok())
    }

    /// Resident memory from `statm`, which stays readable when `status` does not.
    pub fn proc_rss_kib(&self, pid: i32) -> Option<u64> {
        let text = fs::read_to_string(self.proc_root.join(pid.to_string()).join("statm")).ok()?;
        let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
        pages.checked_mul(page_kib()?)
    }

    /// Owner of `/proc/<pid>`: the fallback when `status` cannot be read.
    pub fn owner_uid(&self, pid: i32) -> Option<u32> {
        fs::metadata(self.proc_root.join(pid.to_string()))
            .ok()
            .map(|m| m.uid())
    }

    pub fn proc_cgroup(&self, pid: i32) -> Option<String> {
        fs::read_to_string(self.proc_root.join(pid.to_string()).join("cgroup")).ok()
    }

    /// `(pid, used MiB)` per compute process, plus the rows that could not be parsed.
    pub fn gpu_compute_apps(&self) -> Result<(Vec<(i32, u64)>, usize, Vec<i32>), String> {
        let out = run(
            &self.nvidia_smi,
            &[
                "--query-compute-apps=pid,used_memory",
                "--format=csv,noheader,nounits",
            ],
            None,
            Duration::from_secs(20),
        )?;
        if out.code != Some(0) {
            return Err(format!("nvidia-smi rc={:?}", out.code));
        }
        let mut rows = Vec::new();
        let mut bad = 0;
        let mut bad_pids = Vec::new();
        for line in out.stdout.lines().filter(|l| !l.trim().is_empty()) {
            let parsed = line
                .split_once(',')
                .and_then(|(pid, mib)| Some((pid.trim().parse().ok()?, mib.trim().parse().ok()?)));
            match parsed {
                Some(row) => rows.push(row),
                None => {
                    bad += 1;
                    if let Some(pid) = line.split(',').next().and_then(|p| p.trim().parse().ok()) {
                        bad_pids.push(pid);
                    }
                }
            }
        }
        Ok((rows, bad, bad_pids))
    }

    /// ntfy address with its secret topic; only `https://` and safe for a curl config line.
    pub fn ntfy_url(&self) -> Option<String> {
        let raw = read_user_file(&self.home.join(".config/blackbox/ntfy_url")).ok()?;
        let url = raw.trim();
        (url.starts_with("https://") && !url.contains(['"', '\\', '\n'])).then(|| url.to_string())
    }

    /// Posts `message`; the address travels on curl's stdin, never in argv.
    pub fn send_ntfy(&self, url: &str, title: &str, message: &str) -> Result<bool, String> {
        let body = message
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n");
        let config = format!(
            "url = \"{url}\"\nheader = \"Title: {title}\"\nheader = \"Priority: high\"\nheader = \"Tags: skull\"\ndata-raw = \"{body}\"\n"
        );
        let out = run(
            &self.curl,
            &[
                "-q",
                "--silent",
                "--fail",
                "--max-time",
                "10",
                "--output",
                "/dev/null",
                "--write-out",
                "%{http_code}",
                "--config",
                "-",
            ],
            Some(&config),
            Duration::from_secs(15),
        )?;
        if out.code != Some(0) {
            return Err(format!("curl rc={:?}", out.code));
        }
        Ok(out.stdout.trim().starts_with('2'))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcStat {
    pub comm: String,
    pub ppid: i32,
    pub starttime: u64,
}

pub fn parse_proc_stat(text: &str) -> Option<ProcStat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let fields: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    Some(ProcStat {
        comm: text.get(open + 1..close)?.to_string(),
        ppid: fields.get(1)?.parse().ok()?,
        starttime: fields.get(19)?.parse().ok()?,
    })
}

/// Value of the last `<key> <n> kB` line of `/proc/meminfo`.
pub fn meminfo_kib(text: &str, key: &str) -> Option<u64> {
    let rest = text
        .lines()
        .filter_map(|l| l.strip_prefix(key))
        .next_back()?;
    let mut parts = rest.split_whitespace();
    let value = parts.next()?.parse().ok()?;
    (parts.next() == Some("kB")).then_some(value)
}

/// `avg10` of the `some` or `full` line of a PSI file.
pub fn psi_avg10(text: &str, kind: &str) -> Option<f64> {
    let rest = text
        .lines()
        .find_map(|l| l.trim().strip_prefix(kind)?.strip_prefix(' '))?;
    let value: f64 = rest
        .split_whitespace()
        .find_map(|t| t.strip_prefix("avg10="))?
        .parse()
        .ok()?;
    (value.is_finite() && value >= 0.0).then_some(value)
}

pub fn page_kib() -> Option<u64> {
    // SAFETY: `sysconf` has no preconditions.
    let bytes = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(bytes)
        .ok()
        .map(|b| b / 1024)
        .filter(|k| *k > 0)
}

/// Now in the clock ticks since boot that `/proc/<pid>/stat` uses for `starttime`.
pub fn boot_ticks() -> Option<u64> {
    // SAFETY: `timespec` is plain data that `clock_gettime` only writes; `sysconf` has no preconditions.
    let (rc, now, hz) = unsafe {
        let mut now: libc::timespec = std::mem::zeroed();
        let rc = libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now);
        (rc, now, libc::sysconf(libc::_SC_CLK_TCK))
    };
    let (secs, nanos) = (
        u64::try_from(now.tv_sec).ok()?,
        u64::try_from(now.tv_nsec).ok()?,
    );
    let hz = u64::try_from(hz).ok().filter(|h| *h > 0)?;
    (rc == 0).then(|| secs * hz + nanos * hz / 1_000_000_000)
}

/// At most `max` characters from a small set, for text that a third party chose.
pub fn bounded(text: &str, max: usize) -> String {
    text.chars()
        .take(max)
        .map(|c| {
            if c.is_ascii_alphanumeric() || " ._-:@/+=()".contains(c) {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// One JSONL row. A file that does not take it sends the same content to the journal, and the
/// caller goes on: losing the record must not cost the intervention.
pub fn record(path: &Path, tag: &str, row: &Value) -> Option<String> {
    let err = gpuoom::append_jsonl_row(path, row).err()?;
    let line = format!("bb-watch {tag}: {err}; unrecorded row: {row}");
    eprintln!("{line}");
    Some(line)
}

/// Says once per episode that a switch cannot be understood.
#[derive(Debug, Default)]
pub struct Switch {
    invalid: bool,
}

impl Switch {
    /// A single state for both polling and the final check, plus any warning due.
    pub fn read(&mut self, host: &Host, name: &str) -> (Result<Mode, String>, Option<String>) {
        let result = host.switch_mode(name);
        match &result {
            Ok(_) => {
                self.invalid = false;
                (result, None)
            }
            Err(why) => {
                let due = !std::mem::replace(&mut self.invalid, true);
                let warning = due.then(|| {
                    format!("invalid switch '{name}' ({why}); not acting until it is readable")
                });
                (result, warning)
            }
        }
    }
}

#[derive(Debug)]
pub struct Finished {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a program in its own process group. The deadline counts from the launch and covers
/// stdin, both outputs and the exit; on expiry the whole group is killed. Output that is over the
/// cap or still held open by a descendant is an error.
pub fn run(
    program: &[String],
    args: &[&str],
    input: Option<&str>,
    timeout: Duration,
) -> Result<Finished, String> {
    let (first, lead) = program.split_first().ok_or("empty program")?;
    let deadline = Instant::now() + timeout;
    let mut child = Command::new(first)
        .args(lead)
        .args(args)
        .process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{first}: {e}"))?;
    match converse(&mut child, input.unwrap_or_default().as_bytes(), deadline) {
        Ok((status, [(stdout, cut_out), (stderr, cut_err)])) => {
            if cut_out || cut_err {
                return Err(format!("{first}: output over {OUTPUT_CAP} bytes"));
            }
            Ok(Finished {
                code: status.code(),
                stdout: String::from_utf8_lossy(&stdout).into_owned(),
                stderr: String::from_utf8_lossy(&stderr).into_owned(),
            })
        }
        Err(err) => {
            kill_and_collect(child);
            Err(match err {
                Some(err) => format!("{first}: {err}"),
                None => format!("{first}: timeout after {:.1}s", timeout.as_secs_f64()),
            })
        }
    }
}

fn nonblocking(pipe: impl Into<OwnedFd>) -> Result<File, Option<std::io::Error>> {
    let file = File::from(pipe.into());
    // SAFETY: the descriptor is open and owned by `file`.
    let ok = unsafe {
        let flags = libc::fcntl(file.as_raw_fd(), libc::F_GETFL);
        flags >= 0 && libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
    };
    if ok {
        Ok(file)
    } else {
        Err(Some(std::io::Error::last_os_error()))
    }
}

fn retry(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
}

type Captured = (Vec<u8>, bool);

/// Feeds stdin and drains both outputs until they close and the child exits. `Err(None)` is the
/// deadline. The child is only collected on success, so on error its group id is still its own.
fn converse(
    child: &mut Child,
    mut input: &[u8],
    deadline: Instant,
) -> Result<(ExitStatus, [Captured; 2]), Option<std::io::Error>> {
    let mut stdin = child.stdin.take().map(nonblocking).transpose()?;
    let mut pipes = [
        child.stdout.take().map(nonblocking).transpose()?,
        child.stderr.take().map(nonblocking).transpose()?,
    ];
    let mut captured: [Captured; 2] = Default::default();
    let mut chunk = [0u8; 8192];
    loop {
        if input.is_empty() {
            stdin = None;
        }
        let open = stdin.is_some() || pipes.iter().any(Option::is_some);
        if !open && let Some(status) = child.try_wait()? {
            return Ok((status, captured));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(None);
        }
        if open {
            let wanted = stdin
                .iter()
                .map(|f| (f, libc::POLLOUT))
                .chain(pipes.iter().flatten().map(|f| (f, libc::POLLIN)));
            let mut fds: Vec<libc::pollfd> = wanted
                .map(|(f, events)| libc::pollfd {
                    fd: f.as_raw_fd(),
                    events,
                    revents: 0,
                })
                .collect();
            let wait = i32::try_from(left.as_millis() + 1).unwrap_or(i32::MAX);
            // SAFETY: `fds` is a live array of the given length.
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, wait) } < 0 {
                let err = std::io::Error::last_os_error();
                if !retry(&err) {
                    return Err(Some(err));
                }
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
        if let Some(pipe) = stdin.as_mut() {
            match pipe.write(input) {
                Ok(n) => input = &input[n..],
                Err(e) if retry(&e) => {}
                Err(e) => return Err(Some(e)),
            }
        }
        for (slot, (kept, cut)) in pipes.iter_mut().zip(captured.iter_mut()) {
            let Some(pipe) = slot else { continue };
            match pipe.read(&mut chunk) {
                Ok(0) => *slot = None,
                Ok(n) => {
                    let room = OUTPUT_CAP - kept.len();
                    *cut |= n > room;
                    kept.extend_from_slice(&chunk[..n.min(room)]);
                }
                Err(e) if retry(&e) => {}
                Err(e) => return Err(Some(e)),
            }
        }
    }
}

fn kill_and_collect(mut child: Child) {
    // SAFETY: plain syscall. The child is not collected yet, so its pid still names its group.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    for _ in 0..50 {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    // A child in uninterruptible sleep dies later; collect it then without blocking the guard.
    thread::spawn(move || child.wait());
}

fn utc_timestamp_micros() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let base = format_utc_rfc3339(now.as_secs());
    format!(
        "{}.{:06}+00:00",
        base.trim_end_matches('Z'),
        now.subsec_micros()
    )
}

/// `(YYYY-MM-DD, YYYY-MM-DDTHH:MM:SS+hhmm)` in local time, as `bb sample` names and stamps rows.
pub fn local_date_and_stamp(epoch: f64) -> (String, String) {
    let secs = epoch as libc::time_t;
    // SAFETY: `tm` is plain data and `localtime_r` only writes into it.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the duration of the call.
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return (String::new(), String::new());
    }
    let date = format!(
        "{:04}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday
    );
    let off = tm.tm_gmtoff / 60;
    let stamp = format!(
        "{date}T{:02}:{:02}:{:02}{}{:02}{:02}",
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        if off < 0 { '-' } else { '+' },
        off.abs() / 60,
        off.abs() % 60
    );
    (date, stamp)
}

/// Text of a file below `dir`, or `None`.
pub fn read_in(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(name)).ok()
}

#[cfg(test)]
pub mod testing {
    use super::Host;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// A host whose every root is inside a fresh temporary directory and whose programs do not exist.
    pub fn host(prefix: &str) -> (PathBuf, Host) {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "bb-watch-guard-{prefix}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let missing = |name: &str| vec![dir.join("no-such").join(name).display().to_string()];
        let host = Host {
            proc_root: dir.join("proc"),
            cgroup_root: dir.join("cgroup"),
            data_dir: dir.join("data"),
            home: dir.join("home"),
            systemctl: missing("systemctl"),
            docker: missing("docker"),
            nvidia_smi: missing("nvidia-smi"),
            curl: missing("curl"),
        };
        (dir, host)
    }

    pub fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        fs::write(path, text).expect("write fixture");
    }

    /// A fake program: `/bin/sh <script>` that logs its arguments to `<script>.log` and runs `body`.
    pub fn script(dir: &Path, name: &str, body: &str) -> Vec<String> {
        let path = dir.join("bin").join(name);
        write(
            &path,
            &format!("printf '%s\\n' \"$*\" >> \"$0.log\"\n{body}\n"),
        );
        vec!["/bin/sh".to_string(), path.display().to_string()]
    }

    pub fn calls(program: &[String]) -> Vec<String> {
        fs::read_to_string(format!("{}.log", program[1]))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    pub fn rows(path: &Path) -> Vec<serde_json::Value> {
        fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).expect("json row"))
            .collect()
    }

    pub fn switch(host: &Host, name: &str, mode: &str) {
        write(
            &host.data_dir.join("interruptores.json"),
            &format!("{{\"modos\":{{\"{name}\":\"{mode}\"}}}}"),
        );
    }

    pub fn stat_line(pid: i32, comm: &str, ppid: i32, starttime: u64) -> String {
        format!("{pid} ({comm}) S {ppid} 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 {starttime} 0 0\n")
    }
}

#[cfg(test)]
mod tests {
    use super::testing;
    use super::*;

    #[test]
    fn user_files_reject_fifos_symlinks_and_oversize_inputs() {
        use std::os::unix::ffi::OsStrExt;
        let (dir, host) = testing::host("user-files");
        fs::create_dir_all(&host.data_dir).unwrap();
        let fifo = host.data_dir.join("fifo");
        let path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        assert!(read_user_file(&fifo).is_err());
        fs::rename(&fifo, host.data_dir.join("interruptores.json")).unwrap();
        assert!(host.switch_mode("guardia_gpu").is_err());
        fs::rename(host.data_dir.join("interruptores.json"), &fifo).unwrap();
        let link = host.data_dir.join("link");
        std::os::unix::fs::symlink(&fifo, &link).unwrap();
        assert!(read_user_file(&link).is_err());
        let big = host.data_dir.join("big");
        fs::write(&big, vec![b'x'; 1024 * 1024 + 1]).unwrap();
        assert!(read_user_file(&big).is_err());
        let line = record(&fifo, "test", &json!({"value": 1}));
        assert!(line.is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shared_parsers_reject_absent_or_malformed_readings() {
        assert_eq!(
            meminfo_kib("MemAvailable:   123 kB\n", "MemAvailable:"),
            Some(123)
        );
        for bad in [
            "MemTotal: 1 kB\n",
            "MemAvailable: 1\n",
            "MemAvailable: x kB\n",
            "",
        ] {
            assert_eq!(meminfo_kib(bad, "MemAvailable:"), None, "{bad:?}");
        }
        let psi = "some avg10=1.00 avg60=0\nfull avg10=12.50 avg60=0\n";
        assert_eq!(psi_avg10(psi, "full"), Some(12.5));
        assert_eq!(psi_avg10(psi, "some"), Some(1.0));
        assert_eq!(psi_avg10("full avg10=nan", "full"), None);
        assert_eq!(psi_avg10("some avg10=3.0", "full"), None);
        let stat = parse_proc_stat(&testing::stat_line(7, "a) (b", 3, 999)).expect("stat");
        assert_eq!(
            (stat.comm.as_str(), stat.ppid, stat.starttime),
            ("a) (b", 3, 999)
        );
        assert_eq!(parse_proc_stat("7 (x) S 1"), None);
    }

    #[test]
    fn run_reports_exit_code_output_and_timeout() {
        let (dir, _) = testing::host("run");
        let prog = testing::script(&dir, "p", "echo out; echo err >&2; exit 3");
        let out = run(&prog, &["a", "b"], None, Duration::from_secs(5)).expect("run");
        assert_eq!(
            (out.code, out.stdout.as_str(), out.stderr.as_str()),
            (Some(3), "out\n", "err\n")
        );
        assert_eq!(testing::calls(&prog), ["a b"]);
        let slow = testing::script(&dir, "slow", "exec sleep 5");
        let err = run(&slow, &[], None, Duration::from_millis(100)).err();
        assert!(err.is_some_and(|e| e.contains("timeout")));
        assert!(run(&["/no/such".into()], &[], None, Duration::from_secs(1)).is_err());
        let echo = testing::script(&dir, "echo", "cat");
        let big = "y".repeat(OUTPUT_CAP);
        let out = run(&echo, &[], Some(&big), Duration::from_secs(5)).expect("stdin and stdout");
        assert_eq!(
            out.stdout.len(),
            OUTPUT_CAP,
            "control: exactly the cap is whole"
        );
        let _ = fs::remove_dir_all(dir);
    }

    fn quickly(program: &[String], input: Option<&str>) -> String {
        let started = Instant::now();
        let err = run(program, &[], input, Duration::from_millis(300)).expect_err("must fail");
        assert!(started.elapsed() < Duration::from_secs(2), "{err}");
        err
    }

    #[test]
    fn the_deadline_covers_stdin_and_a_descendant_that_keeps_the_pipe() {
        let (dir, _) = testing::host("run-deadline");
        let late = testing::script(&dir, "late", "sleep 3; cat >/dev/null");
        let big = "x".repeat(256 * 1024);
        assert!(quickly(&late, Some(&big)).contains("timeout"));
        // The child exits at once; the output is not complete, so it is not an empty success.
        let orphan = testing::script(&dir, "orphan", "sleep 3 & echo partial");
        assert!(quickly(&orphan, None).contains("timeout"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_killed_child_and_its_group_are_collected() {
        let (dir, _) = testing::host("run-reap");
        let pids = dir.join("pids");
        let body = format!("sleep 3 & echo $$ $! > '{}'; wait", pids.display());
        quickly(&testing::script(&dir, "p", &body), None);
        let text = fs::read_to_string(&pids).expect("pids");
        let mut pids = text.split_whitespace().map(|p| p.parse::<i32>().unwrap());
        let (child, grandchild) = (pids.next().unwrap(), pids.next().unwrap());
        assert!(
            !Path::new(&format!("/proc/{child}")).exists(),
            "zombie left"
        );
        let alive = || {
            fs::read_to_string(format!("/proc/{grandchild}/stat"))
                .ok()
                .and_then(|t| t.rsplit_once(')').map(|(_, r)| !r.starts_with(" Z")))
                .unwrap_or(false)
        };
        for _ in 0..100 {
            if alive() {
                thread::sleep(Duration::from_millis(10));
            }
        }
        assert!(!alive(), "the grandchild survived the deadline");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn output_over_the_cap_is_an_error_not_a_short_answer() {
        let (dir, _) = testing::host("run-cap");
        let loud = testing::script(&dir, "loud", "head -c 200000 /dev/zero");
        let err = run(&loud, &[], None, Duration::from_secs(5)).expect_err("cut");
        assert!(err.contains("output over"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_invalid_switch_is_not_off_and_warns_once_per_episode() {
        let (dir, host) = testing::host("switch");
        let path = host.data_dir.join("interruptores.json");
        let mut switch = Switch::default();
        testing::switch(&host, "x", "off");
        assert_eq!(switch.read(&host, "x"), (Ok(Mode::Off), None));
        testing::write(&path, r#"{"modos":{}}"#);
        assert_eq!(switch.read(&host, "x"), (Ok(Mode::Off), None), "default");
        for bad in [
            None,
            Some("{broken"),
            Some("[]"),
            Some(r#"{"modos":{"x":"Actuar"}}"#),
            Some(r#"{"modos":{"x":1}}"#),
        ] {
            testing::switch(&host, "x", "actuar");
            assert_eq!(switch.read(&host, "x"), (Ok(Mode::Actuar), None));
            match bad {
                Some(text) => testing::write(&path, text),
                None => fs::remove_file(&path).unwrap(),
            }
            let (mode, warning) = switch.read(&host, "x");
            assert!(mode.is_err(), "{bad:?}");
            assert!(
                warning.is_some_and(|w| w.contains("invalid switch")),
                "{bad:?}"
            );
            let (state, warning) = switch.read(&host, "x");
            assert!(state.is_err() && warning.is_none(), "{bad:?}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_row_the_file_refuses_goes_to_the_journal_whole() {
        let (dir, host) = testing::host("record");
        assert_eq!(host.record_switch("x", json!({"n": 1})), None);
        fs::remove_dir_all(&host.data_dir).unwrap();
        testing::write(&host.data_dir, "a file where the directory should be");
        let line = host.record_switch("x", json!({"n": 2})).expect("journal");
        assert!(line.contains(r#""n":2"#), "{line}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn boot_ticks_orders_real_processes_as_their_starttime_does() {
        let (dir, mut host) = testing::host("ticks");
        host.proc_root = PathBuf::from("/proc");
        let spawn = || Command::new("sleep").arg("5").spawn().expect("spawn sleep");
        let pause = || thread::sleep(Duration::from_millis(50));
        let mut older = spawn();
        pause();
        let queried = boot_ticks().expect("clock");
        pause();
        let mut younger = spawn();
        let started = |child: &Child| host.proc_stat(child.id() as i32).expect("stat").starttime;
        let (before, after) = (started(&older), started(&younger));
        for child in [&mut older, &mut younger] {
            child.kill().expect("kill own child");
            child.wait().expect("collect");
        }
        assert!(
            before <= queried && queried < after,
            "{before} {queried} {after}"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn third_party_text_is_bounded() {
        assert_eq!(bounded("ab\n\u{1b}[\"x", 64), "ab????x");
        assert_eq!(bounded(&"a".repeat(100), 8), "aaaaaaaa");
        assert_eq!(bounded("team/job-1:v2", 64), "team/job-1:v2");
    }

    #[test]
    fn local_stamp_has_the_offset_shape_of_bb_sample() {
        let (date, stamp) = local_date_and_stamp(1_798_761_600.0);
        assert_eq!(stamp.len(), 24, "{stamp}");
        assert!(stamp.starts_with(&date) && matches!(&stamp[19..20], "+" | "-"));
        let colon = format!("{}:{}", &stamp[..22], &stamp[22..]);
        assert_eq!(
            crate::thermal::parse_rfc3339_epoch(&colon),
            Some(1_798_761_600.0)
        );
    }
}
