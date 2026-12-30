//! Lightweight disk-growth attribution: hot-directory deltas and `/proc/<pid>/io` net writes in rotated JSONL.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct AttribConfig {
    pub proc_root: PathBuf,
    pub hot_roots: Vec<PathBuf>,
    pub max_depth: usize,
    pub dir_delta_min_bytes: u64,
    pub proc_delta_min_bytes: u64,
    pub max_log_bytes: u64,
    pub scan_budget: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcSample {
    pub pid: u32,
    pub starttime: u64,
    pub comm: String,
    pub cwd: String,
    pub net_write_bytes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct AttribDelta {
    pub dirs: Vec<(String, u64)>,
    pub procs: Vec<(u32, String, String, u64)>,
    pub logged: bool,
}

impl AttribConfig {
    pub fn default_for(root: &Path) -> Self {
        let hot_roots = if root == Path::new("/") {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            let mut roots = Vec::new();
            if !home.as_os_str().is_empty() {
                roots.push(home.join("projects"));
                roots.push(home.join("scratch"));
                roots.push(home.join("data"));
            }
            roots.push(PathBuf::from("/tmp"));
            roots
        } else {
            vec![root.to_path_buf()]
        };
        Self {
            proc_root: PathBuf::from("/proc"),
            hot_roots,
            max_depth: 3,
            dir_delta_min_bytes: 50 * 1024 * 1024,
            proc_delta_min_bytes: 100 * 1024 * 1024,
            max_log_bytes: 2 * 1024 * 1024,
            scan_budget: Duration::from_secs(10),
        }
    }
}

fn walk_dir_bytes(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    root_dev: u64,
    deadline: Instant,
    out: &mut HashMap<String, u64>,
) -> u64 {
    if Instant::now() >= deadline {
        return 0;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return 0,
    };
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        if Instant::now() >= deadline {
            break;
        }
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() || meta.dev() != root_dev {
            continue;
        }
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.is_dir() {
            total = total.saturating_add(walk_dir_bytes(&path, depth + 1, max_depth, root_dev, deadline, out));
        }
    }
    if depth <= max_depth {
        out.insert(dir.to_string_lossy().into_owned(), total);
    }
    total
}

/// Measure directory byte totals up to `max_depth` within each hot root without crossing mount points.
pub fn dir_sizes(roots: &[PathBuf], max_depth: usize, budget: Duration) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    let deadline = Instant::now() + budget;
    for root in roots {
        if Instant::now() >= deadline {
            break;
        }
        let meta = match fs::symlink_metadata(root) {
            Ok(m) if m.is_dir() => m,
            _ => continue,
        };
        walk_dir_bytes(root, 0, max_depth, meta.dev(), deadline, &mut out);
    }
    out
}

fn parse_stat_comm_start(raw: &str) -> Option<(String, u64)> {
    let open = raw.find('(')?;
    let close = raw.rfind(')')?;
    if close <= open {
        return None;
    }
    let comm = raw[open + 1..close].to_string();
    let rest: Vec<&str> = raw[close + 2..].split_whitespace().collect();
    let starttime = rest.get(19)?.parse::<u64>().ok()?;
    Some((comm, starttime))
}

fn parse_io_net_write(raw: &str) -> Option<u64> {
    let mut write_bytes: Option<u64> = None;
    let mut cancelled: u64 = 0;
    for line in raw.lines() {
        if let Some(val) = line.strip_prefix("write_bytes:") {
            write_bytes = val.trim().parse::<u64>().ok();
        } else if let Some(val) = line.strip_prefix("cancelled_write_bytes:") {
            cancelled = val.trim().parse::<u64>().unwrap_or(0);
        }
    }
    Some(write_bytes?.saturating_sub(cancelled))
}

/// Snapshot `/proc/<pid>/io` net written bytes (`write_bytes - cancelled_write_bytes`) keyed by `(pid, starttime)`.
pub fn proc_io_snapshot(proc_root: &Path) -> Vec<ProcSample> {
    let entries = match fs::read_dir(proc_root) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else { continue };
        let Ok(pid) = pid_str.parse::<u32>() else { continue };
        let pdir = entry.path();
        let Ok(io_raw) = fs::read_to_string(pdir.join("io")) else { continue };
        let Some(net_write_bytes) = parse_io_net_write(&io_raw) else { continue };
        let Ok(stat_raw) = fs::read_to_string(pdir.join("stat")) else { continue };
        let Some((comm, starttime)) = parse_stat_comm_start(&stat_raw) else { continue };
        let cwd = fs::read_link(pdir.join("cwd"))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(ProcSample { pid, starttime, comm, cwd, net_write_bytes });
    }
    out
}

