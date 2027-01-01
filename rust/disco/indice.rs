//! Multi-device filesystem index stored in SQLite via `/usr/bin/sqlite3`.
//! Walks configured roots without following symlinks, skips regenerable caches,
//! and imports external JSONL manifests into the same table.

use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_SQLITE3: &str = "/usr/bin/sqlite3";
const DEFAULT_DB_REL: &str = "data/blackbox/indices/multi_device.db";
const DEFAULT_WD_MOUNT: &str = "/mnt/elements";
const DEFAULT_QUERY_LIMIT: usize = 200;
const SKIP_DIRS: [&str; 12] = [
    "target",
    "node_modules",
    "__pycache__",
    ".venv",
    "rustic-atom",
    "staging-pre-reset",
    "lost+found",
    ".cache",
    ".cargo",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
];
const INSERT_BATCH_ROWS: usize = 500;

/// An entry loaded from an external JSONL manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ManifestEntry {
    rel_path: String,
    size_bytes: u64,
    mtime_epoch: i64,
    kind: String,
    owner_guess: String,
}

#[derive(Clone, Debug)]
struct RootSummary {
    device: String,
    root_label: String,
    source: &'static str,
    entries: usize,
    total_bytes: u64,
}

fn check_sqlite(sqlite_bin: &Path) -> Result<(), String> {
    match fs::metadata(sqlite_bin) {
        Ok(m) if m.is_file() => Ok(()),
        Ok(_) => Err(format!("COULD_NOT_RUN: {} is not a regular file", sqlite_bin.display())),
        Err(e) => Err(format!("COULD_NOT_RUN: {} unavailable ({})", sqlite_bin.display(), e.kind())),
    }
}

fn default_db_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).ok_or("HOME is unset or empty")?;
    Ok(PathBuf::from(home).join(DEFAULT_DB_REL))
}

fn device_for_label(label: &str) -> String {
    if label.starts_with("atom-") {
        "atom".to_string()
    } else {
        label.to_string()
    }
}

fn owner_guess(rel_path: &str) -> String {
    match rel_path.split_once('/') {
        Some((first, _)) if !first.is_empty() => first.to_string(),
        _ => "_root".to_string(),
    }
}

fn is_mountpoint(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    let Ok(parent_meta) = fs::metadata(parent) else {
        return false;
    };
    meta.dev() != parent_meta.dev()
}

fn default_roots(skipped_unmounted: &mut Vec<String>) -> Result<Vec<(String, PathBuf)>, String> {
    let home = PathBuf::from(
        std::env::var_os("HOME").filter(|h| !h.is_empty()).ok_or("HOME is unset or empty")?,
    );
    let mut roots = Vec::new();
    for (label, path) in [
        ("atom-projects", home.join("projects")),
        ("atom-data", home.join("data")),
        ("atom-scratch", home.join("scratch")),
    ] {
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            roots.push((label.to_string(), path));
        }
    }
    let wd = PathBuf::from(DEFAULT_WD_MOUNT);
    if is_mountpoint(&wd) {
        roots.push(("wd-elements".to_string(), wd));
    } else {
        skipped_unmounted.push(format!("wd-elements={DEFAULT_WD_MOUNT}"));
    }
    Ok(roots)
}

fn parse_label_path(raw: &OsString, flag: &str) -> Result<(String, PathBuf), String> {
    let s = raw.to_str().ok_or_else(|| format!("{flag}: non-UTF-8 argument"))?;
    let (label, path) = s
        .split_once('=')
        .ok_or_else(|| format!("{flag}: expected LABEL=PATH, got {s}"))?;
    if label.is_empty() || path.is_empty() {
        return Err(format!("{flag}: label and path must be non-empty"));
    }
    if label.contains('\0') || path.contains('\0') {
        return Err(format!("{flag}: value contains NUL byte"));
    }
    Ok((label.to_string(), PathBuf::from(path)))
}

const SKIP_BACKUP_SUBDIRS: [&str; 5] = [
    "agent-histories",
    "home-config",
    "home-extras",
    "home-local-share",
    "scratch-durable",
];

fn should_skip_dir(parent_name: Option<&str>, name: &str) -> bool {
    SKIP_DIRS.contains(&name)
        || (name == "objects" && parent_name == Some(".git"))
        || (parent_name == Some("atom") && SKIP_BACKUP_SUBDIRS.contains(&name))
}

