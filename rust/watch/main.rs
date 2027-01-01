//! `bb-watch`: consolidated Blackbox memory, GPU and process guards and thermal monitor.

mod gpuoom;
mod guardia_gpu;
mod guardia_proceso;
mod host;
mod memavail;
mod protected;
mod thermal;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn usage() {
    eprintln!(
        "usage:
  bb-watch gpuoom [--mode off|observar|actuar] [--meminfo PATH] [--psi PATH] [--protected PATH] [--switches PATH] [--log PATH] [--critical-pct N] [--daemon] [--json]
  bb-watch thermal [--telemetry PATH] [--state PATH] [--thermal-root PATH] [--switches PATH] [--predictive-log PATH] [--warn-c N] [--crit-c N] [--once] [--daemon] [--recover] [--dry-run] [--json]
  bb-watch memavail
  bb-watch guardia-gpu
  bb-watch guardia-proceso"
    );
}

fn next_arg(args: &mut std::vec::IntoIter<String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_gpuoom(mut args: std::vec::IntoIter<String>) -> Result<i32, String> {
    let mut opts = gpuoom::GpuoomRunOptions {
        meminfo_path: PathBuf::from(gpuoom::DEFAULT_MEMINFO_PATH),
        psi_path: PathBuf::from(gpuoom::DEFAULT_PSI_PATH),
        protected_path: None,
        switches_path: gpuoom::default_switches_path(),
        log_path: gpuoom::default_jsonl_path(),
        explicit_mode: None,
        config: gpuoom::GpuoomConfig::default(),
        json_out: false,
        daemon: false,
    };

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mode" => {
                let raw = next_arg(&mut args, "--mode")?;
                let mode = gpuoom::Mode::parse(&raw)?;
                opts.config.mode = mode;
                opts.explicit_mode = Some(mode);
            }
            "--meminfo" => opts.meminfo_path = PathBuf::from(next_arg(&mut args, "--meminfo")?),
            "--psi" => opts.psi_path = PathBuf::from(next_arg(&mut args, "--psi")?),
            "--protected" => {
                opts.protected_path = Some(PathBuf::from(next_arg(&mut args, "--protected")?))
            }
            "--switches" => opts.switches_path = PathBuf::from(next_arg(&mut args, "--switches")?),
            "--log" => opts.log_path = PathBuf::from(next_arg(&mut args, "--log")?),
            "--critical-pct" => {
                let raw = next_arg(&mut args, "--critical-pct")?;
                let val = raw
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --critical-pct '{raw}'"))?;
                if !val.is_finite() || !(0.0..=100.0).contains(&val) {
                    return Err(format!("--critical-pct out of range: {val}"));
                }
                opts.config.critical_pct = val;
            }
            "--daemon" => opts.daemon = true,
            "--json" => opts.json_out = true,
            "-h" | "--help" => {
                usage();
                return Ok(0);
            }
            other => return Err(format!("unknown gpuoom argument: {other}")),
        }
    }

    Ok(gpuoom::run(&opts))
}

fn parse_thermal(mut args: std::vec::IntoIter<String>) -> Result<i32, String> {
    let mut cfg = thermal::ThermalRunConfig {
        telemetry_path: thermal::default_telemetry_path(),
        state_path: thermal::default_state_path(),
        thermal_root: PathBuf::from(thermal::DEFAULT_THERMAL_ROOT),
        switches_path: thermal::default_switches_path(),
        predictive_log_path: thermal::default_predictive_log_path(),
        warn_c: thermal::DEFAULT_WARN_C,
        crit_c: thermal::DEFAULT_CRIT_C,
        once: false,
        daemon: false,
        json_out: false,
        recover: false,
        dry_run: false,
    };

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--telemetry" => cfg.telemetry_path = PathBuf::from(next_arg(&mut args, "--telemetry")?),
            "--state" => cfg.state_path = PathBuf::from(next_arg(&mut args, "--state")?),
            "--thermal-root" => {
                cfg.thermal_root = PathBuf::from(next_arg(&mut args, "--thermal-root")?)
            }
            "--switches" => cfg.switches_path = PathBuf::from(next_arg(&mut args, "--switches")?),
            "--predictive-log" => {
                cfg.predictive_log_path = PathBuf::from(next_arg(&mut args, "--predictive-log")?)
            }
            "--warn-c" => {
                let raw = next_arg(&mut args, "--warn-c")?;
                cfg.warn_c = raw
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --warn-c '{raw}'"))?;
            }
            "--crit-c" => {
                let raw = next_arg(&mut args, "--crit-c")?;
                cfg.crit_c = raw
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --crit-c '{raw}'"))?;
            }
            "--once" => cfg.once = true,
            "--daemon" => cfg.daemon = true,
            "--recover" => cfg.recover = true,
            "--dry-run" => cfg.dry_run = true,
            "--json" => cfg.json_out = true,
            "-h" | "--help" => {
                usage();
                return Ok(0);
            }
            other => return Err(format!("unknown thermal argument: {other}")),
        }
    }

    Ok(thermal::run(&cfg))
}

