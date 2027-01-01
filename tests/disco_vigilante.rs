#[allow(dead_code)]
#[path = "../rust/disco/main.rs"]
mod disco;

use disco::{Config, Sample, capacity_level, days_left, measure, run, send_ntfy};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bb-disco-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config(scratch: &Scratch) -> Config {
    let tree = scratch.0.join("tree");
    fs::create_dir_all(&tree).unwrap();
    Config {
        root: tree.clone(),
        scan_roots: vec![tree],
        state_dir: scratch.0.join("state"),
        review_budget: Duration::from_secs(60),
        dry_run: false,
    }
}

/// `used / (used + avail)` equals `tenths / 1000`.
fn tenths(tenths: u64) -> Result<Sample, String> {
    Ok(Sample { used: tenths << 20, avail: (1000 - tenths) << 20 })
}

fn step(cfg: &Config, sample: Result<Sample, String>, now: u64, sent: &mut Vec<String>) -> usize {
    run(cfg, sample, now, &mut |m| {
        sent.push(m.to_string());
        Ok(())
    })
    .unwrap()
    .level
}

#[test]
fn hysteresis_gives_one_notice_per_level_change() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    let mut sent = Vec::new();
    // Already above the threshold on the very first run: notice and review right away.
    assert_eq!(step(&cfg, tenths(851), 100, &mut sent), 1);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("revision-100.txt"), "{}", sent[0]);
    // Oscillation around 85 % stays in the same level and silent.
    for (i, value) in [849, 852, 831, 850].into_iter().enumerate() {
        assert_eq!(step(&cfg, tenths(value), 200 + i as u64, &mut sent), 1, "{value}");
    }
    assert_eq!(sent.len(), 1);
    assert_eq!(step(&cfg, tenths(960), 300, &mut sent), 3);
    assert!(sent[1].contains("CRITICO") && sent[1].contains("revision-300.txt"), "{}", sent[1]);
    assert_eq!(step(&cfg, tenths(941), 301, &mut sent), 3);
    assert_eq!(step(&cfg, tenths(939), 302, &mut sent), 2);
    assert_eq!(step(&cfg, tenths(700), 303, &mut sent), 0);
    assert_eq!(sent.len(), 4);
    assert_eq!(capacity_level(91.9, 0), 1);
    assert_eq!(capacity_level(92.0, 0), 2);
}

#[test]
fn under_seven_days_raises_the_level_once() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    let mut sent = Vec::new();
    assert_eq!(step(&cfg, tenths(500), 1_000, &mut sent), 0);
    // +10 points in 7 h with 40 points left: well under a week.
    assert_eq!(step(&cfg, tenths(600), 1_000 + 7 * 3600, &mut sent), 1);
    assert_eq!(step(&cfg, tenths(601), 1_000 + 8 * 3600, &mut sent), 1);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("días restantes"));
    assert_eq!(days_left(&[(0, 0), (600, 500)], 1), None);
}

#[test]
fn undelivered_notice_is_retried_and_dry_run_keeps_no_state() {
    let scratch = Scratch::new();
    let mut cfg = config(&scratch);
    let failed = run(&cfg, tenths(930), 1, &mut |_| Err("down".into()));
    assert!(failed.is_err());
    let mut sent = Vec::new();
    step(&cfg, tenths(930), 2, &mut sent);
    assert_eq!(sent.len(), 1);
    // The retry reuses the review instead of walking the disk again.
    assert!(sent[0].contains("revision-1.txt"), "{}", sent[0]);

    cfg.state_dir = scratch.0.join("dry");
    cfg.dry_run = true;
    step(&cfg, tenths(930), 3, &mut sent);
    assert!(!cfg.state_dir.join("estado_disco.json").exists());
}

#[test]
fn notice_goes_before_the_report_and_a_failed_review_is_retried_silently() {
    let scratch = Scratch::new();
    let mut cfg = config(&scratch);
    let report = cfg.state_dir.join("revision-7.txt");
    let tree = std::mem::replace(&mut cfg.root, scratch.0.join("gone"));
    let mut sent = Vec::new();
    let failed = run(&cfg, tenths(930), 7, &mut |m| {
        assert!(!report.exists(), "the notice must not wait for the review");
        sent.push(m.to_string());
        Ok(())
    });
    assert!(failed.err().unwrap().starts_with("cleanup review failed"));
    assert!(sent.len() == 1 && sent[0].contains("en curso") && sent[0].contains("revision-7.txt"), "{sent:?}");
    assert!(!report.exists());

    cfg.root = tree;
    step(&cfg, tenths(930), 8, &mut sent);
    assert_eq!(sent.len(), 1, "{sent:?}");
    // The retry writes the report where the notice said it would be.
    assert!(report.is_file());
    assert!(!cfg.state_dir.join("revision-8.txt").exists());
}

#[test]
fn impossible_measurement_is_declared_and_fails() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    let result = run(&cfg, measure(&scratch.0.join("missing")), 1, &mut |_| panic!("no notice expected"));
    assert!(result.err().unwrap().starts_with("measurement impossible"));

    let output = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["--dry-run", "--root", "/nonexistent-bb-disco", "--state-dir"])
        .arg(scratch.0.join("state"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("measurement impossible"));
}

