//! `huella --paso`: identity and state fingerprint of the host (periodic half of `tools/huella_host.py`).
//!
//! Every probe is read-only and returns a value or `NOT_COLLECTED: <reason>`. The strings and shapes
//! match the Python ones except where a positive verdict needs more evidence or a free text could carry
//! a host identifier. A positive verdict always rests on something that was read.

use crate::common::{
    Bounded, Mode, blackbox_data_dir, kernel_release, read_switch_mode, registra_switch,
    run_bounded, to_json_indent1, write_atomic,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const NAME: &str = "huella_host";
const NC: &str = "NOT_COLLECTED";
const OTA_PACKAGES: [&str; 2] = ["dgx-spark-ota-update-meta", "nvidia-spark-ota-check"];
const NVIDIA_PACKAGE_FILES: [&str; 2] = [
    "zz-nvidia-drm-override.conf",
    "nvidia-graphics-drivers-kms.conf",
];
const COMMAND_TIMEOUT_S: f64 = 10.0;
const QUERY_TIMEOUT_S: f64 = 4.0;
const SESSION_BUDGET_S: f64 = 48.0;
const COLLECT_BUDGET_S: f64 = 52.0;
const QUERY_CHARS_MAX: usize = 16_384;
const STDOUT_MAX: usize = 32 << 20;
const BUDGET_ERROR: &str = "presupuesto global de consultas agotado";
/// State key, outside the probes, holding the last read value of what the current sample could not read.
const LAST_VALID: &str = "ultima_valida";
/// `/etc/dgx-release` keys that enter the fingerprint: no serial number, host name or UUID.
const DGX_KEYS: [&str; 8] = [
    "DGX_NAME",
    "DGX_PRETTY_NAME",
    "DGX_SWBUILD_DATE",
    "DGX_SWBUILD_VERSION",
    "DGX_COMMIT_ID",
    "DGX_PLATFORM",
    "DGX_OTA_VERSION",
    "DGX_OTA_DATE",
];
/// All that is kept from a kernel journal line: which of these it mentions.
const JOURNAL_TERMS: [&str; 6] = ["nvrm", "gsp", "rpc", "timeout", "fail", "error"];

pub struct Output {
    pub code: i32,
    pub stdout: String,
}

/// `None` when the command could not run, timed out or overflowed.
pub type Runner<'a> = dyn Fn(&[&str], f64) -> Option<Output> + 'a;

pub struct Probe<'a> {
    pub root: &'a Path,
    pub release: String,
    pub display: bool,
    pub run: &'a Runner<'a>,
    /// Monotonic seconds, injectable to test the query budget.
    pub clock: &'a dyn Fn() -> f64,
}

fn nc(reason: &str) -> String {
    format!("{NC}: {reason}")
}

fn is_nc(value: &Value) -> bool {
    value.as_str().is_some_and(|s| s.starts_with(NC))
}

fn read(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).trim().to_string())
}

fn read_nonempty(path: &Path) -> Option<String> {
    read(path).filter(|s| !s.is_empty())
}

fn error_name(err: &std::io::Error) -> &'static str {
    match err.kind() {
        ErrorKind::PermissionDenied => "PermissionError",
        ErrorKind::NotFound => "FileNotFoundError",
        ErrorKind::IsADirectory => "IsADirectoryError",
        _ => "OSError",
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Sorted entries whose name passes `keep`; an absent directory is an empty list.
fn children(dir: &Path, keep: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| keep(&file_name(p)))
        .collect();
    out.sort();
    out
}

fn find_files(dir: &Path, keep: &dyn Fn(&str) -> bool, out: &mut Vec<PathBuf>) {
    for path in children(dir, |_| true) {
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            find_files(&path, keep, out);
        } else if keep(&file_name(&path)) {
            out.push(path);
        }
    }
}

