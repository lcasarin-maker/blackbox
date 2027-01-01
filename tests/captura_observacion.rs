use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::os::unix::fs::MetadataExt;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};
use std::sync::atomic::{AtomicU64, Ordering};
use std::ffi::CString;

#[allow(dead_code)]
#[path = "../rust/captura/main.rs"]
mod captura;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let allowed = PathBuf::from(std::env::var_os("HOME").expect("HOME is required"))
            .join("scratch/blackbox");
        let root = if let Some(override_root) = std::env::var_os("BB_CAPTURE_SCRATCH") {
            let allowed_canonical = allowed.canonicalize().expect("scratch root must exist");
            let root = PathBuf::from(override_root).canonicalize().expect("scratch override must exist");
            assert!(root.starts_with(allowed_canonical), "BB_CAPTURE_SCRATCH must stay under HOME/scratch/blackbox");
            root
        } else {
            fs::create_dir_all(&allowed).unwrap();
            allowed.canonicalize().unwrap()
        };
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = root.join(format!("captura-observacion-{}-{nonce}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/captura_observacion")
}

fn run(root: &Path, ring: &Path, samples: usize, extra: &[String]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_captura-observacion"));
    let mut scratch_root = ring.parent().unwrap();
    while !scratch_root.is_dir() { scratch_root = scratch_root.parent().unwrap(); }
    command.env("BB_CAPTURE_SCRATCH", scratch_root);
    command.args(["--fixture", root.to_str().unwrap(), "--ring", ring.to_str().unwrap(),
                  "--samples", &samples.to_string(), "--ts-base", "1000000000", "--step-seconds", "0.25"]);
    command.args(extra);
    command.output().unwrap()
}

#[test]
fn derived_timestamp_overflow_is_rejected_before_evidence_creation() {
    let scratch = Scratch::new();
    let ring = scratch.0.join("overflow.bin");
    let out = Command::new(env!("CARGO_BIN_EXE_captura-observacion"))
        .env("BB_CAPTURE_SCRATCH", &scratch.0)
        .args(["--fixture", fixture().to_str().unwrap(), "--ring", ring.to_str().unwrap(),
            "--samples", "2", "--ts-base", "1e308", "--step-seconds", "1e308"])
        .output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("timestamp derivado"));
    assert!(!ring.exists());
}

#[test]
fn marked_fixture_rejects_external_marker_symlink() {
    let scratch = Scratch::new();
    let outside = scratch.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret"), "synthetic outside value").unwrap();

    let marker_root = scratch.0.join("marker-fixture");
    copy_tree(&fixture(), &marker_root);
    fs::remove_file(marker_root.join(".bb-capture-fixture")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret"), marker_root.join(".bb-capture-fixture")).unwrap();
    let marker_ring = scratch.0.join("marker-ring.bin");
    let out = run(&marker_root, &marker_ring, 1, &[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("fuera del fixture"));
    assert!(!marker_ring.exists());

}

#[test]
fn marked_fixture_rejects_external_psi_symlink() {
    let scratch = Scratch::new();
    let outside = scratch.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("memory"), "some avg10=42 avg60=40 avg300=38 total=100\nfull avg10=0 avg60=0 avg300=0 total=0\n").unwrap();
    let source_root = scratch.0.join("source-fixture");
    copy_tree(&fixture(), &source_root);
    fs::remove_file(source_root.join("proc/pressure/memory")).unwrap();
    std::os::unix::fs::symlink(outside.join("memory"), source_root.join("proc/pressure/memory")).unwrap();
    let source_ring = scratch.0.join("source-ring.bin");
    let out = run(&source_root, &source_ring, 1, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let row = &python_ring(&source_ring)["samples"][0];
    assert!(row.get("ausente").and_then(|missing| missing.get("psi_memory"))
        .and_then(Value::as_str).is_some_and(|error| error.contains("fuera del fixture")));
    assert!(row["psi"].get("memory").is_none());

    let ancestor_root = scratch.0.join("ancestor-fixture");
    copy_tree(&fixture(), &ancestor_root);
    fs::remove_dir_all(ancestor_root.join("proc/pressure")).unwrap();
    std::os::unix::fs::symlink(&outside, ancestor_root.join("proc/pressure")).unwrap();
    let ancestor_ring = scratch.0.join("ancestor-ring.bin");
    let out = run(&ancestor_root, &ancestor_ring, 1, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let row = &python_ring(&ancestor_ring)["samples"][0];
    assert!(row.get("ausente").and_then(|missing| missing.get("psi_memory"))
        .and_then(Value::as_str).is_some_and(|error| error.contains("fuera del fixture")));
    assert!(row["psi"].get("memory").is_none());
}

#[test]
fn scratch_override_escape_is_rejected_before_ring_creation() {
    let scratch = Scratch::new();
    let ring = scratch.0.join("escape.bin");
    let escape = PathBuf::from(std::env::var_os("HOME").unwrap()).join("scratch");
    let out = Command::new(env!("CARGO_BIN_EXE_captura-observacion"))
        .env("BB_CAPTURE_SCRATCH", &escape)
        .args(["--fixture", fixture().to_str().unwrap(), "--ring", ring.to_str().unwrap(),
            "--samples", "1", "--ts-base", "100", "--step-seconds", "1"])
        .output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("BB_CAPTURE_SCRATCH fuera"));
    assert!(!ring.exists());

    let link = scratch.0.join("escape-link");
    std::os::unix::fs::symlink(PathBuf::from(std::env::var_os("HOME").unwrap()).join("scratch"), &link).unwrap();
    let linked_ring = scratch.0.join("symlink-escape.bin");
    let out = Command::new(env!("CARGO_BIN_EXE_captura-observacion"))
        .env("BB_CAPTURE_SCRATCH", &link)
        .args(["--fixture", fixture().to_str().unwrap(), "--ring", linked_ring.to_str().unwrap(),
            "--samples", "1", "--ts-base", "100", "--step-seconds", "1"])
        .output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("BB_CAPTURE_SCRATCH fuera"));
    assert!(!linked_ring.exists());
}

#[test]
fn rejected_thermal_zone_is_reported_alongside_valid_zone() {
    let scratch = Scratch::new();
    let root = scratch.0.join("fixture");
    copy_tree(&fixture(), &root);
    let outside = scratch.0.join("outside-zone");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("temp"), "99999\n").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("sys/class/thermal/thermal_zone1")).unwrap();
    let ring = scratch.0.join("thermal.bin");
    let out = run(&root, &ring, 1, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let row = &python_ring(&ring)["samples"][0];
    assert_eq!(row["temp_c"]["0"], 93.0);
    assert!(row["ausente"]["tz1"].as_str().unwrap().contains("fuera del fixture"));
}

#[test]
fn thermal_root_symlink_is_rejected_before_enumeration() {
    let scratch = Scratch::new();
    let root = scratch.0.join("fixture");
    copy_tree(&fixture(), &root);
    let outside = scratch.0.join("outside-thermal");
    fs::create_dir_all(outside.join("thermal_zone0")).unwrap();
    fs::write(outside.join("thermal_zone0/temp"), "99999\n").unwrap();
    fs::remove_dir_all(root.join("sys/class/thermal")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("sys/class/thermal")).unwrap();
    let ring = scratch.0.join("thermal-root-link.bin");
    let out = run(&root, &ring, 1, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let row = &python_ring(&ring)["samples"][0];
    assert!(row["ausente"].get("termica").is_some());
    assert!(row.get("temp_c").is_none());
}

#[test]
fn fifo_fixture_source_is_rejected_without_waiting_for_a_writer() {
    let scratch = Scratch::new();
    let root = scratch.0.join("fixture");
    copy_tree(&fixture(), &root);
    let source = root.join("proc/pressure/memory");
    fs::remove_file(&source).unwrap();
    let encoded = CString::new(source.as_os_str().as_encoded_bytes()).unwrap();
    let result = unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) };
    assert_eq!(result, 0);
    let ring = scratch.0.join("fifo.bin");
    let out = run(&root, &ring, 1, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let row = &python_ring(&ring)["samples"][0];
    assert!(row["ausente"]["psi_memory"].as_str().unwrap().contains("archivo regular"));
}