fn snapshot(dir: &Path, out: &mut BTreeMap<PathBuf, (u64, u32, i64, i64, Vec<u8>)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = fs::symlink_metadata(&path).unwrap();
        let content = if meta.is_file() {
            fs::read(&path).unwrap()
        } else if meta.is_symlink() {
            fs::read_link(&path).unwrap().into_os_string().into_encoded_bytes()
        } else {
            Vec::new()
        };
        out.insert(path.clone(), (meta.len(), meta.mode(), meta.mtime(), meta.mtime_nsec(), content));
        if meta.is_dir() {
            snapshot(&path, out);
        }
    }
}

fn row<'a>(report: &'a str, suffix: &str) -> Vec<&'a str> {
    report
        .lines()
        .find(|l| l.ends_with(suffix))
        .unwrap_or_else(|| panic!("no row for {suffix} in {report}"))
        .split('\t')
        .collect()
}

#[test]
fn review_ranks_by_size_and_leaves_the_tree_untouched() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    let tree = &cfg.root;
    let outside = scratch.0.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("huge"), vec![7u8; 4 << 20]).unwrap();
    for dir in ["keep", "app/node_modules/pkg"] {
        fs::create_dir_all(tree.join(dir)).unwrap();
    }
    fs::write(tree.join("keep/data"), vec![1u8; 2 << 20]).unwrap();
    fs::hard_link(tree.join("keep/data"), tree.join("keep/again")).unwrap();
    fs::write(tree.join("app/node_modules/pkg/lib"), vec![2u8; 1 << 20]).unwrap();
    symlink(&outside, tree.join("link")).unwrap();

    let mut before = BTreeMap::new();
    snapshot(&scratch.0.join("tree"), &mut before);
    let mut sent = Vec::new();
    step(&cfg, tenths(900), 50, &mut sent);
    let mut after = BTreeMap::new();
    snapshot(&scratch.0.join("tree"), &mut after);
    assert!(before == after, "the review modified the tree");
    assert_eq!(fs::read(outside.join("huge")).unwrap().len(), 4 << 20);

    let report = fs::read_to_string(cfg.state_dir.join("revision-50.txt")).unwrap();
    let keep = row(&report, "tree/keep");
    let modules = row(&report, "node_modules");
    assert_eq!(keep[2], "requiere decisión");
    assert_eq!(modules[2], "caché regenerable");
    // A hard link counts once and a symbolic link is never followed.
    let bytes: u64 = keep[0].parse().unwrap();
    assert!((2 << 20..4 << 20).contains(&bytes), "{bytes}");
    assert!(!report.contains("outside") && !report.contains("tree/link"));
    assert!(report.find("tree/keep").unwrap() < report.find("node_modules").unwrap());
    assert!(!report.contains("PARCIAL"));
    assert!(report.contains("Recorrido: ") && report.contains(" usados en el disco ("), "{report}");
}

#[test]
fn a_review_cut_by_time_says_it_is_partial() {
    let scratch = Scratch::new();
    let mut cfg = config(&scratch);
    cfg.review_budget = Duration::ZERO;
    step(&cfg, tenths(900), 9, &mut Vec::new());
    let report = fs::read_to_string(cfg.state_dir.join("revision-9.txt")).unwrap();
    assert!(report.contains("MEDICIÓN PARCIAL"));
}

#[test]
fn review_code_has_no_call_that_removes_or_truncates() {
    let main = include_str!("../rust/disco/main.rs");
    let review = include_str!("../rust/disco/review.rs");
    for call in ["remove_file", "remove_dir", "set_len", "truncate(", "File::create", "fs::write", "unlink"] {
        assert!(!review.contains(call), "{call}");
        if call != "remove_file" { assert!(!main.contains(call), "{call}"); }
    }
    assert!(!review.contains("rename") && !review.contains("Command::"));
}

#[test]
fn channel_address_goes_on_stdin_only() {
    let scratch = Scratch::new();
    let fake = scratch.0.join("curl");
    let log = scratch.0.join("log");
    fs::write(&fake, format!("#!/bin/sh\necho \"$@\" > {0}.args\ncat > {0}.stdin\nprintf 200\n", log.display())).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let channel = scratch.0.join("channel");
    fs::write(&channel, "https://example.invalid/fake-topic\n").unwrap();

    send_ntfy(&channel, &fake, "say \"hi\"").unwrap();
    assert!(!fs::read_to_string(scratch.0.join("log.args")).unwrap().contains("fake-topic"));
    let stdin = fs::read_to_string(scratch.0.join("log.stdin")).unwrap();
    assert!(stdin.contains("url = \"https://example.invalid/fake-topic\""));
    assert!(stdin.contains("data-binary = \"say \\\"hi\\\"\""));
    let error = send_ntfy(&scratch.0.join("absent"), &fake, "x").unwrap_err();
    assert!(!error.contains("example"));
}

