//! `bb-ops`: consolidated Rust binary for Blackbox periodic utilities and daemons (Wave 3 Batch 1).

mod common;
mod distros;
mod dmem;
mod earlyoom;
mod energia;
mod estado_externo;
mod gpumem;
mod huella;
mod nvidia;
mod reloj;

use std::env;
use std::process::ExitCode;

fn usage() {
    eprintln!(
        "usage:
  bb-ops dmem-monitor
  bb-ops dmem-tope [--estado]
  bb-ops modulo-nvidia-registro [--escribe]
  bb-ops aviso-gpu-reset [--boot BOOT_ID]
  bb-ops gpumem-historial [--paso]
  bb-ops aviso-earlyoom
  bb-ops medidor-energia --paso
  bb-ops huella --paso
  bb-ops reloj --arranque
  bb-ops estado-externo --traer CONFIG [--destino PATH]
  bb-ops monitor-distros --paso"
    );
}

#[derive(Debug, PartialEq)]
enum Cmd<'a> {
    DmemMonitor,
    DmemTope(&'a [String]),
    ModuloNvidia(&'a [String]),
    AvisoGpuReset(&'a [String]),
    GpumemHistorial(&'a [String]),
    AvisoEarlyoom,
    MedidorEnergia(&'a [String]),
    Huella,
    Reloj,
    EstadoExterno(&'a str, Option<&'a str>),
    MonitorDistros,
}

/// Pure: `Err` is the exit code of a command line that must start nothing.
fn parse(args: &[String]) -> Result<Cmd<'_>, u8> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(2);
    };
    if sub == "-h" || rest.iter().any(|a| a == "-h" || a == "--help") || sub == "--help" {
        return Err(0);
    }
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    let value = |v: &str| !v.is_empty() && !v.starts_with('-');
    match (sub.as_str(), words.as_slice()) {
        ("dmem-monitor", []) => Ok(Cmd::DmemMonitor),
        ("dmem-tope", _) => Ok(Cmd::DmemTope(rest)),
        ("modulo-nvidia-registro", _) => Ok(Cmd::ModuloNvidia(rest)),
        ("aviso-gpu-reset", _) => Ok(Cmd::AvisoGpuReset(rest)),
        ("gpumem-historial", _) => Ok(Cmd::GpumemHistorial(rest)),
        ("aviso-earlyoom", []) => Ok(Cmd::AvisoEarlyoom),
        ("medidor-energia", _) => Ok(Cmd::MedidorEnergia(rest)),
        ("huella", ["--paso"]) => Ok(Cmd::Huella),
        ("reloj", ["--arranque"]) => Ok(Cmd::Reloj),
        ("estado-externo", ["--traer", config]) if value(config) => {
            Ok(Cmd::EstadoExterno(config, None))
        }
        ("estado-externo", ["--traer", config, "--destino", dest])
            if value(config) && value(dest) =>
        {
            Ok(Cmd::EstadoExterno(config, Some(dest)))
        }
        ("monitor-distros", ["--paso"]) => Ok(Cmd::MonitorDistros),
        _ => {
            eprintln!(
                "bb-ops: unknown subcommand or arguments: {}",
                args.join(" ")
            );
            Err(2)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = match parse(&args) {
        Ok(cmd) => cmd,
        Err(code) => {
            usage();
            return ExitCode::from(code);
        }
    };
    let rc = match cmd {
        Cmd::DmemMonitor => dmem::run_dmem_monitor(),
        Cmd::DmemTope(rest) => dmem::run_dmem_tope(rest),
        Cmd::ModuloNvidia(rest) => nvidia::run_modulo_nvidia_registro(rest),
        Cmd::AvisoGpuReset(rest) => nvidia::run_aviso_gpu_reset(rest),
        Cmd::GpumemHistorial(rest) => gpumem::run_gpumem_historial(rest),
        Cmd::AvisoEarlyoom => earlyoom::run_aviso_earlyoom(),
        Cmd::MedidorEnergia(rest) => energia::run_medidor_energia(rest),
        Cmd::Huella => huella::run_huella_paso(),
        Cmd::Reloj => reloj::run_reloj_arranque(),
        Cmd::EstadoExterno(config, dest) => estado_externo::run_estado_externo(config, dest),
        Cmd::MonitorDistros => distros::run_monitor_distros_paso(),
    };
    ExitCode::from(rc as u8)
}

#[cfg(test)]
mod tests {
    use super::{Cmd, common, dmem, earlyoom, energia, gpumem, nvidia, parse};
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "bb-ops-test-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dmem_monitor_and_tope_logic() {
        let ok = dmem::DmemState {
            kernel: "6.17.0-1032-nvidia".to_string(),
            driver_stock: Some("580.95.05".to_string()),
            parche_version: Some("580.95.05".to_string()),
            parche_vermagic: Some("6.17.0-1032-nvidia SMP".to_string()),
            parche_srcversion: Some("AAA".to_string()),
            cargado_srcversion: Some("AAA".to_string()),
            dmem_con_region: Some(true),
        };
        let f_ok = dmem::evaluate_dmem_monitor(&ok);
        assert_eq!(f_ok[0].codigo, "vigente");

        let mut bad = ok;
        bad.parche_vermagic = Some("6.17.0-1000-nvidia SMP".to_string());
        bad.driver_stock = Some("580.99.00".to_string());
        let f_bad = dmem::evaluate_dmem_monitor(&bad);
        assert_eq!(f_bad.len(), 2);
        assert_eq!(f_bad[0].codigo, "kernel_nuevo");
        assert_eq!(f_bad[1].codigo, "driver_nuevo");

        assert_eq!(dmem::parse_region("nv0 60000000000\n"), Some(("nv0".to_string(), 60_000_000_000)));
        assert_eq!(dmem::parse_region("nv0 1\nnv1 2\n"), None);
        assert_eq!(dmem::parse_consumo("nv0 1234\n", "nv0"), Some(1234));
        assert_eq!(dmem::parse_consumo("nv0 max\n", "nv0"), None);

        let (fits, reasons) = dmem::evaluate_dmem_tope(
            Some(50 * dmem::GIB),
            Some(35 * dmem::GIB),
            Some(4 * dmem::GIB),
        );
        assert!(fits && reasons.is_empty());

        let (fits_no, reasons_no) = dmem::evaluate_dmem_tope(
            Some(50 * dmem::GIB),
            Some(41 * dmem::GIB),
            Some(4 * dmem::GIB),
        );
        assert!(!fits_no && !reasons_no.is_empty());
        assert_eq!(dmem::memory_max_warnings(Some("max"), Some("1024")).len(), 1);
    }

    #[test]
    fn gpu_reset_journal_parser_and_nvidia_fields() {
        let clean = nvidia::parse_gpu_boot_facts(&["[    1.234] kernel booted ok"]);
        assert!(!clean.detectado);
        assert!(!clean.gsp_timeout);
        assert!(!clean.xid154);

        let dirty = nvidia::parse_gpu_boot_facts(&[
            "[   24.512] NVRM: _issueRpcAndWait: rpcRecvPoll timedout",
            "[   38.001] NVRM: Xid (PCI:000f:01:00): 154, GPU recovery action changed",
            "[   38.100] Assertion failed: (status == NV_OK) || (status == NV_ERR_GPU_IN_FULLCHIP_RESET)",
            "[   38.200] Check failed: Reset required [NV_ERR_RESET_REQUIRED]",
        ]);
        assert!(dirty.detectado);
        assert!(dirty.gsp_timeout);
        assert!((dirty.gsp_timeout_monotonic_s.unwrap() - 24.512).abs() < 1e-6);
        assert!(dirty.xid154);
        assert_eq!(dirty.gpu_fullchip_reset_asserts, 1);
        assert_eq!(dirty.gpu_reset_required_checks, 1);

        // Xid 1540 must not match 154.
        let non_match = nvidia::parse_gpu_boot_facts(&["[   10.0] NVRM: Xid (PCI:0:1:0): 1540, other"]);
        assert!(!non_match.xid154);
        assert!(!non_match.detectado);
    }

    #[test]
    fn gpumem_report_and_history_dedup() {
        let dir = temp_dir("gpumem");
        let scope = dir.join("system.slice/docker-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.scope");
        fs::create_dir_all(&scope).unwrap();
        let gib10 = 10u64 << 30;
        let gib50 = 50u64 << 30;
        fs::write(dir.join("dmem.capacity"), format!("nv0 {gib50}\n")).unwrap();
        fs::write(dir.join("dmem.current"), format!("nv0 {gib10}\n")).unwrap();
        fs::write(dir.join("system.slice/dmem.current"), format!("nv0 {gib10}\n")).unwrap();
        fs::write(scope.join("dmem.current"), format!("nv0 {gib10}\n")).unwrap();

        let mut docker = BTreeMap::new();
        docker.insert(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            "llmlocal".to_string(),
        );
        let rep = gpumem::gpumem_report(&dir, &docker);
        assert_eq!(rep["estado"], "OK");
        assert_eq!(rep["hojas"][0]["quien"], "contenedor llmlocal");

        let t0 = 1_798_761_600.0;
        let r1 = gpumem::decide_history_row(None, &rep, t0, "boot-1").expect("first row");
        assert_eq!(r1["pico_por_quien"]["contenedor llmlocal"], 10.0);
        // Same report within 10 min is deduplicated.
        assert!(gpumem::decide_history_row(Some(&r1), &rep, t0 + 60.0, "boot-1").is_none());
        // After 10 min heartbeat emits a row.
        assert!(gpumem::decide_history_row(Some(&r1), &rep, t0 + 601.0, "boot-1").is_some());
        // Leaf disappearing emits `termino`.
        let empty = json!({"estado": "OK", "cobrado_total_gib": 0.0, "hojas": []});
        let r_end = gpumem::decide_history_row(Some(&r1), &empty, t0 + 10.0, "boot-1").unwrap();
        assert_eq!(r_end["termino"][0]["quien"], "contenedor llmlocal");
        assert_eq!(r_end["termino"][0]["pico_gib"], 10.0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn earlyoom_burst_grouping_and_formatting() {
        let mut b = earlyoom::Burst::new(20.0);
        b.feed("mem avail: 15000 of 120000 MiB (12.5%)", 1.0); // ignored before kill
        b.feed(
            r#"sending SIGTERM to process 1234 uid 1000 "chrome": badness 800, VmRSS 2000 MiB"#,
            10.0,
        );
        b.feed("mem avail: 8000 of 120000 MiB ( 6.7%)", 11.0);
        b.feed(
            r#"sending SIGKILL to process 1235 uid 1000 "chrome": badness 850, VmRSS 1900 MiB"#,
            12.0,
        );
        assert!(!b.is_ready(31.0));
        assert!(b.is_ready(32.0));
        let summary = b.flush();
        assert_eq!(summary.signals, 2);
        assert_eq!(summary.sigkill, 1);
        assert_eq!(summary.min_pct, Some(6.7));
        let msg = earlyoom::format_burst_message(&summary, &[("llmlocal".to_string(), 35.2, "systemd".to_string())]);
        assert!(msg.contains("chromex2"));
        assert!(msg.contains("6.7 %"));
        assert!(msg.contains("llmlocal 35.2 GiB"));
    }

    #[test]
    fn medidor_energia_parses_shelly_and_tasmota() {
        let sh = energia::parse_meter_payload(
            "shelly",
            r#"{"voltage":127.4,"apower":54.8,"current":0.445}"#,
        );
        assert_eq!(sh["ok"], true);
        assert_eq!(sh["voltaje_v"], 127.4);
        assert_eq!(sh["potencia_w"], 54.8);

        let ta = energia::parse_meter_payload(
            "tasmota",
            r#"{"StatusSNS":{"ENERGY":{"Voltage":120,"Power":42,"Current":0.35}}}"#,
        );
        assert_eq!(ta["ok"], true);
        assert_eq!(ta["potencia_w"], 42.0);

        let bad = energia::parse_meter_payload("shelly", r#"{"voltage":127.0}"#);
        assert_eq!(bad["ok"], false);
        assert_eq!(common::parse_switch_mode(r#"{"modos":{"medidor_energia":"observar"}}"#, "medidor_energia"), common::Mode::Observar);
    }

    #[test]
    fn help_and_unknown_arguments_start_nothing() {
        let args = |line: &str| {
            line.split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        for (line, code) in [
            ("", 2),
            ("--help", 0),
            ("aviso-earlyoom --help", 0),
            ("dmem-monitor -h", 0),
            ("aviso-earlyoom now", 2),
            ("dmem-monitor --once", 2),
            ("huella", 2),
            ("huella --paso extra", 2),
            ("huella --help", 0),
            ("reloj --prueba", 2),
            ("reloj --arranque --help", 0),
            ("monitor-distros --forzar", 2),
            ("estado-externo --traer", 2),
            ("estado-externo --traer --destino", 2),
            ("estado-externo --traer a.json --destino", 2),
        ] {
            assert_eq!(parse(&args(line)), Err(code), "{line}");
        }
        assert_eq!(parse(&args("huella --paso")), Ok(Cmd::Huella));
        assert_eq!(parse(&args("reloj --arranque")), Ok(Cmd::Reloj));
        assert_eq!(
            parse(&args("monitor-distros --paso")),
            Ok(Cmd::MonitorDistros)
        );
        let full = args("estado-externo --traer a.json --destino /x/y.json");
        let expected = Cmd::EstadoExterno("a.json", Some("/x/y.json"));
        assert_eq!(parse(&full), Ok(expected));
    }
}