fn walk_dir_stream(
    dir: &Path,
    rel_prefix: &str,
    parent_name: Option<&str>,
    emit: &mut impl FnMut(&str, &str, u64, i64, &str) -> Result<(), String>,
) -> Result<(), String> {
    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Ok(()),
        Err(e) => return Err(format!("read_dir {}: {e}", dir.display())),
    };
    let mut dir_entries: Vec<_> = read_dir.flatten().collect();
    dir_entries.sort_by_key(|e| e.file_name());

    for entry in dir_entries {
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy();
        if name.contains('\0') {
            continue;
        }
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }
        let rel_path = if rel_prefix.is_empty() {
            name.to_string()
        } else {
            format!("{rel_prefix}/{name}")
        };
        if ft.is_dir() {
            if should_skip_dir(parent_name, &name) {
                continue;
            }
            let owner = owner_guess(&rel_path);
            emit(&rel_path, "dir", 0, meta.mtime(), &owner)?;
            walk_dir_stream(&path, &rel_path, Some(&name), emit)?;
        } else if ft.is_file() {
            let owner = owner_guess(&rel_path);
            emit(&rel_path, "file", meta.len(), meta.mtime(), &owner)?;
        }
    }
    Ok(())
}

fn load_manifest(label: &str, path: &Path) -> Result<(String, Vec<ManifestEntry>), String> {
    let device = device_for_label(label);
    let file = File::open(path).map_err(|e| format!("manifest {}: {e}", path.display()))?;
    let reader = BufReader::new(file);
    let mut entries = Vec::new();
    for (idx, line_res) in reader.lines().enumerate() {
        let line = line_res.map_err(|e| format!("manifest {} line {}: {e}", path.display(), idx + 1))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("manifest {} line {}: invalid JSON ({e})", path.display(), idx + 1))?;
        let rel_path = v
            .get("rel_path")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("manifest {} line {}: missing rel_path", path.display(), idx + 1))?;
        if rel_path.is_empty() || rel_path.contains('\0') {
            return Err(format!("manifest {} line {}: invalid rel_path", path.display(), idx + 1));
        }
        let size_bytes = v
            .get("size_bytes")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("manifest {} line {}: missing size_bytes", path.display(), idx + 1))?;
        let mtime_epoch = v
            .get("mtime_epoch")
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("manifest {} line {}: missing mtime_epoch", path.display(), idx + 1))?;
        let kind = v.get("kind").and_then(Value::as_str).unwrap_or("file");
        if kind.contains('\0') {
            return Err(format!("manifest {} line {}: invalid kind", path.display(), idx + 1));
        }
        let owner = match v.get("owner_guess").and_then(Value::as_str) {
            Some(o) if !o.is_empty() && !o.contains('\0') => o.to_string(),
            _ => owner_guess(rel_path),
        };
        entries.push(ManifestEntry {
            rel_path: rel_path.to_string(),
            size_bytes,
            mtime_epoch,
            kind: kind.to_string(),
            owner_guess: owner,
        });
    }
    Ok((device, entries))
}