#[test]
fn invalid_state_is_reported_and_replaced() {
    for (content, reason) in [("{", "corrupt"), ("{\"esquema\":\"bb-estado-disco/1\"}", "schema")] {
        let scratch = Scratch::new();
        let cfg = config(&scratch);
        fs::create_dir_all(&cfg.state_dir).unwrap();
        fs::write(cfg.state_dir.join("estado_disco.json"), content).unwrap();
        let mut sent = Vec::new();
        let error = run(&cfg, tenths(900), 1, &mut |m| { sent.push(m.to_string()); Ok(()) }).err().unwrap();
        assert!(error.contains(reason), "{error}");
        assert_eq!(sent.len(), 1);
        step(&cfg, tenths(900), 2, &mut sent);
        assert_eq!(sent.len(), 1);
    }
}

#[test]
fn future_samples_are_reported_without_repeating_notice() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    let mut sent = Vec::new();
    step(&cfg, tenths(900), 100, &mut sent);
    step(&cfg, tenths(900), 50, &mut sent);
    assert_eq!(sent.len(), 1);
    let state: serde_json::Value = serde_json::from_slice(&fs::read(cfg.state_dir.join("estado_disco.json")).unwrap()).unwrap();
    assert_eq!(state["samples"].as_array().unwrap().len(), 1);
    let future = serde_json::json!({"esquema":"bb-estado-disco/2", "samples":[[u64::MAX, 1]]});
    fs::write(cfg.state_dir.join("estado_disco.json"), future.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["--dry-run", "--root"]).arg(&cfg.root).arg("--state-dir").arg(&cfg.state_dir).output().unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("1 future sample"), "{:?}", output);
}

#[test]
fn entering_days_alarm_at_existing_level_retries_failed_notice() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    let mut sent = Vec::new();
    step(&cfg, tenths(850), 1000, &mut sent);
    let result = run(&cfg, tenths(900), 1000 + 7 * 3600, &mut |_| Err("down".into()));
    assert!(result.is_err());
    step(&cfg, tenths(900), 1001 + 7 * 3600, &mut sent);
    step(&cfg, tenths(900), 1002 + 7 * 3600, &mut sent);
    assert_eq!(sent.len(), 2);
    assert!(sent[1].contains("días restantes"));
}

#[test]
fn invalid_review_roots_are_partial() {
    let scratch = Scratch::new();
    let mut cfg = config(&scratch);
    let link = scratch.0.join("link");
    symlink(&cfg.root, &link).unwrap();
    let file = scratch.0.join("file");
    fs::write(&file, b"data").unwrap();
    cfg.scan_roots = vec![link, file];
    step(&cfg, tenths(900), 20, &mut Vec::new());
    let report = fs::read_to_string(cfg.state_dir.join("revision-20.txt")).unwrap();
    assert!(report.contains("PARCIAL") && report.contains("no son directorios"), "{report}");
}

#[test]
fn state_report_cannot_escape_state_directory() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    fs::create_dir_all(&cfg.state_dir).unwrap();
    let outside = scratch.0.join("outside");
    let state = serde_json::json!({
        "esquema": "bb-estado-disco/2",
        "capacity_level": 0,
        "days_alarm": false,
        "level": 0,
        "reviewed_level": 0,
        "samples": [],
        "report": outside
    });
    fs::write(cfg.state_dir.join("estado_disco.json"), state.to_string()).unwrap();
    step(&cfg, tenths(900), 21, &mut Vec::new());
    assert!(!outside.exists());
    assert!(cfg.state_dir.join("revision-21.txt").is_file());
}

#[test]
fn failed_state_rename_cleans_own_temporary() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    fs::create_dir_all(cfg.state_dir.join("estado_disco.json")).unwrap();
    assert!(run(&cfg, tenths(500), 1, &mut |_| Ok(())).is_err());
    let names: Vec<_> = fs::read_dir(&cfg.state_dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

#[test]
fn redirects_are_not_delivered() {
    let scratch = Scratch::new();
    let fake = scratch.0.join("curl");
    fs::write(&fake, "#!/bin/sh\ncat >/dev/null\nprintf 302\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let channel = scratch.0.join("channel");
    fs::write(&channel, "https://example.invalid/secret").unwrap();
    let error = send_ntfy(&channel, &fake, "message").unwrap_err();
    assert!(!error.contains("secret"));
}

#[test]
fn unreadable_state_and_dry_run_are_declared() {
    let scratch = Scratch::new();
    let mut cfg = config(&scratch);
    fs::create_dir_all(cfg.state_dir.join("estado_disco.json")).unwrap();
    let mut sent = Vec::new();
    let error = run(&cfg, tenths(900), 5, &mut |m| { sent.push(m.to_string()); Ok(()) }).err().unwrap();
    assert!(error.contains("unreadable"), "{error}");
    assert_eq!(sent.len(), 1);
    cfg.dry_run = true;
    let error = run(&cfg, tenths(900), 6, &mut |_| Ok(())).err().unwrap();
    assert!(error.contains("unreadable"), "{error}");
    assert_eq!(fs::read_dir(&cfg.state_dir).unwrap().count(), 1);
}

#[test]
fn days_and_level_change_share_one_notice() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    let mut sent = Vec::new();
    step(&cfg, tenths(800), 1000, &mut sent);
    step(&cfg, tenths(930), 1000 + 7 * 3600, &mut sent);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("URGENTE") && sent[0].contains("días restantes"));
}

