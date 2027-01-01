//! Daemon mode: 250 ms sampling into the fixed ring, `fdatasync` on its own thread and the
//! `bb-estado-maquina/1` snapshot. Record keys and values stay as `tools/ultimo_aliento.py` wrote them, plus
//! `sensors_age_s` (age of the thermal and hwmon values) and the `seq_end` trailer of each slot.
use super::{Ring, STATE_FORMAT, boot_id, corto, now_seconds, numbered, read_confined, sample_proc, sample_thermal};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::net::{SocketAddr, UdpSocket};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const UDP_MAX_BYTES: usize = 1200;
/// How long the start waits for the first sensor pass before sampling without it.
const SENSOR_STARTUP_WAIT: Duration = Duration::from_millis(500);
const HWMON_PREFIXES: [&str; 3] = ["power", "in", "curr"];

pub struct Config {
    pub root: PathBuf,
    pub ring: PathBuf,
    pub state: PathBuf,
    pub udp: Option<String>,
    pub interval: Duration,
    pub sync_every: Duration,
    pub sync_deadline: Duration,
    pub inventory_every: Duration,
    pub state_every: Duration,
    /// Thermal and hwmon values older than this are reported as absent.
    pub sensor_max_age: Duration,
}

impl Config {
    pub fn new(root: PathBuf, ring: PathBuf, state: PathBuf) -> Self {
        Self {
            root, ring, state, udp: None,
            interval: Duration::from_millis(250),
            sync_every: Duration::from_secs(1),
            sync_deadline: Duration::from_secs(2),
            inventory_every: Duration::from_secs(60),
            state_every: Duration::from_secs(1),
            sensor_max_age: Duration::from_secs(2),
        }
    }
}

pub type SyncFn = Box<dyn FnMut(&File) -> io::Result<()> + Send>;
pub type ReadFn = Arc<dyn Fn(&Path) -> io::Result<String> + Send + Sync>;

/// The only reader of the daemon: the confined open, so a source must be a regular file under `root` and never blocks
/// on open.
pub fn reader(root: PathBuf) -> ReadFn {
    Arc::new(move |path| read_confined(&root, path))
}

#[derive(Default)]
struct SyncState {
    in_progress: Option<(u64, Instant)>,
    calls: u64,
    last_s: Option<f64>,
    max_s: f64,
    slow: u64,
    errors: u64,
    notices: VecDeque<Value>,
}

fn round_to(value: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (value * scale).round() / scale
}

fn sync_once(file: &File, sync: &mut SyncFn, deadline: Duration, state: &Mutex<SyncState>) {
    let started = Instant::now();
    {
        let mut shared = state.lock().unwrap();
        shared.calls += 1;
        shared.in_progress = Some((shared.calls, started));
    }
    let result = sync(file);
    let elapsed = started.elapsed();
    let seconds = elapsed.as_secs_f64();
    let mut shared = state.lock().unwrap();
    if let Err(error) = result {
        shared.errors += 1;
        shared.notices.push_back(json!({"evento":"fsync_error","error":corto(error)}));
    }
    shared.in_progress = None;
    shared.last_s = Some(round_to(seconds, 4));
    shared.max_s = shared.max_s.max(round_to(seconds, 4));
    if elapsed > deadline {
        shared.slow += 1;
        shared.notices.push_back(json!({"evento":"fsync_lento","duracion_s":round_to(seconds, 3),"en_curso":false}));
        eprintln!("captura-observacion: fdatasync took {seconds:.3} s");
    }
}

/// Key, sensor type, trip points and the error that hid the type.
type Zone = (String, Option<String>, Vec<Value>, Option<String>);

#[derive(Default)]
struct Inventory {
    temps: Vec<(String, PathBuf)>,
    zones: Vec<Zone>,
    hwmon_names: Map<String, Value>,
    hwmon: Vec<(String, PathBuf)>,
    missing: Map<String, Value>,
}

