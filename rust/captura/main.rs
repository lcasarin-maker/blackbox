//! Machine capture. `--demonio` replaces `tools/ultimo_aliento.py`; without it the binary only accepts an
//! explicitly marked fixture and writes a new ring under `HOME/scratch/blackbox`.
use serde_json::{Map, Value, json};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub mod daemon;

const RING_BYTES: u64 = 4 * 1024 * 1024;
const HEADER_BYTES: u64 = 4096;
const SLOT_BYTES: usize = 1024;
const SLOT_COUNT: u64 = (RING_BYTES - HEADER_BYTES) / SLOT_BYTES as u64;
const RING_FORMAT: &str = "bb-ultimo-aliento-anillo/1";
const STATE_FORMAT: &str = "bb-estado-maquina/1";
const STATE_MAX_AGE_S: f64 = 5.0;
const PSI_RESOURCES: [&str; 3] = ["cpu", "memory", "io"];
const MEM_KEYS: [&str; 5] = ["MemAvailable", "MemFree", "SwapTotal", "SwapFree", "Dirty"];
const FIXTURE_MARKER: &str = "blackbox-captura-observacion-fixture/1";
/// Daemon outputs, relative to `/` or to a marked fixture root.
const RING_PATH: &str = "var/lib/bb-ultimo-aliento/anillo.bin";
const STATE_PATH: &str = "run/bb-ultimo-aliento/estado_maquina.json";
/// A stored sequence is valid below this. A restart only resumes from the lower half, so the writer keeps room.
const SEQ_LIMIT: u64 = 1 << 53;
/// SIGTERM or SIGINT ends the process within this time, whatever is hung.
const STOP_DEADLINE_S: libc::c_uint = 5;

pub struct WriteFailure {
    pub record: Value,
    pub error: String,
}

/// One slot: `{"seq_end":null,"seq":N,...` then padding and `"seq_end":N` as the very last bytes. JSON keeps the last
/// duplicate, so a head that lost its own tail, or got the tail of another write, never parses as a match. The null
/// comes first: no cut can keep the new `seq` without it.
fn slot_line(record: &Value, slot_bytes: usize) -> Result<Vec<u8>, String> {
    let mut fields = record.as_object().ok_or("record is not an object")?.clone();
    let seq = fields.remove("seq").and_then(|seq| seq.as_u64()).ok_or("record without seq")?;
    fields.remove("seq_end");
    let body = serde_json::to_vec(&fields).map_err(|e| e.to_string())?;
    let mut line = format!("{{\"seq_end\":null,\"seq\":{seq}").into_bytes();
    if !fields.is_empty() { line.push(b','); }
    line.extend_from_slice(&body[1..body.len() - 1]);
    let tail = format!(",\"seq_end\":{seq}}}\n").into_bytes();
    if line.len() + tail.len() > slot_bytes { return Err("registro supera la ranura".into()); }
    line.resize(slot_bytes - tail.len(), b' ');
    line.extend_from_slice(&tail);
    Ok(line)
}

pub fn write_record(file: &File, offset: u64, slot_bytes: usize, record: &Value) -> Result<(), WriteFailure> {
    let failure = |error: String| Err(WriteFailure { record: record.clone(), error });
    let line = match slot_line(record, slot_bytes) {
        Ok(line) => line,
        Err(error) => return failure(error),
    };
    let error = match file.write_at(&line, offset) {
        Ok(written) if written == slot_bytes => return Ok(()),
        Ok(written) => format!("escritura parcial: {written}/{slot_bytes}"),
        Err(error) => error.to_string(),
    };
    // A half-written slot must read as broken at once. Best effort: the write error is what gets reported.
    let _ = file.write_at(b"!", offset);
    failure(error)
}

fn value_error(error: impl std::fmt::Display) -> Value {
    Value::String(error.to_string())
}

fn read_text(path: &Path) -> io::Result<String> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "fuente no es archivo regular"));
    }
    let mut bytes = Vec::with_capacity(4096);
    File::open(path)?.take(65_537).read_to_end(&mut bytes)?;
    if bytes.len() > 65_536 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "fuente supera 65536 bytes"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn corto(error: impl std::fmt::Display) -> String {
    let s = error.to_string();
    s.chars().take(96).collect()
}

