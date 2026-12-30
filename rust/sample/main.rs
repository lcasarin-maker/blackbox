//! Native Rust sampler for blackbox: reads /proc and /sys/fs/cgroup directly
//! in memory with zero subprocess forks and appends a JSONL sample atomically.

use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::env;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const PIDIO_MIN_GROWTH_KB: u64 = 262_144; // 256 MiB
const TOP_N: usize = 5;
const LOCK_MARKER_PREFIX: &str = "blackbox-sample-v1:";

struct Config {
    data_dir: PathBuf,
    proc_root: PathBuf,
    cgroup_root: PathBuf,
    vmstat_path: PathBuf,
    psi_root: PathBuf,
    dry_run: bool,
}

impl Config {
    fn from_env_and_args() -> Result<Self, String> {
        let mut dry_run = false;
        for arg in env::args().skip(1) {
            match arg.as_str() {
                "--dry-run" | "--stdout" => dry_run = true,
                "-h" | "--help" => {
                    println!("Usage: bb-sample [--dry-run|--stdout]");
                    std::process::exit(0);
                }
                other => return Err(format!("unknown argument: {other}")),
            }
        }

        let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        let data_dir = env::var_os("BLACKBOX_DATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share/blackbox"));

        let proc_root = env::var_os("BLACKBOX_PROC")
            .or_else(|| env::var_os("BB_PROC"))
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/proc"));

        let cgroup_root = env::var_os("BLACKBOX_CGROUP")
            .or_else(|| env::var_os("BB_CGROUP_ROOT"))
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/sys/fs/cgroup"));

        let vmstat_path = env::var_os("BB_VMSTAT")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| proc_root.join("vmstat"));

        let psi_root = env::var_os("BB_PSI_ROOT")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| proc_root.join("pressure"));

        Ok(Self {
            data_dir,
            proc_root,
            cgroup_root,
            vmstat_path,
            psi_root,
            dry_run,
        })
    }
}

struct TimeInfo {
    epoch_s: i64,
    iso_ts: String,
    date_ymd: String,
}

fn current_time_info() -> TimeInfo {
    let epoch_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    // SAFETY: localtime_r and strftime operate on stack-allocated libc structs.
    unsafe {
        let t = epoch_s as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return TimeInfo {
                epoch_s,
                iso_ts: format!("{epoch_s}"),
                date_ymd: "1970-01-01".to_string(),
            };
        }
        let mut ts_buf = [0u8; 64];
        let fmt_ts = b"%Y-%m-%dT%H:%M:%S%z\0";
        let n_ts = libc::strftime(
            ts_buf.as_mut_ptr() as *mut libc::c_char,
            ts_buf.len(),
            fmt_ts.as_ptr() as *const libc::c_char,
            &tm,
        );
        let iso_ts = if n_ts > 0 {
            String::from_utf8_lossy(&ts_buf[..n_ts]).into_owned()
        } else {
            format!("{epoch_s}")
        };

        let mut date_buf = [0u8; 32];
        let fmt_date = b"%Y-%m-%d\0";
        let n_date = libc::strftime(
            date_buf.as_mut_ptr() as *mut libc::c_char,
            date_buf.len(),
            fmt_date.as_ptr() as *const libc::c_char,
            &tm,
        );
        let date_ymd = if n_date > 0 {
            String::from_utf8_lossy(&date_buf[..n_date]).into_owned()
        } else {
            "1970-01-01".to_string()
        };

        TimeInfo { epoch_s, iso_ts, date_ymd }
    }
}

fn read_text_opt(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn parse_meminfo(proc_root: &Path) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    let Some(text) = read_text_opt(&proc_root.join("meminfo")) else {
        return map;
    };
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        if let Some(val) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
            map.insert(key.trim().to_string(), val);
        }
    }
    map
}

fn parse_load1(proc_root: &Path) -> Option<f64> {
    let text = read_text_opt(&proc_root.join("loadavg"))?;
    text.split_whitespace().next()?.parse::<f64>().ok()
}