fn trip(read: &ReadFn, zone: &Path, index: &str) -> Value {
    let mut trip = Map::new();
    trip.insert("n".into(), index.parse::<u64>().map(|n| json!(n)).unwrap_or_else(|_| json!(index)));
    let temperature = read(&zone.join(format!("trip_point_{index}_temp")))
        .and_then(|text| text.trim().parse::<i64>().map_err(io::Error::other));
    let result = temperature.and_then(|milli| {
        trip.insert("temp_c".into(), json!(milli as f64 / 1000.0));
        read(&zone.join(format!("trip_point_{index}_type")))
    });
    match result {
        Ok(kind) => { trip.insert("tipo".into(), json!(kind.trim())); }
        Err(error) => { trip.insert("error".into(), json!(corto(error))); }
    }
    Value::Object(trip)
}

fn discover(root: &Path, read: &ReadFn) -> Inventory {
    let mut inventory = Inventory::default();
    for (key, dir) in numbered(root, &root.join("sys/class/thermal"), "thermal_zone", "") {
        let (kind, error) = match read(&dir.join("type")) {
            Ok(text) => (Some(text.trim().to_string()), None),
            Err(error) => (None, Some(corto(error))),
        };
        let trips = numbered(root, &dir, "trip_point_", "_temp").iter()
            .map(|(index, _)| trip(read, &dir, index)).collect();
        inventory.temps.push((key.clone(), dir.join("temp")));
        inventory.zones.push((key, kind, trips, error));
    }
    let mut devices = numbered(root, &root.join("sys/class/hwmon"), "hwmon", "");
    devices.sort_by(|a, b| a.1.cmp(&b.1));
    for (number, dir) in devices {
        let base = format!("hwmon{number}");
        let name = read(&dir.join("name")).map(|text| json!(text.trim())).unwrap_or(Value::Null);
        inventory.hwmon_names.insert(base.clone(), name);
        // Old drivers keep their attributes under hwmonN/device/.
        for sub in ["", "device/"] {
            for prefix in HWMON_PREFIXES {
                for (middle, path) in numbered(root, &dir.join(sub), prefix, "_input") {
                    inventory.hwmon.push((format!("{base}/{sub}{prefix}{middle}_input"), path));
                }
            }
        }
    }
    if inventory.zones.is_empty() {
        inventory.missing.insert("termica".into(),
            json!(format!("sin thermal_zone* en {}", root.join("sys/class/thermal").display())));
    }
    if inventory.hwmon.is_empty() {
        inventory.missing.insert("hwmon".into(),
            json!(format!("sin power/in/curr*_input en {}", root.join("sys/class/hwmon").display())));
    }
    inventory
}

/// What the sensor thread last published. The sampler only copies it, so a slow sysfs read never reaches the ring.
#[derive(Default)]
struct Sensors {
    inventory: Arc<Inventory>,
    generation: u64,
    values: Map<String, Value>,
    missing: Map<String, Value>,
    /// When the published pass started.
    taken: Option<Instant>,
}

fn read_sensors(root: &Path, read: &ReadFn, inventory: &Inventory) -> (Map<String, Value>, Map<String, Value>) {
    let mut record = Map::new();
    let mut missing = inventory.missing.clone();
    sample_thermal(&**read, root, &inventory.temps, &mut record, &mut missing);
    let mut hwmon = Map::new();
    for (key, path) in &inventory.hwmon {
        match read(path).and_then(|text| text.trim().parse::<i64>().map_err(io::Error::other)) {
            Ok(value) => { hwmon.insert(key.clone(), json!(value)); }
            Err(error) => {
                hwmon.insert(key.clone(), Value::Null);
                missing.insert(key.clone(), json!(corto(error)));
            }
        }
    }
    if !hwmon.is_empty() { record.insert("hwmon".into(), Value::Object(hwmon)); }
    (record, missing)
}