fn dgx_fields(text: &str) -> String {
    text.lines()
        .filter(|line| {
            line.is_empty()
                || line
                    .split_once('=')
                    .is_some_and(|(key, _)| DGX_KEYS.contains(&key))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn journal_terms(line: &str) -> Value {
    let low = line.to_lowercase();
    let found: Vec<&str> = JOURNAL_TERMS
        .into_iter()
        .filter(|term| low.contains(term))
        .collect();
    json!(found)
}

/// A module built locally signs its version line with `(user@host)`; that token never enters.
fn without_builder(line: &str) -> String {
    line.split_whitespace()
        .filter(|token| !token.contains('@'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A `name, driver_version` row: a name and a dotted numeric version.
fn names_a_gpu(output: &str) -> bool {
    output.lines().any(|line| {
        let mut fields = line.split(',').map(str::trim);
        let (Some(name), Some(driver)) = (fields.next(), fields.next()) else {
            return false;
        };
        let number = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        !name.is_empty()
            && !name.starts_with('[')
            && driver.contains('.')
            && driver.split('.').all(number)
    })
}

/// Whether one of `needles` appears after the first `head` in an already lowercased line.
fn follows(line: &str, head: &str, needles: &[&str]) -> bool {
    line.split_once(head)
        .is_some_and(|(_, rest)| needles.iter().any(|n| rest.contains(n)))
}

fn word(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    &text[..end]
}

/// Values of every whitespace token `<key><value>`, in order.
fn token_values<'t>(text: &'t str, key: &str) -> Vec<&'t str> {
    text.split_whitespace()
        .filter_map(|t| t.strip_prefix(key))
        .map(word)
        .filter(|v| !v.is_empty())
        .collect()
}

/// Rest of every `options <module> ...` line of a modprobe.d file.
fn module_options<'t>(text: &'t str, modules: &[&str]) -> Vec<&'t str> {
    text.lines()
        .filter_map(|line| {
            let rest = line.trim_start().strip_prefix("options")?;
            let rest = rest.strip_prefix(char::is_whitespace)?.trim_start();
            let (module, options) = rest.split_once(char::is_whitespace)?;
            modules.contains(&module).then_some(options)
        })
        .collect()
}

impl Probe<'_> {
    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn command(&self, argv: &[&str]) -> Option<String> {
        let out = (self.run)(argv, COMMAND_TIMEOUT_S)?;
        (out.code == 0).then(|| out.stdout.trim().to_string())
    }

    fn smi(&self, query: &str, extra: &str) -> Option<String> {
        let query = format!("--query-gpu={query}");
        let format = format!("--format=csv,noheader{extra}");
        self.command(&["nvidia-smi", &query, &format])
    }

    fn os_release(&self) -> Value {
        let Some(text) = read(&self.path("etc/os-release")) else {
            return json!(nc("/etc/os-release unreadable"));
        };
        let pretty = text
            .lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME="))
            .map(|v| v.strip_prefix('"').unwrap_or(v))
            .map(|v| v.split('"').next().unwrap_or("").to_string())
            .unwrap_or_else(|| nc("missing PRETTY_NAME"));
        let mut out = json!({"pretty_name": pretty});
        if let Some(dgx) = read(&self.path("etc/dgx-release")) {
            // This file travels to evidence and public posts.
            out["dgx_release"] = json!(dgx_fields(&dgx));
        }
        out
    }

    fn kernel(&self) -> Value {
        if self.release.is_empty() {
            json!(nc("platform.release empty"))
        } else {
            json!(self.release)
        }
    }

    fn driver_nvidia(&self) -> Value {
        match read_nonempty(&self.path("proc/driver/nvidia/version")) {
            Some(text) => json!(without_builder(text.lines().next().unwrap_or(""))),
            None => json!(nc("/proc/driver/nvidia/version missing or empty")),
        }
    }

    fn ota(&self) -> Value {
        let mut out = Map::new();
        for package in OTA_PACKAGES {
            let version = self
                .command(&["dpkg-query", "-W", "-f=${Version}", package])
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| nc(&format!("{package} not installed or dpkg-query failed")));
            out.insert(package.to_string(), json!(version));
        }
        Value::Object(out)
    }

    fn firmware_cx7(&self) -> Value {
        let mut out = Map::new();
        for dev in children(&self.path("sys/class/infiniband"), |_| true) {
            if !dev.join("fw_ver").exists() {
                continue;
            }
            let version =
                read_nonempty(&dev.join("fw_ver")).unwrap_or_else(|| nc("fw_ver unreadable"));
            let psid =
                read_nonempty(&dev.join("board_id")).unwrap_or_else(|| nc("psid not exposed"));
            out.insert(file_name(&dev), json!({"fw_ver": version, "psid": psid}));
        }
        if out.is_empty() {
            return json!(nc("no /sys/class/infiniband/*/fw_ver"));
        }
        Value::Object(out)
    }

    fn driver_red(&self) -> Value {
        let mut out = Map::new();
        for iface in children(&self.path("sys/class/net"), |_| true) {
            if let Ok(target) = fs::read_link(iface.join("device/driver")) {
                out.insert(file_name(&iface), json!(file_name(&target)));
            }
        }
        if out.is_empty() {
            return json!(nc("no interface with device/driver"));
        }
        Value::Object(out)
    }

    fn usb(&self) -> Value {
        let mut out = Map::new();
        for dev in children(&self.path("sys/bus/usb/devices"), |_| true) {
            if !dev.join("speed").exists() {
                continue;
            }
            let speed = read_nonempty(&dev.join("speed")).unwrap_or_else(|| nc("speed unreadable"));
            let product =
                read_nonempty(&dev.join("product")).unwrap_or_else(|| nc("missing product"));
            out.insert(
                file_name(&dev),
                json!({"speed_mbps": speed, "product": product}),
            );
        }
        if out.is_empty() {
            return json!(nc("no /sys/bus/usb/devices/*/speed"));
        }
        Value::Object(out)
    }

    fn apt(&self) -> Value {
        let base = self.path("etc/apt");
        let mut files = vec![base.join("sources.list")];
        match fs::read_dir(base.join("sources.list.d")) {
            Ok(entries) => {
                for entry in entries {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(err) => {
                            return json!(nc(&format!(
                                "APT enumeration failed: {}",
                                error_name(&err)
                            )));
                        }
                    };
                    let path = entry.path();
                    let name = file_name(&path);
                    if name.ends_with(".sources") || name.ends_with(".list") {
                        files.push(path);
                    }
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return json!(nc(&format!("APT enumeration failed: {}", error_name(&err)))),
        }
        let mut texts = Vec::new();
        for file in &files {
            match fs::read(file) {
                Ok(bytes) => texts.push(String::from_utf8_lossy(&bytes).into_owned()),
                Err(err)
                    if err.kind() == ErrorKind::NotFound && *file == base.join("sources.list") => {}
                Err(err) => {
                    let name = file_name(file);
                    return json!(nc(&format!("{name}: {}", error_name(&err))));
                }
            }
        }
        if texts.is_empty() {
            return json!(nc("no readable APT sources"));
        }
        let live = |host: &str| {
            texts
                .iter()
                .flat_map(|t| t.lines())
                .any(|l| !l.trim_start().starts_with('#') && l.contains(host))
        };
        let (archive, ports) = (live("archive.ubuntu.com"), live("ports.ubuntu.com"));
        json!({"archive": archive, "ports": ports, "mezcla_archive_y_ports": archive && ports})
    }

    fn watchdog(&self) -> Value {
        let mut sysfs = Map::new();
        for wd in children(&self.path("sys/class/watchdog"), |_| true) {
            let field = |k: &str| {
                read_nonempty(&wd.join(k)).unwrap_or_else(|| nc(&format!("{k} unreadable")))
            };
            sysfs.insert(
                file_name(&wd),
                json!({"identity": field("identity"), "state": field("state")}),
            );
        }
        let dev: Vec<String> = children(&self.path("dev"), |n| n.starts_with("watchdog"))
            .iter()
            .map(|p| file_name(p))
            .collect();
        if sysfs.is_empty() && dev.is_empty() {
            return json!(nc("no /sys/class/watchdog or /dev/watchdog*"));
        }
        json!({"sysfs": sysfs, "dev": dev})
    }

    /// NVIDIA display functions only: the SoC root port shares the vendor id.
    fn pci_display(&self) -> Vec<String> {
        children(&self.path("sys/bus/pci/devices"), |_| true)
            .iter()
            .filter(|p| {
                read(&p.join("vendor")).as_deref() == Some("0x10de")
                    && read(&p.join("class")).is_some_and(|c| c.starts_with("0x03"))
            })
            .map(|p| file_name(p))
            .collect()
    }

    fn gpu(&self) -> Value {
        let smi = self
            .smi("name,driver_version,vbios_version", "")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| nc("nvidia-smi produced no output"));
        json!({"smi": smi, "pci_nvidia": self.pci_display()})
    }

    /// Three states that are never inferred from PCI alone.
    fn gpu_gsp(&self) -> Value {
        let pci = self.pci_display();
        let smi = self
            .smi("name,driver_version", "")
            .filter(|s| !s.is_empty());
        let journal = self.command(&["journalctl", "-k", "-b", "--no-pager"]);
        let smi_value = match &smi {
            None => nc("nvidia-smi did not respond"),
            Some(out) if !names_a_gpu(out) => nc("nvidia-smi output without a recognizable GPU"),
            Some(out) => out.clone(),
        };
        let recognized = smi.as_deref().is_some_and(names_a_gpu);
        let mut out = json!({"pci_display_nvidia": pci, "smi": smi_value});
        let mut errors = 0usize;
        // Only kernel lines are evidence; `-- No entries --` with exit 0 is none.
        let kernel: Vec<&str> = journal
            .iter()
            .flat_map(|text| text.lines())
            .filter_map(|line| line.split_once("kernel: ").map(|(_, rest)| rest))
            .collect();
        if journal.is_none() {
            out["kernel_gsp"] = json!(nc("journalctl -k -b failed or permission denied"));
        } else if kernel.is_empty() {
            out["kernel_gsp"] = json!(nc("journalctl -k -b returned no kernel lines"));
        } else {
            let mut lines = 0usize;
            let mut last = None;
            for line in &kernel {
                let low = line.to_lowercase();
                let nvrm = follows(&low, "nvrm", &["timeout", "failed", "rpc"]);
                if !(low.contains("gsp") || nvrm) {
                    continue;
                }
                lines += 1;
                if nvrm || follows(&low, "gsp", &["timeout", "fail", "error"]) {
                    errors += 1;
                }
                last = Some(journal_terms(line));
            }
            out["kernel_gsp"] = json!({"lineas": lines, "errores": errors, "ultima": last});
        }
        out["veredicto"] = json!(if pci.is_empty() {
            "INDETERMINADO"
        } else if smi.is_none() || errors > 0 {
            "PCI_SIN_GSP"
        } else if !recognized || kernel.is_empty() {
            "INDETERMINADO"
        } else {
            "disponible"
        });
        out
    }

    fn pstore(&self) -> Value {
        let mut out = Map::new();
        for rel in ["sys/fs/pstore", "var/lib/systemd/pstore"] {
            let value = match fs::read_dir(self.path(rel)) {
                Ok(entries) => json!(entries.count()),
                Err(_) => json!(nc(&format!("{rel} missing or unreadable"))),
            };
            out.insert(rel.to_string(), value);
        }
        Value::Object(out)
    }

    fn clock_lock(&self) -> Value {
        json!(
            self.smi("clocks.max.sm", ",nounits")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| nc("nvidia-smi produced no output"))
        )
    }

    /// Declared nvidia-drm modeset/fbdev (modprobe.d, then cmdline); the live sysfs value goes apart.
    fn drm_modeset(&self) -> Value {
        let mut files = std::collections::BTreeMap::new();
        for dir in ["usr/lib/modprobe.d", "etc/modprobe.d"] {
            for f in children(&self.path(dir), |n| n.ends_with(".conf")) {
                files.insert(file_name(&f), f);
            }
        }
        let mut declared: Vec<(&str, String, String)> = Vec::new();
        let mut readable = 0;
        for (name, path) in &files {
            let Some(text) = read(path) else { continue };
            readable += 1;
            for options in module_options(&text, &["nvidia-drm", "nvidia_drm"]) {
                for token in options.split_whitespace() {
                    for param in ["modeset", "fbdev"] {
                        if let Some(v) = token_values(token, &format!("{param}=")).first() {
                            declared.push((param, v.to_string(), name.clone()));
                        }
                    }
                }
            }
        }
        if let Some(cmdline) = read(&self.path("proc/cmdline")) {
            readable += 1;
            for token in cmdline.split_whitespace() {
                for module in ["nvidia-drm", "nvidia_drm"] {
                    for param in ["modeset", "fbdev"] {
                        for v in token_values(token, &format!("{module}.{param}=")) {
                            declared.push((param, v.to_string(), "/proc/cmdline".to_string()));
                        }
                    }
                }
            }
        }
        if readable == 0 {
            return json!(nc("no readable modprobe.d or /proc/cmdline"));
        }
        let mut out = Map::new();
        for param in ["modeset", "fbdev"] {
            let own: Vec<Value> = declared
                .iter()
                .filter(|(p, _, _)| *p == param)
                .map(|(p, v, f)| json!({"param": p, "valor": v, "archivo": f}))
                .collect();
            let last = own.last();
            out.insert(
                param.to_string(),
                json!({
                    "efectivo": last.map(|d| d["valor"].clone()),
                    "fuente": last.map(|d| d["archivo"].clone()),
                    "declaraciones": own,
                }),
            );
        }
        let live = read_nonempty(&self.path("sys/module/nvidia_drm/parameters/modeset"))
            .unwrap_or_else(|| {
                nc("/sys/module/nvidia_drm/parameters/modeset unreadable or missing")
            });
        out.insert("sysfs_modeset".to_string(), json!(live));
        let foreign = declared
            .iter()
            .any(|(_, _, f)| !NVIDIA_PACKAGE_FILES.contains(&f.as_str()));
        out.insert("override_no_soportado".to_string(), json!(foreign));
        Value::Object(out)
    }

    fn secure_boot(&self) -> Value {
        let mut unreadable = Vec::new();
        for var in children(&self.path("sys/firmware/efi/efivars"), |n| {
            n.starts_with("SecureBoot-")
        }) {
            match fs::read(&var) {
                // Four attribute bytes and one value byte.
                Ok(bytes) if bytes.len() >= 5 && bytes[4] <= 1 => return json!(bytes[4] == 1),
                Ok(_) => {}
                Err(err) => unreadable.push(format!("{}: {}", file_name(&var), error_name(&err))),
            }
        }
        if let Some(out) = self.command(&["mokutil", "--sb-state"]) {
            let low = out.to_lowercase();
            if low.contains("enabled") {
                return json!(true);
            }
            if low.contains("disabled") {
                return json!(false);
            }
        }
        let mut reason =
            "neither SecureBoot efivars nor mokutil --sb-state returned a state".to_string();
        if !unreadable.is_empty() {
            reason.push_str(&format!(" (unreadable: {})", unreadable.join("; ")));
        }
        json!(nc(&reason))
    }

    /// True only when dkms registers nvidia for this kernel under Secure Boot and a `.ko` lacks a signature.
    fn dkms_unsigned(&self, version: &str, modules: &Path, secure_boot: &Value) -> Value {
        if !self.path("usr/sbin/dkms").exists() {
            return json!(false);
        }
        let Some(status) = self.command(&["dkms", "status"]) else {
            return json!(nc("dkms installed but `dkms status` failed"));
        };
        let tag = format!(", {version},");
        if !status
            .lines()
            .any(|l| l.contains("nvidia") && l.contains(&tag))
        {
            return json!(false);
        }
        match secure_boot.as_bool() {
            Some(false) => return json!(false),
            Some(true) => {}
            None => return secure_boot.clone(),
        }
        let mut kos = Vec::new();
        find_files(
            &modules.join("updates"),
            &|n| n.starts_with("nvidia") && n.contains(".ko"),
            &mut kos,
        );
        for ko in kos {
            let name = file_name(&ko);
            if !name.ends_with(".ko") {
                return json!(nc(&format!("{name} compressed: signature unreadable")));
            }
            match fs::read(&ko) {
                Ok(bytes) if !bytes.ends_with(b"~Module signature appended~\n") => {
                    return json!(true);
                }
                Ok(_) => {}
                Err(err) => return json!(nc(&format!("{name}: {}", error_name(&err)))),
            }
        }
        json!(false)
    }

    fn initrd_ok(path: &Path) -> Value {
        match fs::metadata(path) {
            Ok(meta) => json!(meta.is_file() && meta.len() > 0),
            Err(err) if err.kind() == ErrorKind::NotFound => json!(false),
            Err(err) => json!(nc(&format!("{}: {}", path.display(), error_name(&err)))),
        }
    }

    /// Kernel version that `GRUB_DEFAULT` pins by name.
    fn grub_kernel(&self) -> Option<String> {
        let text = read(&self.path("etc/default/grub"))?;
        let entry = text.lines().find_map(|line| {
            let value = line.trim_end().strip_prefix("GRUB_DEFAULT=")?;
            let value = value.strip_prefix('"').unwrap_or(value);
            let value = value.strip_suffix('"').unwrap_or(value);
            (!value.contains('"')).then_some(value)
        })?;
        entry
            .split("Linux ")
            .skip(1)
            .find_map(|rest| rest.split_whitespace().next())
            .map(str::to_string)
    }

    fn boot_after_update(&self) -> Value {
        let modules = self.path("lib/modules");
        let boot = self.path("boot");
        let mut versions: BTreeSet<String> =
            children(&modules, |n| n.starts_with(|c: char| c.is_ascii_digit()))
                .iter()
                .filter(|p| p.is_dir())
                .map(|p| file_name(p))
                .collect();
        for image in children(&boot, |n| n.starts_with("vmlinuz-")) {
            versions.insert(file_name(&image)["vmlinuz-".len()..].to_string());
        }
        if versions.is_empty() {
            return json!(nc("no kernels in /lib/modules or /boot/vmlinuz-*"));
        }
        let mut versions: Vec<String> = versions.into_iter().collect();
        versions.sort_by_key(|v| {
            v.split(|c: char| !c.is_ascii_digit())
                .filter(|n| !n.is_empty())
                .map(|n| n.parse::<u64>().unwrap_or(u64::MAX))
                .collect::<Vec<u64>>()
        });
        let secure_boot = self.secure_boot();
        let mut kernels = Map::new();
        for v in &versions {
            let dir = modules.join(v);
            let mut found = Vec::new();
            let is_nvidia_ko = |n: &str| n.starts_with("nvidia.ko");
            find_files(&dir.join("updates"), &is_nvidia_ko, &mut found);
            for sub in children(&dir.join("kernel"), |n| n.starts_with("nvidia")) {
                find_files(&sub, &is_nvidia_ko, &mut found);
            }
            found.retain(|ko| fs::metadata(ko).is_ok_and(|m| m.is_file()));
            kernels.insert(
                v.clone(),
                json!({
                    "initrd": Self::initrd_ok(&boot.join(format!("initrd.img-{v}"))),
                    "modulos_nvidia": !found.is_empty(),
                    "dkms_sin_firmar": self.dkms_unsigned(v, &dir, &secure_boot),
                    "kernel_en_uso": *v == self.release,
                }),
            );
        }
        let pinned = self.grub_kernel();
        // The one GRUB will boot when pinned; otherwise the highest.
        let next = match &pinned {
            Some(v) if kernels.contains_key(v) => v.clone(),
            _ => versions[versions.len() - 1].clone(),
        };
        // `dpkg --audit` prints nothing when no package is half configured.
        let dpkg = match self.command(&["dpkg", "--audit"]) {
            Some(out) => json!(out.is_empty()),
            None => json!(nc("dpkg --audit failed")),
        };
        let k = &kernels[&next];
        let no = json!(false);
        let yes = json!(true);
        let image = Self::initrd_ok(&boot.join(format!("vmlinuz-{next}")));
        let ready = if image == no
            || k["initrd"] == no
            || k["modulos_nvidia"] == no
            || k["dkms_sin_firmar"] == yes
            || dpkg == no
        {
            no
        } else if image != yes || k["initrd"] != yes || k["dkms_sin_firmar"] != no {
            json!(nc("kernel image, initrd or DKMS signature not collected"))
        } else if dpkg != yes {
            json!(nc("dpkg audit not collected"))
        } else {
            yes
        };
        json!({
            "kernels": kernels,
            "kernel_nuevo": next,
            "secure_boot": secure_boot,
            "kernel_grub": pinned,
            "dpkg_consistente": dpkg,
            "listo_para_reiniciar": ready,
        })
    }

    fn rec_iommu(&self) -> Value {
        const NOTE: &str = "Medido por un usuario en GX10 (RDMA CX7); riesgo declarado en el hilo: menos aislamiento por IOMMU, no evaluado. No es una orden.";
        const WHO: &str =
            "personal de NVIDIA confirma el ajuste (post 5); el nombre no consta en la evidencia";
        let (actual, meets, note) = match read(&self.path("proc/cmdline")) {
            None => (nc("/proc/cmdline unreadable"), None, NOTE.to_string()),
            Some(cmdline) => match token_values(&cmdline, "iommu.passthrough=").last() {
                None => (
                    "ausente de /proc/cmdline".to_string(),
                    None,
                    format!(
                        "{NOTE} Ausente en cmdline: el valor efectivo depende del kernel y no se leyo."
                    ),
                ),
                Some(v) => (
                    format!("iommu.passthrough={v}"),
                    Some(*v == "1"),
                    NOTE.to_string(),
                ),
            },
        };
        json!({"actual": actual, "recomendado": "iommu.passthrough=1", "hilo": 384436, "post": 5,
               "quien": WHO, "cumple": meets, "nota": note})
    }

    fn rec_overcommit(&self) -> Value {
        const NOTE: &str = "overcommit_memory=2 puede rechazar asignaciones de CUDA y contenedores que reservan mucha memoria virtual; el hilo no da cifras de prueba y el autor no lo probo. Medir con la carga real antes de adoptarlo. No es una orden.";
        let mut actual = Map::new();
        let (mut differs, mut unread) = (false, false);
        for (key, wanted) in [("overcommit_memory", "2"), ("overcommit_ratio", "90")] {
            let found = read_nonempty(&self.path(&format!("proc/sys/vm/{key}")));
            match &found {
                Some(v) => differs |= v != wanted,
                None => unread = true,
            }
            let shown = found.unwrap_or_else(|| nc(&format!("/proc/sys/vm/{key} unreadable")));
            actual.insert(key.to_string(), json!(shown));
        }
        // One difference that was read decides, even when the other value is unreadable.
        let meets = if differs {
            Some(false)
        } else if unread {
            None
        } else {
            Some(true)
        };
        json!({"actual": actual, "recomendado": "vm.overcommit_memory=2 y vm.overcommit_ratio=90",
               "hilo": 368536, "post": 23, "quien": "personal de NVIDIA (Neill)", "cumple": meets, "nota": NOTE})
    }

    fn rec_sbsa(&self) -> Value {
        const NOTE: &str = "action=1 hace panic del kernel en WS0: un wedge produce reinicio automatico y pstore quedo vacio en el hilo. Si el parametro no se expone en sysfs solo se ve lo DECLARADO en modprobe.d, no el valor vivo del modulo. No es una orden.";
        const WHO: &str =
            "hilo de usuario; DGX OS lo trae en el paquete nvidia-sbsa-gwdt-options (post 3)";
        let rec = |actual: String, meets: Option<bool>| {
            json!({"actual": actual, "recomendado": "options sbsa_gwdt action=1", "hilo": 379959,
                   "post": 3, "quien": WHO, "cumple": meets, "nota": NOTE})
        };
        if let Some(live) = read_nonempty(&self.path("sys/module/sbsa_gwdt/parameters/action")) {
            return rec(format!("action={live} (vivo)"), Some(live == "1"));
        }
        let mut declared = Vec::new();
        let mut readable = false;
        for dir in ["usr/lib/modprobe.d", "etc/modprobe.d"] {
            for f in children(&self.path(dir), |n| n.ends_with(".conf")) {
                let Some(text) = read(&f) else { continue };
                readable = true;
                for options in module_options(&text, &["sbsa_gwdt"]) {
                    declared.extend(
                        token_values(options, "action=")
                            .iter()
                            .map(|v| v.to_string()),
                    );
                }
            }
        }
        if let Some(last) = declared.last() {
            return rec(
                format!(
                    "action={last} (declarado en modprobe.d; el parametro no se expone en sysfs)"
                ),
                Some(last == "1"),
            );
        }
        rec(
            nc(if readable {
                "parametro action no expuesto en /sys/module/sbsa_gwdt/parameters y sin declaracion en modprobe.d"
            } else {
                "action no expuesto en sysfs y sin modprobe.d legible"
            }),
            None,
        )
    }

    fn rec_dpms(&self) -> Value {
        const NOTE: &str = "Workaround del personal para ventiladores parados en idle/headless; sin fix y sin medir aqui. Solo lee `xset q`; no cambia nada. No es una orden.";
        const WHO: &str = "personal de NVIDIA (post 20; el nombre no consta en la evidencia)";
        let rec = |actual: String, meets: Option<bool>| {
            json!({"actual": actual, "recomendado": "DPMS deshabilitado (xset -dpms)", "hilo": 378945,
                   "post": 20, "quien": WHO, "cumple": meets, "nota": NOTE})
        };
        if !self.display {
            return rec(nc("no DISPLAY: no X server to query"), None);
        }
        let Some(out) = self.command(&["xset", "q"]) else {
            return rec(nc("`xset q` failed"), None);
        };
        let low = out.to_lowercase();
        let state = low.split("dpms is ").skip(1).find_map(|rest| {
            ["enabled", "disabled"]
                .into_iter()
                .find(|s| rest.starts_with(s))
        });
        match state {
            Some(s) => rec(format!("DPMS {s}"), Some(s == "disabled")),
            None => rec(nc("`xset q` missing DPMS line"), None),
        }
    }

    fn cx7_hotplug(&self) -> Value {
        let flag =
            read(&self.path("sys/devices/platform/MTKP0001:00/pcie_hotplug/hotplug_enabled"))
                .unwrap_or_else(|| nc("hotplug_enabled missing or unreadable"));
        json!({"marcador": self.path("etc/nvidia/cx7-hotplug-enabled").is_file(), "hotplug_enabled": flag})
    }

    /// Observes target, GDM and local sessions; it proves no working login. Never keeps users or ids.
    fn graphical_session(&self, collect_deadline: f64) -> Value {
        match self.graphical_state(collect_deadline) {
            Ok(value) => value,
            Err(reason) => json!(nc(&reason)),
        }
    }

    fn graphical_state(&self, collect_deadline: f64) -> Result<Value, String> {
        let deadline = (self.clock)() + SESSION_BUDGET_S;
        // Returns (exit code, trimmed stdout); `failure` names what could not be read.
        let query = |argv: &[&str], failure: &str| -> Result<(i32, String), String> {
            let now = (self.clock)();
            if now >= deadline {
                return Err(BUDGET_ERROR.to_string());
            }
            let left = (collect_deadline - now).min(QUERY_TIMEOUT_S);
            let out = (left > 0.0).then(|| (self.run)(argv, left)).flatten();
            if (self.clock)() >= deadline {
                return Err(BUDGET_ERROR.to_string());
            }
            let out = out.ok_or_else(|| failure.to_string())?;
            let text = out.stdout.trim().to_string();
            if text.chars().count() > QUERY_CHARS_MAX {
                return Err(failure.to_string());
            }
            Ok((out.code, text))
        };

        let failed = "systemctl get-default unreadable";
        let (code, target) = query(&["systemctl", "get-default"], failed)?;
        if code != 0 {
            return Err(failed.to_string());
        }
        if target != "graphical.target" && target != "multi-user.target" {
            return Err("systemctl get-default ambiguous or unrecognized".to_string());
        }
        let failed = "gdm.service state missing, failed or ambiguous";
        let (code, gdm) = query(&["systemctl", "is-active", "gdm.service"], failed)?;
        if gdm != "active" && gdm != "inactive" {
            return Err(failed.to_string());
        }
        if (gdm == "active" && code != 0) || (gdm == "inactive" && code != 3) {
            return Err("exit code incompatible with gdm.service state".to_string());
        }
        let failed = "loginctl list-sessions unreadable";
        let (code, listing) = query(
            &["loginctl", "list-sessions", "--no-pager", "--no-legend"],
            failed,
        )?;
        if code != 0 {
            return Err(failed.to_string());
        }
        let mut ids: Vec<&str> = Vec::new();
        for line in listing.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.is_empty() {
                continue;
            }
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            // The id becomes an argument: anything but `N` or `cN` is rejected.
            if fields.len() < 5
                || !digits(fields[0].strip_prefix('c').unwrap_or(fields[0]))
                || !digits(fields[1])
            {
                return Err("loginctl list-sessions returned an ambiguous row".to_string());
            }
            ids.push(fields[0]);
        }
        if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
            return Err("loginctl list-sessions returned duplicate IDs".to_string());
        }
        if ids.len() > 32 {
            return Err("loginctl list-sessions exceeded the limit of 32 sessions".to_string());
        }

        const KEYS: [&str; 6] = ["Active", "Remote", "Type", "Class", "Seat", "Display"];
        let (mut graphical, mut greeters) = (0, 0);
        for id in ids {
            let mut argv = vec!["loginctl", "show-session", id, "--all"];
            for key in KEYS {
                argv.extend(["-p", key]);
            }
            let failed = "loginctl show-session unreadable";
            let (code, detail) = query(&argv, failed)?;
            if code != 0 {
                return Err(failed.to_string());
            }
            let mut props = std::collections::BTreeMap::new();
            for line in detail.lines() {
                match line.split_once('=') {
                    Some((k, v)) if KEYS.contains(&k) && !props.contains_key(k) => {
                        props.insert(k, v);
                    }
                    _ => {
                        return Err(
                            "loginctl show-session returned ambiguous properties".to_string()
                        );
                    }
                }
            }
            if props.len() != KEYS.len() {
                return Err("loginctl show-session omitted required properties".to_string());
            }
            let seat = props["Seat"];
            let local_seat = seat
                .strip_prefix("seat")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            if !["yes", "no"].contains(&props["Active"])
                || !["yes", "no"].contains(&props["Remote"])
                || !["tty", "x11", "wayland", "mir", "unspecified"].contains(&props["Type"])
                || !["user", "greeter", "lock-screen", "background"].contains(&props["Class"])
                || !(seat.is_empty() || seat == "-" || local_seat)
            {
                return Err("loginctl show-session returned unrecognized values".to_string());
            }
            let local = props["Active"] == "yes"
                && props["Remote"] == "no"
                && local_seat
                && ["x11", "wayland", "mir"].contains(&props["Type"]);
            if local && props["Class"] == "user" {
                graphical += 1;
            } else if local && props["Class"] == "greeter" {
                greeters += 1;
            }
        }
        let state = if graphical > 0 {
            "sesion_grafica_local_observada"
        } else if gdm == "active" {
            "gdm_activo_sin_sesion_grafica_local"
        } else if target == "multi-user.target" && greeters == 0 {
            "headless_declarado"
        } else {
            return Err("graphical state has no unambiguous classification".to_string());
        };
        Ok(json!({"estado": state, "target": target, "gdm": gdm,
                  "sesiones_graficas_locales": graphical, "greeters": greeters}))
    }

    /// One reading of every probe.
    pub fn collect(&self) -> Map<String, Value> {
        let collect_deadline = (self.clock)() + COLLECT_BUDGET_S;
        let mut out = Map::new();
        let mut put = |name: &str, value: Value| out.insert(name.to_string(), value);
        put("os_release", self.os_release());
        put("kernel", self.kernel());
        put("driver_nvidia", self.driver_nvidia());
        put("ota", self.ota());
        put("firmware_cx7", self.firmware_cx7());
        put("driver_red", self.driver_red());
        put("usb", self.usb());
        put("apt", self.apt());
        put("watchdog", self.watchdog());
        put("gpu", self.gpu());
        put("gpu_gsp", self.gpu_gsp());
        put("pstore", self.pstore());
        put("clock_lock", self.clock_lock());
        put("drm_modeset", self.drm_modeset());
        put("arranque_tras_actualizacion", self.boot_after_update());
        put(
            "recomendaciones_personal",
            json!({"iommu_passthrough": self.rec_iommu(), "overcommit": self.rec_overcommit(),
                   "sbsa_gwdt_action": self.rec_sbsa(), "dpms": self.rec_dpms()}),
        );
        put("cx7_hotplug", self.cx7_hotplug());
        put("sesion_grafica", self.graphical_session(collect_deadline));
        out
    }
}

