//! GPU/UMA OOM guard: reads `/proc/meminfo` and PSI without blocking on `nvidia-smi`.

use crate::thermal::{format_utc_rfc3339, now_epoch_secs};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const DEFAULT_MEMINFO_PATH: &str = "/proc/meminfo";
pub const DEFAULT_PSI_PATH: &str = "/proc/pressure/memory";
pub const DEFAULT_PROTECTED_PATH: &str = "data/procesos_protegidos.json";

pub const DEFAULT_MIN_AVAIL_PCT: f64 = 8.0;
pub const DEFAULT_CRITICAL_PCT: f64 = 2.0;
pub const DEFAULT_PSI_MIN: f64 = 10.0;
pub const DEFAULT_SUSTAINED_SECS: f64 = 3.0;
const GPU_WEIGHT_PCT: u64 = 100;
const SWAP_WEIGHT_PCT: u64 = 30;
const STOP_TIMEOUT_SECS: &str = "15";
const DAEMON_POLL_SECS: u64 = 1;
const HEARTBEAT_TICKS: u64 = 300;
const SWITCH_NAME: &str = "gpuoom";

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_stop(_sig: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::Relaxed);
}

fn blackbox_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BLACKBOX_DATA")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".local/share/blackbox")
}

pub fn default_switches_path() -> PathBuf {
    blackbox_data_dir().join("interruptores.json")
}

pub fn default_jsonl_path() -> PathBuf {
    blackbox_data_dir().join("interruptores/gpuoom.jsonl")
}

const BASELINE_PROTECTED_EXACT: &[&str] = &[
    "node",
    "cowork-linux-he",
    "electron",
    "chrome_crashpad",
    "xorg",
    "xwayland",
    "init",
    "tailscaled",
    "networkmanager",
    "wireplumber",
    "earlyoom",
    "docker",
    "agy",
    "codex",
    "gemini",
    "opencode",
    "bash",
    "zsh",
    "fish",
    "ksh",
    "csh",
    "tcsh",
    "sh",
    "dash",
    "sudo",
    "postgres",
    "postmaster",
    "vllm",
    "bb",
];

const BASELINE_PROTECTED_PREFIX: &[&str] = &[
    "claude",
    "gnome-shell",
    "gnome-session",
    "gdm",
    "systemd",
    "sshd",
    "rustdesk",
    "dbus",
    "pipewire",
    "xdg-",
    "dockerd",
    "docker-proxy",
    "containerd",
    "chrome",
    "chromium",
    "google-chrome",
    "orca",
    "antigravity",
    "bb-",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Observar,
    Actuar,
}

impl Mode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "off" => Ok(Mode::Off),
            "observar" => Ok(Mode::Observar),
            "actuar" => Ok(Mode::Actuar),
            other => Err(format!(
                "invalid --mode '{other}'; expected 'off', 'observar', or 'actuar'"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Observar => "observar",
            Mode::Actuar => "actuar",
        }
    }
}

/// Reads `$BLACKBOX_DATA/interruptores.json`; missing, unreadable, or unknown values yield `Mode::Off`.
pub fn parse_switch_mode(text: &str, name: &str) -> Mode {
    let Ok(val) = serde_json::from_str::<Value>(text) else {
        return Mode::Off;
    };
    let Some(raw) = val
        .get("modos")
        .and_then(Value::as_object)
        .and_then(|m| m.get(name))
        .and_then(Value::as_str)
    else {
        return Mode::Off;
    };
    Mode::parse(raw).unwrap_or(Mode::Off)
}

pub fn read_switch_mode(switches_path: &Path, name: &str) -> Mode {
    let Ok(text) = fs::read_to_string(switches_path) else {
        return Mode::Off;
    };
    parse_switch_mode(&text, name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Calma,
    Pendiente,
    Critico,
    Sostenido,
    SinDato,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Calma => "calma",
            Verdict::Pendiente => "pendiente",
            Verdict::Critico => "critico",
            Verdict::Sostenido => "sostenido",
            Verdict::SinDato => "sin_dato",
        }
    }

    pub fn is_trigger(self) -> bool {
        matches!(self, Verdict::Critico | Verdict::Sostenido)
    }
}