/// Thermal, hwmon and inventory on their own thread, until the sampler drops the other end of `stopped`.
fn watch_sensors(root: PathBuf, read: ReadFn, every: Duration, inventory_every: Duration,
                 shared: Arc<Mutex<Sensors>>, stopped: mpsc::Receiver<()>, first_pass: mpsc::Sender<()>) {
    let mut inventory = Arc::new(Inventory::default());
    let mut inventoried: Option<Instant> = None;
    loop {
        if inventoried.is_none_or(|at| at.elapsed() >= inventory_every) {
            inventoried = Some(Instant::now());
            inventory = Arc::new(discover(&root, &read));
            let mut sensors = shared.lock().unwrap();
            sensors.inventory = inventory.clone();
            sensors.generation += 1;
        }
        let taken = Instant::now();
        let (values, missing) = read_sensors(&root, &read, &inventory);
        {
            let mut sensors = shared.lock().unwrap();
            sensors.values = values;
            sensors.missing = missing;
            sensors.taken = Some(taken);
        }
        let _ = first_pass.send(()); // the sampler stops listening after the start
        if stopped.recv_timeout(every) != Err(mpsc::RecvTimeoutError::Timeout) { return; }
    }
}

#[link(name = "z")]
unsafe extern "C" {
    fn compressBound(source_len: libc::c_ulong) -> libc::c_ulong;
    fn compress(dest: *mut u8, dest_len: *mut libc::c_ulong, source: *const u8, source_len: libc::c_ulong)
        -> libc::c_int;
}

fn zlib(data: &[u8]) -> io::Result<Vec<u8>> {
    // SAFETY: `out` holds compressBound bytes and `len` carries that capacity into zlib.
    unsafe {
        let mut len = compressBound(data.len() as libc::c_ulong);
        let mut out = vec![0u8; len as usize];
        let rc = compress(out.as_mut_ptr(), &mut len, data.as_ptr(), data.len() as libc::c_ulong);
        if rc != 0 { return Err(io::Error::other(format!("zlib rc {rc}"))); }
        out.truncate(len as usize);
        Ok(out)
    }
}

fn udp_payload(record: &Value, zones: &[(String, PathBuf)]) -> io::Result<Vec<u8>> {
    let mut data = json!({"ts":record["ts"],"evento":"ultimo_aliento","boot_id":record["boot"],"seq":record["seq"]});
    for (source, target) in [("MemFree", "mem_free_mb"), ("MemAvailable", "mem_avail_mb"),
                             ("SwapFree", "swap_free_mb"), ("Dirty", "dirty_mb")] {
        if let Some(kib) = record["mem_kb"][source].as_u64() { data[target] = json!(kib / 1024); }
    }
    for (resource, prefix) in [("memory", "psi_mem"), ("cpu", "psi_cpu"), ("io", "psi_io")] {
        let Some(groups) = record["psi"][resource].as_object() else { continue };
        for (group, values) in groups {
            for (index, field) in ["avg10", "avg60", "avg300", "total"].iter().enumerate() {
                data[format!("{prefix}_{group}_{field}")] = values[index].clone();
            }
        }
    }
    if let Some(load) = record["loadavg"].get(0) { data["loadavg_1"] = load.clone(); }
    data["zonas"] = zones.iter().filter_map(|(key, _)| record["temp_c"].get(key)
        .map(|temp| json!({"zona":format!("thermal_zone{key}"),"temp_c":temp}))).take(8).collect();
    let mut packed = zlib(&serde_json::to_vec(&data)?)?;
    if packed.len() > UDP_MAX_BYTES {
        data.as_object_mut().unwrap().remove("zonas");
        packed = zlib(&serde_json::to_vec(&data)?)?;
    }
    if packed.len() > UDP_MAX_BYTES { return Err(io::Error::other("payload exceeds 1200 bytes")); }
    Ok(packed)
}

#[derive(Default)]
struct Udp {
    target: Option<(UdpSocket, SocketAddr)>,
    destination: Option<String>,
    sent: u64,
    errors: u64,
    last_error: Option<String>,
}