fn write_fake_proc(proc_root: &Path, pid: u32, comm: &str, starttime: u64, write_bytes: u64, cancelled: u64) {
    let dir = proc_root.join(pid.to_string());
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("io"),
        format!("write_bytes: {write_bytes}\ncancelled_write_bytes: {cancelled}\n"),
    )
    .unwrap();
    let mut fields = vec!["0"; 20];
    let st_str = starttime.to_string();
    fields[19] = &st_str;
    fs::write(dir.join("stat"), format!("{pid} ({comm}) S 1 {pid} {}\n", fields.join(" "))).unwrap();
}

#[test]
fn attrib_logs_hot_dir_growth_and_stays_silent_below_threshold() {
    let scratch = Scratch::new();
    let state_dir = scratch.0.join("state");
    let hot = scratch.0.join("hot");
    let sub = hot.join("project_a").join("target");
    fs::create_dir_all(&sub).unwrap();
    let proc_root = scratch.0.join("empty_proc");
    fs::create_dir_all(&proc_root).unwrap();

    let cfg = disco::attrib::AttribConfig {
        proc_root,
        hot_roots: vec![hot.clone()],
        max_depth: 3,
        dir_delta_min_bytes: 1024,
        proc_delta_min_bytes: 1024,
        max_log_bytes: 4096,
        scan_budget: Duration::from_secs(5),
    };

    // Baseline run: establishes snapshot without logging.
    let first = disco::attrib::record_growth(&state_dir, &cfg, 100).unwrap();
    assert!(!first.logged);
    assert!(!state_dir.join("crecimiento_disco.jsonl").exists());

    // Negative control: small growth (< 1024 B) writes nothing.
    fs::write(sub.join("small.bin"), vec![1u8; 200]).unwrap();
    let quiet = disco::attrib::record_growth(&state_dir, &cfg, 200).unwrap();
    assert!(!quiet.logged);
    assert!(!state_dir.join("crecimiento_disco.jsonl").exists());

    // Positive control: growth >= 1024 B logs to crecimiento_disco.jsonl.
    fs::write(sub.join("big.bin"), vec![2u8; 2048]).unwrap();
    let grew = disco::attrib::record_growth(&state_dir, &cfg, 300).unwrap();
    assert!(grew.logged);
    assert!(grew.dirs.iter().any(|(p, d)| p == &sub.to_string_lossy() && *d >= 2048));
    let log_text = fs::read_to_string(state_dir.join("crecimiento_disco.jsonl")).unwrap();
    assert!(log_text.contains("big.bin") == false && log_text.contains("project_a/target"));
}

#[test]
fn attrib_tracks_net_proc_io_cancelled_writes_and_pid_reuse() {
    let scratch = Scratch::new();
    let state_dir = scratch.0.join("state");
    let proc_root = scratch.0.join("proc");
    fs::create_dir_all(&proc_root).unwrap();
    write_fake_proc(&proc_root, 101, "rustc", 500, 1000, 0);
    write_fake_proc(&proc_root, 102, "tmpgen", 600, 1000, 0);

    let cfg = disco::attrib::AttribConfig {
        proc_root: proc_root.clone(),
        hot_roots: Vec::new(),
        max_depth: 3,
        dir_delta_min_bytes: 1024,
        proc_delta_min_bytes: 1024,
        max_log_bytes: 4096,
        scan_budget: Duration::from_secs(5),
    };

    assert!(!disco::attrib::record_growth(&state_dir, &cfg, 100).unwrap().logged);

    // PID 101 writes 4096 net bytes; PID 102 writes 5000 but cancels all 5000 (negative control).
    write_fake_proc(&proc_root, 101, "rustc", 500, 5096, 0);
    write_fake_proc(&proc_root, 102, "tmpgen", 600, 6000, 5000);
    let d1 = disco::attrib::record_growth(&state_dir, &cfg, 200).unwrap();
    assert!(d1.logged);
    assert_eq!(d1.procs.len(), 1);
    assert_eq!(d1.procs[0].0, 101);
    assert_eq!(d1.procs[0].3, 4096);

    // PID reuse: PID 101 now has a new starttime (999) and only 200 net bytes -> not attributed to old baseline.
    write_fake_proc(&proc_root, 101, "newproc", 999, 200, 0);
    let d2 = disco::attrib::record_growth(&state_dir, &cfg, 300).unwrap();
    assert!(!d2.logged);
}

#[test]
fn attrib_rotates_jsonl_when_exceeding_max_log_bytes() {
    let scratch = Scratch::new();
    let state_dir = scratch.0.join("state");
    let proc_root = scratch.0.join("proc");
    fs::create_dir_all(&proc_root).unwrap();
    write_fake_proc(&proc_root, 201, "writer", 700, 100, 0);

    let cfg = disco::attrib::AttribConfig {
        proc_root: proc_root.clone(),
        hot_roots: Vec::new(),
        max_depth: 3,
        dir_delta_min_bytes: 100,
        proc_delta_min_bytes: 100,
        max_log_bytes: 180,
        scan_budget: Duration::from_secs(5),
    };

    disco::attrib::record_growth(&state_dir, &cfg, 1).unwrap();
    for step_idx in 1..=4u64 {
        write_fake_proc(&proc_root, 201, "writer", 700, 100 + step_idx * 500, 0);
        disco::attrib::record_growth(&state_dir, &cfg, step_idx + 1).unwrap();
    }
    assert!(state_dir.join("crecimiento_disco.jsonl").is_file());
    assert!(state_dir.join("crecimiento_disco.jsonl.1").is_file());
}