fn open_confined(root: &Path, path: &Path, directory: bool) -> io::Result<File> {
    let canonical = path.canonicalize()?;
    let relative = canonical.strip_prefix(root)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "fuente fuera del fixture"))?;
    let root_name = std::ffi::CString::new(root.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "ruta fixture invalida"))?;
    let root_fd = unsafe { libc::open(root_name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if root_fd < 0 { return Err(io::Error::last_os_error()); }
    let mut current = unsafe { File::from_raw_fd(root_fd) };
    let components: Vec<_> = relative.components().collect();
    if components.is_empty() {
        if directory { return Ok(current); }
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "fuente no es archivo regular"));
    }
    for (index, component) in components.iter().enumerate() {
        let std::path::Component::Normal(name) = component else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "ruta fuente invalida"));
        };
        let name = std::ffi::CString::new(name.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "nombre fuente invalido"))?;
        let last = index + 1 == components.len();
        let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        if last && !directory { flags |= libc::O_NONBLOCK; }
        if !last || directory { flags |= libc::O_DIRECTORY; }
        let fd = unsafe { libc::openat(current.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 { return Err(io::Error::last_os_error()); }
        current = unsafe { File::from_raw_fd(fd) };
    }
    let metadata = current.metadata()?;
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            if directory { "fuente no es directorio" } else { "fuente no es archivo regular" }));
    }
    Ok(current)
}

fn read_confined(root: &Path, path: &Path) -> io::Result<String> {
    let mut bytes = Vec::with_capacity(4096);
    open_confined(root, path, false)?.take(65_537).read_to_end(&mut bytes)?;
    if bytes.len() > 65_536 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "fuente supera 65536 bytes"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

type Reader<'a> = &'a dyn Fn(&Path) -> io::Result<String>;

fn read_psi(read: Reader, root: &Path, resource: &str) -> Result<Value, String> {
    let text = read(&root.join("proc/pressure").join(resource)).map_err(corto)?;
    let mut values = Map::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(kind @ ("some" | "full")) = parts.next() else { continue };
        let fields: std::collections::HashMap<_, _> = parts.filter_map(|p| p.split_once('=')).collect();
        let parse = |key: &str| fields.get(key).ok_or_else(|| format!("falta {key}"));
        let avg10: f64 = parse("avg10")?.parse().map_err(|e: std::num::ParseFloatError| e.to_string())?;
        let avg60: f64 = parse("avg60")?.parse().map_err(|e: std::num::ParseFloatError| e.to_string())?;
        let avg300: f64 = parse("avg300")?.parse().map_err(|e: std::num::ParseFloatError| e.to_string())?;
        if !avg10.is_finite() || !avg60.is_finite() || !avg300.is_finite() {
            return Err("non-finite PSI value".into());
        }
        let total: u64 = parse("total")?.parse().map_err(|e: std::num::ParseIntError| e.to_string())?;
        values.insert(kind.into(), json!([avg10, avg60, avg300, total]));
    }
    if !values.contains_key("some") { return Err("sin linea some".into()); }
    Ok(Value::Object(values))
}

fn read_meminfo(read: Reader, root: &Path) -> Result<Value, String> {
    let text = read(&root.join("proc/meminfo")).map_err(corto)?;
    let mut values = Map::new();
    for line in text.split_inclusive('\n') {
        let Some((key, rest)) = line.split_once(':') else { continue };
        if !MEM_KEYS.contains(&key) { continue }
        let rest = rest.strip_suffix('\n').ok_or_else(|| format!("truncated line for {key}"))?;
        let mut parts = rest.split_whitespace();
        let (Some(number), Some("kB"), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(format!("line without kB unit for {key}"));
        };
        let number = number.parse::<u64>().map_err(|e| e.to_string())?;
        values.insert(key.into(), json!(number));
    }
    let missing: Vec<_> = MEM_KEYS.iter().filter(|key| !values.contains_key(**key)).copied().collect();
    if !missing.is_empty() { return Err(format!("faltan {}", missing.join(","))); }
    Ok(Value::Object(values))
}

