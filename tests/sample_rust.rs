use serde_json::Value;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let pid = std::process::id();
        let path = env::temp_dir().join(format!("bb-sample-test-{prefix}-{pid}-{nanos}"));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o755));
        let samples = self.path.join("data/samples");
        if samples.exists() {
            let _ = fs::set_permissions(&samples, fs::Permissions::from_mode(0o755));
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_bb-sample")
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn write_proc_pid(
    proc_root: &Path,
    pid: u32,
    comm: &str,
    state: char,
    utime_ticks: u64,
    rss_kb: u64,
    vsz_kb: u64,
    swap_kb: u64,
    cgroup_unit: &str,
) {
    let dir = proc_root.join(pid.to_string());
    fs::create_dir_all(&dir).unwrap();
    // 22 fields after ") ": state(0), ..., utime(11), stime(12), ..., starttime(19), vsize(20), rss(21)
    let stat = format!(
        "{pid} ({comm}) {state} 1 {pid} {pid} 0 -1 4194304 0 0 0 0 {utime_ticks} 0 0 0 20 0 1 0 12345 {} {}\n",
        vsz_kb * 1024,
        rss_kb / 4
    );
    let status = format!(
        "Name:\t{comm}\nState:\t{state}\nVmSize:\t{vsz_kb} kB\nVmRSS:\t{rss_kb} kB\nVmSwap:\t{swap_kb} kB\n"
    );
    let cgroup = format!("0::/user.slice/user-1000.slice/user@1000.service/app.slice/{cgroup_unit}\n");
    write_file(&dir.join("stat"), &stat);
    write_file(&dir.join("status"), &status);
    write_file(&dir.join("cgroup"), &cgroup);
}

fn write_slice(dir: &Path, cur_kb: u64, peak_kb: Option<u64>) {
    fs::create_dir_all(dir).unwrap();
    write_file(&dir.join("memory.current"), &format!("{}\n", cur_kb * 1024));
    if let Some(pk) = peak_kb {
        write_file(&dir.join("memory.peak"), &format!("{}\n", pk * 1024));
    }
    write_file(&dir.join("memory.events"), "low 0\nhigh 1\nmax 0\noom 0\noom_kill 0\n");
    write_file(
        &dir.join("memory.pressure"),
        "some avg10=0.50 avg60=0.25 avg300=0.10 total=100\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
    );
    write_file(
        &dir.join("memory.stat"),
        "anon 1048576\nfile 2097152\ninactive_file 524288\nworkingset_refault_file 12\npgscan_direct 3\npgscan_kswapd 7\npgsteal_direct 2\n",
    );
}

fn setup_synthetic_env(base: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let data = base.join("data");
    let proc_root = base.join("proc");
    let cgroup_root = base.join("cgroup");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&proc_root).unwrap();
    fs::create_dir_all(&cgroup_root).unwrap();

    write_file(
        &proc_root.join("meminfo"),
        "MemTotal:       16384000 kB\nMemFree:         4000000 kB\nMemAvailable:    8000000 kB\nSwapTotal:       2097152 kB\nSwapFree:        1048576 kB\nCommitted_AS:    9240576 kB\n",
    );
    write_file(&proc_root.join("vmstat"), "pswpin 100\npswpout 200\n");
    write_file(&proc_root.join("loadavg"), "1.25 0.90 0.75 2/300 4242\n");
    write_file(
        &proc_root.join("pressure/memory"),
        "some avg10=1.50 avg60=0.80 avg300=0.20 total=500\nfull avg10=0.25 avg60=0.10 avg300=0.05 total=50\n",
    );
    write_file(
        &proc_root.join("pressure/io"),
        "some avg10=0.75 avg60=0.40 avg300=0.10 total=100\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
    );
    write_file(
        &proc_root.join("pressure/cpu"),
        "some avg10=2.50 avg60=1.20 avg300=0.60 total=900\n",
    );
    write_file(&proc_root.join("sys/kernel/random/boot_id"), "11111111-2222-3333-4444-555555555555\n");
    write_file(
        &proc_root.join("net/dev"),
        "Inter-|   Receive | Transmit\n face |bytes packets|bytes\n  lo: 100 1 0 0 0 0 0 0 100 1\n  eth0: 50000 10 0 0 0 0 0 0 25000 8\n",
    );
    write_file(
        &proc_root.join("stat"),
        "cpu  100 0 50 1000 0 0 0 0 0 0\ncpu0 50 0 25 500 0 0 0 0 0 0\ncpu1 50 0 25 500 0 0 0 0 0 0\n",
    );

    write_proc_pid(&proc_root, 101, "python3", 'S', 500, 512_000, 1_000_000, 64_000, "worker.scope");
    write_proc_pid(&proc_root, 102, "defunct_child", 'Z', 10, 0, 0, 0, "worker.scope");

    write_slice(&cgroup_root.join("user.slice/user-1000.slice/user@1000.service/app.slice"), 409_600, Some(512_000));
    write_slice(&cgroup_root.join("docker.slice"), 204_800, Some(300_000));
    write_slice(&cgroup_root.join("system.slice"), 102_400, Some(150_000));
    write_slice(&cgroup_root.join("bbllmlocal.slice"), 1_024_000, Some(2_048_000));
    write_slice(
        &cgroup_root.join("user.slice/user-1000.slice/user@1000.service/orca_ptys_orca_daemon_42.slice"),
        51_200,
        Some(64_000),
    );

    (data, proc_root, cgroup_root)
}