/// Pure sustained-duration debounce matching `tools/gpuoom_bb.py`:
/// critical floor triggers immediately; `mem_avail <= min_avail_pct && psi >= psi_min` must hold for `sustained_secs`.
pub fn evaluate_sustained(
    mem_avail_pct: f64,
    psi_some: Option<f64>,
    now_mono: f64,
    since: Option<f64>,
    config: &GpuoomConfig,
) -> (Verdict, Option<f64>, String) {
    let Some(psi) = psi_some else {
        return (Verdict::SinDato, None, "NOT_COLLECTED: PSI".to_string());
    };
    if mem_avail_pct <= config.critical_pct {
        return (
            Verdict::Critico,
            since,
            format!(
                "MemAvailable {mem_avail_pct:.1}% <= critical floor {:.1}%",
                config.critical_pct
            ),
        );
    }
    if !(mem_avail_pct <= config.min_avail_pct && psi >= config.psi_min) {
        return (
            Verdict::Calma,
            None,
            format!("MemAvailable {mem_avail_pct:.1}% / PSI some {psi:.1}"),
        );
    }
    let start = since.unwrap_or(now_mono);
    let elapsed = now_mono - start;
    if elapsed >= config.sustained_secs {
        (
            Verdict::Sostenido,
            Some(start),
            format!(
                "{elapsed:.0}s with MemAvailable {mem_avail_pct:.1}% and PSI some {psi:.1}"
            ),
        )
    } else {
        (
            Verdict::Pendiente,
            Some(start),
            format!("{elapsed:.1}s < {:.1}s", config.sustained_secs),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VictimTier {
    Labeled,
    Llmlocal,
    None,
}

impl VictimTier {
    pub fn as_str(self) -> &'static str {
        match self {
            VictimTier::Labeled => "lanzado_por",
            VictimTier::Llmlocal => "llmlocal",
            VictimTier::None => "none",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProtectedRule {
    pub name: String,
    pub prefix: bool,
}

#[derive(Debug, Clone)]
pub struct ProtectedRules {
    rules: Vec<ProtectedRule>,
}

impl ProtectedRules {
    pub fn baseline() -> Self {
        let mut rules = Vec::with_capacity(
            BASELINE_PROTECTED_EXACT.len() + BASELINE_PROTECTED_PREFIX.len(),
        );
        for name in BASELINE_PROTECTED_EXACT {
            rules.push(ProtectedRule {
                name: (*name).to_string(),
                prefix: false,
            });
        }
        for name in BASELINE_PROTECTED_PREFIX {
            rules.push(ProtectedRule {
                name: (*name).to_string(),
                prefix: true,
            });
        }
        Self { rules }
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("failed to read protected rules {}: {e}", path.display()))?;
        Self::from_json(&text)
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(text)
            .map_err(|e| format!("invalid protected rules JSON: {e}"))?;
        let entries = value
            .get("comm")
            .and_then(Value::as_array)
            .ok_or_else(|| "protected rules JSON missing 'comm' array".to_string())?;
        let mut protected = Self::baseline();
        for entry in entries {
            let Some(name) = entry.get("nombre").and_then(Value::as_str) else {
                continue;
            };
            let trimmed = name.trim().to_ascii_lowercase();
            if trimmed.is_empty() {
                continue;
            }
            let prefix = entry
                .get("prefijo")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            protected.rules.push(ProtectedRule {
                name: trimmed,
                prefix,
            });
        }
        Ok(protected)
    }

    #[cfg(test)]
    pub fn is_protected_comm(&self, comm: &str) -> bool {
        let lower = comm.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return true;
        }
        self.rules.iter().any(|r| {
            if r.prefix {
                lower.starts_with(&r.name)
            } else {
                lower == r.name
            }
        })
    }

    pub fn is_protected_container(&self, name: &str) -> bool {
        let lower = name.trim().trim_start_matches('/').to_ascii_lowercase();
        if lower.is_empty() {
            return true;
        }
        self.rules.iter().any(|r| {
            // Host `docker` prefix protects `dockerd`/`docker-proxy`/`docker` binaries,
            // not arbitrary workload containers whose name starts with `docker-`.
            if r.name == "docker" && r.prefix {
                return lower == "docker"
                    || lower.starts_with("dockerd")
                    || lower.starts_with("docker-proxy");
            }
            if r.prefix {
                lower.starts_with(&r.name)
            } else {
                lower == r.name
            }
        })
    }
}

#[derive(Debug, Clone)]
pub struct ContainerCandidate {
    pub name: String,
    pub launched_by: Option<String>,
    pub anon_kib: u64,
    pub shmem_kib: u64,
    pub swap_kib: u64,
    pub gpu_kib: u64,
}

impl ContainerCandidate {
    pub fn footprint_kib(&self) -> u64 {
        let gpu = self.gpu_kib.saturating_mul(GPU_WEIGHT_PCT) / 100;
        let swap = self.swap_kib.saturating_mul(SWAP_WEIGHT_PCT) / 100;
        self.anon_kib
            .saturating_add(self.shmem_kib)
            .saturating_add(gpu)
            .saturating_add(swap)
    }

    pub fn has_launch_label(&self) -> bool {
        self.launched_by
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty())
    }

    pub fn is_llmlocal(&self) -> bool {
        self.name
            .trim()
            .trim_start_matches('/')
            .eq_ignore_ascii_case("llmlocal")
    }
}

#[derive(Debug, Clone)]
pub struct GpuoomConfig {
    pub mode: Mode,
    pub min_avail_pct: f64,
    pub critical_pct: f64,
    pub psi_min: f64,
    pub sustained_secs: f64,
}

impl Default for GpuoomConfig {
    fn default() -> Self {
        Self {
            mode: Mode::Observar,
            min_avail_pct: DEFAULT_MIN_AVAIL_PCT,
            critical_pct: DEFAULT_CRITICAL_PCT,
            psi_min: DEFAULT_PSI_MIN,
            sustained_secs: DEFAULT_SUSTAINED_SECS,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GpuoomDecision {
    pub status: &'static str,
    pub triggered: bool,
    pub mem_avail_pct: Option<f64>,
    pub psi_some_avg10: Option<f64>,
    pub selected_victim: Option<String>,
    pub victim_tier: VictimTier,
    pub action: String,
    pub reason: String,
}

impl GpuoomDecision {
    pub fn to_json(&self) -> Value {
        json!({
            "status": self.status,
            "triggered": self.triggered,
            "mem_avail_pct": self.mem_avail_pct.map(|v| (v * 100.0).round() / 100.0),
            "psi_some_avg10": self.psi_some_avg10.map(|v| (v * 100.0).round() / 100.0),
            "selected_victim": self.selected_victim,
            "victim_tier": self.victim_tier.as_str(),
            "action": self.action,
            "reason": self.reason,
        })
    }

    pub fn to_jsonl_record(&self, mode: Mode, verdict: Verdict, event_kind: &str) -> Value {
        let confirmed_by_psi = self
            .psi_some_avg10
            .is_some_and(|p| p >= DEFAULT_PSI_MIN);
        json!({
            "ts": format_utc_rfc3339(now_epoch_secs().max(0.0) as u64),
            "event": event_kind,
            "modo": mode.as_str(),
            "status": self.status,
            "veredicto": verdict.as_str(),
            "triggered": self.triggered,
            "habria_actuado": self.triggered,
            "confirmado_por_psi": confirmed_by_psi,
            "mem_avail_pct": self.mem_avail_pct.map(|v| (v * 100.0).round() / 100.0),
            "psi_some_avg10": self.psi_some_avg10.map(|v| (v * 100.0).round() / 100.0),
            "selected_victim": self.selected_victim,
            "victim_tier": self.victim_tier.as_str(),
            "action": self.action,
            "reason": self.reason,
        })
    }

    pub fn format_text(&self) -> String {
        let mem = self
            .mem_avail_pct
            .map(|v| format!("{v:.2}%"))
            .unwrap_or_else(|| "n/a".to_string());
        let psi = self
            .psi_some_avg10
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "n/a".to_string());
        let victim = self.selected_victim.as_deref().unwrap_or("none");
        format!(
            "status={} triggered={} mem_avail={} psi_some_avg10={} victim={} tier={} action={} ({})",
            self.status,
            self.triggered,
            mem,
            psi,
            victim,
            self.victim_tier.as_str(),
            self.action,
            self.reason
        )
    }
}

pub fn append_jsonl_row(path: &Path, record: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let mut fh = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    writeln!(fh, "{record}").map_err(|e| format!("failed to write {}: {e}", path.display()))
}

/// Returns `(mem_total_kib, mem_avail_kib)` if both fields are valid and consistent.
pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let mut total: Option<u64> = None;
    let mut avail: Option<u64> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = parse_kib_field(rest);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail = parse_kib_field(rest);
        }
    }
    let (total, avail) = (total?, avail?);
    if total == 0 || avail > total {
        return None;
    }
    Some((total, avail))
}

fn parse_kib_field(rest: &str) -> Option<u64> {
    let mut parts = rest.split_whitespace();
    let val = parts.next()?.parse::<u64>().ok()?;
    match parts.next() {
        Some("kB") => Some(val),
        _ => None,
    }
}

/// Parses `some avg10=<f64>` from `/proc/pressure/memory`.
pub fn parse_psi_some_avg10(text: &str) -> Option<f64> {
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("some ") else {
            continue;
        };
        for token in rest.split_whitespace() {
            if let Some(raw) = token.strip_prefix("avg10=") {
                let val = raw.parse::<f64>().ok()?;
                if val.is_finite() && val >= 0.0 {
                    return Some(val);
                }
                return None;
            }
        }
        return None;
    }
    None
}

