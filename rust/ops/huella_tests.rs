//! Contract taken from `tests/test_huella_host.py`.

use super::*;
use crate::common::test_dir;
use std::cell::{Cell, RefCell};

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Answers the first entry whose key appears in the joined argv; the rest cannot run.
fn fake<'a>(
    outputs: &'a [(&'a str, i32, &'a str)],
) -> impl Fn(&[&str], f64) -> Option<Output> + 'a {
    move |argv, _| {
        let joined = argv.join(" ");
        outputs
            .iter()
            .find(|(key, _, _)| joined.contains(key))
            .map(|(_, code, out)| Output {
                code: *code,
                stdout: out.to_string(),
            })
    }
}

fn with_probe<T>(root: &Path, run: &Runner<'_>, body: impl FnOnce(&Probe<'_>) -> T) -> T {
    let clock = || 0.0;
    body(&Probe {
        root,
        release: "6.17.0-1032-nvidia".to_string(),
        display: true,
        run,
        clock: &clock,
    })
}

fn has_nc(value: &Value) -> bool {
    is_nc(value)
}

#[test]
fn every_probe_reports_without_inventing_and_serial_never_enters() {
    let root = test_dir("huella-empty");
    let none = fake(&[]);
    let all = with_probe(&root, &none, |p| p.collect());
    assert_eq!(all.len(), 18);
    assert!(has_nc(&all["os_release"]));
    assert!(has_nc(&all["gpu"]["smi"]));

    write(
        &root,
        "etc/os-release",
        "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.3 LTS\"\n",
    );
    write(
        &root,
        "etc/dgx-release",
        "DGX_OTA_VERSION=7.2\nDGX_SERIAL_NUMBER=SN-PRIVATE\nDGX_HOSTNAME=host-private\nDGX_UUID=uuid-private\n",
    );
    write(
        &root,
        "proc/driver/nvidia/version",
        "NVRM version: Module  580.1  Release Build  (user-private@host-private)  Mon\nGCC x\n",
    );
    assert_eq!(
        with_probe(&root, &none, |p| p.driver_nvidia()),
        json!("NVRM version: Module 580.1 Release Build Mon")
    );
    let os = with_probe(&root, &none, |p| p.os_release());
    assert_eq!(
        os,
        json!({"pretty_name": "Ubuntu 24.04.3 LTS", "dgx_release": "DGX_OTA_VERSION=7.2"})
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn hardware_trees_keep_the_python_shapes() {
    let root = test_dir("huella-hw");
    write(
        &root,
        "sys/class/infiniband/rocep1s0f0/fw_ver",
        "28.45.1200\n",
    );
    write(&root, "sys/class/infiniband/rocep1s0f1/fw_ver", "\n");
    fs::create_dir_all(root.join("sys/class/net/enP7s7/device")).unwrap();
    std::os::unix::fs::symlink(
        "../../../../bus/pci/drivers/r8127",
        root.join("sys/class/net/enP7s7/device/driver"),
    )
    .unwrap();
    write(&root, "sys/bus/usb/devices/2-1/speed", "480\n");
    write(&root, "sys/bus/usb/devices/2-1/product", "SSD\n");
    write(
        &root,
        "etc/apt/sources.list",
        "deb http://ports.ubuntu.com/ubuntu-ports noble main\n",
    );
    write(
        &root,
        "etc/apt/sources.list.d/b.list",
        "# deb http://archive.ubuntu.com/ubuntu x\n",
    );
    write(&root, "sys/class/watchdog/watchdog0/identity", "SBSA\n");
    write(&root, "dev/watchdog0", "");
    for (dev, class) in [
        ("0000:01:00.0", "0x030200\n"),
        ("0000:00:00.0", "0x060400\n"),
    ] {
        write(
            &root,
            &format!("sys/bus/pci/devices/{dev}/vendor"),
            "0x10de\n",
        );
        write(&root, &format!("sys/bus/pci/devices/{dev}/class"), class);
    }
    write(&root, "sys/fs/pstore/dmesg-1", "");
    write(
        &root,
        "sys/devices/platform/MTKP0001:00/pcie_hotplug/hotplug_enabled",
        "1\n",
    );
    let outputs = [
        ("dgx-spark-ota-update-meta", 0, "1.2"),
        ("nvidia-spark-ota-check", 1, ""),
        ("clocks.max.sm", 0, "2411\n"),
        ("nvidia-smi", 0, "GB10, 580.95, 97.1"),
    ];
    let run = fake(&outputs);
    let all = with_probe(&root, &run, |p| p.collect());
    assert_eq!(all["ota"]["dgx-spark-ota-update-meta"], "1.2");
    assert!(has_nc(&all["ota"]["nvidia-spark-ota-check"]));
    assert_eq!(all["firmware_cx7"]["rocep1s0f0"]["fw_ver"], "28.45.1200");
    assert!(has_nc(&all["firmware_cx7"]["rocep1s0f1"]["fw_ver"]));
    assert_eq!(all["driver_red"], json!({"enP7s7": "r8127"}));
    assert_eq!(
        all["usb"]["2-1"],
        json!({"speed_mbps": "480", "product": "SSD"})
    );
    assert_eq!(
        all["apt"],
        json!({"archive": false, "ports": true, "mezcla_archive_y_ports": false})
    );
    assert_eq!(all["watchdog"]["dev"], json!(["watchdog0"]));
    fs::create_dir(root.join("etc/apt/sources.list.d/c.list")).unwrap();
    assert!(has_nc(&with_probe(&root, &run, |p| p.apt())));
    assert!(has_nc(&all["watchdog"]["sysfs"]["watchdog0"]["state"]));
    assert_eq!(all["gpu"]["pci_nvidia"], json!(["0000:01:00.0"]));
    assert_eq!(all["pstore"]["sys/fs/pstore"], 1);
    assert!(has_nc(&all["pstore"]["var/lib/systemd/pstore"]));
    assert_eq!(all["clock_lock"], "2411");
    assert_eq!(
        all["cx7_hotplug"],
        json!({"marcador": false, "hotplug_enabled": "1"})
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn gsp_verdict_has_three_states() {
    let root = test_dir("huella-gsp");
    write(&root, "sys/bus/pci/devices/0000:01:00.0/vendor", "0x10de\n");
    write(
        &root,
        "sys/bus/pci/devices/0000:01:00.0/class",
        "0x030000\n",
    );
    let verdict = |outputs: &[(&str, i32, &str)]| {
        let run = fake(outputs);
        with_probe(&root, &run, |p| p.gpu_gsp())
    };
    let smi = ("nvidia-smi", 0, "NVIDIA GB10, 580.178.04");
    let clean = verdict(&[
        smi,
        (
            "journalctl",
            0,
            "oct 12 host kernel: NVRM: loaded\noct 12 host kernel: nvidia: GSP firmware ok",
        ),
    ]);
    assert_eq!(clean["veredicto"], "disponible");
    assert_eq!(
        clean["kernel_gsp"],
        json!({"lineas": 1, "errores": 0, "ultima": ["gsp"]})
    );
    for line in [
        "NVRM: GSP RPC timeout",
        "NVRM: rpc failed",
        "nvidia: GSP init error",
    ] {
        let text = format!("oct 12 host kernel: {line}");
        let bad = verdict(&[smi, ("journalctl", 0, &text)]);
        assert_eq!(bad["veredicto"], "PCI_SIN_GSP", "{line}");
        assert_eq!(bad["kernel_gsp"]["errores"], 1, "{line}");
    }
    assert_eq!(
        verdict(&[("nvidia-smi", 9, "")])["veredicto"],
        "PCI_SIN_GSP"
    );
    assert_eq!(
        verdict(&[smi, ("journalctl", 1, "")])["veredicto"],
        "INDETERMINADO"
    );
    // No positive verdict without a recognizable GPU and kernel lines.
    let fine = "oct 12 host kernel: NVRM: loaded";
    for (row, journal) in [
        ("partial", fine),
        ("NVIDIA GB10, [N/A]", fine),
        ("Unable to determine the device handle, Unknown Error", fine),
        ("NVIDIA GB10, 580.178.04", ""),
        ("NVIDIA GB10, 580.178.04", "-- No entries --"),
    ] {
        let got = verdict(&[("nvidia-smi", 0, row), ("journalctl", 0, journal)]);
        assert_eq!(got["veredicto"], "INDETERMINADO", "{row} / {journal}");
    }
    let named = verdict(&[
        smi,
        (
            "journalctl",
            0,
            "oct 12 host-private custom: GSP sample\noct 12 host-private kernel: nvidia-host-private: GSP uuid-private error",
        ),
    ]);
    assert_eq!(
        named["kernel_gsp"],
        json!({"lineas": 1, "errores": 1, "ultima": ["gsp", "error"]})
    );
    assert!(!named.to_string().contains("private"), "{named}");
    fs::remove_file(root.join("sys/bus/pci/devices/0000:01:00.0/class")).unwrap();
    assert_eq!(
        verdict(&[smi, ("journalctl", 0, "")])["veredicto"],
        "INDETERMINADO"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn drm_declarations_and_foreign_override() {
    let root = test_dir("huella-drm");
    let none = fake(&[]);
    write(
        &root,
        "etc/modprobe.d/nvidia-graphics-drivers-kms.conf",
        "options nvidia_drm modeset=1\n",
    );
    write(
        &root,
        "etc/modprobe.d/zz-nvidia-drm-override.conf",
        "options nvidia-drm modeset=0\n",
    );
    let packaged = with_probe(&root, &none, |p| p.drm_modeset());
    assert_eq!(packaged["modeset"]["efectivo"], "0");
    assert_eq!(packaged["modeset"]["fuente"], "zz-nvidia-drm-override.conf");
    assert_eq!(packaged["override_no_soportado"], false);
    assert_eq!(
        packaged["fbdev"],
        json!({"efectivo": null, "fuente": null, "declaraciones": []})
    );

    write(
        &root,
        "etc/modprobe.d/50-mine.conf",
        "# c\noptions nvidia-drm modeset=1 fbdev=1\n",
    );
    write(
        &root,
        "usr/lib/modprobe.d/50-mine.conf",
        "options nvidia-drm modeset=0\n",
    );
    write(&root, "proc/cmdline", "ro nvidia_drm.modeset=1 quiet\n");
    let mine = with_probe(&root, &none, |p| p.drm_modeset());
    assert_eq!(mine["override_no_soportado"], true);
    assert_eq!(mine["modeset"]["fuente"], "/proc/cmdline");
    assert_eq!(
        mine["modeset"]["declaraciones"].as_array().unwrap().len(),
        4
    );
    assert_eq!(mine["fbdev"]["efectivo"], "1");
    let _ = fs::remove_dir_all(root);
}

fn kernel(root: &Path, version: &str, initrd: Option<&str>, modules: bool) {
    write(root, &format!("lib/modules/{version}/modules.dep"), "");
    if modules {
        write(
            root,
            &format!("lib/modules/{version}/kernel/nvidia-580-open/nvidia.ko"),
            "m",
        );
    }
    if let Some(text) = initrd {
        write(root, &format!("boot/initrd.img-{version}"), text);
    }
    write(root, &format!("boot/vmlinuz-{version}"), "k");
}

#[test]
fn ready_to_reboot_blocks_on_initrd_modules_dpkg_and_follows_grub() {
    let root = test_dir("huella-boot");
    let none = fake(&[]);
    let boot = |run: &Runner<'_>| with_probe(&root, run, |p| p.boot_after_update());
    assert!(has_nc(&boot(&none)));
    kernel(&root, "6.17.0-1032-nvidia", Some("x"), true);
    kernel(&root, "7.0.0-1019-nvidia", Some("x"), true);
    write(
        &root,
        "sys/firmware/efi/efivars/SecureBoot-8be4",
        "\x06\x00\x00\x00\x01",
    );
    let unread = boot(&none);
    assert!(has_nc(&unread["dpkg_consistente"]) && has_nc(&unread["listo_para_reiniciar"]));
    let clean = fake(&[("dpkg --audit", 0, "")]);
    let ok = boot(&clean);
    assert_eq!(ok["kernel_nuevo"], "7.0.0-1019-nvidia");
    assert_eq!(ok["secure_boot"], true);
    assert_eq!(ok["listo_para_reiniciar"], true);
    assert_eq!(
        ok["kernels"]["6.17.0-1032-nvidia"],
        json!({"initrd": true, "modulos_nvidia": true, "dkms_sin_firmar": false, "kernel_en_uso": true})
    );
    let half = fake(&[("dpkg --audit", 0, "half configured:\n nvidia-dkms")]);
    assert_eq!(boot(&half)["listo_para_reiniciar"], false);
    assert_eq!(ok["dpkg_consistente"], true);

    let image = root.join("boot/vmlinuz-7.0.0-1019-nvidia");
    fs::remove_file(&image).unwrap();
    assert_eq!(boot(&clean)["listo_para_reiniciar"], false);
    fs::write(&image, "k").unwrap();

    // An initrd or a module that is not a regular file is no evidence.
    let initrd = root.join("boot/initrd.img-7.0.0-1019-nvidia");
    fs::remove_file(&initrd).unwrap();
    write(&root, "boot/initrd.img-7.0.0-1019-nvidia/x", "x");
    assert_eq!(boot(&clean)["listo_para_reiniciar"], false);
    fs::remove_dir_all(&initrd).unwrap();
    fs::write(&initrd, "x").unwrap();
    let ko = root.join("lib/modules/7.0.0-1019-nvidia/kernel/nvidia-580-open/nvidia.ko");
    fs::remove_file(&ko).unwrap();
    std::os::unix::fs::symlink("/nonexistent-bb", &ko).unwrap();
    assert_eq!(boot(&clean)["listo_para_reiniciar"], false);
    fs::remove_file(&ko).unwrap();
    fs::write(&ko, "m").unwrap();
    // A Secure Boot byte that is neither 0 nor 1 is not "off".
    let efivar = "sys/firmware/efi/efivars/SecureBoot-8be4";
    write(&root, efivar, "\x06\x00\x00\x00\x07");
    assert!(has_nc(&boot(&clean)["secure_boot"]));
    write(&root, efivar, "\x06\x00\x00\x00\x01");

    // The highest kernel is broken, but GRUB boots the pinned one.
    fs::remove_file(root.join("boot/initrd.img-7.0.0-1019-nvidia")).unwrap();
    assert_eq!(boot(&clean)["listo_para_reiniciar"], false);
    write(
        &root,
        "etc/default/grub",
        "GRUB_TIMEOUT=5\nGRUB_DEFAULT=\"Advanced>DGX OS, with Linux 6.17.0-1032-nvidia\"\n",
    );
    let pinned = boot(&clean);
    assert_eq!(pinned["kernel_grub"], "6.17.0-1032-nvidia");
    assert_eq!(pinned["kernel_nuevo"], "6.17.0-1032-nvidia");
    assert_eq!(pinned["listo_para_reiniciar"], true);
    write(&root, "etc/default/grub", "GRUB_DEFAULT=0\n");
    assert_eq!(boot(&none)["kernel_grub"], Value::Null);

    write(&root, "boot/initrd.img-7.0.0-1019-nvidia", "x");
    fs::remove_file(root.join("lib/modules/7.0.0-1019-nvidia/kernel/nvidia-580-open/nvidia.ko"))
        .unwrap();
    assert_eq!(boot(&clean)["listo_para_reiniciar"], false);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn unsigned_dkms_module_under_secure_boot_blocks() {
    let root = test_dir("huella-dkms");
    let version = "7.0.0-1019-nvidia";
    kernel(&root, version, Some("x"), true);
    write(&root, "usr/sbin/dkms", "");
    write(
        &root,
        "sys/firmware/efi/efivars/SecureBoot-a",
        "\x06\x00\x00\x00\x01",
    );
    let status = format!("nvidia/580, {version}, aarch64: installed\n");
    let outputs = [("dkms status", 0, status.as_str()), ("dpkg --audit", 0, "")];
    let run = fake(&outputs);
    let ko = format!("lib/modules/{version}/updates/nvidia.ko");
    let boot = || with_probe(&root, &run, |p| p.boot_after_update());
    write(&root, &ko, "unsigned");
    assert_eq!(boot()["kernels"][version]["dkms_sin_firmar"], true);
    assert_eq!(boot()["listo_para_reiniciar"], false);
    write(&root, &ko, "mod\n~Module signature appended~\n");
    assert_eq!(boot()["listo_para_reiniciar"], true);
    write(&root, &format!("{ko}.zst"), "z");
    assert!(has_nc(&boot()["listo_para_reiniciar"]));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn staff_recommendations_are_never_true_by_default() {
    let root = test_dir("huella-rec");
    let dpms = fake(&[("xset q", 0, "  DPMS is Disabled\n")]);
    let meets = |run: &Runner<'_>| {
        let all = with_probe(&root, run, |p| p.collect());
        let rec = &all["recomendaciones_personal"];
        [
            "iommu_passthrough",
            "overcommit",
            "sbsa_gwdt_action",
            "dpms",
        ]
        .map(|k| rec[k]["cumple"].clone())
    };
    let none = fake(&[]);
    assert_eq!(
        meets(&none),
        [Value::Null, Value::Null, Value::Null, Value::Null]
    );
    write(&root, "proc/cmdline", "ro iommu.passthrough=1 quiet");
    write(&root, "proc/sys/vm/overcommit_memory", "2\n");
    write(&root, "proc/sys/vm/overcommit_ratio", "90\n");
    write(
        &root,
        "etc/modprobe.d/x.conf",
        "options sbsa_gwdt action=1\n",
    );
    assert_eq!(
        meets(&dpms),
        [json!(true), json!(true), json!(true), json!(true)]
    );
    write(&root, "proc/sys/vm/overcommit_ratio", "50\n");
    write(&root, "sys/module/sbsa_gwdt/parameters/action", "0\n");
    assert_eq!(meets(&dpms)[1..3], [json!(false), json!(false)]);
    let _ = fs::remove_dir_all(root);
}

fn session_props(class: &str, remote: &str, seat: &str) -> String {
    format!("Active=yes\nRemote={remote}\nType=wayland\nClass={class}\nSeat={seat}\nDisplay=:0\n")
}

fn session(target: &str, gdm: (i32, &str), listing: &str, detail: &str) -> Value {
    let outputs = [
        ("get-default", 0, target),
        ("is-active", gdm.0, gdm.1),
        ("list-sessions", 0, listing),
        ("show-session", 0, detail),
    ];
    let run = fake(&outputs);
    with_probe(Path::new("/nonexistent"), &run, |p| {
        p.graphical_session(52.0)
    })
}

#[test]
fn graphical_session_states_and_ambiguity() {
    let row = "c21 1000 synthetic seat0 tty2 active no\n";
    let local = session(
        "graphical.target",
        (0, "active"),
        row,
        &session_props("user", "no", "seat0"),
    );
    assert_eq!(local["estado"], "sesion_grafica_local_observada");
    assert!(!local.to_string().contains("synthetic") && !local.to_string().contains("c21"));
    let greeter = session(
        "graphical.target",
        (0, "active"),
        row,
        &session_props("greeter", "no", "seat0"),
    );
    assert_eq!(greeter["estado"], "gdm_activo_sin_sesion_grafica_local");
    assert_eq!(greeter["greeters"], 1);
    let headless = session("multi-user.target", (3, "inactive"), "", "");
    assert_eq!(
        headless,
        json!({"estado": "headless_declarado", "target": "multi-user.target", "gdm": "inactive",
               "sesiones_graficas_locales": 0, "greeters": 0})
    );
    let ambiguous = [
        session("rescue.target", (3, "inactive"), "", ""),
        session("graphical.target", (3, "inactive"), "", ""),
        session("multi-user.target", (4, "unknown"), "", ""),
        session("multi-user.target", (0, "inactive"), "", ""),
        session("multi-user.target", (3, "inactive"), "1 x\n", ""),
        // A valid detail: only the id check stands between this row and `loginctl show-session --all`.
        session(
            "graphical.target",
            (0, "active"),
            "--all 1000 u seat0 tty2\n",
            &session_props("user", "no", "seat0"),
        ),
        session(
            "graphical.target",
            (0, "active"),
            row,
            "Active=yes\nActive=no\n",
        ),
        session(
            "multi-user.target",
            (3, "inactive"),
            &format!("1 {}", "x".repeat(17000)),
            "",
        ),
    ];
    for value in ambiguous {
        assert!(has_nc(&value), "{value}");
    }
}

#[test]
fn graphical_session_respects_both_budgets() {
    let rows: String = (1..11)
        .map(|i| format!("{i} 1000 u seat0 tty2\n"))
        .collect();
    let detail = session_props("user", "no", "seat0");
    let now = Cell::new(0.0);
    let calls = RefCell::new(Vec::new());
    let run = |argv: &[&str], timeout: f64| {
        calls.borrow_mut().push(timeout);
        now.set(now.get() + 4.0);
        let joined = argv.join(" ");
        let (code, out) = if joined.contains("get-default") {
            (0, "graphical.target".to_string())
        } else if joined.contains("is-active") {
            (0, "active".to_string())
        } else if joined.contains("list-sessions") {
            (0, rows.clone())
        } else {
            (0, detail.clone())
        };
        Some(Output { code, stdout: out })
    };
    let clock = || now.get();
    let probe = Probe {
        root: Path::new("/nonexistent"),
        release: String::new(),
        display: false,
        run: &run,
        clock: &clock,
    };
    let spent = probe.graphical_session(52.0);
    assert!(spent.as_str().unwrap().contains("presupuesto"), "{spent}");
    assert_eq!(calls.borrow().len(), 12);

    // With 1 s left of the collection budget, the one query that starts gets 1 s.
    now.set(0.0);
    calls.borrow_mut().clear();
    assert!(has_nc(&probe.graphical_session(1.0)));
    assert_eq!(*calls.borrow(), vec![1.0]);
}

#[test]
fn differences_label_lost_and_recovered_readings() {
    let map = |v: Value| v.as_object().unwrap().clone();
    let lost = differences(
        &map(json!({"x": "1"})),
        &map(json!({"x": "NOT_COLLECTED: z"})),
    );
    assert_eq!(lost[0]["etiqueta"], "perdida_de_lectura");
    let back = differences(&map(json!({})), &map(json!({"x": "1"})));
    assert_eq!(back[0]["etiqueta"], "lectura_recuperada");
    let both = differences(
        &map(json!({"x": "NOT_COLLECTED: a"})),
        &map(json!({"x": "NOT_COLLECTED: b"})),
    );
    assert!(both[0].get("etiqueta").is_none());
    assert!(differences(&map(json!({"x": 1})), &map(json!({"x": 1}))).is_empty());
}

#[test]
fn step_records_first_and_changes_only_and_off_touches_nothing() {
    let dir = test_dir("huella-step");
    let (state, log) = (dir.join("huella_host.json"), dir.join("log"));
    let value = Cell::new(1);
    let collect = || json!({"a": value.get()}).as_object().unwrap().clone();
    let run = |mode| step(mode, &collect, &state, Some(&log)).unwrap();
    assert!(
        step(
            Mode::Off,
            &|| panic!("off must not read"),
            &state,
            Some(&log)
        )
        .unwrap()
        .is_none()
    );
    assert!(!state.exists() && !log.exists());

    let first = run(Mode::Observar).unwrap();
    assert_eq!(
        (&first["primera"], &first["habria_actuado"]),
        (&json!(true), &json!(false))
    );
    assert!(run(Mode::Observar).is_none());
    value.set(2);
    let changed = run(Mode::Observar).unwrap();
    assert_eq!(changed["habria_actuado"], true);
    assert_eq!(
        changed["diferencias"],
        json!([{"sonda": "a", "antes": 1, "despues": 2}])
    );
    assert!(changed.get("accion").is_none());
    assert_eq!(fs::read_to_string(&state).unwrap(), "{\n \"a\": 2\n}");
    assert_eq!(
        fs::read_to_string(log.join("huella_host.jsonl"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    value.set(3);
    let act = run(Mode::Actuar).unwrap();
    assert!(act["accion"].as_str().unwrap().starts_with("UNSUPPORTED"));
    let rows = || fs::read_to_string(log.join("huella_host.jsonl")).unwrap();
    let before = rows();
    for broken in ["{broken", "[1]", r#"{"a":1,"ultima_valida":7}"#] {
        fs::write(&state, broken).unwrap();
        let unread = || panic!("nothing is collected over an unusable state");
        let got = step(Mode::Observar, &unread, &state, Some(&log));
        assert!(got.is_err(), "{broken}");
        assert_eq!(fs::read_to_string(&state).unwrap(), broken);
    }
    assert_eq!(rows(), before);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn the_last_read_value_survives_a_failed_reading() {
    let dir = test_dir("huella-last");
    let (state, log) = (dir.join("huella_host.json"), dir.join("log"));
    let sample = RefCell::new(json!({"kernel": "known", "gpu": {"smi": "GB10", "pci": ["a"]}}));
    let collect = || sample.borrow().as_object().unwrap().clone();
    let run = || step(Mode::Observar, &collect, &state, Some(&log)).unwrap();
    let saved = || -> Value { serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap() };
    run();
    assert!(saved().get("ultima_valida").is_none());

    let unread = "NOT_COLLECTED: unavailable";
    *sample.borrow_mut() = json!({"kernel": unread, "gpu": {"smi": unread, "pci": ["b"]}});
    let lost = run().unwrap();
    assert_eq!(lost["diferencias"][1]["etiqueta"], "perdida_de_lectura");
    // The probe keys say what was read now; the memory says what was read last.
    assert_eq!(saved()["kernel"], unread);
    let memory = json!({"kernel": "known", "gpu": {"smi": "GB10", "pci": ["b"]}});
    assert_eq!(saved()["ultima_valida"], memory);
    assert!(run().is_none());
    assert_eq!(saved()["ultima_valida"], memory);

    *sample.borrow_mut() = json!({"kernel": "newer", "gpu": {"smi": "GB10", "pci": ["b"]}});
    let back = run().unwrap();
    assert_eq!(back["diferencias"][1]["etiqueta"], "lectura_recuperada");
    assert_eq!(back["diferencias"][1]["ultima_valida"], "known");
    assert!(saved().get("ultima_valida").is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn free_text_from_an_earlier_pass_never_reaches_the_log() {
    let dir = test_dir("huella-scrub");
    let (state, log) = (dir.join("huella_host.json"), dir.join("log"));
    let old = json!({
        "driver_nvidia": "NVRM  580.1  (user-private@host-private)  Mon",
        "os_release": {"dgx_release": "DGX_OTA_VERSION=7.2\nDGX_HOSTNAME=host-private"},
        "gpu_gsp": {"kernel_gsp": {"ultima": "oct 12 host-private custom: GSP uuid-private"}},
        "kernel": "a"});
    fs::write(&state, old.to_string()).unwrap();
    let collect = || {
        json!({"driver_nvidia": "NVRM 580.1 Mon", "os_release": {"dgx_release": "DGX_OTA_VERSION=7.3"},
               "gpu_gsp": {"kernel_gsp": {"ultima": ["gsp"]}}, "kernel": "b"})
        .as_object()
        .unwrap()
        .clone()
    };
    let event = step(Mode::Observar, &collect, &state, Some(&log))
        .unwrap()
        .unwrap();
    assert_eq!(event["diferencias"].as_array().unwrap().len(), 2);
    let written = fs::read_to_string(log.join("huella_host.jsonl")).unwrap()
        + &fs::read_to_string(&state).unwrap();
    assert!(!written.contains("private"), "{written}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn missing_leaf_is_remembered_and_apt_enumeration_errors_are_unread() {
    let old = json!({"present": "old", "remaining": "same"});
    let new = json!({"remaining": "same"});
    assert_eq!(last_valid(Some(&old), &new), old);
    let dir = test_dir("huella-missing-leaf");
    let state = dir.join("state.json");
    let previous = json!({"os_release": old}).as_object().unwrap().clone();
    let current = json!({"os_release": new}).as_object().unwrap().clone();
    step(Mode::Observar, &|| previous.clone(), &state, Some(&dir)).unwrap();
    let event = step(Mode::Observar, &|| current.clone(), &state, Some(&dir))
        .unwrap()
        .unwrap();
    assert_eq!(event["diferencias"][0]["ultima_valida"]["present"], "old");
    let saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    assert_eq!(saved["ultima_valida"]["os_release"]["present"], "old");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn apt_enumeration_failure_is_not_collected() {
    let root = test_dir("huella-apt-enumeration");
    write(
        &root,
        "etc/apt/sources.list",
        "deb https://ports.ubuntu.com/ubuntu x main\n",
    );
    write(&root, "etc/apt/sources.list.d", "not a directory");
    let run = fake(&[]);
    assert!(has_nc(&with_probe(&root, &run, |p| p.apt())));
    let _ = fs::remove_dir_all(root);
}