#[test]
fn positive_control_synthetic_sample_and_dry_run() {
    let tmp = TempDir::new("pos");
    let (data, proc_root, cgroup_root) = setup_synthetic_env(&tmp.path);

    let out = Command::new(bin_path())
        .arg("--dry-run")
        .env("BLACKBOX_DATA", &data)
        .env("BLACKBOX_PROC", &proc_root)
        .env("BLACKBOX_CGROUP", &cgroup_root)
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    // --dry-run must not create samples/ or state files
    assert!(!data.join("samples").exists());
    assert!(!data.join("vsz_prev").exists());
    assert!(!data.join("cpu_prev").exists());

    let stdout = String::from_utf8(out.stdout).unwrap();
    let v: Value = serde_json::from_str(stdout.trim()).unwrap();

    assert!(v["ts"].as_str().is_some());
    assert_eq!(v["boot_id"], "11111111-2222-3333-4444-555555555555");
    assert_eq!(v["mem_free_kb"], 4_000_000);
    assert_eq!(v["mem_avail_kb"], 8_000_000);
    assert_eq!(v["commit_pct"], 50.0);
    assert_eq!(v["load1"], 1.25);
    assert_eq!(v["zombies"], 1);

    assert_eq!(v["psi"]["mem_some"], 1.5);
    assert_eq!(v["psi"]["mem_full"], 0.25);
    assert_eq!(v["psi"]["io_some"], 0.75);
    assert_eq!(v["psi"]["cpu_some"], 2.5);

    assert_eq!(v["swap"]["free_kb"], 1_048_576);
    assert_eq!(v["swap"]["total_kb"], 2_097_152);
    assert_eq!(v["swap"]["top"][0]["pid"], 101);
    assert_eq!(v["swap"]["top"][0]["swap_kb"], 64_000);

    assert_eq!(v["top_rss"][0]["pid"], 101);
    assert_eq!(v["top_rss"][0]["rss_kb"], 512_000);
    assert_eq!(v["top_rss"][0]["unit"], "worker.scope");

    assert!(v["pidio"].is_array());
    assert!(v["cpu_top"].is_array());

    let slices = v["slices"].as_array().unwrap();
    let slice_names: Vec<&str> = slices
        .iter()
        .filter_map(|s| s["slice"].as_str())
        .collect();
    for expected in ["app", "docker", "system", "llmlocal", "orca"] {
        assert!(slice_names.contains(&expected), "missing slice {expected} in {slice_names:?}");
    }
    let orca = slices.iter().find(|s| s["slice"] == "orca").unwrap();
    assert_eq!(orca["unit"], "orca_ptys_orca_daemon_42.slice");
    assert_eq!(orca["cur_kb"], 51_200);
}