impl Udp {
    /// `IP:PORT` or `[IPv6]:PORT`, literal addresses only: a DNS lookup could stall the sampler.
    fn open(destination: Option<&str>) -> Self {
        let mut udp = Udp { destination: destination.map(str::to_string), ..Udp::default() };
        let Some(text) = destination else { return udp };
        let opened = text.parse::<SocketAddr>().map_err(|e| e.to_string())
            .and_then(|address| if address.port() == 0 { Err("port 0".into()) } else { Ok(address) })
            .and_then(|address| {
                let socket = UdpSocket::bind(if address.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })
                    .map_err(|e| e.to_string())?;
                socket.set_nonblocking(true).map_err(|e| e.to_string())?;
                Ok((socket, address))
            });
        match opened {
            Ok(target) => udp.target = Some(target),
            Err(error) => {
                eprintln!("captura-observacion: UDP disabled: {error}");
                udp.last_error = Some(format!("destino invalido: {}", corto(error)));
            }
        }
        udp
    }

    fn send(&mut self, record: &Value, zones: &[(String, PathBuf)]) {
        let Some((socket, address)) = &self.target else { return };
        match udp_payload(record, zones).and_then(|packet| socket.send_to(&packet, address)) {
            Ok(_) => self.sent += 1,
            Err(error) => {
                if self.errors == 0 { eprintln!("captura-observacion: UDP send failed: {error}"); }
                self.errors += 1;
                self.last_error = Some(corto(error));
            }
        }
    }
}

fn iso_utc(ts: f64) -> String {
    let millis = (ts * 1000.0) as i64;
    let seconds = (millis / 1000) as libc::time_t;
    // SAFETY: gmtime_r only writes the zeroed `tm` that it receives.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::gmtime_r(&seconds, &mut tm) };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}+00:00", tm.tm_year + 1900, tm.tm_mon + 1,
        tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec, millis % 1000)
}

/// Temporary file in the same directory plus rename: a reader sees the old or the new snapshot.
pub fn write_state(path: &Path, value: &Value) -> io::Result<()> {
    let name = path.file_name().ok_or_else(|| io::Error::other("state path has no file name"))?;
    let temporary = path.with_file_name(format!(".{}.{}.tmp", name.to_string_lossy(), std::process::id()));
    // A leftover of an earlier process with the same pid; if it cannot go, the exclusive create says why.
    let _ = fs::remove_file(&temporary);
    let result = OpenOptions::new().write(true).create_new(true).mode(0o644).open(&temporary)
        .and_then(|mut file| file.write_all(&serde_json::to_vec(value)?))
        .and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        // Best effort: the write error is what gets reported.
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// `mlockall(MCL_CURRENT|MCL_FUTURE)` when root; returns "ok" or the reason.
pub fn lock_memory(euid: u32, mlockall: impl FnOnce(libc::c_int) -> libc::c_int) -> String {
    if euid != 0 { return "omitido: no es root".into(); }
    if mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) == 0 { return "ok".into(); }
    let error = io::Error::last_os_error();
    format!("fallo: errno {} ({error})", error.raw_os_error().unwrap_or(0))
}

struct Daemon<'a> {
    config: &'a Config,
    ring: Ring,
    boot: String,
    read: ReadFn,
    sensors: Arc<Mutex<Sensors>>,
    generation: u64,
    inventory: Arc<Inventory>,
    last: Value,
    mlock: String,
    sync: Arc<Mutex<SyncState>>,
    warned_sync: u64,
    udp: Udp,
    ring_errors: u64,
    state_errors: u64,
    delays: u64,
}