/// Entries of a directory reached through the confined open, as (the `*` of `prefix*suffix`, path): numbers first and
/// in numeric order.
fn numbered(root: &Path, dir: &Path, prefix: &str, suffix: &str) -> Vec<(String, PathBuf)> {
    let Ok(handle) = open_confined(root, dir, true) else { return Vec::new() };
    let Ok(entries) = fs::read_dir(format!("/proc/self/fd/{}", handle.as_raw_fd())) else { return Vec::new() };
    let mut found: Vec<(String, PathBuf)> = entries.flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let key = name.strip_prefix(prefix)?.strip_suffix(suffix)?.to_string();
        Some((key, dir.join(name)))
    }).collect();
    found.sort_by_key(|(key, _)| {
        let number = key.parse::<u64>().ok();
        (number.is_none(), number, key.clone())
    });
    found
}

fn discover_zones(root: &Path) -> Vec<(String, PathBuf)> {
    numbered(root, &root.join("sys/class/thermal"), "thermal_zone", "").into_iter()
        .map(|(key, zone)| (key, zone.join("temp"))).collect()
}

/// PSI, meminfo and load, the only sources the sampling thread reads; every unreadable one is declared in `missing`.
fn sample_proc(read: Reader, root: &Path, record: &mut Map<String, Value>, missing: &mut Map<String, Value>) {
    let mut psi = Map::new();
    for resource in PSI_RESOURCES {
        match read_psi(read, root, resource) {
            Ok(value) => { psi.insert(resource.into(), value); }
            Err(error) => { missing.insert(format!("psi_{resource}"), value_error(error)); }
        }
    }
    record.insert("psi".into(), Value::Object(psi));
    match read_meminfo(read, root) {
        Ok(value) => { record.insert("mem_kb".into(), value); }
        Err(error) => { missing.insert("meminfo".into(), value_error(error)); }
    }
    match read(&root.join("proc/loadavg")) {
        Ok(text) => {
            let parsed: Result<Vec<f64>, _> = text.split_whitespace().take(3).map(str::parse).collect();
            match parsed {
                Ok(values) if values.len() == 3 && values.iter().all(|v| v.is_finite()) => { record.insert("loadavg".into(), json!(values)); }
                Ok(_) => { missing.insert("loadavg".into(), value_error("non-finite loadavg value")); }
                _ => { missing.insert("loadavg".into(), value_error("formato invalido")); }
            }
        }
        Err(error) => { missing.insert("loadavg".into(), value_error(corto(error))); }
    }
}

fn sample_thermal(read: Reader, root: &Path, zones: &[(String, PathBuf)], record: &mut Map<String, Value>,
                  missing: &mut Map<String, Value>) {
    if zones.is_empty() {
        missing.insert("termica".into(), value_error(format!("sin thermal_zone* en {}", root.join("sys/class/thermal").display())));
        return;
    }
    let mut temps = Map::new();
    for (key, path) in zones {
        match read(path).and_then(|s| s.trim().parse::<i64>().map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))) {
            Ok(milli) => { temps.insert(key.clone(), json!(milli as f64 / 1000.0)); }
            Err(error) => {
                temps.insert(key.clone(), Value::Null);
                missing.insert(format!("tz{key}"), value_error(corto(error)));
            }
        }
    }
    record.insert("temp_c".into(), Value::Object(temps));
}

fn boot_id(read: Reader, root: &Path) -> String {
    read(&root.join("proc/sys/kernel/random/boot_id"))
        .map(|s| s.trim().replace('-', ""))
        .unwrap_or_else(|_| "desconocido".into())
}

fn capture(root: &Path, zones: &[(String, PathBuf)], boot: &str, ts: f64, seq: u64,
           state_check: Option<&Path>, now: f64) -> Value {
    let mut record = Map::new();
    record.insert("seq".into(), json!(seq));
    record.insert("ts".into(), json!(ts));
    record.insert("boot".into(), json!(boot));
    record.insert("tipo".into(), json!("muestra"));
    let mut missing = Map::new();
    let read = |path: &Path| read_confined(root, path);
    sample_proc(&read, root, &mut record, &mut missing);
    sample_thermal(&read, root, zones, &mut record, &mut missing);
    if let Some(path) = state_check
        && let Err(error) = validate_state(root, path, now, STATE_MAX_AGE_S) {
            missing.insert("estado".into(), value_error(error));
        }
    if !missing.is_empty() { record.insert("ausente".into(), Value::Object(missing)); }
    Value::Object(record)
}