fn sql_literal(s: &str) -> String {
    if s.bytes().any(|b| b == b'\n' || b == b'\r' || b == 0) {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut out = String::with_capacity(s.len() * 2 + 16);
        out.push_str("CAST(X'");
        for b in s.bytes() {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out.push_str("' AS TEXT)");
        return out;
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn sql_like_substring(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len() + 2);
    out.push('%');
    for ch in pattern.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out.push('%');
    out
}

const SCHEMA_SQL: &str = "\
PRAGMA journal_mode=WAL;
PRAGMA synchronous=NORMAL;
PRAGMA temp_store=MEMORY;
PRAGMA cache_size=-65536;
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS entries (
    device TEXT NOT NULL,
    root_label TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    mtime_epoch INTEGER NOT NULL,
    kind TEXT NOT NULL,
    owner_guess TEXT NOT NULL,
    PRIMARY KEY (device, root_label, rel_path)
);
CREATE TABLE IF NOT EXISTS scans (
    device TEXT NOT NULL,
    root_label TEXT NOT NULL,
    last_scan_epoch INTEGER NOT NULL,
    entry_count INTEGER NOT NULL,
    total_bytes INTEGER NOT NULL,
    PRIMARY KEY (device, root_label)
);
CREATE INDEX IF NOT EXISTS idx_entries_rel_path ON entries(rel_path);
CREATE INDEX IF NOT EXISTS idx_entries_device ON entries(device);
";

fn flush_entry_batch(writer: &mut impl Write, batch: &mut Vec<String>) -> Result<(), String> {
    if batch.is_empty() {
        return Ok(());
    }
    writer
        .write_all(
            b"INSERT OR REPLACE INTO entries (device, root_label, rel_path, size_bytes, mtime_epoch, kind, owner_guess) VALUES ",
        )
        .map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;
    for (idx, row) in batch.iter().enumerate() {
        if idx > 0 {
            writer
                .write_all(b",")
                .map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;
        }
        writer
            .write_all(row.as_bytes())
            .map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;
    }
    writer
        .write_all(b";\n")
        .map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;
    batch.clear();
    Ok(())
}

fn write_stream_sqlite(
    sqlite_bin: &Path,
    db_path: &Path,
    scan_epoch: u64,
    roots: &[(String, PathBuf)],
    manifests: &[(String, String, Vec<ManifestEntry>)],
) -> Result<Vec<RootSummary>, String> {
    check_sqlite(sqlite_bin)?;
    if let Some(parent) = db_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }

    let mut child = Command::new(sqlite_bin)
        .args(["-bail", "-batch", "-noheader", "-cmd", ".timeout 5000"])
        .arg(db_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("COULD_NOT_RUN: spawn {}: {e}", sqlite_bin.display()))?;

    let stdin = child.stdin.take().ok_or("COULD_NOT_RUN: sqlite3 stdin unavailable")?;
    let mut writer = BufWriter::with_capacity(256 * 1024, stdin);
    let mut summaries = Vec::with_capacity(roots.len() + manifests.len());

    let stream_result: Result<(), String> = (|| {
        writer
            .write_all(SCHEMA_SQL.as_bytes())
            .map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;

        for (root_label, path) in roots {
            let device = device_for_label(root_label);
            let dev_sql = sql_literal(&device);
            let root_sql = sql_literal(root_label);
            writeln!(
                writer,
                "DELETE FROM entries WHERE device = {dev_sql} AND root_label = {root_sql};"
            )
            .map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;

            let mut count: usize = 0;
            let mut total_bytes: u64 = 0;
            let mut batch: Vec<String> = Vec::with_capacity(INSERT_BATCH_ROWS);
            walk_dir_stream(path, "", None, &mut |rel_path, kind, size_bytes, mtime_epoch, owner| {
                count = count.saturating_add(1);
                total_bytes = total_bytes.saturating_add(size_bytes);
                batch.push(format!(
                    "({dev_sql},{root_sql},{},{size_bytes},{mtime_epoch},{},{})",
                    sql_literal(rel_path),
                    sql_literal(kind),
                    sql_literal(owner),
                ));
                if batch.len() >= INSERT_BATCH_ROWS {
                    flush_entry_batch(&mut writer, &mut batch)?;
                }
                Ok(())
            })?;
            flush_entry_batch(&mut writer, &mut batch)?;

            writeln!(
                writer,
                "INSERT OR REPLACE INTO scans (device, root_label, last_scan_epoch, entry_count, total_bytes) VALUES ({dev_sql}, {root_sql}, {scan_epoch}, {count}, {total_bytes});"
            )
            .map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;
            summaries.push(RootSummary {
                device,
                root_label: root_label.clone(),
                source: "fs",
                entries: count,
                total_bytes,
            });
        }

        for (device, root_label, entries) in manifests {
            let dev_sql = sql_literal(device);
            let root_sql = sql_literal(root_label);
            writeln!(
                writer,
                "DELETE FROM entries WHERE device = {dev_sql} AND root_label = {root_sql};"
            )
            .map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;
            let mut total_bytes: u64 = 0;
            let mut batch: Vec<String> = Vec::with_capacity(INSERT_BATCH_ROWS);
            for entry in entries {
                total_bytes = total_bytes.saturating_add(entry.size_bytes);
                batch.push(format!(
                    "({dev_sql},{root_sql},{},{},{},{},{})",
                    sql_literal(&entry.rel_path),
                    entry.size_bytes,
                    entry.mtime_epoch,
                    sql_literal(&entry.kind),
                    sql_literal(&entry.owner_guess),
                ));
                if batch.len() >= INSERT_BATCH_ROWS {
                    flush_entry_batch(&mut writer, &mut batch)?;
                }
            }
            flush_entry_batch(&mut writer, &mut batch)?;
            writeln!(
                writer,
                "INSERT OR REPLACE INTO scans (device, root_label, last_scan_epoch, entry_count, total_bytes) VALUES ({dev_sql}, {root_sql}, {scan_epoch}, {}, {total_bytes});",
                entries.len(),
            )
            .map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;
            summaries.push(RootSummary {
                device: device.clone(),
                root_label: root_label.clone(),
                source: "manifest",
                entries: entries.len(),
                total_bytes,
            });
        }

        writeln!(writer, "COMMIT;").map_err(|e| format!("sqlite3 stdin write failed: {e}"))?;
        writer.flush().map_err(|e| format!("sqlite3 stdin write failed: {e}"))
    })();

    // If streaming failed before COMMIT, drop stdin so SQLite rolls back the uncommitted transaction.
    drop(writer);

    let mut stderr_buf = Vec::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_end(&mut stderr_buf);
    }
    let status = child
        .wait()
        .map_err(|e| format!("COULD_NOT_RUN: wait sqlite3: {e}"))?;
    if !status.success() {
        let msg = String::from_utf8_lossy(&stderr_buf).trim().to_string();
        return Err(format!("sqlite3 failed ({status}): {msg}"));
    }
    stream_result?;
    Ok(summaries)
}

