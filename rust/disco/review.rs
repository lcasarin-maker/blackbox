//! Read-only cleanup review: it walks metadata and proposes. It has no way to change what it looks at.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Directories up to this many levels below a scan root are listed on their own; deeper ones add to their ancestor.
const GROUP_DEPTH: usize = 2;
const TOP: usize = 50;

struct Unit {
    path: PathBuf,
    cache: bool,
    bytes: u64,
    newest: i64,
}

/// Only what a tool rebuilds or downloads again; anything in doubt needs a decision.
fn is_cache(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let parent = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
    matches!(name, "node_modules" | "__pycache__" | "_cacache")
        || (parent == ".cache" && name != "huggingface")
        || (parent == ".cargo" && name == "registry")
        || fs::symlink_metadata(path.join("CACHEDIR.TAG")).is_ok_and(|m| m.is_file())
}

fn lower_priority() {
    // SAFETY: both calls take integers only and affect the calling process. 3 << 13 is the idle I/O class.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
        libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
    }
}

/// Returns the report text; the caller decides where it goes. `used` is what the filesystem reports as taken.
pub fn build_report(root: &Path, scan_roots: &[PathBuf], used: u64, budget: Duration, now: u64) -> io::Result<String> {
    lower_priority();
    let device = fs::metadata(root)?.dev();
    let started = Instant::now();
    let mut units: HashMap<PathBuf, Unit> = HashMap::new();
    let mut seen_dirs = HashSet::new();
    let mut seen_links = HashSet::new();
    let (mut unreadable, mut timed_out, mut invalid_roots) = (0u64, false, 0u64);

    'roots: for scan_root in scan_roots {
        // (directory, unit it adds to, levels below the scan root)
        let mut stack = vec![(scan_root.clone(), scan_root.clone(), 0)];
        while let Some((dir, inherited, depth)) = stack.pop() {
            if started.elapsed() >= budget {
                timed_out = true;
                break 'roots;
            }
            let Ok(meta) = fs::symlink_metadata(&dir) else {
                unreadable += 1;
                continue;
            };
            if depth == 0 && !meta.is_dir() {
                invalid_roots += 1;
                continue;
            }
            if !meta.is_dir() || meta.dev() != device || !seen_dirs.insert(meta.ino()) {
                continue;
            }
            let inside_cache = units.get(&inherited).is_some_and(|u| u.cache);
            let cache = !inside_cache && is_cache(&dir);
            let key = if !inside_cache && (cache || depth <= GROUP_DEPTH) { dir.clone() } else { inherited };
            let unit = units.entry(key.clone()).or_insert_with(|| Unit { path: key.clone(), cache, bytes: 0, newest: 0 });
            unit.bytes += meta.blocks() * 512;
            unit.newest = unit.newest.max(meta.mtime());
            let Ok(entries) = fs::read_dir(&dir) else {
                unreadable += 1;
                continue;
            };
            for entry in entries {
                if started.elapsed() >= budget {
                    timed_out = true;
                    break 'roots;
                }
                // `DirEntry::metadata` does not follow symbolic links.
                let Ok((path, meta)) = entry.and_then(|e| Ok((e.path(), e.metadata()?))) else {
                    unreadable += 1;
                    continue;
                };
                if meta.is_dir() {
                    stack.push((path, key.clone(), depth + 1));
                } else if meta.is_file() && meta.dev() == device && (meta.nlink() < 2 || seen_links.insert(meta.ino())) {
                    unit.bytes += meta.blocks() * 512;
                    unit.newest = unit.newest.max(meta.mtime());
                }
            }
        }
    }

    let mut ranked: Vec<Unit> = units.into_values().collect();
    let walked: u64 = ranked.iter().map(|u| u.bytes).sum();
    ranked.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));

    let mut text = String::from("# Revisión de limpieza de disco\n\nSólo lectura: nada se borró ni se movió.\n");
    if timed_out {
        text.push_str("MEDICIÓN PARCIAL: se agotó el tiempo; los tamaños son mínimos y falta parte del árbol.\n");
    }
    if invalid_roots > 0 {
        text.push_str(&format!("MEDICIÓN PARCIAL: {invalid_roots} raíces no son directorios o son enlaces simbólicos.\n"));
    }
    if unreadable > 0 {
        text.push_str(&format!("MEDICIÓN PARCIAL: {unreadable} rutas sin permiso o ilegibles.\n"));
    }
    text.push_str(&format!(
        "Recorrido: {walked} bytes de {used} usados en el disco ({:.1} %).\n",
        walked as f64 * 100.0 / used.max(1) as f64
    ));
    text.push_str("\nbytes\tdías sin cambios\tclase\truta\n");
    for unit in ranked.iter().take(TOP) {
        let age = (now as i64 - unit.newest).max(0) / 86400;
        let class = if unit.cache { "caché regenerable" } else { "requiere decisión" };
        let path: String = unit.path.to_string_lossy().chars().map(|c| if c.is_control() { '?' } else { c }).collect();
        text.push_str(&format!("{}\t{age}\t{class}\t{path}\n", unit.bytes));
    }
    Ok(text)
}