/// The guard daemons take no arguments, so anything on the command line keeps them from starting.
fn starts_daemon(args: &[String]) -> Result<bool, String> {
    match args.first().map(String::as_str) {
        None => Ok(true),
        Some("-h" | "--help") => Ok(false),
        Some(other) => Err(format!("unknown argument: {other}")),
    }
}

fn run_guard(name: &str, args: &[String]) -> Result<i32, String> {
    if !starts_daemon(args)? {
        usage();
        return Ok(0);
    }
    let protected = || protected::Protected::load(Path::new(protected::DEFAULT_PATH));
    let host = host::Host::from_env();
    match name {
        "memavail" => {
            let ranks = memavail::Ranks::load(Path::new(memavail::DEFAULT_RANKS_PATH));
            memavail::run(memavail::Guard::new(host, protected(), ranks))
        }
        "guardia-gpu" => guardia_gpu::run(guardia_gpu::Guard::new(host)),
        _ => {
            let cfg = guardia_proceso::Config::from_env(|name| env::var_os(name))?;
            guardia_proceso::run(cfg, host, protected())
        }
    }
}

fn main() -> ExitCode {
    let mut args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        return ExitCode::from(2);
    }
    let sub = args.remove(0);
    let result = match sub.as_str() {
        "gpuoom" => parse_gpuoom(args.into_iter()),
        "thermal" => parse_thermal(args.into_iter()),
        name @ ("memavail" | "guardia-gpu" | "guardia-proceso") => run_guard(name, &args),
        "-h" | "--help" => {
            usage();
            Ok(0)
        }
        other => Err(format!("unknown subcommand: {other}")),
    };
    match result {
        Ok(code) => ExitCode::from(code as u8),
        Err(err) => {
            eprintln!("bb-watch: {err}");
            usage();
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::gpuoom::{
        self, ContainerCandidate, GpuoomConfig, Mode, ProtectedRules, Verdict, VictimTier,
    };
    use super::thermal::{
        self, AlertState, CLEAR_HYSTERESIS_C, FULL_CPU_QUOTA, REMINDER_INTERVAL_SECS,
        ThermalLevel, ThermalState,
    };
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(prefix: &str) -> PathBuf {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "bb-watch-test-{prefix}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn meminfo(total_kib: u64, avail_kib: u64) -> String {
        format!("MemTotal:       {total_kib} kB\nMemAvailable:   {avail_kib} kB\n")
    }

    fn psi(some_avg10: f64) -> String {
        format!(
            "some avg10={some_avg10:.2} avg60=0.00 avg300=0.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"
        )
    }

    fn cand(name: &str, launched_by: Option<&str>, anon: u64, gpu: u64, swap: u64) -> ContainerCandidate {
        ContainerCandidate {
            name: name.to_string(),
            launched_by: launched_by.map(str::to_string),
            anon_kib: anon,
            shmem_kib: 0,
            swap_kib: swap,
            gpu_kib: gpu,
        }
    }

    // Never call `run_guard` here: a regression would start a real daemon from the test run.
    #[test]
    fn guard_daemons_start_only_without_arguments() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(super::starts_daemon(&args(&[])), Ok(true));
        for help in [&["--help"][..], &["-h"], &["--help", "--daemon"]] {
            assert_eq!(super::starts_daemon(&args(help)), Ok(false));
        }
        for unknown in [&["--daemon"][..], &["--once"], &["x", "--help"]] {
            assert!(super::starts_daemon(&args(unknown)).is_err());
        }
    }

    #[test]
    fn gpuoom_no_trigger_when_mem_high_or_psi_low() {
        let rules = ProtectedRules::baseline();
        let cfg = GpuoomConfig::default();
        let cands = vec![cand("batch-a", Some("agent"), 10_000, 20_000, 0)];

        let d1 = gpuoom::evaluate(Some(&meminfo(100_000, 12_000)), Some(&psi(25.0)), &rules, &cands, &cfg);
        assert_eq!(d1.status, "OK");
        assert!(!d1.triggered);
        assert_eq!(d1.selected_victim, None);
        assert_eq!(d1.victim_tier, VictimTier::None);
        assert_eq!(d1.action, "none");

        let d2 = gpuoom::evaluate(Some(&meminfo(100_000, 5_000)), Some(&psi(4.0)), &rules, &cands, &cfg);
        assert_eq!(d2.status, "OK");
        assert!(!d2.triggered);
        assert_eq!(d2.selected_victim, None);
        assert_eq!(d2.action, "none");
    }

    #[test]
    fn gpuoom_picks_largest_labeled_before_llmlocal() {
        let rules = ProtectedRules::baseline();
        let cfg = GpuoomConfig::default();
        let cands = vec![
            cand("llmlocal", None, 500_000, 500_000, 0),
            cand("job-small", Some("worker"), 10_000, 10_000, 0),
            cand("job-big", Some("worker"), 10_000, 80_000, 100_000),
        ];

        let d = gpuoom::evaluate(Some(&meminfo(100_000, 6_000)), Some(&psi(15.0)), &rules, &cands, &cfg);
        assert_eq!(d.status, "OK");
        assert!(d.triggered);
        assert_eq!(d.selected_victim.as_deref(), Some("job-big"));
        assert_eq!(d.victim_tier, VictimTier::Labeled);
        assert_eq!(d.action, "would_stop");
    }

    #[test]
    fn gpuoom_llmlocal_only_on_critical_without_labeled() {
        let rules = ProtectedRules::baseline();
        let cfg = GpuoomConfig::default();
        let only_llm = vec![cand("llmlocal", None, 500_000, 500_000, 0)];

        let d_normal = gpuoom::evaluate(
            Some(&meminfo(100_000, 5_000)),
            Some(&psi(15.0)),
            &rules,
            &only_llm,
            &cfg,
        );
        assert!(d_normal.triggered);
        assert_eq!(d_normal.selected_victim, None);
        assert_eq!(d_normal.victim_tier, VictimTier::None);
        assert_eq!(d_normal.action, "none");

        let d_crit = gpuoom::evaluate(
            Some(&meminfo(100_000, 1_500)),
            Some(&psi(0.5)),
            &rules,
            &only_llm,
            &cfg,
        );
        assert!(d_crit.triggered);
        assert_eq!(d_crit.selected_victim.as_deref(), Some("llmlocal"));
        assert_eq!(d_crit.victim_tier, VictimTier::Llmlocal);
        assert_eq!(d_crit.action, "would_stop");
    }

    #[test]
    fn gpuoom_refuses_protected_desktop_processes() {
        let rules = ProtectedRules::from_json(
            r#"{"comm":[
                {"nombre":"gnome-shell","prefijo":true},
                {"nombre":"chrome","prefijo":true},
                {"nombre":"orca","prefijo":true},
                {"nombre":"antigravity","prefijo":true},
                {"nombre":"sshd","prefijo":true},
                {"nombre":"docker","prefijo":true}
            ]}"#,
        )
        .expect("parse protected rules");
        assert!(rules.is_protected_comm("gnome-shell"));
        assert!(rules.is_protected_comm("chrome"));
        assert!(rules.is_protected_comm("orca-ide"));
        assert!(rules.is_protected_comm("antigravity"));
        assert!(rules.is_protected_comm("sshd"));
        assert!(rules.is_protected_comm("dockerd"));
        assert!(rules.is_protected_comm("bash"));
        assert!(rules.is_protected_comm("systemd"));

        let cfg = GpuoomConfig::default();
        let cands = vec![
            cand("gnome-shell", Some("bad"), 999_999, 999_999, 0),
            cand("google-chrome", Some("bad"), 999_999, 999_999, 0),
            cand("orca-ide", Some("bad"), 999_999, 999_999, 0),
            cand("antigravity", Some("bad"), 999_999, 999_999, 0),
            cand("dockerd", Some("bad"), 999_999, 999_999, 0),
            cand("sshd", Some("bad"), 999_999, 999_999, 0),
            cand("bash", Some("bad"), 999_999, 999_999, 0),
        ];
        let d = gpuoom::evaluate(
            Some(&meminfo(100_000, 1_000)),
            Some(&psi(50.0)),
            &rules,
            &cands,
            &cfg,
        );
        assert!(d.triggered);
        assert_eq!(d.selected_victim, None);
        assert_eq!(d.victim_tier, VictimTier::None);
        assert_eq!(d.action, "none");
    }

    #[test]
    fn gpuoom_returns_not_collected_on_malformed_inputs() {
        let rules = ProtectedRules::baseline();
        let cfg = GpuoomConfig::default();

        let d1 = gpuoom::evaluate(Some("corrupted meminfo"), Some(&psi(12.0)), &rules, &[], &cfg);
        assert_eq!(d1.status, "NOT_COLLECTED");
        assert!(!d1.triggered);
        assert_eq!(d1.action, "not_collected");

        let d2 = gpuoom::evaluate(
            Some(&meminfo(100_000, 5_000)),
            Some("broken psi line"),
            &rules,
            &[],
            &cfg,
        );
        assert_eq!(d2.status, "NOT_COLLECTED");
        assert!(!d2.triggered);
        assert_eq!(d2.action, "not_collected");

        let d3 = gpuoom::evaluate(None, None, &rules, &[], &cfg);
        assert_eq!(d3.status, "NOT_COLLECTED");
    }

    #[test]
    fn gpuoom_sustained_debounce_and_switch_mode_parsing() {
        let cfg = GpuoomConfig::default();
        // Low PSI -> calma.
        let (v, s, _) = gpuoom::evaluate_sustained(6.0, Some(5.0), 10.0, None, &cfg);
        assert_eq!(v, Verdict::Calma);
        assert_eq!(s, None);
        // Sustained starts -> pendiente until 3.0s.
        let (v, s, _) = gpuoom::evaluate_sustained(6.0, Some(12.0), 10.0, None, &cfg);
        assert_eq!(v, Verdict::Pendiente);
        assert_eq!(s, Some(10.0));
        let (v, s, _) = gpuoom::evaluate_sustained(6.0, Some(12.0), 12.5, s, &cfg);
        assert_eq!(v, Verdict::Pendiente);
        assert_eq!(s, Some(10.0));
        let (v, s, _) = gpuoom::evaluate_sustained(6.0, Some(12.0), 13.0, s, &cfg);
        assert_eq!(v, Verdict::Sostenido);
        assert_eq!(s, Some(10.0));
        // Critical floor triggers immediately regardless of PSI.
        let (v, _, _) = gpuoom::evaluate_sustained(1.5, Some(0.0), 20.0, None, &cfg);
        assert_eq!(v, Verdict::Critico);
        // Missing PSI -> sin_dato.
        let (v, s, _) = gpuoom::evaluate_sustained(5.0, None, 21.0, Some(10.0), &cfg);
        assert_eq!(v, Verdict::SinDato);
        assert_eq!(s, None);

        // Switch mode parsing fails closed to Off.
        assert_eq!(
            gpuoom::parse_switch_mode(r#"{"modos":{"gpuoom":"observar"}}"#, "gpuoom"),
            Mode::Observar
        );
        assert_eq!(
            gpuoom::parse_switch_mode(r#"{"modos":{"gpuoom":"actuar"}}"#, "gpuoom"),
            Mode::Actuar
        );
        assert_eq!(
            gpuoom::parse_switch_mode(r#"{"modos":{"gpuoom":"bogus"}}"#, "gpuoom"),
            Mode::Off
        );
        assert_eq!(gpuoom::parse_switch_mode("not json", "gpuoom"), Mode::Off);
    }

    #[test]
    fn gpuoom_appends_jsonl_row() {
        let dir = temp_dir("gpuoom-jsonl");
        let log_path = dir.join("interruptores/gpuoom.jsonl");
        let rules = ProtectedRules::baseline();
        let cfg = GpuoomConfig::default();
        let d = gpuoom::evaluate(Some(&meminfo(100_000, 50_000)), Some(&psi(0.1)), &rules, &[], &cfg);
        let row = d.to_jsonl_record(Mode::Observar, Verdict::Calma, "heartbeat");
        gpuoom::append_jsonl_row(&log_path, &row).expect("append jsonl");

        let content = fs::read_to_string(&log_path).expect("read jsonl");
        let parsed: serde_json::Value = serde_json::from_str(content.trim()).expect("valid json");
        assert_eq!(parsed["modo"], "observar");
        assert_eq!(parsed["event"], "heartbeat");
        assert_eq!(parsed["veredicto"], "calma");
        assert_eq!(parsed["habria_actuado"], false);
        assert_eq!(parsed["confirmado_por_psi"], false);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn thermal_transitions_and_hysteresis() {
        let (l, d) = thermal::evaluate(
            ThermalLevel::Normal,
            Some(&thermal::ThermalReading {
                max_temp_c: 70.0,
                zone: "gpu".to_string(),
                source: "telemetry",
            }),
            85.0,
            92.0,
            CLEAR_HYSTERESIS_C,
        );
        assert_eq!(l, ThermalLevel::Normal);
        assert_eq!(d.level, "normal");
        assert_eq!(d.action, "none");

        let (l, d) = thermal::evaluate(
            l,
            Some(&thermal::ThermalReading {
                max_temp_c: 85.0,
                zone: "thermal_zone0".to_string(),
                source: "telemetry",
            }),
            85.0,
            92.0,
            CLEAR_HYSTERESIS_C,
        );
        assert_eq!(l, ThermalLevel::Warn);
        assert_eq!(d.level, "warn");
        assert_eq!(d.action, "warn");

        let (l, d) = thermal::evaluate(
            l,
            Some(&thermal::ThermalReading {
                max_temp_c: 81.0,
                zone: "thermal_zone0".to_string(),
                source: "telemetry",
            }),
            85.0,
            92.0,
            CLEAR_HYSTERESIS_C,
        );
        assert_eq!(l, ThermalLevel::Warn);
        assert_eq!(d.level, "warn");

        let (l, d) = thermal::evaluate(
            l,
            Some(&thermal::ThermalReading {
                max_temp_c: 93.0,
                zone: "thermal_zone2".to_string(),
                source: "sysfs",
            }),
            85.0,
            92.0,
            CLEAR_HYSTERESIS_C,
        );
        assert_eq!(l, ThermalLevel::Crit);
        assert_eq!(d.level, "crit");
        assert_eq!(d.action, "throttle_critical");

        let (l, _) = thermal::evaluate(
            l,
            Some(&thermal::ThermalReading {
                max_temp_c: 88.0,
                zone: "thermal_zone2".to_string(),
                source: "sysfs",
            }),
            85.0,
            92.0,
            CLEAR_HYSTERESIS_C,
        );
        assert_eq!(l, ThermalLevel::Crit);

        let (l, d) = thermal::evaluate(
            l,
            Some(&thermal::ThermalReading {
                max_temp_c: 86.0,
                zone: "thermal_zone2".to_string(),
                source: "sysfs",
            }),
            85.0,
            92.0,
            CLEAR_HYSTERESIS_C,
        );
        assert_eq!(l, ThermalLevel::Warn);
        assert_eq!(d.level, "warn");
        assert_eq!(d.action, "warn");

        let (l, d) = thermal::evaluate(
            l,
            Some(&thermal::ThermalReading {
                max_temp_c: 79.9,
                zone: "thermal_zone2".to_string(),
                source: "sysfs",
            }),
            85.0,
            92.0,
            CLEAR_HYSTERESIS_C,
        );
        assert_eq!(l, ThermalLevel::Normal);
        assert_eq!(d.level, "normal");
        assert_eq!(d.action, "restore");
    }

    #[test]
    fn thermal_reads_telemetry_and_falls_back_to_sysfs() {
        let dir = temp_dir("thermal");
        let telemetry = dir.join("atom_gpu_telemetry.jsonl");
        let sysfs = dir.join("thermal");
        fs::create_dir_all(sysfs.join("thermal_zone0")).unwrap();
        fs::create_dir_all(sysfs.join("thermal_zone1")).unwrap();
        fs::write(sysfs.join("thermal_zone0/temp"), "61200\n").unwrap();
        fs::write(sysfs.join("thermal_zone1/temp"), "86500\n").unwrap();

        let r_sys = thermal::read_thermal(&telemetry, &sysfs).expect("sysfs fallback");
        assert_eq!(r_sys.source, "sysfs");
        assert_eq!(r_sys.zone, "thermal_zone1");
        assert!((r_sys.max_temp_c - 86.5).abs() < 1e-6);

        fs::write(
            &telemetry,
            concat!(
                "not json\n",
                "{\"evento\":\"muestra\",\"gpu_temp_c\":55.0,\"zonas\":[{\"zona\":\"thermal_zone0\",\"temp_c\":60.0}]}\n",
                "{\"evento\":\"muestra\",\"gpu_temp_c\":92.5,\"zonas\":[{\"zona\":\"thermal_zone3\",\"temp_c\":94.0}]}\n"
            ),
        )
        .unwrap();
        let r_tel = thermal::read_thermal(&telemetry, &sysfs).expect("telemetry reading");
        assert_eq!(r_tel.source, "telemetry");
        assert_eq!(r_tel.zone, "thermal_zone3");
        assert!((r_tel.max_temp_c - 94.0).abs() < 1e-6);

        let empty_sysfs = dir.join("empty");
        fs::create_dir_all(&empty_sysfs).unwrap();
        let missing_tel = dir.join("missing.jsonl");
        let (_, d_none) = thermal::evaluate(
            ThermalLevel::Normal,
            thermal::read_thermal(&missing_tel, &empty_sysfs).as_ref(),
            85.0,
            92.0,
            CLEAR_HYSTERESIS_C,
        );
        assert_eq!(d_none.status, "NOT_COLLECTED");
        assert_eq!(d_none.level, "unknown");
        assert_eq!(d_none.action, "none");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn thermal_alerts_dedup_reminder_and_quota_steps() {
        let state = |st, temp, zones: &[&str]| ThermalState {
            state: st,
            temp_c: Some(temp),
            hottest_zone: "thermal_zone0".to_string(),
            since: Some("2027-01-01T00:00:00Z".to_string()),
            zones_sustained: zones.iter().map(|z| (*z).to_string()).collect(),
            schema_valid: true,
        };

        // Initial normal and unknown do not emit notifications.
        let (a, st, rem) = thermal::decide_alerts(None, Some(&state(AlertState::Normal, 50.0, &[])), None, 0.0);
        assert!(a.is_empty());
        assert_eq!(st, AlertState::Normal);
        assert_eq!(rem, None);

        let (a, st, rem) = thermal::decide_alerts(Some(st), Some(&state(AlertState::Sustained, 90.0, &["thermal_zone0"])), rem, 10.0);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].urgency, "normal");
        assert_eq!(st, AlertState::Sustained);

        // Same state produces no duplicate alert.
        let (a, st, rem) = thermal::decide_alerts(Some(st), Some(&state(AlertState::Sustained, 91.0, &["thermal_zone0"])), rem, 20.0);
        assert!(a.is_empty());

        // Over100 alerts immediately and reminds after 600s.
        let (a, st, rem) = thermal::decide_alerts(Some(st), Some(&state(AlertState::Over100, 101.2, &["thermal_zone0"])), rem, 30.0);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].urgency, "critical");
        assert_eq!(rem, Some(30.0));

        let (a, st, rem) = thermal::decide_alerts(Some(st), Some(&state(AlertState::Over100, 101.5, &["thermal_zone0"])), rem, 30.0 + REMINDER_INTERVAL_SECS - 1.0);
        assert!(a.is_empty());

        let (a, st, rem) = thermal::decide_alerts(Some(st), Some(&state(AlertState::Over100, 101.5, &["thermal_zone0"])), rem, 30.0 + REMINDER_INTERVAL_SECS);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].urgency, "critical");
        assert_eq!(rem, Some(30.0 + REMINDER_INTERVAL_SECS));

        // Return to normal clears reminder.
        let (a, st, rem) = thermal::decide_alerts(Some(st), Some(&state(AlertState::Normal, 65.0, &[])), rem, 700.0);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].urgency, "low");
        assert_eq!(st, AlertState::Normal);
        assert_eq!(rem, None);

        // Quota steps down on sustained hot, respects 30s interval, steps up on normal, restores on stale telemetry.
        let hot = state(AlertState::Sustained, 91.0, &["thermal_zone0"]);
        let cool = state(AlertState::Normal, 60.0, &[]);
        assert_eq!(thermal::next_quota(400, Some(&hot), None, None, 100.0), (Some(200), "thermal_step_down"));
        assert_eq!(thermal::next_quota(200, Some(&hot), Some(100.0), None, 120.0), (None, "step_interval"));
        assert_eq!(thermal::next_quota(200, Some(&hot), Some(100.0), None, 130.0), (Some(100), "thermal_step_down"));
        assert_eq!(thermal::next_quota(100, Some(&hot), Some(130.0), None, 160.0), (None, "hold"));
        assert_eq!(thermal::next_quota(100, Some(&cool), Some(160.0), None, 190.0), (Some(200), "thermal_step_up"));
        assert_eq!(thermal::next_quota(200, None, Some(190.0), Some(100.0), 221.0), (Some(FULL_CPU_QUOTA), "telemetry_missing_restore"));
        assert_eq!(thermal::next_quota(200, None, Some(190.0), Some(150.0), 220.0), (None, "telemetry_missing"));
    }

    #[test]
    fn thermal_rfc3339_roundtrip_and_state_parse() {
        let ts = thermal::format_utc_rfc3339(1_798_761_600);
        assert_eq!(ts, "2027-01-01T00:00:00Z");
        let epoch = thermal::parse_rfc3339_epoch(&ts).expect("parse utc");
        assert!((epoch - 1_798_761_600.0).abs() < 1e-6);

        let raw = r#"{"esquema":"bb-estado-termico/2","estado":"sostenida","desde":"2027-01-01T00:00:00Z","zona_mas_caliente":"thermal_zone0","temp_c":90.5,"zonas_en_sostenida":["thermal_zone0"],"actualizado":"2027-01-01T00:00:10+00:00"}"#;
        let fresh = thermal::parse_thermal_state(raw, 1_798_761_620.0).expect("fresh state");
        assert_eq!(fresh.state, AlertState::Sustained);
        assert_eq!(fresh.zones_sustained, vec!["thermal_zone0"]);
        assert!(fresh.schema_valid);
        // Stale after 60s.
        assert!(thermal::parse_thermal_state(raw, 1_798_761_700.0).is_none());
    }

    #[test]
    fn thermal_predictive_slope_rules_and_switch_modes() {
        // Fewer than 4 points or constant timestamp returns None.
        assert_eq!(thermal::pendiente_c_min(&[(0.0, 50.0), (5.0, 51.0), (10.0, 52.0)]), None);
        assert_eq!(
            thermal::pendiente_c_min(&[(10.0, 50.0), (10.0, 51.0), (10.0, 52.0), (10.0, 53.0)]),
            None
        );

        // +6 C/min slope: 0.1 C/s. Starting at 93.0 -> after 35 s = 96.5? Let's use 92.5 + 0.1 * t.
        let rising: Vec<(f64, f64)> = (0..8)
            .map(|i| {
                let t = 1_000.0 + (i * 5) as f64;
                (t, 92.5 + (i * 5) as f64 * 0.1)
            })
            .collect();
        let pend = thermal::pendiente_c_min(&rising).expect("valid slope");
        assert!((pend - 6.0).abs() < 1e-6);

        let d_short = thermal::decide_predictive(&rising, Some(10.0));
        assert!(d_short.dispara);
        assert_eq!(d_short.regla, Some("prediccion>=tope"));
        assert_eq!(d_short.causa_probable, Some("cpu_o_soc (GPU casi ociosa)"));

        // High and rising without crossing 96 C in 30 s: 94.0 + 3.0 C/min -> 95.5 C.
        let high_rising: Vec<(f64, f64)> = (0..8)
            .map(|i| {
                let t = 1_000.0 + (i * 5) as f64;
                (t, 93.75 + (i * 5) as f64 * 0.05)
            })
            .collect();
        // last is 93.75 + 1.75 = 95.5, pred = 97.0 (hits tope). Shift start down:
        let _ = high_rising;
        let alta: Vec<(f64, f64)> = (0..8)
            .map(|i| {
                let t = 1_000.0 + (i * 5) as f64;
                (t, 92.25 + (i * 5) as f64 * 0.05)
            })
            .collect();
        let d_alta = thermal::decide_predictive(&alta, Some(40.0));
        assert!(d_alta.dispara);
        assert_eq!(d_alta.regla, Some("alta_y_subiendo"));
        assert_eq!(d_alta.causa_probable, Some("gpu"));

        // Slow 10-min heat accumulation (120 samples, +1.0 C/min ending at 86.0 C).
        let accum: Vec<(f64, f64)> = (0..thermal::PREDICTIVE_ACUM_VENTANA)
            .map(|i| {
                let t = 1_000.0 + (i * 5) as f64;
                let end = (thermal::PREDICTIVE_ACUM_VENTANA - 1) as f64;
                (t, 86.0 - (end - i as f64) * (5.0 / 60.0))
            })
            .collect();
        let d_accum = thermal::decide_accumulation(&accum);
        assert!(d_accum.dispara);
        assert_eq!(d_accum.regla, Some("acumulacion_de_calor"));
        assert!((d_accum.pendiente10_c_min.unwrap() - 1.0).abs() < 0.02);

        // Mode gating: off writes nothing, stale writes nothing, observar writes habria_actuado, actuar fails closed.
        let dir = temp_dir("predictive");
        let log_path = dir.join("interruptores/termico_predictivo.jsonl");
        let fresh_now = rising.last().unwrap().0 + 5.0;

        assert!(
            thermal::predictive_step(Mode::Off, &rising, Some(10.0), Some(2.5), fresh_now, &log_path)
                .is_none()
        );
        assert!(!log_path.exists());

        assert!(
            thermal::predictive_step(
                Mode::Observar,
                &rising,
                Some(10.0),
                Some(2.5),
                fresh_now + thermal::PREDICTIVE_FRESCURA_S + 10.0,
                &log_path
            )
            .is_none()
        );
        assert!(!log_path.exists());

        let obs = thermal::predictive_step(
            Mode::Observar,
            &rising,
            Some(10.0),
            Some(2.5),
            fresh_now,
            &log_path,
        )
        .expect("observar emits event");
        assert_eq!(obs["modo"], "observar");
        assert_eq!(obs["habria_actuado"], true);
        assert!(obs.get("accion").is_none());

        let act = thermal::predictive_step(
            Mode::Actuar,
            &rising,
            Some(10.0),
            Some(2.5),
            fresh_now,
            &log_path,
        )
        .expect("actuar emits fail-closed event");
        assert_eq!(act["modo"], "actuar");
        assert_eq!(act["habria_actuado"], true);
        assert!(
            act["accion"]
                .as_str()
                .unwrap_or("")
                .starts_with("UNSUPPORTED:")
        );

        let lines: Vec<String> = fs::read_to_string(&log_path)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(lines.len(), 2);

        // Dict form of `zonas` is also parsed cleanly.
        let (parsed, gpu_w) = thermal::parse_telemetry_series(
            r#"{"ts":"2027-01-01T00:00:00Z","gpu_power_w":12.5,"zonas":{"z0":{"temp_c":50.0},"z1":{"temp_c":88.2}}}"#,
            10,
        );
        assert_eq!(parsed.len(), 1);
        assert!((parsed[0].1 - 88.2).abs() < 1e-6);
        assert_eq!(gpu_w, Some(12.5));

        let _ = fs::remove_dir_all(&dir);
    }
}