/// One entry per probe whose value changed; losing or recovering a reading is labelled.
pub fn differences(previous: &Map<String, Value>, current: &Map<String, Value>) -> Vec<Value> {
    let names: BTreeSet<&String> = previous.keys().chain(current.keys()).collect();
    let mut out = Vec::new();
    for name in names {
        let before = previous
            .get(name)
            .cloned()
            .unwrap_or_else(|| json!(nc("probe missing in previous fingerprint")));
        let after = current
            .get(name)
            .cloned()
            .unwrap_or_else(|| json!(nc("probe missing in current fingerprint")));
        if before == after {
            continue;
        }
        let label = match (is_nc(&before), is_nc(&after)) {
            (false, true) => Some("perdida_de_lectura"),
            (true, false) => Some("lectura_recuperada"),
            _ => None,
        };
        let mut row = json!({"sonda": name, "antes": before, "despues": after});
        if let Some(label) = label {
            row["etiqueta"] = json!(label);
        }
        out.push(row);
    }
    out
}

/// `new` with every unread leaf taken from `old`, the last sample that had it.
fn last_valid(old: Option<&Value>, new: &Value) -> Value {
    match (old, new) {
        (Some(old), new) if is_nc(new) && !is_nc(old) => old.clone(),
        (Some(Value::Object(old)), Value::Object(new)) => {
            let mut merged = old.clone();
            for (key, value) in new {
                merged.insert(key.clone(), last_valid(old.get(key), value));
            }
            Value::Object(merged)
        }
        _ => new.clone(),
    }
}