fn python_ring(path: &Path) -> Value {
    let code = r#"import json,sys; sys.path.insert(0,'.'); from tools import ultimo_aliento as u; r=u.leer_anillo(sys.argv[1]); print(json.dumps({'header':r['cabecera'],'seqs':[x['seq'] for x in r['registros']],'samples':[x for x in r['registros'] if x.get('tipo')=='muestra'],'ilegibles':r['ilegibles']},separators=(',',':')) )"#;
    let out = Command::new("python3").args(["-B", "-I", "-c", code, path.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "python reader failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for item in fs::read_dir(source).unwrap() {
        let item = item.unwrap();
        let dest = target.join(item.file_name());
        if item.file_type().unwrap().is_dir() {
            copy_tree(&item.path(), &dest);
        } else {
            fs::copy(item.path(), dest).unwrap();
        }
    }
}

#[test]
fn ring_matches_authentic_python_reader_and_retains_every_sequence() {
    let scratch = Scratch::new();
    let ring = scratch.0.join("rust-ring.bin");
    let out = run(&fixture(), &ring, 256, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let stored = python_ring(&ring);
    assert_eq!(stored["ilegibles"], 0);
    assert_eq!(stored["seqs"], json!((0..256).collect::<Vec<_>>()));
    assert_eq!(stored["samples"].as_array().unwrap().len(), 256);
    assert_eq!(stored["samples"][0]["boot"], "0123456789abcdef0123456789abcdef");
    assert_eq!(stored["samples"][0]["ts"], 1_000_000_000.0);
    assert_eq!(stored["samples"][0]["psi"]["memory"]["some"], json!([2.5,1.25,0.2,223456]));
    assert_eq!(stored["samples"][0]["mem_kb"]["MemAvailable"], 60_115_000);
    assert_eq!(stored["samples"][0]["temp_c"]["0"], 93.0);
    assert_eq!(stored["samples"][0]["loadavg"], json!([3.1,2.05,1.0]));
    assert_eq!(report["build_profile"], if cfg!(debug_assertions) { "debug" } else { "release" });
    assert!(report["latency_ms"]["p95"].as_f64().unwrap() <= 25.0);
    assert!(report["peak_rss_mib"].as_f64().unwrap() <= 48.0);
    assert_eq!(fs::metadata(&ring).unwrap().len(), 4 * 1024 * 1024);
    assert!(fs::metadata(&ring).unwrap().blocks() * 512 >= 4 * 1024 * 1024);
}

#[test]
fn unreadable_psi_is_reported_and_other_fields_survive() {
    let scratch = Scratch::new();
    let root = scratch.0.join("fixture");
    copy_tree(&fixture(), &root);
    fs::write(root.join("proc/pressure/memory"), "malformed input\n").unwrap();
    let ring = scratch.0.join("ring.bin");
    let out = run(&root, &ring, 1, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stored = python_ring(&ring);
    let row = &stored["samples"][0];
    assert!(row["ausente"]["psi_memory"].as_str().unwrap().contains("sin linea some"));
    assert_eq!(row["mem_kb"]["MemAvailable"], 60_115_000);
    assert_eq!(row["temp_c"]["0"], 93.0);
}

#[test]
fn stale_source_is_declared_in_observe_mode_while_other_fields_survive() {
    let scratch = Scratch::new();
    let ring = scratch.0.join("ring.bin");
    let state = fixture().join("estado-viejo.json");
    let extra = vec!["--state-check".into(), state.display().to_string(), "--now".into(), "1006".into()];
    let out = run(&fixture(), &ring, 1, &extra);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stored = python_ring(&ring);
    let row = &stored["samples"][0];
    assert!(row["ausente"]["estado"].as_str().unwrap().contains("sello viejo"));
    assert_eq!(row["mem_kb"]["MemAvailable"], 60_115_000);
    assert_eq!(row["temp_c"]["0"], 93.0);
}

#[test]
fn nonfinite_psi_is_declared_and_other_sources_survive() {
    let scratch = Scratch::new();
    let root = scratch.0.join("fixture");
    copy_tree(&fixture(), &root);
    fs::write(root.join("proc/pressure/memory"),
        "some avg10=NaN avg60=1.25 avg300=0.20 total=223456\nfull avg10=0 avg60=0 avg300=0 total=0\n").unwrap();
    let ring = scratch.0.join("ring.bin");
    let out = run(&root, &ring, 1, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stored = python_ring(&ring);
    let row = &stored["samples"][0];
    assert!(row["ausente"]["psi_memory"].as_str().unwrap().contains("non-finite"));
    assert_eq!(row["mem_kb"]["MemAvailable"], 60_115_000);
    assert_eq!(row["temp_c"]["0"], 93.0);
}

#[test]
fn missing_fixture_is_rejected_without_falling_back_to_live_proc() {
    let out = Command::new(env!("CARGO_BIN_EXE_captura-observacion")).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("falta --fixture"));
}

#[test]
fn malformed_nonfinite_and_unbounded_arguments_are_rejected_before_opening_output() {
    let scratch = Scratch::new();
    for (name, samples, ts, step, expected) in [
        ("too-many", "4093", "1000000000", "0.25", "fuera del rango"),
        ("nan-time", "1", "NaN", "0.25", "no finito"),
        ("infinite-step", "1", "1000000000", "inf", "no finito"),
    ] {
        let ring = scratch.0.join(format!("{name}.bin"));
        let out = Command::new(env!("CARGO_BIN_EXE_captura-observacion"))
            .args(["--fixture", fixture().to_str().unwrap(), "--ring", ring.to_str().unwrap(),
                "--samples", samples, "--ts-base", ts, "--step-seconds", step])
            .output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{name}");
        assert!(String::from_utf8_lossy(&out.stderr).contains(expected), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(!ring.exists(), "{name} created an output despite invalid input");
    }
}

#[test]
fn oversized_source_is_declared_while_other_sources_survive() {
    let scratch = Scratch::new();
    let root = scratch.0.join("fixture");
    copy_tree(&fixture(), &root);
    fs::write(root.join("proc/meminfo"), "MemAvailable: 1 kB\n".repeat(10_000)).unwrap();
    let ring = scratch.0.join("ring.bin");
    let out = run(&root, &ring, 1, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let row = &python_ring(&ring)["samples"][0];
    assert!(row["ausente"]["meminfo"].as_str().unwrap().contains("65536"));
    assert_eq!(row["psi"]["memory"]["some"], json!([2.5,1.25,0.2,223456]));
    assert_eq!(row["temp_c"]["0"], 93.0);
}

#[test]
fn existing_destination_is_preserved_and_refused() {
    let scratch = Scratch::new();
    let ring = scratch.0.join("existing.bin");
    fs::write(&ring, "pre-existing evidence").unwrap();
    let out = run(&fixture(), &ring, 1, &[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("destino existente"));
    assert_eq!(fs::read(ring).unwrap(), b"pre-existing evidence");
}

#[test]
fn output_open_failure_returns_partial_sample_and_declares_could_not_run() {
    let scratch = Scratch::new();
    let non_directory = scratch.0.join("not-a-directory");
    fs::write(&non_directory, "occupied").unwrap();
    let destination = non_directory.join("ring.bin");
    let out = run(&fixture(), &destination, 1, &[]);
    assert_eq!(out.status.code(), Some(2));
    let partial: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(partial["boot"], "0123456789abcdef0123456789abcdef");
    assert_eq!(partial["temp_c"]["0"], 93.0);
    assert!(String::from_utf8_lossy(&out.stderr).contains("COULD_NOT_RUN"));
    assert!(String::from_utf8_lossy(&out.stderr).contains("open"));
}

#[test]
fn real_read_only_descriptor_write_failure_preserves_partial_record() {
    let scratch = Scratch::new();
    let path = scratch.0.join("readonly.bin");
    File::create(&path).unwrap().write_all(b"existing evidence").unwrap();
    let file = OpenOptions::new().read(true).open(&path).unwrap();
    let record = json!({"seq":0,"boot":"0123456789abcdef0123456789abcdef","tipo":"muestra","temp_c":{"0":93.0}});
    let failure = captura::write_record(&file, 0, 1024, &record).unwrap_err();
    assert!(failure.error.contains("Bad file descriptor"), "{}", failure.error);
    assert_eq!(failure.record, record);
}

#[test]
fn missing_peak_rss_is_an_instrument_failure_not_zero() {
    assert!(captura::parse_peak_rss("VmRSS: 100 kB\n").is_err());
}

// --- daemon mode ---------------------------------------------------------------------------------------------------
// Every daemon below reads a synthetic root and writes under HOME/scratch/blackbox.

use captura::daemon::{self, Config, ReadFn, SyncFn};
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BOOT: &str = "0123456789abcdef0123456789abcdef";
const SLOTS: u64 = 4092;

struct Sandbox {
    scratch: Scratch,
    root: PathBuf,
    ring: PathBuf,
    state: PathBuf,
}

fn put(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Marked synthetic /proc and /sys: `zones` thermal zones with three trips each and one hwmon chip.
fn sandbox(zones: usize) -> Sandbox {
    let scratch = Scratch::new();
    let root = scratch.0.join("root");
    put(&root, ".bb-capture-fixture", "blackbox-captura-observacion-fixture/1\n");
    put(&root, "proc/sys/kernel/random/boot_id", "01234567-89ab-cdef-0123-456789abcdef\n");
    for resource in ["cpu", "memory", "io"] {
        put(&root, &format!("proc/pressure/{resource}"),
            "some avg10=1.50 avg60=0.75 avg300=0.10 total=123456\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n");
    }
    put(&root, "proc/meminfo", "MemTotal: 131072000 kB\nMemFree: 1696136 kB\nMemAvailable: 60115000 kB\n\
SwapTotal: 16777212 kB\nSwapFree: 16000000 kB\nDirty: 168 kB\n");
    put(&root, "proc/loadavg", "3.10 2.05 1.00 4/812 99999\n");
    fs::create_dir_all(root.join("sys/class/thermal")).unwrap();
    for n in 0..zones {
        let zone = format!("sys/class/thermal/thermal_zone{n}");
        put(&root, &format!("{zone}/type"), &format!("soc_zone{n}\n"));
        put(&root, &format!("{zone}/temp"), &format!("{}\n", 93000 + n * 500));
        for (i, temp, kind) in [(0, 104800, "critical"), (2, 99800, "hot"), (10, 89800, "passive")] {
            put(&root, &format!("{zone}/trip_point_{i}_temp"), &format!("{temp}\n"));
            put(&root, &format!("{zone}/trip_point_{i}_type"), &format!("{kind}\n"));
        }
    }
    for (file, value) in [("name", "fake_pmic"), ("power1_input", "82400000"), ("in0_input", "19500"),
                          ("curr1_input", "4200"), ("temp1_input", "50000"), ("device/power2_input", "1500000")] {
        put(&root, &format!("sys/class/hwmon/hwmon0/{file}"), &format!("{value}\n"));
    }
    let ring = root.join("var/lib/bb-ultimo-aliento/anillo.bin");
    let state = root.join("run/bb-ultimo-aliento/estado_maquina.json");
    fs::create_dir_all(ring.parent().unwrap()).unwrap();
    fs::create_dir_all(state.parent().unwrap()).unwrap();
    Sandbox { scratch, root, ring, state }
}

impl Sandbox {
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command.env_remove("BB_ULTIMO_ALIENTO_UDP");
        command.env("BB_CAPTURE_SCRATCH", &self.scratch.0).stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }

    fn arguments(&self) -> Vec<String> {
        ["--demonio", "--raiz", self.root.to_str().unwrap()].map(String::from).to_vec()
    }

    fn daemon(&self) -> Command {
        let mut command = self.command(env!("CARGO_BIN_EXE_captura-observacion"));
        command.args(self.arguments());
        command
    }

    fn start(&self, extra: &[&str]) -> Daemon {
        Daemon(Some(self.daemon().args(extra).spawn().unwrap()))
    }

    fn state_value(&self) -> Option<Value> {
        serde_json::from_slice(&fs::read(&self.state).ok()?).ok()
    }

    fn last_seq(&self) -> u64 {
        self.state_value().and_then(|state| state["ultima"]["seq"].as_u64()).unwrap_or(0)
    }

    fn wait_seq(&self, seq: u64) {
        wait_for("sample in state", || self.last_seq() >= seq);
    }

    /// Runs until `samples` more records exist, then stops with SIGTERM.
    fn run_some(&self, from: u64, extra: &[&str]) -> String {
        let daemon = self.start(extra);
        wait_for("new samples", || self.last_seq() >= from);
        daemon.stop(libc::SIGTERM)
    }

    fn records(&self) -> Vec<Value> {
        records(&self.ring).0
    }

    fn config(&self) -> Config {
        let mut config = Config::new(self.root.clone(), self.ring.clone(), self.state.clone());
        config.interval = Duration::from_millis(20);
        config.sync_every = Duration::from_millis(50);
        config.state_every = Duration::from_millis(50);
        config
    }

    /// In-process daemon with an injected sync, until `until` holds.
    fn run_in_process(&self, config: Config, sync: SyncFn, until: impl Fn() -> bool) {
        let read = daemon::reader(config.root.clone());
        self.run_with(config, read, sync, until);
    }

    fn run_with(&self, config: Config, read: ReadFn, sync: SyncFn, until: impl Fn() -> bool) {
        let (ring, notes) = captura::Ring::open(&self.ring, false).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            daemon::run(&config, ring, notes, "omitido: prueba".into(), read, sync, &flag).unwrap()
        });
        wait_for("in-process condition", until);
        stop.store(true, Ordering::SeqCst);
        thread.join().unwrap();
    }
}

struct Daemon(Option<Child>);

impl Daemon {
    fn pid(&self) -> i32 {
        self.0.as_ref().unwrap().id() as i32
    }

    fn alive(&mut self) -> bool {
        self.0.as_mut().unwrap().try_wait().unwrap().is_none()
    }

    fn finish(mut self) -> Output {
        let mut child = self.0.take().unwrap();
        let limit = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > limit {
                let _ = child.kill();
                panic!("the daemon did not exit: {:?}", child.wait_with_output());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        child.wait_with_output().unwrap()
    }

    fn stop(self, signal: i32) -> String {
        assert_eq!(unsafe { libc::kill(self.pid(), signal) }, 0);
        let output = self.finish();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(output.status.code(), Some(0), "{stderr}");
        stderr
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(15);
    while !condition() {
        assert!(Instant::now() < limit, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn python(code: &str, args: &[&str]) -> Value {
    let code = format!("import json,sys; sys.path.insert(0,'.'); {code}");
    let out = Command::new("python3").args(["-B", "-I", "-c", &code]).args(args).output().unwrap();
    assert!(out.status.success(), "python failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

/// Records and torn-slot count as the authentic Python reader sees them.
fn records(ring: &Path) -> (Vec<Value>, u64) {
    let read = python("from tools import ultimo_aliento as u; r=u.leer_anillo(sys.argv[1]); \
print(json.dumps([r['registros'], r['ilegibles']]))", &[ring.to_str().unwrap()]);
    (read[0].as_array().unwrap().clone(), read[1].as_u64().unwrap())
}

fn of_kind<'a>(records: &'a [Value], key: &str, value: &str) -> Vec<&'a Value> {
    records.iter().filter(|record| record[key] == value).collect()
}

fn seqs(records: &[Value]) -> Vec<u64> {
    records.iter().map(|record| record["seq"].as_u64().unwrap()).collect()
}

fn python_writes_ring(ring: &Path, count: u64) {
    python("from tools import ultimo_aliento as u; a=u.Anillo(sys.argv[1]); a.abrir(); \
[a.escribir({'tipo':'muestra','boot':'anterior','ts':float(i),'i':i}) for i in range(int(sys.argv[2]))]; \
a.cerrar(); print('null')", &[ring.to_str().unwrap(), &count.to_string()]);
}

#[test]
fn daemon_ring_and_state_are_read_by_the_unchanged_python_readers() {
    let sandbox = sandbox(7);
    let daemon = sandbox.start(&["--intervalo", "0.05"]);
    sandbox.wait_seq(30);
    // `--estado` is the freshness check of every consumer: rc 0 only with a stamp younger than 5 s.
    let cli = |mode: &str| Command::new("python3")
        .args(["-B", "-I", "tools/ultimo_aliento.py", mode, "--estado-ruta", sandbox.state.to_str().unwrap(),
               "--anillo", sandbox.ring.to_str().unwrap()])
        .output().unwrap();
    let estado = cli("--estado");
    assert_eq!(estado.status.code(), Some(0), "{}", String::from_utf8_lossy(&estado.stdout));
    let report: Value = serde_json::from_slice(&estado.stdout).unwrap();
    assert_eq!(report["fresco"], true);
    assert_eq!(report["anillo"]["ilegibles"], 0);

    // The verdict reader, unchanged, over the ring the daemon is writing.
    let verdict = python("from pathlib import Path; from tools import reboot_verdict as rv; \
rv.ANILLO=Path(sys.argv[1]); print(json.dumps(rv.aliento_en(sys.argv[2], 0.0, 4e9)))",
        &[sandbox.ring.to_str().unwrap(), BOOT]);
    assert!(verdict["filas_en_ventana"].as_u64().unwrap() >= 10, "{verdict}");
    assert_eq!(verdict["ultima_lectura"]["temp_c"]["6"], 96.0);
    assert!((0.04..0.2).contains(&verdict["periodo_s"].as_f64().unwrap()), "{verdict}");
    assert_eq!(verdict["curva_termica"][0]["termica"]["0"], 93.0);

    let pid = daemon.pid();
    daemon.stop(libc::SIGTERM);
    let volcado = cli("--volcar");
    assert_eq!(volcado.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&volcado.stderr).contains("de 4092 ranuras; 0 ilegibles"));

    // Fields that the external admission consumer reads from the snapshot.
    let state = sandbox.state_value().unwrap();
    assert_eq!(state["formato"], "bb-estado-maquina/1");
    assert_eq!(state["boot"], BOOT);
    assert_eq!(state["pid"], pid);
    assert_eq!(state["ultima"]["mem_kb"]["MemAvailable"], 60_115_000);
    assert_eq!(state["ultima"]["temp_c"]["1"], 93.5);
    assert_eq!(state["zonas"]["0"]["trips"][0], json!({"n":0,"temp_c":104.8,"tipo":"critical"}));
    assert_eq!(state["zonas"]["0"]["trips"][2]["n"], 10);
    assert_eq!(state["hwmon_nombres"], json!({"hwmon0":"fake_pmic"}));
    assert_eq!(state["mlock"], if unsafe { libc::geteuid() } == 0 { "ok" } else { "omitido: no es root" });
    assert!(state["ts_iso"].as_str().unwrap().ends_with("+00:00"));
    assert_eq!(fs::metadata(&sandbox.state).unwrap().mode() & 0o444, 0o444, "unprivileged readers");
    assert_eq!(fs::metadata(&sandbox.ring).unwrap().mode() & 0o444, 0o444, "unprivileged readers");
    assert_eq!(fs::read_dir(sandbox.state.parent().unwrap()).unwrap().count(), 1, "no temporary left");

    let records = sandbox.records();
    assert_eq!(records[0]["evento"], "arranque");
    assert_eq!(records[0]["notas"], json!(["anillo nuevo"]));
    assert_eq!(records[0]["pid"], pid);
    assert_eq!(records[0]["intervalo_s"], 0.05);
    let inventory = of_kind(&records, "tipo", "inventario");
    assert_eq!(inventory.len(), 8);
    assert_eq!(inventory[6]["zona"], "6");
    assert_eq!(inventory[6]["zona_tipo"], "soc_zone6");
    assert_eq!(inventory[7]["nombres"], json!({"hwmon0":"fake_pmic"}));
    let sample = of_kind(&records, "tipo", "muestra")[0];
    assert_eq!(sample["hwmon"], json!({"hwmon0/power1_input":82400000,"hwmon0/device/power2_input":1500000,
        "hwmon0/in0_input":19500,"hwmon0/curr1_input":4200}));
    assert!(sample.get("ausente").is_none() && sample.get("recortado").is_none(), "{sample}");
    assert_eq!(records.last().unwrap()["evento"], "parada");
    assert_eq!(records.last().unwrap()["atrasos"], 0);
}

#[test]
fn snapshot_and_records_equal_the_python_daemon_on_the_same_inputs() {
    let rust = sandbox(3);
    fs::remove_file(rust.root.join("proc/pressure/io")).unwrap();
    rust.run_some(8, &["--intervalo", "0.05"]);
    let ring = rust.scratch.0.join("python-ring.bin");
    let state = rust.scratch.0.join("python-state.json");
    let mut command = rust.command("python3");
    command.args(["-B", "-I", "tools/ultimo_aliento.py", "--raiz", rust.root.to_str().unwrap(), "--anillo",
        ring.to_str().unwrap(), "--estado-ruta", state.to_str().unwrap(), "--intervalo", "0.05"]);
    let daemon = Daemon(Some(command.spawn().unwrap()));
    wait_for("python samples", || fs::read(&state).ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|value| value["ultima"]["seq"].as_u64() >= Some(8)));
    daemon.stop(libc::SIGTERM);

    let stable = |mut value: Value| {
        for key in ["ts", "ts_iso", "seq", "pid", "anillo", "fsync", "atrasos", "sensors_age_s"] {
            value.as_object_mut().unwrap().remove(key);
        }
        if value["ultima"].is_object() {
            for key in ["ts", "seq", "sensors_age_s"] { value["ultima"].as_object_mut().unwrap().remove(key); }
        }
        // Error texts differ by language runtime; the set of unreadable sources must not.
        for path in ["ultima", ""] {
            let holder = if path.is_empty() { &mut value } else { &mut value[path] };
            if let Some(missing) = holder.get_mut("ausente").and_then(Value::as_object_mut) {
                for text in missing.values_mut() { *text = json!("unreadable"); }
            }
        }
        value
    };
    let python_state: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let rust_state = rust.state_value().unwrap();
    assert_eq!(rust_state["fsync"].as_object().unwrap().keys().collect::<Vec<_>>(),
               python_state["fsync"].as_object().unwrap().keys().collect::<Vec<_>>());
    assert_eq!(stable(rust_state), stable(python_state));

    let (rust_records, python_records) = (rust.records(), records(&ring).0);
    for kind in ["muestra", "inventario"] {
        assert_eq!(stable(of_kind(&rust_records, "tipo", kind)[0].clone()),
                   stable(of_kind(&python_records, "tipo", kind)[0].clone()), "{kind}");
    }
    for event in ["arranque", "parada"] {
        let keys = |records: &[Value]| of_kind(records, "evento", event)[0].as_object().unwrap()
            .keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&rust_records), keys(&python_records), "{event}");
    }
}

#[test]
fn default_paths_and_cadences_are_the_ones_consumers_expect() {
    let config = captura::daemon_config(&[], None).unwrap();
    let python = python("from tools import ultimo_aliento as u; print(json.dumps([u.ANILLO_RUTA,u.ESTADO_RUTA,\
u.INTERVALO_S,u.SYNC_CADA_S,u.FSYNC_PLAZO_S,u.INVENTARIO_CADA_S,u.ESTADO_CADA_S]))", &[]);
    assert_eq!(python, json!([config.ring.to_str(), config.state.to_str(), config.interval.as_secs_f64(),
        config.sync_every.as_secs_f64(), config.sync_deadline.as_secs_f64(),
        config.inventory_every.as_secs_f64(), config.state_every.as_secs_f64()]));
    assert_eq!(config.root, Path::new("/"));
}

#[test]
fn binary_calls_fdatasync_and_republishes_the_stamp_every_second() {
    let sandbox = sandbox(1);
    let trace = sandbox.scratch.0.join("trace.txt");
    let mut command = sandbox.command("strace");
    command.args(["-f", "-qq", "--kill-on-exit", "-ttt", "-e", "trace=fdatasync", "-o", trace.to_str().unwrap(),
        env!("CARGO_BIN_EXE_captura-observacion")]).args(sandbox.arguments());
    let strace = Daemon(Some(command.spawn().expect("strace is required")));
    wait_for("first stamp", || sandbox.state_value().is_some());
    let pid = sandbox.state_value().unwrap()["pid"].as_i64().unwrap() as i32;
    let mut stamps: Vec<f64> = Vec::new();
    let until = Instant::now() + Duration::from_millis(3400);
    while Instant::now() < until {
        let ts = sandbox.state_value().expect("snapshot is always whole")["ts"].as_f64().unwrap();
        if stamps.last() != Some(&ts) { stamps.push(ts); }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    assert_eq!(strace.finish().status.code(), Some(0));
    assert!(stamps.len() >= 4, "{stamps:?}");
    for pair in stamps.windows(2) {
        assert!((0.9..1.6).contains(&(pair[1] - pair[0])), "{stamps:?}");
    }
    let calls: Vec<f64> = fs::read_to_string(&trace).unwrap().lines()
        .filter(|line| line.contains("fdatasync("))
        .map(|line| line.split_whitespace().nth(1).unwrap().parse().unwrap()).collect();
    // One for the new header, one per second and a last one on the way out.
    assert!(calls.len() >= 5, "{calls:?}");
    for pair in calls[1..calls.len() - 1].windows(2) {
        assert!((0.9..1.6).contains(&(pair[1] - pair[0])), "{calls:?}");
    }
    let sample_gap = |records: Vec<Value>| {
        let ts: Vec<f64> = of_kind(&records, "tipo", "muestra").iter().map(|r| r["ts"].as_f64().unwrap()).collect();
        (ts[ts.len() - 1] - ts[0]) / (ts.len() - 1) as f64
    };
    let gap = sample_gap(sandbox.records());
    assert!((0.23..0.3).contains(&gap), "{gap}");
}

#[test]
fn a_hung_fdatasync_is_noted_once_while_sampling_continues() {
    let sandbox = sandbox(1);
    let mut config = sandbox.config();
    config.sync_deadline = Duration::from_millis(200);
    let window = Arc::new(Mutex::new((0u64, 0u64, false)));
    let seen = window.clone();
    let state = sandbox.state.clone();
    let sync: SyncFn = Box::new(move |_| {
        if seen.lock().unwrap().2 { return Ok(()); }
        let seq = || fs::read(&state).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["ultima"]["seq"].as_u64()).unwrap_or(0);
        let (start, first) = (Instant::now(), seq());
        while start.elapsed() < Duration::from_secs(3)
            && !(start.elapsed() > Duration::from_millis(500) && seq() >= first + 20) {
            std::thread::sleep(Duration::from_millis(5));
        }
        *seen.lock().unwrap() = (first, seq(), true);
        Ok(())
    });
    let done = window.clone();
    let end = sandbox.state.clone();
    sandbox.run_in_process(config, sync, move || done.lock().unwrap().2 && fs::read(&end).ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|v| v["fsync"]["lentos"] == 1));
    let (first, last, _) = *window.lock().unwrap();
    assert!(last >= first + 20, "sampling stopped while fdatasync hung: {first}..{last}");
    let records = sandbox.records();
    let slow = of_kind(&records, "evento", "fsync_lento");
    assert_eq!(slow.len(), 2, "{slow:?}");
    assert_eq!(slow[0]["en_curso"], true);
    assert!(slow[0]["lleva_s"].as_f64().unwrap() > 0.2);
    assert_eq!(slow[1]["en_curso"], false);
    assert!(slow[1]["duracion_s"].as_f64().unwrap() >= 0.5);
}

#[test]
fn a_failed_fdatasync_is_recorded_and_the_last_one_covers_the_stop_event() {
    let sandbox = sandbox(1);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let ring = sandbox.ring.clone();
    let sync: SyncFn = Box::new(move |_| {
        let stopped = fs::read(&ring).unwrap().windows(8).any(|window| window == b"\"parada\"");
        seen.lock().unwrap().push(stopped);
        Err(std::io::Error::from_raw_os_error(libc::EIO))
    });
    let count = calls.clone();
    sandbox.run_in_process(sandbox.config(), sync, move || count.lock().unwrap().len() >= 3);
    assert_eq!(calls.lock().unwrap().last(), Some(&true), "the stop event was not synced");
    let records = sandbox.records();
    let failed = of_kind(&records, "evento", "fsync_error");
    assert!(failed.len() >= 2 && failed[0]["error"].as_str().unwrap().contains("os error 5"), "{failed:?}");
    assert!(sandbox.state_value().unwrap()["fsync"]["errores"].as_u64().unwrap() >= 3);
    assert!(of_kind(&records, "tipo", "muestra").len() >= 5);
}

#[test]
fn restart_continues_a_python_ring_counts_the_torn_slot_and_python_can_take_it_back() {
    let sandbox = sandbox(1);
    python_writes_ring(&sandbox.ring, 10);
    // A cut in the middle of a write: half of a long record over the tail of a short one.
    let mut torn = serde_json::to_vec(&json!({"seq":4 + SLOTS,"tipo":"muestra","fill":"x".repeat(700)})).unwrap();
    torn.truncate(512);
    let file = OpenOptions::new().write(true).open(&sandbox.ring).unwrap();
    std::os::unix::fs::FileExt::write_all_at(&file, &torn, 4096 + 4 * 1024).unwrap();
    // A leftover temporary and a truncated snapshot from the previous boot.
    fs::write(&sandbox.state, "{\"formato\":\"bb-estado-ma").unwrap();

    let daemon = sandbox.start(&["--intervalo", "0.05"]);
    sandbox.wait_seq(15);
    daemon.stop(libc::SIGINT);
    let (all, unreadable) = records(&sandbox.ring);
    assert_eq!(unreadable, 1);
    assert_eq!(seqs(&all)[..9], [0, 1, 2, 3, 5, 6, 7, 8, 9]);
    assert_eq!(seqs(&all)[9..12], [10, 11, 12]);
    assert_eq!(all[9]["evento"], "arranque");
    assert_eq!(all[9]["notas"], json!(["1 ranuras ilegibles (escritura cortada)"]));
    assert_eq!(all.last().unwrap()["evento"], "parada", "SIGINT stops cleanly");
    assert!(!sandbox.ring.with_extension("bin.previo").exists());
    assert_eq!(sandbox.state_value().unwrap()["formato"], "bb-estado-maquina/1");

    // Rollback: the Python daemon opens the same ring and keeps counting.
    let reopened = python("from tools import ultimo_aliento as u; a=u.Anillo(sys.argv[1]); n=a.abrir(); \
print(json.dumps([n, a.seq]))", &[sandbox.ring.to_str().unwrap()]);
    assert_eq!(reopened[1].as_u64().unwrap(), seqs(&all).last().unwrap() + 1);
    assert_eq!(reopened[0], json!(["1 ranuras ilegibles (escritura cortada)"]));
}

#[test]
fn restart_after_a_wrap_keeps_the_slot_of_each_sequence() {
    let sandbox = sandbox(1);
    python_writes_ring(&sandbox.ring, SLOTS + 5);
    sandbox.run_some(SLOTS + 10, &["--intervalo", "0.05"]);
    let all = sandbox.records();
    assert_eq!(all.len() as u64, SLOTS);
    let start = of_kind(&all, "evento", "arranque")[0]["seq"].as_u64().unwrap();
    assert_eq!(start, SLOTS + 5);
    let mut slot = vec![0; 1024];
    let file = File::open(&sandbox.ring).unwrap();
    std::os::unix::fs::FileExt::read_exact_at(&file, &mut slot, 4096 + (start % SLOTS) * 1024).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&slot).unwrap()["seq"], start);
    assert_eq!(fs::metadata(&sandbox.ring).unwrap().len(), 4 * 1024 * 1024);
}

#[test]
fn a_truncated_or_foreign_ring_is_renamed_and_never_overwritten() {
    for damage in ["truncated", "foreign", "header"] {
        let sandbox = sandbox(1);
        python_writes_ring(&sandbox.ring, 5);
        let mut bytes = fs::read(&sandbox.ring).unwrap();
        match damage {
            "truncated" => bytes.truncate(1024 * 1024),
            "foreign" => bytes = b"forensic data of another version\n".to_vec(),
            _ => bytes[..16].fill(0),
        }
        fs::write(&sandbox.ring, &bytes).unwrap();
        sandbox.run_some(8, &["--intervalo", "0.05"]);
        let previous = sandbox.ring.with_extension("bin.previo");
        assert_eq!(fs::read(&previous).unwrap(), bytes, "{damage}");
        let all = sandbox.records();
        assert_eq!(all[0]["notas"], json!([
            format!("anillo invalido renombrado a {}", previous.display()), "anillo nuevo"]), "{damage}");
        assert_eq!(fs::metadata(&sandbox.ring).unwrap().len(), 4 * 1024 * 1024);
    }
}

#[test]
fn a_second_instance_on_the_same_ring_leaves_without_touching_it() {
    let sandbox = sandbox(1);
    let first = sandbox.start(&["--intervalo", "0.05"]);
    sandbox.wait_seq(5);
    let second = Daemon(Some(sandbox.daemon().spawn().unwrap())).finish();
    assert_eq!(second.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&second.stderr).contains("another instance"));
    assert!(!sandbox.ring.with_extension("bin.previo").exists());
    sandbox.wait_seq(sandbox.last_seq() + 5);
    first.stop(libc::SIGTERM);
    assert_eq!(of_kind(&sandbox.records(), "evento", "arranque").len(), 1);
}

/// A file size limit stands in for a full disk: the kernel refuses (or shortens) the write.
fn limit_file_size(command: &mut Command, bytes: libc::rlim_t) {
    unsafe {
        command.pre_exec(move || {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let limit = libc::rlimit { rlim_cur: bytes, rlim_max: libc::RLIM_INFINITY };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        });
    }
}

fn set_limit(pid: i32, bytes: libc::rlim_t) {
    let limit = libc::rlimit { rlim_cur: bytes, rlim_max: libc::RLIM_INFINITY };
    assert_eq!(unsafe { libc::prlimit(pid, libc::RLIMIT_FSIZE, &limit, std::ptr::null_mut()) }, 0);
}

#[test]
fn full_disk_at_creation_exits_with_an_error_and_a_later_start_recovers() {
    let sandbox = sandbox(1);
    let previous = sandbox.ring.with_extension("bin.previo");
    fs::write(&previous, "older evidence").unwrap();
    for _ in 0..2 {
        let mut command = sandbox.daemon();
        limit_file_size(&mut command, 1024 * 1024);
        let output = Daemon(Some(command.spawn().unwrap())).finish();
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("cannot open ring"));
        assert!(!sandbox.state.exists(), "no snapshot may claim a live daemon");
        assert!(!sandbox.ring.with_extension("bin.new").exists(), "no temporary ring left");
    }
    assert_eq!(fs::read(&previous).unwrap(), b"older evidence");
    sandbox.run_some(8, &["--intervalo", "0.05"]);
    assert_eq!(sandbox.records()[0]["notas"], json!(["anillo nuevo"]));
    assert_eq!(fs::read(&previous).unwrap(), b"older evidence");
}