#[test]
fn non_utf8_state_dir_is_rejected_before_notice() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let scratch = Scratch::new();
    let mut cfg = config(&scratch);
    cfg.state_dir = scratch.0.join(OsStr::from_bytes(b"state-\xff"));
    let mut sent = false;
    let err = run(&cfg, tenths(900), 1, &mut |_| {
        sent = true;
        Ok(())
    })
    .err()
    .unwrap();
    assert!(!sent, "notice must not be sent when state_dir is non-UTF-8");
    assert!(err.contains("UTF-8"), "{err}");
}

#[test]
fn malformed_state_field_is_reported() {
    for state in [
        serde_json::json!({"esquema": "bb-estado-disco/2"}),
        serde_json::json!({
            "esquema": "bb-estado-disco/2",
            "capacity_level": "bad",
            "days_alarm": false,
            "level": 0,
            "reviewed_level": 0,
            "samples": []
        }),
    ] {
        let scratch = Scratch::new();
        let cfg = config(&scratch);
        fs::create_dir_all(&cfg.state_dir).unwrap();
        fs::write(cfg.state_dir.join("estado_disco.json"), state.to_string()).unwrap();
        let mut sent = Vec::new();
        let err = run(&cfg, tenths(900), 1, &mut |m| {
            sent.push(m.to_string());
            Ok(())
        })
        .err()
        .unwrap();
        assert!(err.contains("malformed"), "{err}");
        assert_eq!(sent.len(), 1);
        // Replaced with valid state on the first run, so the next run succeeds silently.
        step(&cfg, tenths(900), 2, &mut sent);
        assert_eq!(sent.len(), 1);
    }
}

#[test]
fn only_own_temporary_is_removed() {
    let main = include_str!("../rust/disco/main.rs");
    assert_eq!(main.matches("remove_file").count(), 1);

    let scratch = Scratch::new();
    let cfg = config(&scratch);
    fs::create_dir_all(cfg.state_dir.join("estado_disco.json")).unwrap();
    fs::write(cfg.state_dir.join(".tmp-foreign"), b"keep").unwrap();
    fs::write(cfg.state_dir.join("keep.txt"), b"keep").unwrap();
    assert!(run(&cfg, tenths(500), 1, &mut |_| Ok(())).is_err());
    assert!(cfg.state_dir.join(".tmp-foreign").is_file());
    assert!(cfg.state_dir.join("keep.txt").is_file());
}

#[test]
fn state_and_send_errors_are_both_reported() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    fs::create_dir_all(&cfg.state_dir).unwrap();
    fs::write(cfg.state_dir.join("estado_disco.json"), "{").unwrap();
    let err = run(&cfg, tenths(900), 1, &mut |_| Err("down".into())).err().unwrap();
    assert!(err.contains("corrupt"), "{err}");
    assert!(err.contains("notice not delivered: down"), "{err}");
}

#[test]
fn orphan_temporaries_are_cleaned() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    fs::create_dir_all(&cfg.state_dir).unwrap();
    let orphan = cfg.state_dir.join(".tmp-999999-123456");
    let foreign = cfg.state_dir.join(".tmp-foreign");
    let keep = cfg.state_dir.join("keep.txt");
    let link = cfg.state_dir.join(".tmp-888888-123456");
    fs::write(&orphan, b"orphan").unwrap();
    fs::write(&foreign, b"foreign").unwrap();
    fs::write(&keep, b"keep").unwrap();
    symlink(&keep, &link).unwrap();

    step(&cfg, tenths(500), 1, &mut Vec::new());
    assert!(!orphan.exists());
    assert!(foreign.is_file());
    assert!(keep.is_file());
    assert!(fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()));
}

#[test]
fn dry_run_does_not_announce_a_report() {
    let scratch = Scratch::new();
    let mut cfg = config(&scratch);
    cfg.dry_run = true;
    let mut sent = Vec::new();
    let outcome = run(&cfg, tenths(900), 1, &mut |m| {
        sent.push(m.to_string());
        Ok(())
    })
    .unwrap();
    assert!(outcome.report.is_none(), "{:?}", outcome.report);
    assert_eq!(sent.len(), 1);
    assert!(!sent[0].contains("revision-1.txt"), "{}", sent[0]);
    assert!(!sent[0].contains("informe"), "{}", sent[0]);
}

#[test]
fn cachedir_tag_symlink_is_not_followed() {
    let scratch = Scratch::new();
    let cfg = config(&scratch);
    let outside = scratch.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let outside_tag = outside.join("tag");
    fs::write(&outside_tag, b"Signature: 8a477f597d28d172789f06886806bc55").unwrap();

    let not_cache = cfg.root.join("not_cache");
    fs::create_dir_all(&not_cache).unwrap();
    fs::write(not_cache.join("data"), vec![1u8; 1 << 20]).unwrap();
    symlink(&outside_tag, not_cache.join("CACHEDIR.TAG")).unwrap();

    step(&cfg, tenths(900), 50, &mut Vec::new());
    let report = fs::read_to_string(cfg.state_dir.join("revision-50.txt")).unwrap();
    let entry = row(&report, "tree/not_cache");
    assert_eq!(entry[2], "requiere decisión");
}