/// Reduces the free text an earlier pass stored, so that no difference row copies it.
fn scrub(sample: &mut Map<String, Value>) {
    if let Some(driver) = sample.get_mut("driver_nvidia")
        && let Some(line) = driver.as_str()
    {
        *driver = json!(without_builder(line));
    }
    if let Some(release) = sample
        .get_mut("os_release")
        .and_then(|v| v.get_mut("dgx_release"))
        && let Some(text) = release.as_str()
    {
        *release = json!(dgx_fields(text));
    }
    if let Some(last) = sample
        .get_mut("gpu_gsp")
        .and_then(|v| v.get_mut("kernel_gsp"))
        .and_then(|v| v.get_mut("ultima"))
        && let Some(text) = last.as_str()
    {
        *last = journal_terms(text);
    }
}

struct Saved {
    probes: Map<String, Value>,
    memory: Map<String, Value>,
}

/// Absent is the first reading. Anything that is not a fingerprint is an error and stays as it is.
fn load_state(state: &Path) -> Result<Option<Saved>, String> {
    let shown = state.display();
    let text = match fs::read_to_string(state) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("{shown} not read, left untouched: {err}")),
    };
    let mut probes: Map<String, Value> = serde_json::from_str(&text)
        .map_err(|err| format!("{shown} is not a JSON object, left untouched: {err}"))?;
    let mut memory = match probes.remove(LAST_VALID) {
        None => Map::new(),
        Some(Value::Object(memory)) => memory,
        Some(_) => {
            return Err(format!(
                "{shown}: {LAST_VALID} is not an object, left untouched"
            ));
        }
    };
    scrub(&mut probes);
    scrub(&mut memory);
    Ok(Some(Saved { probes, memory }))
}