#[test]
fn disk_filling_while_running_keeps_the_old_snapshot_and_counts_every_failure() {
    let sandbox = sandbox(1);
    let mut command = sandbox.daemon();
    command.args(["--intervalo", "0.05"]).stderr(Stdio::null());
    limit_file_size(&mut command, libc::RLIM_INFINITY);
    let mut daemon = Daemon(Some(command.spawn().unwrap()));
    sandbox.wait_seq(5);

    // Nothing can be written: the previous snapshot stays whole and its stamp ages.
    set_limit(daemon.pid(), 0);
    std::thread::sleep(Duration::from_millis(300));
    let frozen = sandbox.state_value().expect("the old snapshot survives")["ts"].as_f64().unwrap();
    std::thread::sleep(Duration::from_millis(1300));
    assert_eq!(sandbox.state_value().unwrap()["ts"].as_f64().unwrap(), frozen);
    assert!(daemon.alive());
    assert_eq!(fs::read_dir(sandbox.state.parent().unwrap()).unwrap().count(), 1, "no temporary left");

    set_limit(daemon.pid(), libc::RLIM_INFINITY);
    wait_for("fresh snapshot", || sandbox.state_value().unwrap()["ts"].as_f64().unwrap() > frozen);
    let state = sandbox.state_value().unwrap();
    assert!(state["errores"]["anillo"].as_u64().unwrap() > 5, "{state}");
    assert!(state["errores"]["estado"].as_u64().unwrap() >= 1, "{state}");

    // Only the ring region is full: a short write tears one slot and the snapshot keeps coming.
    let next = sandbox.last_seq() + 30;
    set_limit(daemon.pid(), 4096 + next * 1024 + 512);
    let before = sandbox.state_value().unwrap()["errores"]["anillo"].as_u64().unwrap();
    wait_for("ring failures in the snapshot", ||
        sandbox.state_value().unwrap()["errores"]["anillo"].as_u64().unwrap() > before + 5);
    assert!(daemon.alive());
    set_limit(daemon.pid(), libc::RLIM_INFINITY);
    sandbox.wait_seq(sandbox.last_seq() + 10);
    daemon.stop(libc::SIGTERM);
    let (all, unreadable) = records(&sandbox.ring);
    assert_eq!(unreadable, 1, "the short write is reported, never read as data");
    assert!(!seqs(&all).contains(&next));
    assert!(*seqs(&all).last().unwrap() > next + 5, "the ring resumes after the failures");
}