/// Strict victim priority order:
/// 1. Non-protected containers with non-empty `lanzado_por` label (largest footprint first).
/// 2. `llmlocal` container ONLY when no labeled container exists and `is_critical` is true.
/// 3. Never protected/desktop processes or containers.
pub fn select_victim(
    candidates: &[ContainerCandidate],
    protected: &ProtectedRules,
    is_critical: bool,
) -> (Option<String>, VictimTier) {
    let labeled = candidates
        .iter()
        .filter(|c| c.has_launch_label() && !protected.is_protected_container(&c.name))
        .max_by_key(|c| (c.footprint_kib(), Reverse(c.name.as_str())));

    if let Some(victim) = labeled {
        return (Some(victim.name.clone()), VictimTier::Labeled);
    }

    if is_critical {
        let llmlocal = candidates
            .iter()
            .filter(|c| c.is_llmlocal() && !protected.is_protected_container(&c.name))
            .max_by_key(|c| (c.footprint_kib(), Reverse(c.name.as_str())));
        if let Some(victim) = llmlocal {
            return (Some(victim.name.clone()), VictimTier::Llmlocal);
        }
    }

    (None, VictimTier::None)
}

pub fn evaluate(
    meminfo_text: Option<&str>,
    psi_text: Option<&str>,
    protected: &ProtectedRules,
    candidates: &[ContainerCandidate],
    config: &GpuoomConfig,
) -> GpuoomDecision {
    let Some((total_kib, avail_kib)) = meminfo_text.and_then(parse_meminfo) else {
        return not_collected("missing or malformed meminfo");
    };
    let Some(psi_some) = psi_text.and_then(parse_psi_some_avg10) else {
        return GpuoomDecision {
            mem_avail_pct: Some(avail_kib as f64 * 100.0 / total_kib as f64),
            ..not_collected("missing or malformed PSI memory pressure")
        };
    };

    let mem_avail_pct = avail_kib as f64 * 100.0 / total_kib as f64;
    let is_critical = mem_avail_pct <= config.critical_pct;
    let triggered =
        is_critical || (mem_avail_pct <= config.min_avail_pct && psi_some >= config.psi_min);

    if !triggered {
        return GpuoomDecision {
            status: "OK",
            triggered: false,
            mem_avail_pct: Some(mem_avail_pct),
            psi_some_avg10: Some(psi_some),
            selected_victim: None,
            victim_tier: VictimTier::None,
            action: "none".to_string(),
            reason: format!(
                "below trigger threshold (mem_avail={mem_avail_pct:.2}%, psi={psi_some:.2})"
            ),
        };
    }

    let (victim, tier) = select_victim(candidates, protected, is_critical);
    let action = if victim.is_some() {
        "would_stop".to_string()
    } else {
        "none".to_string()
    };
    let reason = if let Some(ref name) = victim {
        if is_critical {
            format!(
                "critical floor {mem_avail_pct:.2}% <= {:.2}%: selected {name}",
                config.critical_pct
            )
        } else {
            format!(
                "mem_avail {mem_avail_pct:.2}% <= {:.2}% and psi {psi_some:.2} >= {:.2}: selected {name}",
                config.min_avail_pct, config.psi_min
            )
        }
    } else if is_critical {
        format!("critical floor {mem_avail_pct:.2}% reached but no eligible victim")
    } else {
        format!(
            "triggered (mem_avail {mem_avail_pct:.2}%, psi {psi_some:.2}) but no eligible labeled victim"
        )
    };

    GpuoomDecision {
        status: "OK",
        triggered: true,
        mem_avail_pct: Some(mem_avail_pct),
        psi_some_avg10: Some(psi_some),
        selected_victim: victim,
        victim_tier: tier,
        action,
        reason,
    }
}