fn set_mtime(path: &Path, epoch_secs: i64) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
    let times = [
        libc::timespec { tv_sec: epoch_secs, tv_nsec: 0 },
        libc::timespec { tv_sec: epoch_secs, tv_nsec: 0 },
    ];
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    assert_eq!(rc, 0, "utimensat failed: {}", std::io::Error::last_os_error());
}

#[test]
fn crash_trend_detects_accelerating_streak_via_cli_json() {
    let scratch = Scratch::new();
    let reboots = scratch.0.join("reboots.jsonl");
    let lines = [
        r#"{"boot_id":"b1","esquema":"bb-reboot/1","journal_danado":true,"duracion_s":36000}"#,
        r#"{"boot_id":"b2","esquema":"bb-reboot/1","cierre_pid1":true,"duracion_s":500}"#,
        r#"{"boot_id":"b3","esquema":"bb-reboot/1","panic_linea":"Kernel panic","hora_inicio":"2026-11-01T00:00:00+00:00","hora_fin_registrada":"2026-11-01T03:20:00+00:00"}"#,
        r#"{"boot_id":"b4","esquema":"bb-reboot/1","cierre_pid1":false,"etiqueta":"CORTE_ABRUPTO","duracion_h":1.111}"#,
    ];
    fs::write(&reboots, lines.join("\n") + "\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["crash-trend", "--reboots"])
        .arg(&reboots)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&output.stderr));
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(v["status"], "alert");
    assert_eq!(v["degradation_trend"]["streak_len"], 3);
    assert!(v["degradation_trend"]["min_ratio"].as_f64().unwrap() >= 2.0);
    assert_eq!(v["recent_crashes"].as_array().unwrap().len(), 3);
    assert_eq!(v["intervals_secs"].as_array().unwrap().len(), 3);
}