pub fn validate_state(root: &Path, path: &Path, now: f64, max_age: f64) -> Result<(), String> {
    let text = read_confined(root, path).map_err(corto)?;
    let value: Value = serde_json::from_str(&text).map_err(corto)?;
    if value.get("formato").and_then(Value::as_str) != Some(STATE_FORMAT) {
        return Err(format!("formato distinto de {STATE_FORMAT}"));
    }
    let ts = value.get("ts").and_then(Value::as_f64).ok_or_else(|| "sin sello ts".to_string())?;
    let age = now - ts;
    if age > max_age { return Err(format!("sello viejo: {age:.1} s (max {max_age:.1} s)")); }
    if age < -max_age { return Err(format!("sello en el futuro: {:.1} s", -age)); }
    Ok(())
}

fn padded(value: &Value, len: usize) -> io::Result<Vec<u8>> {
    let mut data = serde_json::to_vec(value).map_err(io::Error::other)?;
    if data.len() >= len { return Err(io::Error::new(io::ErrorKind::InvalidData, "JSON supera cabecera")); }
    data.resize(len - 1, b' ');
    data.push(b'\n');
    Ok(data)
}

/// Drops the largest fields until the record fits in its slot and declares what it dropped.
fn padded_to_fit(record: &Value) -> Value {
    let fits = |value: &Value| slot_line(value, SLOT_BYTES).is_ok();
    let mut value = record.clone();
    let mut dropped = Vec::new();
    for key in ["hwmon", "temp_c", "ausente", "psi", "trips", "nombres"] {
        if fits(&value) { return value; }
        if value.as_object_mut().is_some_and(|map| map.remove(key).is_some()) {
            dropped.push(key);
            value["recortado"] = json!(dropped);
        }
    }
    if fits(&value) { return value; }
    let mut head = Map::new();
    for key in ["seq", "ts", "boot", "tipo"] {
        if let Some(found) = record.get(key) { head.insert(key.into(), found.clone()); }
    }
    head.insert("recortado".into(), json!("todo"));
    Value::Object(head)
}

fn valid_ring(file: &File) -> io::Result<bool> {
    if file.metadata()?.len() != RING_BYTES { return Ok(false); }
    let mut header_bytes = vec![0; HEADER_BYTES as usize];
    file.read_exact_at(&mut header_bytes, 0)?;
    Ok(serde_json::from_slice::<Value>(&header_bytes).is_ok_and(|header| {
        header["formato"] == RING_FORMAT && header["tamano"] == RING_BYTES &&
            header["encabezado"] == HEADER_BYTES && header["registro"] == SLOT_BYTES as u64 &&
            header["ranuras"] == SLOT_COUNT
    }))
}

pub struct Ring { file: Arc<File>, seq: u64 }

/// Every output is opened without following a link, must be a regular file and comes back locked.
fn open_output(path: &Path, create_new: bool) -> io::Result<File> {
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).create_new(create_new)
        .mode(0o644).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "output is not a regular file"));
    }
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    File::open(parent)?.sync_all()
}

/// Only zeros: what an interrupted creation leaves, with nothing worth keeping.
fn blank(file: &File) -> io::Result<bool> {
    let mut chunk = vec![0; 64 * 1024];
    let mut offset = 0;
    loop {
        let read = file.read_at(&mut chunk, offset)?;
        if read == 0 { return Ok(true); }
        if chunk[..read].iter().any(|byte| *byte != 0) { return Ok(false); }
        offset += read as u64;
    }
}