fn not_collected(reason: &str) -> GpuoomDecision {
    GpuoomDecision {
        status: "NOT_COLLECTED",
        triggered: false,
        mem_avail_pct: None,
        psi_some_avg10: None,
        selected_victim: None,
        victim_tier: VictimTier::None,
        action: "not_collected".to_string(),
        reason: reason.to_string(),
    }
}

/// Discovers running Docker containers via `docker ps` without touching `nvidia-smi`.
pub fn list_containers() -> Vec<ContainerCandidate> {
    let output = Command::new("docker")
        .args([
            "ps",
            "--no-trunc",
            "--format",
            "{{.ID}}\t{{.Names}}\t{{.Label \"lanzado_por\"}}",
        ])
        .output();
    let Ok(out) = output else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let id = parts.next()?.trim();
            let name = parts.next()?.trim();
            if id.is_empty() || name.is_empty() {
                return None;
            }
            let launched_by = parts
                .next()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string);
            let (anon_kib, shmem_kib, swap_kib) = read_container_memory_stat(id);
            Some(ContainerCandidate {
                name: name.to_string(),
                launched_by,
                anon_kib,
                shmem_kib,
                swap_kib,
                gpu_kib: 0,
            })
        })
        .collect()
}

fn read_container_memory_stat(container_id: &str) -> (u64, u64, u64) {
    let candidates = [
        format!("/sys/fs/cgroup/system.slice/docker-{container_id}.scope/memory.stat"),
        format!("/sys/fs/cgroup/docker/{container_id}/memory.stat"),
    ];
    for path in &candidates {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let mut anon = 0u64;
        let mut shmem = 0u64;
        let mut swap = 0u64;
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let Some(key) = parts.next() else { continue };
            let Some(bytes) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
                continue;
            };
            match key {
                "anon" | "rss" => anon = bytes / 1024,
                "shmem" => shmem = bytes / 1024,
                "swap" => swap = bytes / 1024,
                _ => {}
            }
        }
        return (anon, shmem, swap);
    }
    (0, 0, 0)
}