impl Daemon<'_> {
    fn write(&mut self, mut record: Map<String, Value>) -> Value {
        // A sample already carries the time it was read at.
        record.entry("ts").or_insert_with(|| json!(round_to(now_seconds(), 3)));
        record.insert("boot".into(), json!(self.boot));
        let mut record = Value::Object(record);
        match self.ring.write(&record) {
            Ok(seq) => record["seq"] = json!(seq),
            Err(failure) => {
                if self.ring_errors == 0 {
                    eprintln!("captura-observacion: ring write failed, state and UDP continue: {}", failure.error);
                }
                self.ring_errors += 1;
            }
        }
        record
    }

    fn event(&mut self, mut fields: Value) {
        fields["tipo"] = json!("evento");
        if let Value::Object(map) = fields { self.write(map); }
    }

    fn sample(&self) -> Map<String, Value> {
        let mut record = Map::new();
        let mut missing = Map::new();
        record.insert("tipo".into(), json!("muestra"));
        record.insert("ts".into(), json!(round_to(now_seconds(), 3)));
        sample_proc(&*self.read, &self.config.root, &mut record, &mut missing);
        {
            let sensors = self.sensors.lock().unwrap();
            let age = sensors.taken.map(|at| at.elapsed());
            match age {
                Some(age) if age <= self.config.sensor_max_age => {
                    record.extend(sensors.values.clone());
                    missing.extend(sensors.missing.clone());
                    record.insert("sensors_age_s".into(), json!(round_to(age.as_secs_f64(), 3)));
                }
                _ => {
                    let reason = match age {
                        Some(age) => format!("stale sensor reading: {:.1} s old", age.as_secs_f64()),
                        None => "sensor reading pending".into(),
                    };
                    missing.insert("termica".into(), json!(reason));
                    missing.insert("hwmon".into(), json!(reason));
                }
            }
        }
        if !missing.is_empty() { record.insert("ausente".into(), Value::Object(missing)); }
        record
    }

    /// Records a new inventory: one record per zone plus one with the hwmon names, which do not fit in one slot.
    fn take_inventory(&mut self) {
        {
            let sensors = self.sensors.lock().unwrap();
            if sensors.generation == self.generation { return; }
            self.generation = sensors.generation;
            self.inventory = sensors.inventory.clone();
        }
        let mut records: Vec<Value> = self.inventory.zones.iter().map(|(key, kind, trips, error)| {
            let mut record = json!({"tipo":"inventario","zona":key,"zona_tipo":kind,"trips":trips});
            if let Some(error) = error { record["error"] = json!(error); }
            record
        }).collect();
        records.push(json!({"tipo":"inventario","nombres":self.inventory.hwmon_names,
            "ausente":self.inventory.missing}));
        for record in records {
            if let Value::Object(map) = record { self.write(map); }
        }
    }

    /// Never blocks on the disk: a hung `fdatasync` is noted once while it is still running.
    fn watch_sync(&mut self) {
        let (hung, notices) = {
            let mut shared = self.sync.lock().unwrap();
            let hung = shared.in_progress.filter(|(call, started)| {
                *call != self.warned_sync && started.elapsed() > self.config.sync_deadline
            });
            (hung, std::mem::take(&mut shared.notices))
        };
        if let Some((call, started)) = hung {
            self.warned_sync = call;
            let seconds = round_to(started.elapsed().as_secs_f64(), 3);
            eprintln!("captura-observacion: fdatasync hung for {seconds} s; sampling continues");
            self.event(json!({"evento":"fsync_lento","en_curso":true,"lleva_s":seconds}));
        }
        for notice in notices { self.event(notice); }
    }

    /// `ts` is the time of the last sample, never the time of publication. No sample, no snapshot.
    fn state(&self) -> Option<Value> {
        let ts = self.last["ts"].as_f64()?;
        let zones: Map<String, Value> = self.inventory.zones.iter()
            .map(|(key, kind, trips, _)| (key.clone(), json!({"tipo":kind,"trips":trips}))).collect();
        let fsync = {
            let shared = self.sync.lock().unwrap();
            json!({"ultimo_s":shared.last_s,"max_s":shared.max_s,"lentos":shared.slow,"errores":shared.errors,
                "en_curso_s":shared.in_progress.map(|(_, started)| round_to(started.elapsed().as_secs_f64(), 3))})
        };
        Some(json!({"formato":STATE_FORMAT,"ts":ts,"ts_iso":iso_utc(ts),"boot":self.boot,
            "pid":std::process::id(),"intervalo_s":self.config.interval.as_secs_f64(),"ultima":self.last,
            "zonas":zones,"hwmon_nombres":self.inventory.hwmon_names,"fsync":fsync,"mlock":self.mlock,
            "udp":{"destino":self.udp.destination,"enviados":self.udp.sent,"errores":self.udp.errors,
                "ultimo_error":self.udp.last_error},
            "errores":{"anillo":self.ring_errors,"estado":self.state_errors},"atrasos":self.delays,
            "anillo":self.config.ring.to_string_lossy()}))
    }

    fn publish(&mut self) {
        let Some(state) = self.state() else { return };
        if let Err(error) = write_state(&self.config.state, &state) {
            if self.state_errors == 0 {
                eprintln!("captura-observacion: cannot write {}: {error}", self.config.state.display());
            }
            self.state_errors += 1;
        }
    }
}