/// A complete, synced and locked empty ring.
fn build_ring(path: &Path) -> io::Result<File> {
    // A leftover of an interrupted attempt; if it cannot go, the exclusive create below says why.
    let _ = fs::remove_file(path);
    let file = open_output(path, true)?;
    // posix_fallocate preserves the source ring's allocated-space contract.
    let rc = unsafe { libc::posix_fallocate(file.as_raw_fd(), 0, RING_BYTES as libc::off_t) };
    if rc != 0 { return Err(io::Error::from_raw_os_error(rc)); }
    let header = json!({"formato":RING_FORMAT,"tamano":RING_BYTES,"encabezado":HEADER_BYTES,
        "registro":SLOT_BYTES,"ranuras":SLOT_COUNT,"creado":(now_seconds() * 1000.0).round() / 1000.0});
    file.write_all_at(&padded(&header, HEADER_BYTES as usize)?, 0)?;
    file.sync_data()?;
    Ok(file)
}

/// The sequence of a slot, only if both copies agree and it belongs to this position.
fn slot_seq(slot: &[u8], index: u64) -> Option<u64> {
    let value: Value = serde_json::from_slice(slot).ok()?;
    let seq = value.get("seq")?.as_u64()?;
    // Slots written before `seq_end` existed do not carry it.
    let whole = value.get("seq_end").is_none_or(|end| end.as_u64() == Some(seq));
    (whole && seq < SEQ_LIMIT / 2 && seq % SLOT_COUNT == index).then_some(seq)
}

impl Ring {
    /// Opens or creates the ring under an exclusive `flock` and returns notes for the start event. A new ring is built
    /// aside and renamed into place; a file with another geometry or a broken header moves to `.previo` only then, and
    /// only if it holds data. `WouldBlock` means that another instance writes it.
    pub fn open(path: &Path, create_new: bool) -> io::Result<(Self, Vec<String>)> {
        if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
        let mut file = open_output(path, create_new)?;
        // The lock sits on an inode: whoever lost the race against a rename holds a file that is no longer the ring.
        if fs::symlink_metadata(path)?.ino() != file.metadata()?.ino() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let mut notes = Vec::new();
        let mut _previous = None; // keeps the old lock until the new ring is in place
        let length = file.metadata()?.len();
        if length == 0 || !valid_ring(&file)? {
            let temporary = with_suffix(path, ".new");
            let fresh = build_ring(&temporary).inspect_err(|_| {
                // Best effort: the creation error is what gets reported.
                let _ = fs::remove_file(&temporary);
            })?;
            if !blank(&file)? {
                fs::rename(path, with_suffix(path, ".previo"))?;
                sync_parent(path)?;
                notes.push(format!("anillo invalido renombrado a {}.previo", path.display()));
            } else if length != 0 {
                notes.push("incomplete ring replaced".into());
            }
            fs::rename(&temporary, path)?;
            sync_parent(path)?;
            notes.push("anillo nuevo".into());
            _previous = Some(std::mem::replace(&mut file, fresh));
        }
        let mut seq = 0;
        let mut torn = 0;
        let mut slot = vec![0; SLOT_BYTES];
        for i in 0..SLOT_COUNT {
            if file.read_exact_at(&mut slot, HEADER_BYTES + i * SLOT_BYTES as u64).is_err() {
                torn += 1;
                continue;
            }
            if slot[0] == 0 { continue; }
            match slot_seq(&slot, i) {
                Some(found) => seq = seq.max(found + 1),
                None => torn += 1,
            }
        }
        if torn > 0 { notes.push(format!("{torn} ranuras ilegibles (escritura cortada)")); }
        Ok((Self { file: Arc::new(file), seq }, notes))
    }

    /// The sequence advances even when the write fails, so one bad slot cannot stop the ring.
    fn write(&mut self, record: &Value) -> Result<u64, WriteFailure> {
        let seq = self.seq;
        self.seq += 1;
        let mut value = record.clone();
        value["seq"] = json!(seq);
        let offset = HEADER_BYTES + (seq % SLOT_COUNT) * SLOT_BYTES as u64;
        write_record(&self.file, offset, SLOT_BYTES, &padded_to_fit(&value))?;
        Ok(seq)
    }
}

fn now_seconds() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

pub fn parse_peak_rss(status: &str) -> Result<f64, String> {
    let value = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).ok_or("falta VmHWM")?;
    let kib = value.split_whitespace().next().ok_or("VmHWM vacio")?.parse::<f64>().map_err(|e| e.to_string())?;
    let mib = kib / 1024.0;
    if !mib.is_finite() || mib <= 0.0 { return Err("VmHWM invalido".into()); }
    Ok(mib)
}