#[test]
fn an_oversized_sample_is_trimmed_and_declared_and_missing_sources_are_named() {
    let big = sandbox(2);
    for i in 2..80 {
        put(&big.root, &format!("sys/class/hwmon/hwmon0/power{i}_input"), "82400000\n");
    }
    big.run_some(6, &["--intervalo", "0.05"]);
    let all = big.records();
    let sample = of_kind(&all, "tipo", "muestra")[0];
    assert_eq!(sample["recortado"], json!(["hwmon"]));
    assert_eq!(sample["temp_c"], json!({"0":93.0,"1":93.5}));

    let bare = sandbox(0);
    fs::remove_dir_all(bare.root.join("proc/pressure")).unwrap();
    fs::remove_dir_all(bare.root.join("sys/class/hwmon")).unwrap();
    bare.run_some(6, &["--intervalo", "0.05"]);
    let all = bare.records();
    let sample = of_kind(&all, "tipo", "muestra")[0];
    assert_eq!(sample["ausente"].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["hwmon", "psi_cpu", "psi_io", "psi_memory", "termica"]);
    assert_eq!(sample["mem_kb"]["MemAvailable"], 60_115_000);
    assert!(of_kind(&all, "tipo", "inventario")[0]["ausente"].get("termica").is_some());
}