fn parse_psi_file(path: &Path) -> (Option<f64>, Option<f64>) {
    let Some(text) = read_text_opt(path) else {
        return (None, None);
    };
    let mut some = None;
    let mut full = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(kind) = parts.next() else { continue };
        for kv in parts {
            if let Some((k, v)) = kv.split_once('=') {
                if k == "avg10" {
                    if let Ok(num) = v.parse::<f64>() {
                        match kind {
                            "some" => some = Some(num),
                            "full" => full = Some(num),
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    (some, full)
}

fn parse_vmstat_swap(vmstat_path: &Path) -> (Option<u64>, Option<u64>) {
    let Some(text) = read_text_opt(vmstat_path) else {
        return (None, None);
    };
    let mut pswpin = None;
    let mut pswpout = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        match (parts.next(), parts.next()) {
            (Some("pswpin"), Some(v)) => pswpin = v.parse::<u64>().ok(),
            (Some("pswpout"), Some(v)) => pswpout = v.parse::<u64>().ok(),
            _ => {}
        }
    }
    (pswpin, pswpout)
}

fn parse_net_dev(proc_root: &Path) -> String {
    let Some(text) = read_text_opt(&proc_root.join("net/dev")) else {
        return String::new();
    };
    let mut out = Vec::new();
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface.is_empty() || iface == "lo" {
            continue;
        }
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() >= 9 {
            let rx = cols[0].parse::<u64>().unwrap_or(0);
            let tx = cols[8].parse::<u64>().unwrap_or(0);
            if rx > 0 {
                out.push(format!("{iface}:{rx}:{tx}"));
            }
        }
    }
    out.join(",")
}

fn parse_cpu_jiffies(proc_root: &Path) -> String {
    let Some(text) = read_text_opt(&proc_root.join("stat")) else {
        return String::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(core) = parts.next() else { continue };
        if !core.starts_with("cpu") || core == "cpu" {
            continue;
        }
        let nums: Vec<u64> = parts.filter_map(|s| s.parse::<u64>().ok()).collect();
        if nums.len() >= 4 {
            let idle = nums[3];
            let total: u64 = nums.iter().sum();
            out.push(format!("{core}:{idle}:{total}"));
        }
    }
    out.join(",")
}

#[derive(Clone)]
struct ProcEntry {
    pid: u32,
    comm: String,
    state: char,
    rss_kb: u64,
    vsz_kb: u64,
    swap_kb: u64,
    cpu_s: u64,
    starttime_ticks: Option<u64>,
    unit: String,
}

fn read_cgroup_unit(proc_pid_dir: &Path) -> String {
    let Some(text) = read_text_opt(&proc_pid_dir.join("cgroup")) else {
        return "?".to_string();
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("0::/") {
            let unit = rest.rsplit('/').next().unwrap_or("");
            return if unit.is_empty() { "?".to_string() } else { unit.to_string() };
        }
    }
    "?".to_string()
}

fn parse_stat_line(text: &str) -> Option<(String, char, u64, u64, u64, u64)> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    let comm = text[open + 1..close].to_string();
    let after = text.get(close + 1..)?.trim_start();
    let fields: Vec<&str> = after.split_whitespace().collect();
    if fields.len() <= 21 {
        return None;
    }
    let state = fields[0].chars().next().unwrap_or('?');
    let utime = fields[11].parse::<u64>().ok()?;
    let stime = fields[12].parse::<u64>().ok()?;
    let starttime = fields[19].parse::<u64>().ok()?;
    let vsize_bytes = fields[20].parse::<u64>().unwrap_or(0);
    let rss_pages = fields[21].parse::<u64>().unwrap_or(0);
    Some((comm, state, utime + stime, starttime, vsize_bytes, rss_pages))
}

struct StatusFields {
    name: Option<String>,
    state: Option<char>,
    vm_size_kb: Option<u64>,
    vm_rss_kb: Option<u64>,
    vm_swap_kb: Option<u64>,
}

fn parse_status_file(text: &str) -> StatusFields {
    let mut out = StatusFields {
        name: None,
        state: None,
        vm_size_kb: None,
        vm_rss_kb: None,
        vm_swap_kb: None,
    };
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let val = v.trim();
        match k {
            "Name" => out.name = Some(val.to_string()),
            "State" => out.state = val.chars().next(),
            "VmSize" => out.vm_size_kb = val.split_whitespace().next().and_then(|s| s.parse().ok()),
            "VmRSS" => out.vm_rss_kb = val.split_whitespace().next().and_then(|s| s.parse().ok()),
            "VmSwap" => out.vm_swap_kb = val.split_whitespace().next().and_then(|s| s.parse().ok()),
            _ => {}
        }
    }
    out
}

fn collect_procs(proc_root: &Path) -> Vec<ProcEntry> {
    let clk_tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let clk_tck = if clk_tck > 0 { clk_tck as u64 } else { 100 };
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let page_kb = if page_size > 0 { (page_size as u64) / 1024 } else { 4 };

    let Ok(entries) = fs::read_dir(proc_root) else {
        return Vec::new();
    };

    let mut procs = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else { continue };
        let Ok(pid) = name_str.parse::<u32>() else { continue };

        let pid_dir = entry.path();
        let stat_opt = read_text_opt(&pid_dir.join("stat")).and_then(|t| parse_stat_line(&t));
        let status_opt = read_text_opt(&pid_dir.join("status")).map(|t| parse_status_file(&t));

        if stat_opt.is_none() && status_opt.is_none() {
            continue;
        }

        let (stat_comm, stat_state, ticks, starttime_ticks, vsize_bytes, rss_pages) = match stat_opt {
            Some((c, s, t, st, vs, rp)) => (Some(c), Some(s), t, Some(st), vs, rp),
            None => (None, None, 0, None, 0, 0),
        };

        let status = status_opt.unwrap_or(StatusFields {
            name: None,
            state: None,
            vm_size_kb: None,
            vm_rss_kb: None,
            vm_swap_kb: None,
        });

        let comm = status.name.or(stat_comm).unwrap_or_else(|| "?".to_string());
        let state = stat_state.or(status.state).unwrap_or('?');
        let rss_kb = status.vm_rss_kb.unwrap_or(rss_pages.saturating_mul(page_kb));
        let vsz_kb = status.vm_size_kb.unwrap_or(vsize_bytes / 1024);
        let swap_kb = status.vm_swap_kb.unwrap_or(0);
        let cpu_s = ticks / clk_tck;
        let unit = read_cgroup_unit(&pid_dir);

        procs.push(ProcEntry {
            pid,
            comm,
            state,
            rss_kb,
            vsz_kb,
            swap_kb,
            cpu_s,
            starttime_ticks,
            unit,
        });
    }
    procs
}