fn stop_container(victim: &str) -> Result<(), String> {
    let output = Command::new("docker")
        .args(["stop", "-t", STOP_TIMEOUT_SECS, victim])
        .output()
        .map_err(|e| format!("failed to run docker stop for {victim}: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "docker stop -t {STOP_TIMEOUT_SECS} {victim} failed (rc={:?}): {}",
            output.status.code(),
            stderr.trim()
        ))
    }
}

fn load_protected(protected_path: Option<&Path>) -> Result<ProtectedRules, String> {
    match protected_path {
        Some(path) => ProtectedRules::load(path),
        None => {
            let default_path = Path::new(DEFAULT_PROTECTED_PATH);
            if default_path.exists() {
                ProtectedRules::load(default_path)
            } else {
                Ok(ProtectedRules::baseline())
            }
        }
    }
}

pub struct GpuoomRunOptions {
    pub meminfo_path: PathBuf,
    pub psi_path: PathBuf,
    pub protected_path: Option<PathBuf>,
    pub switches_path: PathBuf,
    pub log_path: PathBuf,
    pub explicit_mode: Option<Mode>,
    pub config: GpuoomConfig,
    pub json_out: bool,
    pub daemon: bool,
}

fn execute_action_if_needed(
    mode: Mode,
    decision: &mut GpuoomDecision,
    protected: &ProtectedRules,
) -> i32 {
    let mut exit_code = if decision.status == "OK" { 0 } else { 1 };
    if mode == Mode::Actuar
        && decision.triggered
        && let Some(ref victim) = decision.selected_victim
    {
        if protected.is_protected_container(victim) {
            decision.action = "blocked_protected".to_string();
            decision.reason = format!("refused to stop protected target {victim}");
            exit_code = 1;
        } else {
            match stop_container(victim) {
                Ok(()) => {
                    decision.action = "stopped".to_string();
                    decision.reason =
                        format!("stopped {victim} via docker stop -t {STOP_TIMEOUT_SECS}");
                }
                Err(err) => {
                    decision.action = "stop_failed".to_string();
                    decision.reason = err;
                    exit_code = 1;
                }
            }
        }
    }
    exit_code
}