#[test]
fn a_zone_that_appears_later_enters_the_inventory_and_the_samples() {
    let sandbox = sandbox(1);
    let mut config = sandbox.config();
    config.inventory_every = Duration::from_millis(100);
    let (state, root) = (sandbox.state.clone(), sandbox.root.clone());
    sandbox.run_in_process(config, Box::new(|_| Ok(())), move || {
        let seen = fs::read(&state).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if seen.is_some() && !root.join("sys/class/thermal/thermal_zone1/temp").exists() {
            put(&root, "sys/class/thermal/thermal_zone1/temp", "70000\n");
        }
        seen.is_some_and(|v| v["ultima"]["temp_c"]["1"] == 70.0 && v["zonas"]["1"].is_object())
    });
}

#[test]
fn mlockall_is_only_for_root_and_its_failure_is_reported() {
    assert_eq!(daemon::lock_memory(1000, |_| panic!("not root")), "omitido: no es root");
    assert_eq!(daemon::lock_memory(0, |flags| {
        assert_eq!(flags, libc::MCL_CURRENT | libc::MCL_FUTURE);
        0
    }), "ok");
    assert!(daemon::lock_memory(0, |_| {
        unsafe { *libc::__errno_location() = libc::ENOMEM };
        -1
    }).starts_with("fallo: errno 12"));
}