fn read_vsz_prev(path: &Path) -> HashMap<u32, u64> {
    let mut map = HashMap::new();
    let Some(text) = read_text_opt(path) else {
        return map;
    };
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(pid_s), Some(vsz_s)) = (parts.next(), parts.next()) {
            if let (Ok(pid), Ok(vsz)) = (pid_s.parse::<u32>(), vsz_s.parse::<u64>()) {
                map.insert(pid, vsz);
            }
        }
    }
    map
}

struct CpuPrev {
    epoch_s: i64,
    pswpin: u64,
    pswpout: u64,
    cpu_by_pid: HashMap<u32, u64>,
}

fn read_cpu_prev(path: &Path) -> Option<CpuPrev> {
    let text = read_text_opt(path)?;
    let mut lines = text.lines();
    let header = lines.next()?;
    let mut hparts = header.split_whitespace();
    if hparts.next()? != "#" {
        return None;
    }
    let epoch_s = hparts.next()?.parse::<i64>().ok()?;
    let pswpin = hparts.next()?.parse::<u64>().ok()?;
    let pswpout = hparts.next()?.parse::<u64>().ok()?;
    let mut cpu_by_pid = HashMap::new();
    for line in lines {
        let mut parts = line.split_whitespace();
        if let (Some(pid_s), Some(cpu_s)) = (parts.next(), parts.next()) {
            if let (Ok(pid), Ok(cpu)) = (pid_s.parse::<u32>(), cpu_s.parse::<u64>()) {
                cpu_by_pid.insert(pid, cpu);
            }
        }
    }
    Some(CpuPrev {
        epoch_s,
        pswpin,
        pswpout,
        cpu_by_pid,
    })
}