fn query_sqlite_json(sqlite_bin: &Path, db_path: &Path, sql: &str) -> Result<Vec<Value>, String> {
    check_sqlite(sqlite_bin)?;
    if !db_path.is_file() {
        return Err(format!("COULD_NOT_RUN: index database not found at {}", db_path.display()));
    }
    let mut child = Command::new(sqlite_bin)
        .args(["-bail", "-batch", "-readonly", "-json", "-cmd", ".timeout 5000"])
        .arg(db_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("COULD_NOT_RUN: spawn {}: {e}", sqlite_bin.display()))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(sql.as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("COULD_NOT_RUN: wait sqlite3: {e}"))?;
    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("sqlite3 query failed ({}): {msg}", output.status));
    }
    let trimmed = String::from_utf8_lossy(&output.stdout);
    if trimmed.trim().is_empty() {
        return Ok(Vec::new());
    }
    let parsed: Value = serde_json::from_str(trimmed.trim())
        .map_err(|e| format!("sqlite3 returned invalid JSON: {e}"))?;
    match parsed {
        Value::Array(rows) => Ok(rows),
        _ => Err("sqlite3 JSON output was not an array".to_string()),
    }
}

/// Scan local roots and/or import JSONL manifests atomically into `db_path`.
pub fn scan_with_sqlite(
    sqlite_bin: &Path,
    db_path: &Path,
    roots: &[(String, PathBuf)],
    manifests: &[(String, PathBuf)],
    skipped_unmounted: &[String],
    scan_epoch: u64,
) -> Result<Value, String> {
    check_sqlite(sqlite_bin)?;
    // Validate roots and load manifests before opening the database transaction.
    for (label, path) in roots {
        let meta = fs::symlink_metadata(path)
            .map_err(|e| format!("root {label} ({}): {e}", path.display()))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(format!("root {label} ({}): not a regular directory", path.display()));
        }
    }
    let mut loaded_manifests = Vec::with_capacity(manifests.len());
    for (label, path) in manifests {
        let (device, entries) = load_manifest(label, path)?;
        loaded_manifests.push((device, label.clone(), entries));
    }
    let summaries = write_stream_sqlite(sqlite_bin, db_path, scan_epoch, roots, &loaded_manifests)?;
    let total_entries: usize = summaries.iter().map(|s| s.entries).sum();
    let total_bytes: u64 = summaries.iter().map(|s| s.total_bytes).sum();
    let roots_json: Vec<Value> = summaries
        .iter()
        .map(|s| {
            json!({
                "device": s.device,
                "root_label": s.root_label,
                "source": s.source,
                "entries": s.entries,
                "total_bytes": s.total_bytes,
            })
        })
        .collect();
    Ok(json!({
        "db": db_path.to_string_lossy(),
        "scan_epoch": scan_epoch,
        "roots": roots_json,
        "skipped_unmounted": skipped_unmounted,
        "total_entries": total_entries,
        "total_bytes": total_bytes,
    }))
}