#[test]
fn snapshot_is_replaced_by_rename_and_never_rewritten_in_place() {
    let scratch = Scratch::new();
    let path = scratch.0.join("estado_maquina.json");
    daemon::write_state(&path, &json!({"n":1,"fill":"x".repeat(20_000)})).unwrap();
    let mut held = File::open(&path).unwrap();
    daemon::write_state(&path, &json!({"n":2})).unwrap();
    let mut old = String::new();
    std::io::Read::read_to_string(&mut held, &mut old).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&old).unwrap()["n"], 1);
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap()["n"], 2);
    let blocked = scratch.0.join("blocked");
    fs::create_dir(&blocked).unwrap();
    assert!(daemon::write_state(&blocked, &json!({})).is_err());
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 2, "no temporary left");
}

#[test]
fn udp_sends_each_sample_compressed_and_a_bad_destination_does_not_stop_sampling() {
    let sandbox = sandbox(9);
    let receiver = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let witness = receiver.local_addr().unwrap().to_string();
    let daemon = sandbox.start(&["--intervalo", "0.05", "--udp", &witness]);
    let mut datagram = vec![0; 65_535];
    let length = receiver.recv(&mut datagram).unwrap();
    assert!(length <= 1200, "{length}");
    sandbox.wait_seq(20);
    assert!(sandbox.state_value().unwrap()["udp"]["enviados"].as_u64().unwrap() >= 2);
    daemon.stop(libc::SIGTERM);
    let packet = sandbox.scratch.0.join("datagram.bin");
    fs::write(&packet, &datagram[..length]).unwrap();
    let data = python("import zlib; print(zlib.decompress(open(sys.argv[1],'rb').read()).decode())",
        &[packet.to_str().unwrap()]);
    assert_eq!(data["evento"], "ultimo_aliento");
    assert_eq!(data["boot_id"], BOOT);
    assert!(data["seq"].is_u64() && data["ts"].is_f64());
    assert_eq!(data["mem_avail_mb"], 60_115_000 / 1024);
    assert_eq!(data["swap_free_mb"], 16_000_000 / 1024);
    assert_eq!(data["psi_mem_some_avg10"], 1.5);
    assert_eq!(data["psi_io_full_total"], 0);
    assert_eq!(data["loadavg_1"], 3.1);
    assert_eq!(data["zonas"].as_array().unwrap().len(), 8);
    assert_eq!(data["zonas"][0], json!({"zona":"thermal_zone0","temp_c":93.0}));

    for bad in ["witness.lan:5140", "127.0.0.1:0"] {
        let from = sandbox.last_seq();
        sandbox.run_some(from + 8, &["--intervalo", "0.05", "--udp", bad]);
        let state = sandbox.state_value().unwrap();
        assert!(state["udp"]["ultimo_error"].as_str().unwrap().starts_with("destino invalido"), "{state}");
        assert_eq!(state["udp"]["enviados"], 0);
    }
}

#[test]
fn help_and_unknown_arguments_leave_without_starting_the_daemon() {
    let sandbox = sandbox(1);
    for (extra, code, text) in [
        (&["--help"][..], 0, "usage:"),
        (&["-h"][..], 0, "usage:"),
        (&["--bogus"][..], 2, "unknown argument"),
        (&["--volcar", "x"][..], 2, "unknown argument"),
        (&["--anillo", "x"][..], 2, "unknown argument"),
        (&["--estado-ruta", "x"][..], 2, "unknown argument"),
        (&["--intervalo"][..], 2, "missing value"),
        (&["--intervalo", "0"][..], 2, "--intervalo"),
        (&["--intervalo", "NaN"][..], 2, "--intervalo"),
    ] {
        let output = Daemon(Some(sandbox.daemon().args(extra).spawn().unwrap())).finish();
        let all = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert_eq!(output.status.code(), Some(code), "{extra:?}: {all}");
        assert!(all.contains(text), "{extra:?}: {all}");
        assert!(!sandbox.ring.exists() && !sandbox.state.exists(), "{extra:?} started the daemon");
    }
}

#[test]
fn test_root_needs_the_fixture_marker_and_a_place_under_scratch() {
    let sandbox = sandbox(1);
    let refused = |text: &str| {
        let output = Daemon(Some(sandbox.daemon().spawn().unwrap())).finish();
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(stderr.contains(text), "{stderr}");
        assert!(!sandbox.ring.exists() && !sandbox.state.exists());
    };
    fs::remove_file(sandbox.root.join(".bb-capture-fixture")).unwrap();
    refused("COULD_NOT_RUN");
    put(&sandbox.root, ".bb-capture-fixture", "something else\n");
    refused("fixture sin marcador");

    let outside = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("outside-{}", std::process::id()));
    copy_tree(&sandbox.root, &outside);
    fs::write(outside.join(".bb-capture-fixture"), "blackbox-captura-observacion-fixture/1\n").unwrap();
    let output = Daemon(Some(sandbox.command(env!("CARGO_BIN_EXE_captura-observacion"))
        .args(["--demonio", "--raiz", outside.to_str().unwrap()]).spawn().unwrap())).finish();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("destino fuera"));
    assert!(!outside.join("var/lib/bb-ultimo-aliento/anillo.bin").exists());
    fs::remove_dir_all(&outside).unwrap();
}

#[test]
fn no_output_is_written_through_a_link() {
    let victim = |sandbox: &Sandbox| {
        let path = sandbox.scratch.0.join("victim");
        fs::write(&path, "untouched").unwrap();
        path
    };
    // A directory on the way to an output.
    let linked = sandbox(1);
    let elsewhere = linked.scratch.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::remove_dir_all(linked.root.join("var")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, linked.root.join("var")).unwrap();
    let output = Daemon(Some(linked.daemon().spawn().unwrap())).finish();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not a plain directory"));
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);

    // The ring itself, and a FIFO in its place.
    for kind in ["link", "fifo"] {
        let sandbox = sandbox(1);
        let target = victim(&sandbox);
        if kind == "link" {
            std::os::unix::fs::symlink(&target, &sandbox.ring).unwrap();
        } else {
            fifo(&sandbox.ring);
        }
        let output = Daemon(Some(sandbox.daemon().spawn().unwrap())).finish();
        assert_eq!(output.status.code(), Some(1), "{kind}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("cannot open ring"), "{kind}: {stderr}");
        assert!(kind == "link" || stderr.contains("not a regular file"), "{kind}: {stderr}");
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        assert!(!sandbox.state.exists());
    }

    // The temporaries of the ring and of the snapshot, and the snapshot name.
    let sandbox = sandbox(1);
    let target = victim(&sandbox);
    std::os::unix::fs::symlink(&target, sandbox.ring.with_extension("bin.new")).unwrap();
    std::os::unix::fs::symlink(&target, &sandbox.state).unwrap();
    let daemon = sandbox.start(&["--intervalo", "0.05"]);
    sandbox.wait_seq(5);
    daemon.stop(libc::SIGTERM);
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
    assert!(fs::symlink_metadata(&sandbox.state).unwrap().is_file());

    let state = sandbox.scratch.0.join("snapshot.json");
    let temporary = state.with_file_name(format!(".snapshot.json.{}.tmp", std::process::id()));
    std::os::unix::fs::symlink(&target, &temporary).unwrap();
    daemon::write_state(&state, &json!({"n":1})).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
    assert!(fs::symlink_metadata(&state).unwrap().is_file() && !temporary.exists());
}

fn fifo(path: &Path) {
    let encoded = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) }, 0);
}

#[test]
fn the_daemon_reads_only_regular_files_inside_the_fixture() {
    let sandbox = sandbox(2);
    let outside = sandbox.scratch.0.join("outside");
    put(&outside, "loadavg", "49.75 23.50 17.25 1/1 1\n");
    put(&outside, "chip/power9_input", "99\n");
    let replace = |relative: &str| {
        let path = sandbox.root.join(relative);
        fs::remove_file(&path).unwrap();
        path
    };
    std::os::unix::fs::symlink(outside.join("loadavg"), replace("proc/loadavg")).unwrap();
    // No writer ever opens these: a blocking open would hang the daemon.
    for relative in ["proc/pressure/memory", "sys/class/thermal/thermal_zone1/temp",
                     "sys/class/thermal/thermal_zone0/trip_point_0_temp", "sys/class/hwmon/hwmon0/in0_input"] {
        fifo(&replace(relative));
    }
    std::os::unix::fs::symlink(outside.join("chip"), sandbox.root.join("sys/class/hwmon/hwmon1")).unwrap();

    let daemon = sandbox.start(&["--intervalo", "0.05"]);
    sandbox.wait_seq(10);
    daemon.stop(libc::SIGTERM);
    let state = sandbox.state_value().unwrap();
    let last = &state["ultima"];
    let missing = |key: &str| last["ausente"][key].as_str().unwrap_or_else(|| panic!("{key}: {last}")).to_string();
    assert!(missing("loadavg").contains("fuera del fixture"));
    assert!(last.get("loadavg").is_none());
    assert!(missing("psi_memory").contains("archivo regular"));
    assert!(missing("tz1").contains("archivo regular"));
    assert!(missing("hwmon0/in0_input").contains("archivo regular"));
    assert!(state["zonas"]["0"]["trips"][0]["error"].as_str().unwrap().contains("archivo regular"));
    assert!(!last["hwmon"].as_object().unwrap().keys().any(|key| key.starts_with("hwmon1")), "{last}");
}