fn write_state_atomic(path: &Path, content: &str) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".new");
    let tmp_path = PathBuf::from(tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp_path)?;
    f.write_all(content.as_bytes())?;
    f.flush()?;
    fs::rename(&tmp_path, path)?;
    Ok(())
}

fn parse_cg_events(path: &Path) -> Value {
    let Some(text) = read_text_opt(path) else {
        return Value::Null;
    };
    let mut map = Map::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
            if let Ok(num) = v.parse::<u64>() {
                map.insert(k.to_string(), json!(num));
            }
        }
    }
    if map.is_empty() { Value::Null } else { Value::Object(map) }
}

fn parse_cg_pressure(path: &Path) -> Value {
    let Some(text) = read_text_opt(path) else {
        return Value::Null;
    };
    let mut map = Map::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(kind) = parts.next() else { continue };
        for kv in parts {
            let Some((k, v)) = kv.split_once('=') else { continue };
            let key = format!("{kind}_{k}");
            if let Ok(num) = v.parse::<u64>() {
                map.insert(key, json!(num));
            } else if let Ok(num) = v.parse::<f64>() {
                map.insert(key, json!(num));
            }
        }
    }
    if map.is_empty() { Value::Null } else { Value::Object(map) }
}

fn parse_cg_reclaim(path: &Path) -> Value {
    let mut raw: HashMap<String, u64> = HashMap::new();
    if let Some(text) = read_text_opt(path) {
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
                if let Ok(num) = v.parse::<u64>() {
                    raw.insert(k.to_string(), num);
                }
            }
        }
    }
    let fields = [
        ("workingset_refault_file", "refault_file", false),
        ("pgscan_direct", "pgscan_direct", false),
        ("pgscan_kswapd", "pgscan_kswapd", false),
        ("pgsteal_direct", "pgsteal_direct", false),
        ("inactive_file", "inactive_file_kb", true),
        ("anon", "anon_kb", true),
        ("file", "file_kb", true),
    ];
    let mut map = Map::new();
    for (src, dst, to_kb) in fields {
        let val = match raw.get(src) {
            Some(&n) => json!(if to_kb { n / 1024 } else { n }),
            None => Value::String("NOT_COLLECTED".to_string()),
        };
        map.insert(dst.to_string(), val);
    }
    Value::Object(map)
}

fn read_slice_entry(name: &str, dir: &Path, unit: Option<&str>) -> Option<Value> {
    let cur_str = read_text_opt(&dir.join("memory.current"))?;
    let cur_bytes = cur_str.trim().parse::<u64>().ok()?;
    let peak_kb = read_text_opt(&dir.join("memory.peak"))
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|b| json!(b / 1024))
        .unwrap_or(Value::Null);
    let events = parse_cg_events(&dir.join("memory.events"));
    let pressure = parse_cg_pressure(&dir.join("memory.pressure"));
    let reclaim = parse_cg_reclaim(&dir.join("memory.stat"));

    let mut obj = Map::new();
    obj.insert("slice".to_string(), json!(name));
    if let Some(u) = unit {
        obj.insert("unit".to_string(), json!(u));
    }
    obj.insert("cur_kb".to_string(), json!(cur_bytes / 1024));
    obj.insert("peak_kb".to_string(), peak_kb);
    obj.insert("events".to_string(), events);
    obj.insert("pressure".to_string(), pressure);
    obj.insert("reclaim".to_string(), reclaim);
    Some(Value::Object(obj))
}

fn find_user_app_slices(cgroup_root: &Path) -> Vec<PathBuf> {
    let uid = unsafe { libc::geteuid() };
    let direct = cgroup_root
        .join("user.slice")
        .join(format!("user-{uid}.slice"))
        .join(format!("user@{uid}.service"))
        .join("app.slice");
    if direct.is_dir() {
        return vec![direct];
    }
    let mut found = Vec::new();
    let Ok(users) = fs::read_dir(cgroup_root.join("user.slice")) else {
        return found;
    };
    for u in users.flatten() {
        let uname = u.file_name();
        let ustr = uname.to_string_lossy();
        if !ustr.starts_with("user-") || !ustr.ends_with(".slice") {
            continue;
        }
        let Ok(svcs) = fs::read_dir(u.path()) else { continue };
        for s in svcs.flatten() {
            let sname = s.file_name();
            let sstr = sname.to_string_lossy();
            if sstr.starts_with("user@") && sstr.ends_with(".service") {
                let app = s.path().join("app.slice");
                if app.is_dir() {
                    found.push(app);
                }
            }
        }
    }
    found.sort();
    found
}