/// Safe case-insensitive substring search over `rel_path`.
pub fn query_with_sqlite(
    sqlite_bin: &Path,
    db_path: &Path,
    pattern: &str,
    device_filter: Option<&str>,
    limit: usize,
) -> Result<Value, String> {
    if pattern.contains('\0') {
        return Err("query pattern contains NUL byte".to_string());
    }
    if let Some(d) = device_filter
        && d.contains('\0')
    {
        return Err("device filter contains NUL byte".to_string());
    }
    let like_pat = sql_literal(&sql_like_substring(pattern));
    let mut sql = format!(
        "SELECT device, root_label, rel_path, size_bytes, mtime_epoch, kind, owner_guess \
         FROM entries WHERE lower(rel_path) LIKE lower({like_pat}) ESCAPE '\\'"
    );
    if let Some(dev) = device_filter {
        let dev_sql = sql_literal(dev);
        sql.push_str(&format!(" AND (device = {dev_sql} OR root_label = {dev_sql})"));
    }
    sql.push_str(&format!(" ORDER BY device, root_label, rel_path LIMIT {limit};\n"));
    let rows = query_sqlite_json(sqlite_bin, db_path, &sql)?;
    Ok(json!({
        "db": db_path.to_string_lossy(),
        "pattern": pattern,
        "device": device_filter,
        "count": rows.len(),
        "results": rows,
    }))
}

/// Per-device entry counts, total bytes, and last scan timestamp.
pub fn stats_with_sqlite(sqlite_bin: &Path, db_path: &Path) -> Result<Value, String> {
    let devices_sql = "\
SELECT device,
       COALESCE(SUM(entry_count), 0) AS entries,
       COALESCE(SUM(total_bytes), 0) AS total_bytes,
       COALESCE(MAX(last_scan_epoch), 0) AS last_scan_epoch,
       COUNT(*) AS roots
FROM scans
GROUP BY device
ORDER BY device;
";
    let totals_sql = "\
SELECT COALESCE(SUM(entry_count), 0) AS total_entries,
       COALESCE(SUM(total_bytes), 0) AS total_bytes,
       COALESCE(MAX(last_scan_epoch), 0) AS last_scan_epoch
FROM scans;
";
    let devices = query_sqlite_json(sqlite_bin, db_path, devices_sql)?;
    let totals = query_sqlite_json(sqlite_bin, db_path, totals_sql)?;
    let t = totals.first();
    Ok(json!({
        "db": db_path.to_string_lossy(),
        "devices": devices,
        "total_entries": t.and_then(|v| v["total_entries"].as_u64()).unwrap_or(0),
        "total_bytes": t.and_then(|v| v["total_bytes"].as_u64()).unwrap_or(0),
        "last_scan_epoch": t.and_then(|v| v["last_scan_epoch"].as_u64()).unwrap_or(0),
    }))
}

pub fn cli(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let sqlite_bin = Path::new(DEFAULT_SQLITE3);
    let sub = args.next();
    match sub.as_deref().and_then(|s| s.to_str()) {
        Some("scan") => cli_scan(args, sqlite_bin),
        Some("query") => cli_query(args, sqlite_bin),
        Some("stats") => cli_stats(args, sqlite_bin),
        _ => super::usage(),
    }
}