fn peak_rss_mib() -> Result<f64, String> {
    let status = read_text(Path::new("/proc/self/status")).map_err(corto)?;
    parse_peak_rss(&status)
}

fn percentile(values: &[f64], p: f64) -> f64 {
    if values.is_empty() { return 0.0; }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[((sorted.len() - 1) as f64 * p).floor() as usize]
}

fn parse_args(args: &[String]) -> Result<std::collections::HashMap<String, String>, String> {
    let allowed = ["--fixture", "--ring", "--samples", "--ts-base", "--step-seconds", "--state-check", "--now"];
    let mut parsed = std::collections::HashMap::new();
    let mut i = 0;
    while i < args.len() {
        let name = args[i].as_str();
        if !allowed.contains(&name) { return Err(format!("argumento desconocido: {name}")); }
        let value = args.get(i + 1).ok_or_else(|| format!("falta valor para {name}"))?;
        if value.starts_with("--") { return Err(format!("valor ausente para {name}")); }
        if parsed.insert(name.to_string(), value.clone()).is_some() { return Err(format!("argumento duplicado: {name}")); }
        i += 2;
    }
    Ok(parsed)
}

fn finite_arg(values: &std::collections::HashMap<String, String>, name: &str, fallback: f64) -> Result<f64, String> {
    let value = values.get(name).map(|v| v.parse::<f64>().map_err(|e| e.to_string())).transpose()?.unwrap_or(fallback);
    if !value.is_finite() { return Err(format!("valor no finito para {name}")); }
    Ok(value)
}

fn validate_fixture(path: &Path) -> Result<PathBuf, String> {
    let canonical = path.canonicalize().map_err(|e| format!("fixture: {}", corto(e)))?;
    if !canonical.is_dir() { return Err("fixture no es directorio".into()); }
    let marker = read_confined(&canonical, &canonical.join(".bb-capture-fixture")).map_err(corto)?;
    if marker.trim() != FIXTURE_MARKER { return Err("fixture sin marcador aislado".into()); }
    Ok(canonical)
}

fn validate_destination(path: &Path) -> Result<(), String> {
    within_scratch(path)?;
    if path.exists() { return Err("destino existente; se conserva evidencia previa".into()); }
    Ok(())
}

fn within_scratch(path: &Path) -> Result<(), String> {
    let home = env::var_os("HOME").ok_or("falta HOME")?;
    let allowed = PathBuf::from(home).join("scratch/blackbox");
    let requested = env::var_os("BB_CAPTURE_SCRATCH");
    let root = match allowed.canonicalize() {
        Ok(root) => root,
        Err(_error) if requested.is_none() => {
            fs::create_dir_all(&allowed).map_err(corto)?;
            allowed.canonicalize().map_err(corto)?
        }
        Err(error) => return Err(format!("HOME/scratch/blackbox: {}", corto(error))),
    };
    let scratch = if let Some(value) = requested {
        let requested = PathBuf::from(value);
        let canonical = requested.canonicalize().map_err(|e| format!("BB_CAPTURE_SCRATCH: {}", corto(e)))?;
        if !canonical.starts_with(&root) { return Err("BB_CAPTURE_SCRATCH fuera de HOME/scratch/blackbox".into()); }
        canonical
    } else { root.clone() };
    let root = scratch;
    let parent = path.parent().ok_or("destino sin directorio padre")?.canonicalize().map_err(corto)?;
    if !parent.starts_with(root) { return Err("destino fuera de HOME/scratch/blackbox".into()); }
    Ok(())
}

fn fail(message: &str, record: Option<&Value>) -> i32 {
    if let Some(value) = record { println!("{}", value); }
    eprintln!("COULD_NOT_RUN: {message}");
    2
}