fn find_orca_slices(cgroup_root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(users) = fs::read_dir(cgroup_root.join("user.slice")) else {
        return found;
    };
    for u in users.flatten() {
        let uname = u.file_name();
        let ustr = uname.to_string_lossy();
        if !ustr.starts_with("user-") || !ustr.ends_with(".slice") {
            continue;
        }
        let Ok(svcs) = fs::read_dir(u.path()) else { continue };
        for s in svcs.flatten() {
            let sname = s.file_name();
            let sstr = sname.to_string_lossy();
            if !sstr.starts_with("user@") || !sstr.ends_with(".service") {
                continue;
            }
            let Ok(units) = fs::read_dir(s.path()) else { continue };
            for unit in units.flatten() {
                let uname = unit.file_name();
                let ustr = uname.to_string_lossy();
                if ustr.starts_with("orca_ptys_orca_daemon_") && ustr.ends_with(".slice") && unit.path().is_dir() {
                    found.push(unit.path());
                }
            }
        }
    }
    found.sort();
    found
}

fn collect_slices(cgroup_root: &Path) -> (Vec<Value>, Value) {
    let mut slices = Vec::new();
    let app_dirs = find_user_app_slices(cgroup_root);
    if let Some(app_dir) = app_dirs.first() {
        if let Some(entry) = read_slice_entry("app", app_dir, None) {
            slices.push(entry);
        }
    }
    for (name, dir_name) in [
        ("docker", "docker.slice"),
        ("system", "system.slice"),
        ("llmlocal", "bbllmlocal.slice"),
    ] {
        if let Some(entry) = read_slice_entry(name, &cgroup_root.join(dir_name), None) {
            slices.push(entry);
        }
    }
    for orca_dir in find_orca_slices(cgroup_root) {
        let unit = orca_dir.file_name().map(|s| s.to_string_lossy().into_owned());
        if let Some(entry) = read_slice_entry("orca", &orca_dir, unit.as_deref()) {
            slices.push(entry);
        }
    }

    let claude_scopes = match app_dirs.first() {
        None => Value::Null,
        Some(app_dir) => {
            let mut scopes = Vec::new();
            if let Ok(entries) = fs::read_dir(app_dir) {
                let mut paths: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_dir()
                            && p.file_name()
                                .map(|n| {
                                    let s = n.to_string_lossy();
                                    s.starts_with("app") && s.contains("com.anthropic.Claude-") && s.ends_with(".scope")
                                })
                                .unwrap_or(false)
                    })
                    .collect();
                paths.sort();
                for scope_dir in paths {
                    let mut state = "ok";
                    let cur_kb = match read_text_opt(&scope_dir.join("memory.current"))
                        .and_then(|s| s.trim().parse::<u64>().ok())
                    {
                        Some(b) => json!(b / 1024),
                        None => {
                            state = "unavailable";
                            Value::Null
                        }
                    };
                    let peak_kb = read_text_opt(&scope_dir.join("memory.peak"))
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .map(|b| json!(b / 1024))
                        .unwrap_or(Value::Null);
                    let process_count = match read_text_opt(&scope_dir.join("cgroup.procs")) {
                        Some(t) => json!(t.lines().filter(|l| !l.trim().is_empty()).count()),
                        None => {
                            state = "unavailable";
                            Value::Null
                        }
                    };
                    let unit = scope_dir
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    scopes.push(json!({
                        "unit": unit,
                        "memory_current_kb": cur_kb,
                        "memory_peak_kb": peak_kb,
                        "process_count": process_count,
                        "state": state,
                    }));
                }
            }
            Value::Array(scopes)
        }
    };

    (slices, claude_scopes)
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn open_lock_file(lock_path: &Path) -> io::Result<File> {
    let c_path = CString::new(lock_path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "lock path contains NUL"))?;
    // SAFETY: c_path is NUL-terminated; O_NOFOLLOW prevents symlink following.
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o666,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let info = file.metadata()?;
    if !info.file_type().is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "sample lock is not a regular file"));
    }
    if unsafe { libc::flock(fd, libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let current = fs::symlink_metadata(lock_path)?;
    if (current.dev(), current.ino()) != (info.dev(), info.ino()) {
        return Err(io::Error::new(io::ErrorKind::Other, "sample lock changed while acquiring it"));
    }
    Ok(file)
}

struct PendingGuard(Option<PathBuf>);
impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            let _ = fs::remove_file(p);
        }
    }
}