fn append_rotated_jsonl(log_path: &Path, line: &[u8], max_bytes: u64) -> std::io::Result<()> {
    if let Ok(meta) = fs::metadata(log_path)
        && meta.len() >= max_bytes
    {
        let backup = log_path.with_extension("jsonl.1");
        let _ = fs::rename(log_path, &backup);
    }
    let mut file = OpenOptions::new().create(true).append(true).open(log_path)?;
    file.write_all(line)?;
    file.write_all(b"\n")
}

/// Compute growth deltas since `atribucion_prev.json`, log to `crecimiento_disco.jsonl` if non-empty, and save baseline.
pub fn record_growth(state_dir: &Path, cfg: &AttribConfig, now: u64) -> Result<AttribDelta, String> {
    fs::create_dir_all(state_dir).map_err(|e| format!("attrib state_dir: {e}"))?;
    let prev_path = state_dir.join("atribucion_prev.json");
    let prev: Value = fs::read(&prev_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);

    let prev_dirs: HashMap<String, u64> = prev["dirs"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_u64()?)))
        .collect();
    let prev_procs: HashMap<(u32, u64), u64> = prev["procs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some(((p[0].as_u64()? as u32, p[1].as_u64()?), p[2].as_u64()?)))
        .collect();

    let cur_dirs = dir_sizes(&cfg.hot_roots, cfg.max_depth, cfg.scan_budget);
    let cur_procs = proc_io_snapshot(&cfg.proc_root);

    let mut dir_deltas: Vec<(String, u64)> = if prev_dirs.is_empty() {
        Vec::new()
    } else {
        cur_dirs
            .iter()
            .filter_map(|(path, &bytes)| {
                let delta = bytes.saturating_sub(prev_dirs.get(path).copied().unwrap_or(0));
                (delta >= cfg.dir_delta_min_bytes).then(|| (path.clone(), delta))
            })
            .collect()
    };
    dir_deltas.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    dir_deltas.truncate(15);

    let mut proc_deltas: Vec<(u32, String, String, u64)> = if prev == Value::Null {
        Vec::new()
    } else {
        cur_procs
            .iter()
            .filter_map(|p| {
                let base = prev_procs.get(&(p.pid, p.starttime)).copied().unwrap_or(0);
                let delta = p.net_write_bytes.saturating_sub(base);
                (delta >= cfg.proc_delta_min_bytes).then(|| (p.pid, p.comm.clone(), p.cwd.clone(), delta))
            })
            .collect()
    };
    proc_deltas.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
    proc_deltas.truncate(10);

    let logged = !dir_deltas.is_empty() || !proc_deltas.is_empty();
    if logged {
        let entry = json!({
            "ts": now,
            "dirs": dir_deltas.iter().map(|(p, d)| json!({"path": p, "delta_bytes": d})).collect::<Vec<_>>(),
            "procs": proc_deltas.iter().map(|(pid, comm, cwd, d)| json!({
                "pid": pid, "comm": comm, "cwd": cwd, "delta_bytes": d
            })).collect::<Vec<_>>(),
        });
        append_rotated_jsonl(
            &state_dir.join("crecimiento_disco.jsonl"),
            entry.to_string().as_bytes(),
            cfg.max_log_bytes,
        )
        .map_err(|e| format!("attrib jsonl: {e}"))?;
    }

    let next_state = json!({
        "ts": now,
        "dirs": cur_dirs,
        "procs": cur_procs.iter().map(|p| json!([p.pid, p.starttime, p.net_write_bytes])).collect::<Vec<_>>(),
    });
    super::write_own(&prev_path, next_state.to_string().as_bytes())
        .map_err(|e| format!("attrib prev state: {e}"))?;

    Ok(AttribDelta { dirs: dir_deltas, procs: proc_deltas, logged })
}