pub fn run(opts: &GpuoomRunOptions) -> i32 {
    let protected = match load_protected(opts.protected_path.as_deref()) {
        Ok(rules) => rules,
        Err(err) => {
            let d = not_collected(&err);
            print_decision(&d, opts.json_out);
            return 1;
        }
    };

    if !opts.daemon {
        let mode = opts
            .explicit_mode
            .unwrap_or_else(|| read_switch_mode(&opts.switches_path, SWITCH_NAME));
        if mode == Mode::Off {
            let d = GpuoomDecision {
                status: "OK",
                triggered: false,
                mem_avail_pct: None,
                psi_some_avg10: None,
                selected_victim: None,
                victim_tier: VictimTier::None,
                action: "off".to_string(),
                reason: "switch gpuoom is off".to_string(),
            };
            print_decision(&d, opts.json_out);
            return 0;
        }

        let meminfo_text = fs::read_to_string(&opts.meminfo_path).ok();
        let psi_text = fs::read_to_string(&opts.psi_path).ok();
        let candidates = match (
            meminfo_text.as_deref().and_then(parse_meminfo),
            psi_text.as_deref().and_then(parse_psi_some_avg10),
        ) {
            (Some((total, avail)), Some(psi))
                if (avail as f64 * 100.0 / total as f64) <= opts.config.critical_pct
                    || ((avail as f64 * 100.0 / total as f64) <= opts.config.min_avail_pct
                        && psi >= opts.config.psi_min) =>
            {
                list_containers()
            }
            _ => Vec::new(),
        };

        let mut decision = evaluate(
            meminfo_text.as_deref(),
            psi_text.as_deref(),
            &protected,
            &candidates,
            &opts.config,
        );
        let exit_code = execute_action_if_needed(mode, &mut decision, &protected);

        if decision.triggered {
            let verdict = if decision
                .mem_avail_pct
                .is_some_and(|m| m <= opts.config.critical_pct)
            {
                Verdict::Critico
            } else {
                Verdict::Sostenido
            };
            let record = decision.to_jsonl_record(mode, verdict, "trigger");
            if let Err(err) = append_jsonl_row(&opts.log_path, &record) {
                eprintln!("bb-watch gpuoom: {err}");
            }
        }

        print_decision(&decision, opts.json_out);
        return exit_code;
    }

    STOP_REQUESTED.store(false, Ordering::Relaxed);
    // SAFETY: `handle_stop` only performs a relaxed atomic store.
    unsafe {
        libc::signal(libc::SIGTERM, handle_stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, handle_stop as *const () as libc::sighandler_t);
    }

    let start = Instant::now();
    let mut sustained_since: Option<f64> = None;
    let mut tick: u64 = 0;

    while !STOP_REQUESTED.load(Ordering::Relaxed) {
        let mode = opts
            .explicit_mode
            .unwrap_or_else(|| read_switch_mode(&opts.switches_path, SWITCH_NAME));

        if mode == Mode::Off {
            sustained_since = None;
            if tick == 0 || tick % HEARTBEAT_TICKS == 0 {
                let d = GpuoomDecision {
                    status: "OK",
                    triggered: false,
                    mem_avail_pct: None,
                    psi_some_avg10: None,
                    selected_victim: None,
                    victim_tier: VictimTier::None,
                    action: "off".to_string(),
                    reason: "switch gpuoom is off".to_string(),
                };
                print_decision(&d, opts.json_out);
            }
        } else {
            let now_mono = start.elapsed().as_secs_f64();
            let meminfo_text = fs::read_to_string(&opts.meminfo_path).ok();
            let psi_text = fs::read_to_string(&opts.psi_path).ok();
            let parsed_mem = meminfo_text.as_deref().and_then(parse_meminfo);
            let parsed_psi = psi_text.as_deref().and_then(parse_psi_some_avg10);

            let (verdict, mut decision) = match parsed_mem {
                None => {
                    sustained_since = None;
                    (Verdict::SinDato, not_collected("missing or malformed meminfo"))
                }
                Some((total, avail)) => {
                    let pct = avail as f64 * 100.0 / total as f64;
                    let (v, next_since, reason) =
                        evaluate_sustained(pct, parsed_psi, now_mono, sustained_since, &opts.config);
                    sustained_since = next_since;

                    if v == Verdict::SinDato {
                        (
                            v,
                            GpuoomDecision {
                                mem_avail_pct: Some(pct),
                                ..not_collected(&reason)
                            },
                        )
                    } else if v.is_trigger() {
                        let candidates = list_containers();
                        let d = evaluate(
                            meminfo_text.as_deref(),
                            psi_text.as_deref(),
                            &protected,
                            &candidates,
                            &opts.config,
                        );
                        (v, d)
                    } else {
                        (
                            v,
                            GpuoomDecision {
                                status: "OK",
                                triggered: false,
                                mem_avail_pct: Some(pct),
                                psi_some_avg10: parsed_psi,
                                selected_victim: None,
                                victim_tier: VictimTier::None,
                                action: "none".to_string(),
                                reason,
                            },
                        )
                    }
                }
            };

            let _ = execute_action_if_needed(mode, &mut decision, &protected);

            let is_heartbeat = tick == 0 || tick % HEARTBEAT_TICKS == 0;
            if verdict.is_trigger() || is_heartbeat || decision.status != "OK" {
                let kind = if verdict.is_trigger() {
                    "trigger"
                } else if decision.status != "OK" {
                    "error"
                } else {
                    "heartbeat"
                };
                if verdict.is_trigger() || is_heartbeat {
                    let record = decision.to_jsonl_record(mode, verdict, kind);
                    if let Err(err) = append_jsonl_row(&opts.log_path, &record) {
                        eprintln!("bb-watch gpuoom: {err}");
                    }
                }
                print_decision(&decision, opts.json_out);
            }

            // After firing with a selected victim, require a fresh sustained window.
            if verdict.is_trigger() && decision.selected_victim.is_some() {
                sustained_since = None;
            }
        }

        tick += 1;
        thread::sleep(Duration::from_secs(DAEMON_POLL_SECS));
    }

    0
}

fn print_decision(decision: &GpuoomDecision, json_out: bool) {
    if json_out {
        println!("{}", decision.to_json());
    } else {
        println!("{}", decision.format_text());
    }
}