fn atomic_sample_append(destination: &Path, line: &str) -> io::Result<()> {
    let mut lock_os = destination.as_os_str().to_os_string();
    lock_os.push(".lock");
    let lock_path = PathBuf::from(lock_os);
    let mut lock_file = open_lock_file(&lock_path)?;

    let mut marker = String::new();
    lock_file.read_to_string(&mut marker)?;
    let marker = marker.trim_end_matches('\n');
    if !marker.is_empty() && !marker.starts_with(LOCK_MARKER_PREFIX) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "unrecognized sample lock file"));
    }

    let mut pending_os = destination.as_os_str().to_os_string();
    pending_os.push(".bb-sample.pending");
    let pending_path = PathBuf::from(pending_os);

    if let Ok(meta) = fs::symlink_metadata(&pending_path) {
        let uid = unsafe { libc::geteuid() };
        let expected = format!("{LOCK_MARKER_PREFIX}{}:{}", meta.dev(), meta.ino());
        if meta.file_type().is_symlink()
            || !meta.file_type().is_file()
            || meta.uid() != uid
            || meta.nlink() != 1
            || marker != expected
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unrecognized sample staging file"));
        }
        fs::remove_file(&pending_path)?;
    }

    let c_pending = CString::new(pending_path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "pending path contains NUL"))?;
    let pfd = unsafe {
        libc::open(
            c_pending.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if pfd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut pending_file = unsafe { File::from_raw_fd(pfd) };
    let mut guard = PendingGuard(Some(pending_path.clone()));

    let pmeta = pending_file.metadata()?;
    lock_file.set_len(0)?;
    lock_file.seek(SeekFrom::Start(0))?;
    writeln!(lock_file, "{LOCK_MARKER_PREFIX}{}:{}", pmeta.dev(), pmeta.ino())?;
    lock_file.flush()?;

    if let Ok(dmeta) = fs::symlink_metadata(destination) {
        let mut src = File::open(destination)?;
        let len = dmeta.len();
        if len > 0 {
            src.seek(SeekFrom::End(-1))?;
            let mut last = [0u8; 1];
            src.read_exact(&mut last)?;
            if last[0] != b'\n' {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "sample file ends with an incomplete record",
                ));
            }
            src.seek(SeekFrom::Start(0))?;
            io::copy(&mut src, &mut pending_file)?;
        }
        let _ = fs::set_permissions(&pending_path, dmeta.permissions());
    } else {
        let _ = fs::set_permissions(&pending_path, fs::Permissions::from_mode(0o644));
    }

    pending_file.write_all(line.as_bytes())?;
    pending_file.write_all(b"\n")?;
    pending_file.flush()?;
    pending_file.sync_all()?;
    drop(pending_file);

    fs::rename(&pending_path, destination)?;
    guard.0 = None;
    Ok(())
}