#[test]
fn a_meminfo_line_without_unit_or_newline_is_unreadable() {
    let whole = "MemFree: 2 kB\nSwapTotal: 3 kB\nSwapFree: 4 kB\nDirty: 5 kB\n";
    for (last, reason) in [("MemAvailable: 9", "truncated"), ("MemAvailable: 9 kB", "truncated"),
                           ("MemAvailable: 9\n", "without kB"), ("MemAvailable: 9 k\n", "without kB")] {
        let scratch = Scratch::new();
        let root = scratch.0.join("fixture");
        copy_tree(&fixture(), &root);
        fs::write(root.join("proc/meminfo"), format!("{whole}{last}")).unwrap();
        let ring = scratch.0.join("ring.bin");
        let out = run(&root, &ring, 1, &[]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let row = &python_ring(&ring)["samples"][0];
        assert!(row["ausente"]["meminfo"].as_str().unwrap().contains(reason), "{last:?}: {row}");
        assert!(row.get("mem_kb").is_none(), "{last:?}: {row}");
    }
}

// --- ring integrity ------------------------------------------------------------------------------------------------

const SLOT: usize = 1024;

/// A sample as the daemon writes it, and the same as the Python daemon wrote it before `seq_end`.
fn sample_record(seq: u64, value: u64) -> Value {
    json!({"seq":seq,"ts":1_000_000.0 + value as f64,"boot":BOOT,"tipo":"muestra","temp_c":{"0":93.0,"1":93.5},
        "psi":{"cpu":{"some":[1.5,0.75,0.1,value]}},"mem_kb":{"MemAvailable":60_000_000 + value},
        "loadavg":[3.1,2.05,1.0]})
}

fn rust_slot(scratch: &Scratch, record: &Value) -> Vec<u8> {
    let path = scratch.0.join("slot.bin");
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
    assert!(captura::write_record(&file, 0, SLOT, record).is_ok());
    fs::read(&path).unwrap()
}

fn python_slot(scratch: &Scratch, record: &Value) -> Vec<u8> {
    let path = scratch.0.join("slot.bin");
    // `Anillo.escribir` puts `seq` first.
    python("from tools import ultimo_aliento as u; d=json.loads(sys.argv[2]); \
open(sys.argv[1],'wb').write(u.serializar({'seq':d.pop('seq'),**d})); print('null')",
        &[path.to_str().unwrap(), &record.to_string()]);
    fs::read(&path).unwrap()
}

#[test]
fn a_slot_repeats_its_sequence_in_its_last_bytes_and_readers_hide_it() {
    let scratch = Scratch::new();
    let slot = rust_slot(&scratch, &sample_record(7, 1));
    assert_eq!(slot.len(), SLOT);
    assert!(slot.starts_with(b"{\"seq_end\":null,\"seq\":7,") && slot.ends_with(b",\"seq_end\":7}\n"),
        "{}", String::from_utf8_lossy(&slot));
    let read = python("from tools import ultimo_aliento as u; \
print(json.dumps(u._parsear_ranuras(bytes.fromhex(sys.argv[1]), 1024, 1)))",
        &[&slot.iter().map(|byte| format!("{byte:02x}")).collect::<String>()]);
    assert_eq!(read[1], 0);
    assert_eq!(read[0][0], sample_record(7, 1), "consumers see the record as before");
}

/// Every split of a slot between the write that was there and the one that did not finish, in both orders. Only the
/// bytes of one whole write may be read as data, by the Python reader and by the restart of the daemon.
#[test]
fn a_mix_of_two_writes_is_never_read_as_data() {
    let scratch = Scratch::new();
    type Writer = fn(&Scratch, &Value) -> Vec<u8>;
    let writers: [(&str, Writer, Writer); 3] = [
        ("rust over python", python_slot, rust_slot),
        ("rust over rust", rust_slot, rust_slot),
        ("python over rust", rust_slot, python_slot),
    ];
    for (pair, old_writer, new_writer) in writers {
        // One template per side; each slot gets its own sequences, with the same residue for old and new.
        let old_template = old_writer(&scratch, &sample_record(1000, 11));
        let new_template = new_writer(&scratch, &sample_record(1000 + SLOTS, 2222));
        for reversed in [false, true] {
            let ring = scratch.0.join("mixed.bin");
            let _ = fs::remove_file(&ring);
            drop(captura::Ring::open(&ring, false).unwrap());
            let file = OpenOptions::new().write(true).open(&ring).unwrap();
            let mut whole = Vec::new();
            let mut mixes = 0;
            for cut in 1..SLOT {
                let index = 1000 + cut as u64;
                let renumber = |template: &[u8], from: u64, to: u64| {
                    // Same byte length: both sequences keep four digits.
                    let text = String::from_utf8(template.to_vec()).unwrap();
                    text.replace(&format!(":{from},"), &format!(":{to},"))
                        .replace(&format!(":{from}}}"), &format!(":{to}}}")).into_bytes()
                };
                let old = renumber(&old_template, 1000, index);
                let new = renumber(&new_template, 1000 + SLOTS, index + SLOTS);
                assert!(old.len() == SLOT && new.len() == SLOT);
                let (head, tail) = if reversed { (&old, &new) } else { (&new, &old) };
                let mixed = [&head[..cut], &tail[cut..]].concat();
                if mixed == old { whole.push(index); }
                else if mixed == new { whole.push(index + SLOTS); }
                else { mixes += 1; }
                std::os::unix::fs::FileExt::write_all_at(&file, &mixed, 4096 + index * SLOT as u64).unwrap();
            }
            drop(file);
            assert!(mixes > 500, "{pair}: {mixes}");
            let (read, unreadable) = records(&ring);
            let mut found = seqs(&read);
            found.sort();
            whole.sort();
            assert_eq!(found, whole, "{pair} reversed={reversed}");
            assert_eq!(unreadable, mixes, "{pair} reversed={reversed}");
            let (_ring, notes) = captura::Ring::open(&ring, false).unwrap();
            assert_eq!(notes, [format!("{mixes} ranuras ilegibles (escritura cortada)")], "{pair}");
        }
    }
}

#[test]
fn a_short_write_invalidates_its_slot_at_once() {
    let sandbox = sandbox(0);
    // Sequence 2 and the last slot exist, so the daemon resumes at 4092 and reaches slot 2 with an old record there.
    python("from tools import ultimo_aliento as u; a=u.Anillo(sys.argv[1]); a.abrir(); a.seq=2; \
a.escribir({'tipo':'muestra','boot':'anterior'}); a.seq=a.ranuras-1; \
a.escribir({'tipo':'muestra','boot':'anterior'}); a.cerrar(); print('null')", &[sandbox.ring.to_str().unwrap()]);
    let mut command = sandbox.daemon();
    command.args(["--intervalo", "0.05"]).stderr(Stdio::null());
    limit_file_size(&mut command, 4096 + 2 * 1024 + 700);
    let daemon = Daemon(Some(command.spawn().unwrap()));
    wait_for("ring errors", || sandbox.state_value()
        .is_some_and(|state| state["errores"]["anillo"].as_u64() > Some(0)));
    daemon.stop(libc::SIGTERM);
    let (all, unreadable) = records(&sandbox.ring);
    assert_eq!(unreadable, 1);
    assert!(!seqs(&all).contains(&(SLOTS + 2)) && !seqs(&all).contains(&2), "{:?}", seqs(&all));
    assert_eq!(seqs(&all), [SLOTS - 1, SLOTS, SLOTS + 1]);
    // Invalidated on the spot, not only rejected because its tail is missing.
    assert_eq!(fs::read(&sandbox.ring).unwrap()[4096 + 2 * 1024], b'!');
}

#[test]
fn an_impossible_sequence_is_an_unreadable_slot_and_never_stops_the_start() {
    let sandbox = sandbox(1);
    python_writes_ring(&sandbox.ring, 5);
    let file = OpenOptions::new().write(true).open(&sandbox.ring).unwrap();
    // u64::MAX, a huge one that sits on its own position, and a valid number in another slot.
    let huge = (1u64 << 60) / SLOTS * SLOTS + 200;
    for (slot, seq) in [(100, u64::MAX), (200, huge), (300, 7)] {
        let mut line = serde_json::to_vec(&json!({"seq":seq,"tipo":"muestra"})).unwrap();
        line.resize(1023, b' ');
        line.push(b'\n');
        std::os::unix::fs::FileExt::write_all_at(&file, &line, 4096 + slot * 1024).unwrap();
    }
    drop(file);
    sandbox.run_some(12, &["--intervalo", "0.05"]);
    let (all, unreadable) = records(&sandbox.ring);
    assert_eq!(unreadable, 3);
    assert_eq!(of_kind(&all, "evento", "arranque")[0]["seq"], 5);
    assert_eq!(of_kind(&all, "evento", "arranque")[0]["notas"], json!(["3 ranuras ilegibles (escritura cortada)"]));
}

#[test]
fn an_interrupted_creation_never_replaces_the_previous_ring() {
    let sandbox = sandbox(1);
    let previous = sandbox.ring.with_extension("bin.previo");
    let temporary = sandbox.ring.with_extension("bin.new");
    let original = b"FOREIGN RING ORIGINAL".to_vec();
    fs::write(&sandbox.ring, &original).unwrap();

    // The disk is full while the new ring is built: nothing moves.
    let mut command = sandbox.daemon();
    limit_file_size(&mut command, 1024 * 1024);
    assert_eq!(Daemon(Some(command.spawn().unwrap())).finish().status.code(), Some(1));
    assert_eq!(fs::read(&sandbox.ring).unwrap(), original);
    assert!(!previous.exists() && !temporary.exists());

    sandbox.run_some(5, &["--intervalo", "0.05"]);
    assert_eq!(fs::read(&previous).unwrap(), original);

    // What an interrupted creation leaves behind: empty or only zeros, plus its temporary.
    for (length, note) in [(0, None), (4096, Some("incomplete ring replaced")),
                           (4 << 20, Some("incomplete ring replaced"))] {
        fs::write(&sandbox.ring, vec![0; length]).unwrap();
        fs::write(&temporary, "half built").unwrap();
        fs::remove_file(&sandbox.state).unwrap();
        sandbox.run_some(3, &["--intervalo", "0.05"]);
        assert_eq!(fs::read(&previous).unwrap(), original, "{length}");
        assert!(!temporary.exists());
        let notes: Vec<&str> = note.into_iter().chain(["anillo nuevo"]).collect();
        assert_eq!(sandbox.records()[0]["notas"], json!(notes), "{length}");
    }
}

// --- slow sources, freshness and the stop --------------------------------------------------------------------------

#[test]
fn a_hung_sensor_ages_into_absent_while_ring_stamp_and_stop_go_on() {
    for hang in ["temp", "type"] {
        let sandbox = sandbox(1);
        let mut config = sandbox.config();
        config.sensor_max_age = Duration::from_millis(300);
        let reader = daemon::reader(config.root.clone());
        let armed = Arc::new(AtomicBool::new(hang == "type"));
        let trigger = armed.clone();
        // `temp` hangs once a first value exists; `type` hangs the very first inventory.
        let read: ReadFn = Arc::new(move |path| {
            if path.ends_with(hang) && trigger.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(8));
            }
            reader(path)
        });
        let state = sandbox.state.clone();
        let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
        let log = seen.clone();
        let started = Instant::now();
        sandbox.run_with(config, read, Box::new(|_| Ok(())), move || {
            let Some(value) = fs::read(&state).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
                return false;
            };
            if value["ultima"]["temp_c"]["0"] == 93.0 { armed.store(true, Ordering::SeqCst); }
            let mut log = log.lock().unwrap();
            log.push(value);
            let absent = log.iter().filter(|v| v["ultima"]["ausente"]["termica"].is_string()).count();
            absent > 0 && log.last().unwrap()["ultima"]["seq"].as_u64() > log[0]["ultima"]["seq"].as_u64().map(|s| s + 20)
        });
        assert!(started.elapsed() < Duration::from_secs(6), "{hang}: the hung read held the loop or the stop");
        let seen = seen.lock().unwrap();
        assert!(seen.iter().all(|state| state["ts"] == state["ultima"]["ts"]), "{hang}: the stamp is the sample time");
        let last = &seen.last().unwrap()["ultima"];
        assert!(last.get("temp_c").is_none() && last.get("sensors_age_s").is_none(), "{last}");
        assert_eq!(last["mem_kb"]["MemAvailable"], 60_115_000);
        let reason = last["ausente"]["termica"].as_str().unwrap();
        assert!(reason.contains(if hang == "temp" { "stale" } else { "pending" }), "{reason}");
        if hang == "temp" {
            let fresh = seen.iter().find(|state| state["ultima"]["temp_c"]["0"] == 93.0).unwrap();
            assert!(fresh["ultima"]["sensors_age_s"].as_f64().unwrap() <= 0.3);
        }
    }
}