#[test]
fn delta_control_consecutive_runs() {
    let tmp = TempDir::new("delta");
    let (data, proc_root, cgroup_root) = setup_synthetic_env(&tmp.path);

    let r1 = Command::new(bin_path())
        .env("BLACKBOX_DATA", &data)
        .env("BLACKBOX_PROC", &proc_root)
        .env("BLACKBOX_CGROUP", &cgroup_root)
        .output()
        .unwrap();
    assert!(r1.status.success(), "run 1 failed: {}", String::from_utf8_lossy(&r1.stderr));

    // Advance CPU ticks (+10s at 100 Hz = +1000 ticks), VmSize (+512 MiB > 256 MiB), and swap counters.
    std::thread::sleep(Duration::from_millis(1100));
    write_proc_pid(&proc_root, 101, "python3", 'R', 1500, 512_000, 1_524_288, 64_000, "worker.scope");
    write_file(&proc_root.join("vmstat"), "pswpin 220\npswpout 310\n");

    let r2 = Command::new(bin_path())
        .env("BLACKBOX_DATA", &data)
        .env("BLACKBOX_PROC", &proc_root)
        .env("BLACKBOX_CGROUP", &cgroup_root)
        .output()
        .unwrap();
    assert!(r2.status.success(), "run 2 failed: {}", String::from_utf8_lossy(&r2.stderr));

    let samples_dir = data.join("samples");
    let jsonl_file = fs::read_dir(&samples_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("jsonl"))
        .expect("expected .jsonl file");
    let lines: Vec<String> = fs::read_to_string(&jsonl_file)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(lines.len(), 2);

    let second: Value = serde_json::from_str(&lines[1]).unwrap();
    assert_eq!(second["pidio"][0]["pid"], 101);
    assert_eq!(second["pidio"][0]["crecio_kb"], 524_288);
    assert_eq!(second["pidio"][0]["nuevo"], false);

    assert_eq!(second["cpu_top"][0]["pid"], 101);
    assert_eq!(second["cpu_top"][0]["cpu_s"], 10);
    assert!(second["cpu_top"][0]["pct_nucleo"].as_f64().unwrap() > 0.0);

    assert!(second["swap"]["in_pag_s"].as_f64().unwrap() > 0.0);
    assert!(second["swap"]["out_pag_s"].as_f64().unwrap() > 0.0);
}

#[test]
fn negative_control_missing_sources_and_unwritable_target() {
    let tmp = TempDir::new("neg");
    let empty_proc = tmp.path.join("empty_proc");
    let empty_cgroup = tmp.path.join("empty_cgroup");
    let data = tmp.path.join("data");
    fs::create_dir_all(&empty_proc).unwrap();
    fs::create_dir_all(&empty_cgroup).unwrap();
    fs::create_dir_all(&data).unwrap();

    // Missing/unreadable files degrade cleanly without panicking.
    let out = Command::new(bin_path())
        .arg("--stdout")
        .env("BLACKBOX_DATA", &data)
        .env("BLACKBOX_PROC", &empty_proc)
        .env("BLACKBOX_CGROUP", &empty_cgroup)
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().trim()).unwrap();
    assert!(v["mem_free_kb"].is_null());
    assert!(v["load1"].is_null());
    assert!(v["psi"]["mem_some"].is_null());
    assert_eq!(v["zombies"], 0);
    assert_eq!(v["slices"].as_array().unwrap().len(), 0);

    // Unwritable target fails closed and leaves existing JSONL untouched.
    let samples_dir = data.join("samples");
    fs::create_dir_all(&samples_dir).unwrap();
    // Pre-populate today's file (and any file) via a first valid run, then lock down samples/.
    let first = Command::new(bin_path())
        .env("BLACKBOX_DATA", &data)
        .env("BLACKBOX_PROC", &empty_proc)
        .env("BLACKBOX_CGROUP", &empty_cgroup)
        .output()
        .unwrap();
    assert!(first.status.success());

    let jsonl_file = fs::read_dir(&samples_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("jsonl"))
        .unwrap();
    let before = fs::read(&jsonl_file).unwrap();

    fs::set_permissions(&samples_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let failed = Command::new(bin_path())
        .env("BLACKBOX_DATA", &data)
        .env("BLACKBOX_PROC", &empty_proc)
        .env("BLACKBOX_CGROUP", &empty_cgroup)
        .output()
        .unwrap();
    fs::set_permissions(&samples_dir, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(!failed.status.success(), "expected failure on unwritable samples dir");
    let after = fs::read(&jsonl_file).unwrap();
    assert_eq!(before, after, "existing JSONL must remain untouched on write failure");
}