fn run(args: &[String]) -> i32 {
    let values = match parse_args(args) { Ok(v) => v, Err(e) => return fail(&e, None) };
    let Some(fixture_path) = values.get("--fixture").map(PathBuf::from) else { return fail("falta --fixture", None); };
    let root = match validate_fixture(&fixture_path) { Ok(p) => p, Err(e) => return fail(&e, None) };
    let Some(ring_path) = values.get("--ring").map(PathBuf::from) else { return fail("falta --ring", None); };
    if let Err(error) = validate_destination(&ring_path) { return fail(&error, None); }
    let samples = match values.get("--samples").map(|v| v.parse::<usize>()).transpose() {
        Ok(Some(v @ 1..=4092)) => v,
        Ok(Some(_)) => return fail("--samples fuera del rango 1..4092", None),
        Ok(None) => return fail("falta --samples", None),
        Err(e) => return fail(&e.to_string(), None),
    };
    let ts_base = match finite_arg(&values, "--ts-base", now_seconds()) { Ok(v) => v, Err(e) => return fail(&e, None) };
    let step = match finite_arg(&values, "--step-seconds", 0.25) { Ok(v) if v > 0.0 => v, Ok(_) => return fail("--step-seconds debe ser positivo", None), Err(e) => return fail(&e, None) };
    if (0..samples).any(|i| !(ts_base + i as f64 * step).is_finite()) {
        return fail("timestamp derivado fuera de rango", None);
    }
    let mut state_check = values.get("--state-check").map(PathBuf::from);
    if let Some(path) = state_check.as_mut() {
        let checked = match path.canonicalize() { Ok(p) => p, Err(e) => return fail(&corto(e), None) };
        if !checked.starts_with(&root) { return fail("--state-check fuera del fixture", None); }
        if !checked.is_file() { return fail("--state-check no es archivo regular", None); }
        *path = checked;
    }
    let now = match finite_arg(&values, "--now", now_seconds()) { Ok(v) => v, Err(e) => return fail(&e, None) };
    let zones = discover_zones(&root);
    let boot = boot_id(&|path| read_confined(&root, path), &root);
    let mut ring = match Ring::open(&ring_path, true) {
        Ok((ring, _notes)) => ring,
        Err(error) => {
            let partial = capture(&root, &zones, &boot, ts_base, 0, state_check.as_deref(), now);
            return fail(&format!("open {}: {}", ring_path.display(), error), Some(&partial));
        }
    };
    let mut latencies = Vec::with_capacity(samples);
    let mut first = Value::Null;
    for i in 0..samples {
        let start = std::time::Instant::now();
        let record = capture(&root, &zones, &boot, ts_base + i as f64 * step, ring.seq, state_check.as_deref(), now);
        let result = ring.write(&record);
        latencies.push(start.elapsed().as_secs_f64() * 1000.0);
        if i == 0 { first = record.clone(); }
        if let Err(error) = result {
            return fail(&format!("write {}: {}", ring_path.display(), error.error), Some(&error.record));
        }
    }
    let peak_rss = match peak_rss_mib() {
        Ok(value) => value,
        Err(error) => return fail(&format!("memoria pico no medible: {error}"), Some(&first)),
    };
    let report = json!({"implementation":"rust-captura/1",
        "build_profile": if cfg!(debug_assertions) {"debug"} else {"release"},
        "samples":samples,
        "boot":first["boot"],"first_record":first,
        "latency_ms":{"p50":percentile(&latencies,0.50),"p95":percentile(&latencies,0.95),"max":latencies.iter().copied().fold(0.0,f64::max)},
        "peak_rss_mib":peak_rss,"ring":{"format":RING_FORMAT,"bytes":RING_BYTES,
            "header_bytes":HEADER_BYTES,"slot_bytes":SLOT_BYTES,"slots":SLOT_COUNT},
        "sync":"excluded; fixture mode does not sync"});
    println!("{report}");
    0
}

const USAGE: &str = "usage: captura-observacion --demonio [--udp IP:PORT] [--intervalo SECONDS]
       test mode: --demonio --raiz MARKED_FIXTURE [--udp IP:PORT]; sources and outputs under the fixture, which must
                  live under HOME/scratch/blackbox
       fixture comparison: --fixture DIR --ring PATH --samples N [--ts-base S] [--step-seconds S] [--state-check PATH] [--now S]";