fn build_sample(cfg: &Config, now: &TimeInfo) -> Value {
    let meminfo = parse_meminfo(&cfg.proc_root);
    let mem_free_kb = meminfo.get("MemFree").copied();
    let mem_avail_kb = meminfo.get("MemAvailable").copied();
    let mem_total_kb = meminfo.get("MemTotal").copied();
    let swap_free_kb = meminfo.get("SwapFree").copied();
    let swap_total_kb = meminfo.get("SwapTotal").copied();
    let committed_as = meminfo.get("Committed_AS").copied();

    let commit_pct = match (mem_total_kb, swap_total_kb, committed_as) {
        (Some(mt), st, Some(c)) if mt + st.unwrap_or(0) > 0 => {
            Some(round2((c as f64) * 100.0 / ((mt + st.unwrap_or(0)) as f64)))
        }
        _ => None,
    };

    let (mem_some, mem_full) = parse_psi_file(&cfg.psi_root.join("memory"));
    let (io_some, _) = parse_psi_file(&cfg.psi_root.join("io"));
    let (cpu_some, _) = parse_psi_file(&cfg.psi_root.join("cpu"));

    let load1 = parse_load1(&cfg.proc_root);
    let boot_id = read_text_opt(&cfg.proc_root.join("sys/kernel/random/boot_id"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let red = parse_net_dev(&cfg.proc_root);
    let cpu_jiffies = parse_cpu_jiffies(&cfg.proc_root);

    let procs = collect_procs(&cfg.proc_root);
    let zombies = procs.iter().filter(|p| p.state == 'Z').count() as u64;

    // top_rss: top 5 by rss_kb
    let mut rss_candidates: Vec<&ProcEntry> = procs
        .iter()
        .filter(|p| p.rss_kb > 0 && p.starttime_ticks.is_some())
        .collect();
    rss_candidates.sort_by(|a, b| b.rss_kb.cmp(&a.rss_kb).then_with(|| a.pid.cmp(&b.pid)));
    let top_rss: Vec<Value> = rss_candidates
        .into_iter()
        .take(TOP_N)
        .map(|p| {
            json!({
                "rss_kb": p.rss_kb,
                "pid": p.pid,
                "comm": p.comm,
                "unit": p.unit,
                "starttime_ticks": p.starttime_ticks.unwrap_or(0),
            })
        })
        .collect();

    // pidio: VmSize growth > 256 MiB compared to vsz_prev
    let vsz_prev_path = cfg.data_dir.join("vsz_prev");
    let vsz_prev = read_vsz_prev(&vsz_prev_path);
    let mut pidio_items: Vec<(u64, bool, &ProcEntry)> = Vec::new();
    if !vsz_prev.is_empty() {
        for p in &procs {
            let (growth, is_new) = match vsz_prev.get(&p.pid) {
                Some(&prev) => (p.vsz_kb.saturating_sub(prev), false),
                None => (p.vsz_kb, true),
            };
            if growth > PIDIO_MIN_GROWTH_KB {
                pidio_items.push((growth, is_new, p));
            }
        }
        pidio_items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.pid.cmp(&b.2.pid)));
    }
    let pidio: Vec<Value> = pidio_items
        .into_iter()
        .take(TOP_N)
        .map(|(growth, is_new, p)| {
            json!({
                "pid": p.pid,
                "crecio_kb": growth,
                "comm": p.comm,
                "unit": p.unit,
                "nuevo": is_new,
            })
        })
        .collect();

    // cpu_top and swap rates compared to cpu_prev
    let (pswpin_opt, pswpout_opt) = parse_vmstat_swap(&cfg.vmstat_path);
    let cpu_prev_path = cfg.data_dir.join("cpu_prev");
    let cpu_prev = read_cpu_prev(&cpu_prev_path);

    let mut cpu_items: Vec<(u64, bool, &ProcEntry)> = Vec::new();
    let mut in_pag_s = 0.0_f64;
    let mut out_pag_s = 0.0_f64;

    if let Some(prev) = &cpu_prev {
        let dt = now.epoch_s - prev.epoch_s;
        if dt > 0 {
            for p in &procs {
                let (delta, is_new) = match prev.cpu_by_pid.get(&p.pid) {
                    Some(&old_s) => {
                        if p.cpu_s > old_s {
                            (p.cpu_s - old_s, false)
                        } else {
                            (0, false)
                        }
                    }
                    None => (p.cpu_s, true),
                };
                if delta > 0 {
                    cpu_items.push((delta, is_new, p));
                }
            }
            cpu_items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.pid.cmp(&b.2.pid)));

            if let Some(cur_in) = pswpin_opt {
                if cur_in > prev.pswpin {
                    in_pag_s = round1((cur_in - prev.pswpin) as f64 / dt as f64);
                }
            }
            if let Some(cur_out) = pswpout_opt {
                if cur_out > prev.pswpout {
                    out_pag_s = round1((cur_out - prev.pswpout) as f64 / dt as f64);
                }
            }
        }
    }

    let dt_s = cpu_prev.as_ref().map(|p| now.epoch_s - p.epoch_s).unwrap_or(0).max(1) as f64;
    let cpu_top: Vec<Value> = cpu_items
        .into_iter()
        .take(TOP_N)
        .map(|(delta, is_new, p)| {
            json!({
                "pid": p.pid,
                "cpu_s": delta,
                "pct_nucleo": round1(100.0 * (delta as f64) / dt_s),
                "comm": p.comm,
                "unit": p.unit,
                "nuevo": is_new,
            })
        })
        .collect();

    // swap.top: top 5 by swap_kb > 0
    let mut swap_candidates: Vec<&ProcEntry> = procs.iter().filter(|p| p.swap_kb > 0).collect();
    swap_candidates.sort_by(|a, b| b.swap_kb.cmp(&a.swap_kb).then_with(|| a.pid.cmp(&b.pid)));
    let swap_top: Vec<Value> = swap_candidates
        .into_iter()
        .take(TOP_N)
        .map(|p| {
            json!({
                "pid": p.pid,
                "swap_kb": p.swap_kb,
                "comm": p.comm,
                "unit": p.unit,
            })
        })
        .collect();

    let (slices, claude_scopes) = collect_slices(&cfg.cgroup_root);

    if !cfg.dry_run {
        let mut vsz_buf = String::new();
        for p in &procs {
            use std::fmt::Write as _;
            let _ = writeln!(vsz_buf, "{} {} {}", p.pid, p.vsz_kb, p.comm);
        }
        let _ = write_state_atomic(&vsz_prev_path, &vsz_buf);

        let mut cpu_buf = format!(
            "# {} {} {}\n",
            now.epoch_s,
            pswpin_opt.unwrap_or(0),
            pswpout_opt.unwrap_or(0)
        );
        for p in &procs {
            use std::fmt::Write as _;
            let _ = writeln!(cpu_buf, "{} {} {}", p.pid, p.cpu_s, p.comm);
        }
        let _ = write_state_atomic(&cpu_prev_path, &cpu_buf);
    }

    json!({
        "ts": now.iso_ts,
        "boot_id": boot_id,
        "mem_free_kb": mem_free_kb,
        "mem_avail_kb": mem_avail_kb,
        "commit_pct": commit_pct,
        "zombies": zombies,
        "load1": load1,
        "top_rss": top_rss,
        "pidio": pidio,
        "cpu_top": cpu_top,
        "slices": slices,
        "claude_scopes": claude_scopes,
        "swap": {
            "free_kb": swap_free_kb,
            "total_kb": swap_total_kb,
            "in_pag_s": in_pag_s,
            "out_pag_s": out_pag_s,
            "top": swap_top,
        },
        "psi": {
            "mem_some": mem_some,
            "mem_full": mem_full,
            "io_some": io_some,
            "cpu_some": cpu_some,
        },
        "red": red,
        "cpu_jiffies": cpu_jiffies,
    })
}

fn run() -> Result<(), String> {
    let cfg = Config::from_env_and_args()?;
    let now = current_time_info();

    if !cfg.dry_run {
        let samples_dir = cfg.data_dir.join("samples");
        fs::create_dir_all(&samples_dir)
            .map_err(|e| format!("failed to create {}: {e}", samples_dir.display()))?;
        let _ = fs::set_permissions(&cfg.data_dir, fs::Permissions::from_mode(0o700));
    }

    let sample = build_sample(&cfg, &now);
    let line = serde_json::to_string(&sample)
        .map_err(|e| format!("failed to serialize sample: {e}"))?;

    if cfg.dry_run {
        println!("{line}");
        return Ok(());
    }

    let dest = cfg.data_dir.join("samples").join(format!("{}.jsonl", now.date_ymd));
    atomic_sample_append(&dest, &line)
        .map_err(|e| format!("failed to append sample to {}: {e}", dest.display()))?;
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("[bb-sample] {err}");
        std::process::exit(1);
    }
}