#[test]
fn crash_trend_negative_non_accelerating_and_ledger_override() {
    let scratch = Scratch::new();
    let stable = scratch.0.join("stable.jsonl");
    fs::write(
        &stable,
        [
            r#"{"boot_id":"s1","esquema":"bb-reboot/1","journal_danado":true,"duracion_s":3600}"#,
            r#"{"boot_id":"s2","esquema":"bb-reboot/1","journal_danado":true,"duracion_s":3500}"#,
            r#"{"boot_id":"s3","esquema":"bb-reboot/1","journal_danado":true,"duracion_s":4000}"#,
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();
    let report = disco::crash_trend::analyze(&stable).unwrap();
    assert_eq!(report["status"], "ok");
    assert!(report["degradation_trend"].is_null());

    // Valid override removes the first crash from the accelerating streak; invalid cross-boot override is ignored.
    let overridden = scratch.0.join("overridden.jsonl");
    fs::write(
        &overridden,
        [
            r#"{"boot_id":"BOOT-1","esquema":"bb-reboot/1","journal_danado":true,"duracion_s":36000}"#,
            r#"{"boot_id":"boot-2","esquema":"bb-reboot/1","panic_linea":"panic","duracion_s":12000}"#,
            r#"{"boot_id":"boot1","anula":true,"corrige_linea":1}"#,
            r#"{"boot_id":"boot-3","esquema":"bb-reboot/1","journal_danado":true,"duracion_s":4000}"#,
            r#"{"boot_id":"boot-2","anula":true,"corrige_linea":4}"#,
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();
    let report = disco::crash_trend::analyze(&overridden).unwrap();
    assert_eq!(report["status"], "ok");
    assert!(report["degradation_trend"].is_null());
    assert_eq!(report["recent_crashes"].as_array().unwrap().len(), 2);
    assert_eq!(report["intervals_secs"], serde_json::json!([12000.0, 4000.0]));

    // Malformed JSON fails closed with could_not_run.
    let corrupt = scratch.0.join("corrupt.jsonl");
    fs::write(&corrupt, "{not json\n").unwrap();
    let err = disco::crash_trend::analyze(&corrupt).unwrap_err();
    assert_eq!(err["status"], "could_not_run");
}

#[test]
fn wd_ttl_checks_ttl_expires_prorroga_and_missing_root_read_only() {
    let scratch = Scratch::new();
    let missing = scratch.0.join("does-not-exist");
    let output = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["wd-ttl", "--wd-root"])
        .arg(&missing)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(v["wd_mounted"], false);
    assert_eq!(v["ttl_days"], 30);
    assert_eq!(v["count"], 0);
    assert_eq!(v["expired"], serde_json::json!([]));

    let wd = scratch.0.join("wd");
    let staging = wd.join("respaldos/staging-pre-reset");
    let quarantine = wd.join("extension/archive/cuarentena");
    let old_ttl = staging.join("old-ttl");
    let fresh = staging.join("fresh");
    let prorroga = staging.join("with-prorroga");
    let expired_file = quarantine.join("by-expires");
    let future_file = quarantine.join("future-expires");
    for d in [&old_ttl, &fresh, &prorroga, &expired_file, &future_file] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(prorroga.join("PRORROGA"), b"keep\n").unwrap();
    fs::write(expired_file.join("EXPIRES"), b"2026-12-01\n").unwrap();
    fs::write(future_file.join("EXPIRES"), b"2027-02-01\n").unwrap();

    // Fixed reference: 2027-01-01T00:00:00Z = 1_798_761_600.
    let now: i64 = 1_798_761_600;
    set_mtime(&old_ttl, now - 40 * 86_400);
    set_mtime(&fresh, now - 5 * 86_400);
    set_mtime(&prorroga, now - 90 * 86_400);
    set_mtime(&expired_file, now - 1 * 86_400);
    set_mtime(&future_file, now - 90 * 86_400);

    let report = disco::wd_ttl::check(&wd, 30, now as u64);
    assert_eq!(report["wd_mounted"], true);
    assert_eq!(report["ttl_days"], 30);
    assert_eq!(report["count"], 2);
    let expired = report["expired"].as_array().unwrap();
    assert_eq!(expired.len(), 2);
    assert!(expired.iter().any(|e| e["path"] == expired_file.to_string_lossy().as_ref() && e["reason"] == "expires_file"));
    assert!(expired.iter().any(|e| e["path"] == old_ttl.to_string_lossy().as_ref() && e["reason"] == "ttl"));
    // Strictly read-only: nothing deleted.
    assert!(old_ttl.exists() && expired_file.exists() && prorroga.exists() && fresh.exists() && future_file.exists());
}

#[test]
fn indice_scan_skips_symlinks_and_caches_and_supports_query_stats() {
    let scratch = Scratch::new();
    let db = scratch.0.join("indices/multi_device.db");
    let root = scratch.0.join("tree");
    let outside = scratch.0.join("outside");
    for d in [
        root.join("alpha/sub"),
        root.join(".git/objects/aa"),
        root.join(".git/refs"),
        root.join("target/debug"),
        root.join("node_modules/pkg"),
        root.join("__pycache__"),
        root.join(".venv/lib"),
        root.join("respaldos/rustic-atom/data/aa"),
        root.join("respaldos/staging-pre-reset/old"),
        root.join(".cache/pip"),
        outside.clone(),
    ] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(root.join("alpha/sub/Report_One.txt"), b"hello world").unwrap();
    fs::write(root.join("top.md"), b"top").unwrap();
    fs::write(root.join(".git/refs/HEAD"), b"ref").unwrap();
    fs::write(root.join(".git/objects/aa/blob"), b"obj").unwrap();
    fs::write(root.join("target/debug/bin"), b"compiled").unwrap();
    fs::write(root.join("node_modules/pkg/index.js"), b"js").unwrap();
    fs::write(root.join("__pycache__/mod.pyc"), b"pyc").unwrap();
    fs::write(root.join(".venv/lib/site.py"), b"py").unwrap();
    fs::write(root.join("respaldos/rustic-atom/data/aa/pack"), b"packblob").unwrap();
    fs::write(root.join("respaldos/staging-pre-reset/old/dump"), b"dump").unwrap();
    fs::write(root.join(".cache/pip/wheel"), b"wheel").unwrap();
    fs::write(outside.join("secret_outside.txt"), b"nope").unwrap();
    symlink(outside.join("secret_outside.txt"), root.join("link_file")).unwrap();
    symlink(&outside, root.join("link_dir")).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "scan", "--db"])
        .arg(&db)
        .args(["--root", &format!("atom-proj={}", root.display()), "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let scan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(scan["roots"][0]["device"], "atom");
    assert_eq!(scan["roots"][0]["root_label"], "atom-proj");
    // Exact file bytes: "hello world" (11) + "top" (3) + "ref" (3) = 17.
    assert_eq!(scan["total_bytes"], 17);

    // Substring query is case-insensitive and returns exact file metadata.
    let q = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "query", "report_one", "--db"])
        .arg(&db)
        .args(["--device", "atom", "--json"])
        .output()
        .unwrap();
    assert_eq!(q.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&q.stderr));
    let qv: serde_json::Value = serde_json::from_slice(&q.stdout).unwrap();
    assert_eq!(qv["count"], 1);
    assert_eq!(qv["results"][0]["rel_path"], "alpha/sub/Report_One.txt");
    assert_eq!(qv["results"][0]["size_bytes"], 11);
    assert_eq!(qv["results"][0]["owner_guess"], "alpha");

    // Device filter mismatch returns zero rows.
    let q_miss = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "query", "report_one", "--db"])
        .arg(&db)
        .args(["--device", "other", "--json"])
        .output()
        .unwrap();
    assert_eq!(q_miss.status.code(), Some(0));
    let qmv: serde_json::Value = serde_json::from_slice(&q_miss.stdout).unwrap();
    assert_eq!(qmv["count"], 0);

    // Symlinks and cache/backup blob dirs must not appear.
    for forbidden in [
        "secret_outside",
        "link_file",
        "link_dir",
        "objects/aa",
        "target/debug",
        "node_modules",
        "__pycache__",
        ".venv",
        "rustic-atom",
        "staging-pre-reset",
        ".cache",
    ] {
        let qf = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
            .args(["indice", "query", forbidden, "--db"])
            .arg(&db)
            .arg("--json")
            .output()
            .unwrap();
        let qfv: serde_json::Value = serde_json::from_slice(&qf.stdout).unwrap();
        assert_eq!(qfv["count"], 0, "unexpected match for {forbidden}: {qfv}");
    }

    // Wildcard chars in query are treated literally, not as SQL LIKE wildcards.
    let qw = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "query", "%", "--db"])
        .arg(&db)
        .arg("--json")
        .output()
        .unwrap();
    let qwv: serde_json::Value = serde_json::from_slice(&qw.stdout).unwrap();
    assert_eq!(qwv["count"], 0);

    // Stats match scan summary.
    let st = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "stats", "--db"])
        .arg(&db)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(st.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&st.stderr));
    let sv: serde_json::Value = serde_json::from_slice(&st.stdout).unwrap();
    assert_eq!(sv["total_bytes"], 17);
    assert_eq!(sv["devices"][0]["device"], "atom");
    assert_eq!(sv["devices"][0]["roots"], 1);
    assert!(sv["last_scan_epoch"].as_u64().unwrap() > 0);

    // Re-scan after removing top.md clears the stale entry atomically.
    fs::remove_file(root.join("top.md")).unwrap();
    let out2 = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "scan", "--db"])
        .arg(&db)
        .args(["--root", &format!("atom-proj={}", root.display()), "--json"])
        .output()
        .unwrap();
    assert_eq!(out2.status.code(), Some(0));
    let scan2: serde_json::Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(scan2["total_bytes"], 14);
}