/// Runs until `stop` is set. The ring arrives open and locked.
pub fn run(config: &Config, ring: Ring, notes: Vec<String>, mlock: String, read: ReadFn, mut sync: SyncFn,
           stop: &AtomicBool) -> io::Result<()> {
    let shared = Arc::new(Mutex::new(SyncState::default()));
    let mut daemon = Daemon {
        config, boot: boot_id(&*read, &config.root), read: read.clone(), sensors: Arc::default(), generation: 0,
        inventory: Arc::default(), last: Value::Null,
        mlock: mlock.clone(), sync: shared.clone(), warned_sync: 0, udp: Udp::open(config.udp.as_deref()),
        ring_errors: 0, state_errors: 0, delays: 0, ring,
    };
    let file = daemon.ring.file.clone();
    daemon.event(json!({"evento":"arranque","pid":std::process::id(),"notas":notes,"mlock":mlock,
        "raiz":config.root.to_string_lossy(),"intervalo_s":config.interval.as_secs_f64()}));
    let (stop_sensors, sensors_stopped) = mpsc::channel::<()>();
    let (first_pass, sensors_ready) = mpsc::channel::<()>();
    {
        let (root, sensors) = (config.root.clone(), daemon.sensors.clone());
        let (every, inventory_every) = (config.interval, config.inventory_every);
        // Never joined: a hung sysfs read must not hold the stop.
        std::thread::Builder::new().name("sensors".into()).stack_size(256 * 1024).spawn(move || {
            watch_sensors(root, read, every, inventory_every, sensors, sensors_stopped, first_pass)
        })?;
    }
    let (stop_sync, stopped) = mpsc::channel::<()>();
    let (done_sync, done) = mpsc::channel::<()>();
    let (every, deadline) = (config.sync_every, config.sync_deadline);
    // With MCL_FUTURE the whole thread stack stays locked, so it is kept small.
    std::thread::Builder::new().name("fdatasync".into()).stack_size(256 * 1024).spawn(move || {
        while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
            sync_once(&file, &mut sync, deadline, &shared);
        }
        sync_once(&file, &mut sync, deadline, &shared); // carries the `parada` event to disk
        let _ = done_sync.send(()); // the receiver is gone only if the deadline already passed
    })?;
    // A slow first pass only delays the start by this much; the samples then declare the sensors absent.
    if sensors_ready.recv_timeout(SENSOR_STARTUP_WAIT).is_err() {
        eprintln!("captura-observacion: first sensor reading is late; sampling without it");
    }
    drop(sensors_ready);
    let mut published: Option<Instant> = None;
    let mut next = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        daemon.take_inventory();
        let record = daemon.sample();
        daemon.last = daemon.write(record);
        daemon.udp.send(&daemon.last, &daemon.inventory.temps);
        daemon.watch_sync();
        // Half a period of slack: a tick that lands just short of the second must not wait one more.
        if published.is_none_or(|at| at.elapsed() + config.interval / 2 >= config.state_every) {
            published = Some(Instant::now());
            daemon.publish();
        }
        next += config.interval;
        if Instant::now() > next + config.interval {
            daemon.delays += 1; // more than one period late: re-anchor instead of bursting
            next = Instant::now();
        }
        while !stop.load(Ordering::SeqCst) && Instant::now() < next {
            std::thread::sleep((next - Instant::now()).min(Duration::from_millis(50)));
        }
    }
    daemon.watch_sync();
    let delays = daemon.delays;
    daemon.event(json!({"evento":"parada","atrasos":delays}));
    drop(stop_sensors);
    drop(stop_sync);
    if done.recv_timeout(config.sync_deadline).is_err() {
        eprintln!("captura-observacion: last fdatasync did not finish in time");
    }
    daemon.publish();
    Ok(())
}