fn cli_scan(mut args: impl Iterator<Item = OsString>, sqlite_bin: &Path) -> ExitCode {
    let mut db_path: Option<PathBuf> = None;
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    let mut manifests: Vec<(String, PathBuf)> = Vec::new();
    let mut as_json = false;

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => as_json = true,
            Some("--db") => match args.next() {
                Some(v) => db_path = Some(PathBuf::from(v)),
                None => return super::usage(),
            },
            Some("--root") => match args.next() {
                Some(v) => match parse_label_path(&v, "--root") {
                    Ok(pair) => roots.push(pair),
                    Err(e) => {
                        eprintln!("bb-disco indice scan: {e}");
                        return ExitCode::from(64);
                    }
                },
                None => return super::usage(),
            },
            Some("--import-manifest") => match args.next() {
                Some(v) => match parse_label_path(&v, "--import-manifest") {
                    Ok(pair) => manifests.push(pair),
                    Err(e) => {
                        eprintln!("bb-disco indice scan: {e}");
                        return ExitCode::from(64);
                    }
                },
                None => return super::usage(),
            },
            _ => return super::usage(),
        }
    }

    let db = match db_path.map(Ok).unwrap_or_else(default_db_path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("bb-disco indice scan: {e}");
            return ExitCode::from(2);
        }
    };
    let mut skipped_unmounted = Vec::new();
    if roots.is_empty() && manifests.is_empty() {
        match default_roots(&mut skipped_unmounted) {
            Ok(r) => roots = r,
            Err(e) => {
                eprintln!("bb-disco indice scan: {e}");
                return ExitCode::from(2);
            }
        }
    }
    let now_secs = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs(),
        Err(_) => {
            eprintln!("bb-disco indice scan: clock before Unix epoch");
            return ExitCode::from(2);
        }
    };
    match scan_with_sqlite(sqlite_bin, &db, &roots, &manifests, &skipped_unmounted, now_secs) {
        Ok(report) => {
            if as_json {
                println!("{report}");
            } else {
                println!(
                    "db={} entries={} bytes={}",
                    db.display(),
                    report["total_entries"].as_u64().unwrap_or(0),
                    report["total_bytes"].as_u64().unwrap_or(0)
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("bb-disco indice scan: {e}");
            ExitCode::from(2)
        }
    }
}

fn cli_query(mut args: impl Iterator<Item = OsString>, sqlite_bin: &Path) -> ExitCode {
    let mut pattern: Option<String> = None;
    let mut db_path: Option<PathBuf> = None;
    let mut device: Option<String> = None;
    let mut limit = DEFAULT_QUERY_LIMIT;
    let mut as_json = false;

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => as_json = true,
            Some("--db") => match args.next() {
                Some(v) => db_path = Some(PathBuf::from(v)),
                None => return super::usage(),
            },
            Some("--device") => match args.next().and_then(|v| v.into_string().ok()) {
                Some(v) => device = Some(v),
                None => return super::usage(),
            },
            Some("--limit") => match args.next().and_then(|v| v.to_str()?.parse::<usize>().ok()) {
                Some(v) => limit = v,
                None => return super::usage(),
            },
            Some(s) if s.starts_with('-') => return super::usage(),
            Some(s) if pattern.is_none() => pattern = Some(s.to_string()),
            _ => return super::usage(),
        }
    }

    let Some(pattern) = pattern else {
        return super::usage();
    };
    let db = match db_path.map(Ok).unwrap_or_else(default_db_path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("bb-disco indice query: {e}");
            return ExitCode::from(2);
        }
    };
    match query_with_sqlite(sqlite_bin, &db, &pattern, device.as_deref(), limit) {
        Ok(report) => {
            if as_json {
                println!("{report}");
            } else {
                for row in report["results"].as_array().into_iter().flatten() {
                    println!(
                        "{}\t{}\t{}\t{}\t{}",
                        row["device"].as_str().unwrap_or(""),
                        row["root_label"].as_str().unwrap_or(""),
                        row["size_bytes"].as_u64().unwrap_or(0),
                        row["mtime_epoch"].as_i64().unwrap_or(0),
                        row["rel_path"].as_str().unwrap_or(""),
                    );
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("bb-disco indice query: {e}");
            ExitCode::from(2)
        }
    }
}

fn cli_stats(mut args: impl Iterator<Item = OsString>, sqlite_bin: &Path) -> ExitCode {
    let mut db_path: Option<PathBuf> = None;
    let mut as_json = false;

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => as_json = true,
            Some("--db") => match args.next() {
                Some(v) => db_path = Some(PathBuf::from(v)),
                None => return super::usage(),
            },
            _ => return super::usage(),
        }
    }

    let db = match db_path.map(Ok).unwrap_or_else(default_db_path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("bb-disco indice stats: {e}");
            return ExitCode::from(2);
        }
    };
    match stats_with_sqlite(sqlite_bin, &db) {
        Ok(report) => {
            if as_json {
                println!("{report}");
            } else {
                println!(
                    "db={} entries={} bytes={} last_scan_epoch={}",
                    db.display(),
                    report["total_entries"].as_u64().unwrap_or(0),
                    report["total_bytes"].as_u64().unwrap_or(0),
                    report["last_scan_epoch"].as_u64().unwrap_or(0)
                );
                for dev in report["devices"].as_array().into_iter().flatten() {
                    println!(
                        "{}\troots={}\tentries={}\tbytes={}\tlast_scan_epoch={}",
                        dev["device"].as_str().unwrap_or(""),
                        dev["roots"].as_u64().unwrap_or(0),
                        dev["entries"].as_u64().unwrap_or(0),
                        dev["total_bytes"].as_u64().unwrap_or(0),
                        dev["last_scan_epoch"].as_u64().unwrap_or(0),
                    );
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("bb-disco indice stats: {e}");
            ExitCode::from(2)
        }
    }
}