#[test]
fn indice_import_manifest_and_sql_quote_injection_safety() {
    let scratch = Scratch::new();
    let db = scratch.0.join("multi_device.db");
    let manifest = scratch.0.join("external.jsonl");
    let payload = "dir/a'); DROP TABLE entries; -- 100%_done.txt";
    let multiline = "dir/line1\n.shell echo unsafe\nline2.txt";
    let lines = [
        serde_json::json!({
            "rel_path": payload,
            "size_bytes": 42,
            "mtime_epoch": 1700000001,
            "kind": "file"
        })
        .to_string(),
        serde_json::json!({
            "rel_path": multiline,
            "size_bytes": 58,
            "mtime_epoch": 1700000002,
            "kind": "file"
        })
        .to_string(),
    ];
    fs::write(&manifest, lines.join("\n") + "\n").unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "scan", "--db"])
        .arg(&db)
        .args(["--import-manifest", &format!("ext-nas={}", manifest.display()), "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let scan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(scan["total_entries"], 2);
    assert_eq!(scan["total_bytes"], 100);

    // Querying the injection string round-trips verbatim and leaves both rows intact.
    let q = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "query", "DROP TABLE entries", "--db"])
        .arg(&db)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(q.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&q.stderr));
    let qv: serde_json::Value = serde_json::from_slice(&q.stdout).unwrap();
    assert_eq!(qv["count"], 1);
    assert_eq!(qv["results"][0]["rel_path"], payload);
    assert_eq!(qv["results"][0]["device"], "ext-nas");

    let q_wild = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "query", "100%_", "--db"])
        .arg(&db)
        .arg("--json")
        .output()
        .unwrap();
    let qwv: serde_json::Value = serde_json::from_slice(&q_wild.stdout).unwrap();
    assert_eq!(qwv["count"], 1);

    let q_nl = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "query", "line1\n.shell", "--db"])
        .arg(&db)
        .arg("--json")
        .output()
        .unwrap();
    let qnv: serde_json::Value = serde_json::from_slice(&q_nl.stdout).unwrap();
    assert_eq!(qnv["count"], 1);
    assert_eq!(qnv["results"][0]["rel_path"], multiline);

    // Malformed manifest fails closed without wiping existing rows.
    let bad = scratch.0.join("bad.jsonl");
    fs::write(&bad, "{invalid json\n").unwrap();
    let fail = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "scan", "--db"])
        .arg(&db)
        .args(["--import-manifest", &format!("ext-nas={}", bad.display())])
        .output()
        .unwrap();
    assert_eq!(fail.status.code(), Some(2));
    let st = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "stats", "--db"])
        .arg(&db)
        .arg("--json")
        .output()
        .unwrap();
    let sv: serde_json::Value = serde_json::from_slice(&st.stdout).unwrap();
    assert_eq!(sv["total_entries"], 2);
}

#[test]
fn indice_missing_sqlite_or_db_fails_closed_could_not_run() {
    let scratch = Scratch::new();
    let missing_sqlite = scratch.0.join("no-sqlite3");
    let db = scratch.0.join("multi.db");
    let err = disco::indice::scan_with_sqlite(&missing_sqlite, &db, &[], &[], &[], 123).unwrap_err();
    assert!(err.starts_with("COULD_NOT_RUN"), "{err}");
    let err_q = disco::indice::query_with_sqlite(&missing_sqlite, &db, "x", None, 10).unwrap_err();
    assert!(err_q.starts_with("COULD_NOT_RUN"), "{err_q}");

    let missing_db = Command::new(env!("CARGO_BIN_EXE_bb-disco"))
        .args(["indice", "stats", "--db"])
        .arg(scratch.0.join("absent.db"))
        .output()
        .unwrap();
    assert_eq!(missing_db.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing_db.stderr).contains("COULD_NOT_RUN"));
}