#[test]
fn the_last_snapshot_keeps_the_time_of_its_sample() {
    let sandbox = sandbox(1);
    let ring = sandbox.ring.clone();
    // Only the sync that carries the stop event is slow, so the final publication comes well after the last sample.
    let sync: SyncFn = Box::new(move |_| {
        if fs::read(&ring).unwrap().windows(8).any(|window| window == b"\"parada\"") {
            std::thread::sleep(Duration::from_millis(1200));
        }
        Ok(())
    });
    let state = sandbox.state.clone();
    sandbox.run_in_process(sandbox.config(), sync, move || state.exists());
    let stamped = sandbox.state_value().unwrap();
    assert_eq!(stamped["ts"], stamped["ultima"]["ts"]);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
    assert!(now - stamped["ts"].as_f64().unwrap() >= 1.1, "{stamped}");
}

/// Leaves no room in the pipe, so the next write to it blocks its thread. Only call while the other side is quiet.
fn fill_pipe(fd: i32) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        for size in [4096usize, 1] {
            while libc::write(fd, [0u8; 4096].as_ptr().cast(), size) > 0 {}
        }
        libc::fcntl(fd, libc::F_SETFL, flags);
    }
}

#[test]
fn a_stop_that_hangs_ends_within_its_deadline() {
    let sandbox = sandbox(1);
    let mut ends = [0; 2];
    assert_eq!(unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    let (_reader, writer) = unsafe { (File::from_raw_fd(ends[0]), File::from_raw_fd(ends[1])) };
    let mut command = sandbox.daemon();
    command.args(["--intervalo", "0.05"]).stderr(Stdio::from(writer.try_clone().unwrap()));
    limit_file_size(&mut command, libc::RLIM_INFINITY);
    let mut daemon = Daemon(Some(command.spawn().unwrap()));
    sandbox.wait_seq(5);
    // The first failed ring write is reported on stderr: with the pipe full, the sampling thread stays there.
    fill_pipe(writer.as_raw_fd());
    set_limit(daemon.pid(), 0);
    std::thread::sleep(Duration::from_millis(500));
    let held = sandbox.last_seq();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(sandbox.last_seq(), held);
    assert!(daemon.alive());
    let asked = Instant::now();
    assert_eq!(unsafe { libc::kill(daemon.pid(), libc::SIGTERM) }, 0);
    let output = daemon.finish();
    assert!((4.0..8.0).contains(&asked.elapsed().as_secs_f64()), "{:?}", asked.elapsed());
    assert_eq!(output.status.signal(), Some(libc::SIGALRM), "{output:?}");
}

#[test]
fn test_mode_does_not_inherit_the_udp_destination() {
    let sandbox = sandbox(1);
    let receiver = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver.set_nonblocking(true).unwrap();
    let witness = receiver.local_addr().unwrap().to_string();
    let mut command = sandbox.daemon();
    command.env("BB_ULTIMO_ALIENTO_UDP", &witness).args(["--intervalo", "0.05"]);
    let daemon = Daemon(Some(command.spawn().unwrap()));
    sandbox.wait_seq(10);
    daemon.stop(libc::SIGTERM);
    assert!(receiver.recv(&mut [0; 2048]).is_err());
    assert_eq!(sandbox.state_value().unwrap()["udp"]["destino"], Value::Null);
    // The production configuration does inherit it, and the flag wins.
    assert_eq!(captura::daemon_config(&[], Some(witness.clone())).unwrap().udp, Some(witness));
    assert_eq!(captura::daemon_config(&["--udp".into(), "192.0.2.1:9".into()], Some("192.0.2.2:9".into()))
        .unwrap().udp.as_deref(), Some("192.0.2.1:9"));
}

#[test]
fn an_oversized_udp_payload_is_counted_and_not_sent() {
    let sandbox = sandbox(1);
    let mut state = 815u64;
    let boot: String = (0..60_000).map(|_| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        char::from(b'!' + (state >> 33) as u8 % 90)
    }).filter(|c| *c != '-').collect();
    put(&sandbox.root, "proc/sys/kernel/random/boot_id", &boot);
    let receiver = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver.set_nonblocking(true).unwrap();
    let witness = receiver.local_addr().unwrap().to_string();
    let mut command = sandbox.daemon();
    command.args(["--intervalo", "0.05", "--udp", &witness]).stderr(Stdio::null());
    let daemon = Daemon(Some(command.spawn().unwrap()));
    wait_for("udp error", || sandbox.state_value().is_some_and(|v| v["udp"]["errores"].as_u64() > Some(0)));
    daemon.stop(libc::SIGTERM);
    assert_eq!(sandbox.state_value().unwrap()["udp"]["ultimo_error"], "payload exceeds 1200 bytes");
    assert!(receiver.recv(&mut [0; 2048]).is_err());
}

/// Read-only check of the production sources through the confined open. Needs a host with PSI and thermal zones:
/// `cargo test --test captura_observacion real_host -- --ignored`.
#[test]
#[ignore = "reads the real /proc and /sys"]
fn real_host_sources_are_readable_through_the_confined_open() {
    let sandbox = sandbox(1);
    let mut config = sandbox.config();
    config.root = PathBuf::from("/");
    config.interval = Duration::from_millis(250);
    let state = sandbox.state.clone();
    sandbox.run_in_process(config, Box::new(|_| Ok(())), move || fs::read(&state).ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|v| v["ultima"]["seq"].as_u64() >= Some(30)));
    let state = sandbox.state_value().unwrap();
    let last = &state["ultima"];
    println!("absent={} zones={} temps={} hwmon={} age={}", last["ausente"], state["zonas"].as_object().unwrap().len(),
        last["temp_c"], state["hwmon_nombres"], last["sensors_age_s"]);
    assert!(last["mem_kb"]["MemAvailable"].as_u64() > Some(0) && last["loadavg"].is_array());
    assert_eq!(last["psi"].as_object().unwrap().len(), 3);
    assert!(last["temp_c"].as_object().unwrap().values().all(Value::is_number));
    assert!(state["zonas"]["0"]["trips"].as_array().is_some_and(|trips| !trips.is_empty()));
}