/// Creates the directories of an output under the fixture root without going through a link.
fn fixture_directories(root: &Path, output: &str) -> Result<(), String> {
    let mut path = root.to_path_buf();
    for part in Path::new(output).parent().into_iter().flat_map(Path::components) {
        path.push(part);
        if let Err(error) = fs::create_dir(&path)
            && error.kind() != io::ErrorKind::AlreadyExists { return Err(format!("{}: {}", path.display(), corto(error))); }
        if !fs::symlink_metadata(&path).map_err(corto)?.is_dir() {
            return Err(format!("output directory is not a plain directory: {}", path.display()));
        }
    }
    Ok(())
}

/// Output paths are fixed. `--raiz` is the test seam: it only reaches a marked fixture under scratch, and the outputs
/// hang from it. `udp_env` is the inherited destination, which test mode ignores.
pub fn daemon_config(args: &[String], udp_env: Option<String>) -> Result<daemon::Config, String> {
    let mut values = std::collections::HashMap::new();
    for pair in args.chunks(2) {
        let name = pair[0].as_str();
        if !["--raiz", "--udp", "--intervalo"].contains(&name) {
            return Err(format!("unknown argument: {name}"));
        }
        let value = pair.get(1).filter(|v| !v.starts_with("--")).ok_or_else(|| format!("missing value for {name}"))?;
        if values.insert(name, value.clone()).is_some() { return Err(format!("duplicate argument: {name}")); }
    }
    let interval = values.get("--intervalo").map(|raw| {
        raw.parse::<f64>().ok().and_then(|s| Duration::try_from_secs_f64(s).ok())
            .filter(|d| !d.is_zero() && d.as_secs() < 3600)
            .ok_or("--intervalo must be positive and under one hour")
    }).transpose()?;
    let (root, udp_env) = match values.get("--raiz") {
        None => (PathBuf::from("/"), udp_env),
        Some(raw) => {
            let root = validate_fixture(Path::new(raw))?;
            within_scratch(&root)?;
            fixture_directories(&root, RING_PATH)?;
            fixture_directories(&root, STATE_PATH)?;
            (root, None)
        }
    };
    let mut config = daemon::Config::new(root.clone(), root.join(RING_PATH), root.join(STATE_PATH));
    config.udp = values.get("--udp").cloned().or(udp_env).filter(|v| !v.is_empty());
    if let Some(interval) = interval { config.interval = interval; }
    Ok(config)
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn request_stop(_signal: libc::c_int) {
    // Only async-signal-safe calls. SIGALRM keeps its default action and ends a stop that hangs.
    if !STOP.swap(true, Ordering::SeqCst) {
        unsafe { libc::alarm(STOP_DEADLINE_S) };
    }
}

fn run_daemon(args: &[String]) -> i32 {
    let config = match daemon_config(args, env::var("BB_ULTIMO_ALIENTO_UDP").ok()) {
        Ok(v) => v,
        Err(e) => return fail(&e, None),
    };
    // SAFETY: the handler only stores into an atomic and arms the alarm.
    unsafe {
        let handler = request_stop as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::signal(libc::SIGALRM, libc::SIG_DFL);
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
    }
    let (ring, notes) = match Ring::open(&config.ring, false) {
        Ok(opened) => opened,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            return fail(&format!("another instance writes {}", config.ring.display()), None);
        }
        Err(error) => {
            eprintln!("captura-observacion: cannot open ring {}: {error}", config.ring.display());
            return 1;
        }
    };
    if let Some(parent) = config.state.parent()
        && let Err(error) = fs::create_dir_all(parent) {
            eprintln!("captura-observacion: cannot create {}: {error}", parent.display());
        }
    // SAFETY: geteuid and mlockall take no pointers.
    let mlock = daemon::lock_memory(unsafe { libc::geteuid() }, |flags| unsafe { libc::mlockall(flags) });
    if mlock != "ok" { eprintln!("captura-observacion: mlockall: {mlock}"); }
    let read = daemon::reader(config.root.clone());
    match daemon::run(&config, ring, notes, mlock, read, Box::new(File::sync_data), &STOP) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("captura-observacion: {error}");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let code = if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        0
    } else if args.first().is_some_and(|a| a == "--demonio") {
        run_daemon(&args[1..])
    } else {
        run(&args)
    };
    std::process::exit(code);
}