/// `off` neither reads nor writes. Otherwise the fingerprint is always saved and an event is
/// recorded on the first reading or when something changed.
pub fn step(
    mode: Mode,
    collect: &dyn Fn() -> Map<String, Value>,
    state: &Path,
    log_dir: Option<&Path>,
) -> Result<Option<Value>, String> {
    if mode == Mode::Off {
        return Ok(None);
    }
    let previous = load_state(state)?;
    let current = collect();
    let mut memory = Map::new();
    // Record before saving: if the log fails, the next pass still sees the difference.
    let mut event = match &previous {
        None => json!({"modo": mode.as_str(), "primera": true, "habria_actuado": false}),
        Some(saved) => {
            for (name, value) in &current {
                let sample = saved.memory.get(name).or_else(|| saved.probes.get(name));
                let valid = last_valid(sample, value);
                if valid != *value {
                    memory.insert(name.clone(), valid);
                }
            }
            let mut diffs = differences(&saved.probes, &current);
            for row in &mut diffs {
                let known = row["sonda"]
                    .as_str()
                    .and_then(|n| memory.get(n).or_else(|| saved.memory.get(n)));
                if let Some(known) = known {
                    row[LAST_VALID] = known.clone();
                }
            }
            if diffs.is_empty() {
                Value::Null
            } else {
                json!({"modo": mode.as_str(), "primera": false, "habria_actuado": true, "diferencias": diffs})
            }
        }
    };
    if !event.is_null() {
        if mode == Mode::Actuar {
            event["accion"] = json!("UNSUPPORTED: sin accion cableada; la huella solo observa");
        }
        registra_switch(NAME, event.clone(), log_dir)?;
    }
    let mut saved = current;
    if !memory.is_empty() {
        saved.insert(LAST_VALID.to_string(), Value::Object(memory));
    }
    write_atomic(state, to_json_indent1(&Value::Object(saved)).as_bytes())
        .map_err(|e| format!("write({}): {e}", state.display()))?;
    Ok((!event.is_null()).then_some(event))
}

fn system_run(argv: &[&str], timeout_s: f64) -> Option<Output> {
    let spec = Bounded::new(argv, Duration::from_secs_f64(timeout_s), STDOUT_MAX);
    let ran = run_bounded(spec).ok()?;
    Some(Output {
        code: ran.code,
        stdout: ran.stdout,
    })
}

pub fn run_huella_paso() -> i32 {
    let mode = read_switch_mode(NAME);
    let started = Instant::now();
    let clock = move || started.elapsed().as_secs_f64();
    let probe = Probe {
        root: Path::new("/"),
        release: kernel_release(),
        display: std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()),
        run: &system_run,
        clock: &clock,
    };
    let state = blackbox_data_dir().join("huella_host.json");
    match step(mode, &|| probe.collect(), &state, None) {
        Ok(_) => 0,
        Err(err) => {
            eprintln!("huella: {err}");
            1
        }
    }
}

#[cfg(test)]
#[path = "huella_tests.rs"]
mod tests;
