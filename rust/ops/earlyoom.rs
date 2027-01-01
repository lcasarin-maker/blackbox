//! `aviso-earlyoom` subcommand (mirrors `tools/aviso_earlyoom.py`).

use crate::common::{Mode, home_dir, read_switch_mode, registra_switch, run_cmd};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const SWITCH_NAME: &str = "aviso_earlyoom";
const QUIET_SECS: f64 = 20.0;

#[derive(Debug, Clone, PartialEq)]
pub enum EarlyoomEvent {
    Kill {
        signal: String,
        name: String,
    },
    MemAvail {
        avail_pct: f64,
    },
}

pub fn parse_earlyoom_line(line: &str) -> Option<EarlyoomEvent> {
    if let Some(idx) = line.find("sending SIG") {
        let rest = &line[idx + "sending ".len()..];
        let (signal, after_sig) = rest.split_once(' ')?;
        if !signal.starts_with("SIG") || !signal.bytes().all(|b| b.is_ascii_uppercase()) {
            return None;
        }
        if !after_sig.starts_with("to process ") {
            return None;
        }
        let q1 = after_sig.find('"')?;
        let after_q1 = &after_sig[q1 + 1..];
        let q2 = after_q1.rfind("\": badness ")?;
        let name = after_q1[..q2].to_string();
        return Some(EarlyoomEvent::Kill {
            signal: signal.to_string(),
            name,
        });
    }
    if let Some(idx) = line.find("mem avail:") {
        let rest = &line[idx + "mem avail:".len()..];
        let lparen = rest.find('(')?;
        let rparen = rest[lparen..].find("%)")?;
        let pct_str = rest[lparen + 1..lparen + rparen].trim();
        let pct = pct_str.parse::<f64>().ok().filter(|v| v.is_finite())?;
        return Some(EarlyoomEvent::MemAvail { avail_pct: pct });
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct BurstSummary {
    pub signals: usize,
    pub sigkill: usize,
    pub names: Vec<(String, usize)>,
    pub min_pct: Option<f64>,
}

pub struct Burst {
    pub quiet_secs: f64,
    kills: Vec<(String, String)>,
    min_pct: Option<f64>,
    last_t: Option<f64>,
}

impl Burst {
    pub fn new(quiet_secs: f64) -> Self {
        Self {
            quiet_secs,
            kills: Vec::new(),
            min_pct: None,
            last_t: None,
        }
    }

    pub fn feed(&mut self, line: &str, t: f64) {
        let Some(ev) = parse_earlyoom_line(line) else {
            return;
        };
        match ev {
            EarlyoomEvent::Kill { signal, name } => {
                self.kills.push((signal, name));
                self.last_t = Some(t);
            }
            EarlyoomEvent::MemAvail { avail_pct } if !self.kills.is_empty() => {
                self.min_pct = Some(match self.min_pct {
                    None => avail_pct,
                    Some(cur) => cur.min(avail_pct),
                });
            }
            EarlyoomEvent::MemAvail { .. } => {}
        }
    }

    pub fn is_ready(&self, t: f64) -> bool {
        !self.kills.is_empty() && self.last_t.map(|lt| t - lt >= self.quiet_secs).unwrap_or(false)
    }

    pub fn flush(&mut self) -> BurstSummary {
        let signals = self.kills.len();
        let sigkill = self.kills.iter().filter(|(s, _)| s == "SIGKILL").count();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for (_, name) in self.kills.drain(..) {
            *counts.entry(name).or_insert(0) += 1;
        }
        let mut names: Vec<(String, usize)> = counts.into_iter().collect();
        names.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        names.truncate(5);
        let min_pct = self.min_pct.take();
        self.last_t = None;
        BurstSummary {
            signals,
            sigkill,
            names,
            min_pct,
        }
    }
}

pub fn format_burst_message(summary: &BurstSummary, gpu: &[(String, f64, String)]) -> String {
    let who = summary
        .names
        .iter()
        .map(|(n, c)| format!("{n}x{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let pct = summary
        .min_pct
        .map(|p| format!("; memoria libre minima {p:.1} %"))
        .unwrap_or_default();
    let base = format!(
        "earlyoom mato {} procesos ({} con SIGKILL): {}{}.",
        summary.signals, summary.sigkill, who, pct
    );
    if gpu.is_empty() {
        return format!("{base} GPU: sin consumidores legibles.");
    }
    let top = gpu
        .iter()
        .map(|(n, gib, lbl)| format!("{n} {gib:.1} GiB (lanzado_por={lbl})"))
        .collect::<Vec<_>>()
        .join("; ");
    format!("{base} Mayor GPU ahora: {top}")
}

fn gpu_culprits() -> Vec<(String, f64, String)> {
    let Some((0, stdout, _)) = run_cmd(
        "nvidia-smi",
        &[
            "--query-compute-apps=pid,used_memory",
            "--format=csv,noheader,nounits",
        ],
    ) else {
        return Vec::new();
    };
    let mut rows: Vec<(u64, u64)> = stdout
        .lines()
        .filter_map(|line| {
            let (pid_s, mib_s) = line.split_once(',')?;
            Some((mib_s.trim().parse().ok()?, pid_s.trim().parse().ok()?))
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    rows.truncate(3);

    rows.into_iter()
        .map(|(mib, pid)| {
            let mut name = format!("pid {pid}");
            let mut label = "?".to_string();
            if let Ok(cg) = fs::read_to_string(format!("/proc/{pid}/cgroup"))
                && let Some(idx) = cg.find("docker-")
            {
                let rest = &cg[idx + "docker-".len()..];
                if rest.len() >= 12 && rest[..12].bytes().all(|b| b.is_ascii_hexdigit()) {
                    let cid = &rest[..12];
                    if let Some((0, info, _)) = run_cmd(
                        "docker",
                        &[
                            "inspect",
                            "--format",
                            "{{.Name}}|{{index .Config.Labels \"lanzado_por\"}}",
                            cid,
                        ],
                    ) {
                        let trimmed = info.trim();
                        if let Some((n, e)) = trimmed.split_once('|') {
                            let clean_n = n.trim_start_matches('/');
                            if !clean_n.is_empty() {
                                name = clean_n.to_string();
                            }
                            label = if e.is_empty() {
                                "sin etiqueta".to_string()
                            } else {
                                e.to_string()
                            };
                        }
                    }
                }
            }
            (name, mib as f64 / 1024.0, label)
        })
        .collect()
}

fn read_ntfy_url() -> Option<String> {
    let raw = fs::read_to_string(home_dir().join(".config/blackbox/ntfy_url")).ok()?;
    let trimmed = raw.trim();
    if trimmed.starts_with("https://") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn send_ntfy(url: &str, message: &str) -> Result<bool, String> {
    let mut child = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--max-time",
            "10",
            "--max-redirs",
            "0",
            "-X",
            "POST",
            "-H",
            "Title: bb-earlyoom",
            "-H",
            "Priority: high",
            "-H",
            "Tags: skull",
            "--data-binary",
            message,
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let escaped = url.replace('\\', "\\\\").replace('"', "\\\"");
        writeln!(stdin, "url = \"{escaped}\"").map_err(|e| format!("write curl config: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("wait curl: {e}"))?;
    Ok(out.status.success())
}

pub fn run_aviso_earlyoom() -> i32 {
    let mut child = match Command::new("journalctl")
        .args(["-u", "earlyoom", "-f", "-n", "0", "-o", "cat"])
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            eprintln!("aviso-earlyoom: failed to spawn journalctl: {err}");
            return 1;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        return 1;
    };

    let (tx, rx) = mpsc::channel::<Option<String>>();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(l) => {
                    if tx.send(Some(l)).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(None);
    });

    let start = Instant::now();
    let mut burst = Burst::new(QUIET_SECS);
    loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Some(line)) => burst.feed(&line, start.elapsed().as_secs_f64()),
            Ok(None) => {
                let _ = child.wait();
                return 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return 1,
        }
        let now = start.elapsed().as_secs_f64();
        if burst.is_ready(now) {
            let summary = burst.flush();
            let mode = read_switch_mode(SWITCH_NAME);
            if mode != Mode::Off {
                let msg = format_burst_message(&summary, &gpu_culprits());
                let mut row: Value = json!({
                    "modo": mode.as_str(),
                    "habria_avisado": true,
                    "mensaje": msg,
                    "senales": summary.signals,
                    "enviado": false,
                });
                if mode == Mode::Actuar {
                    match read_ntfy_url() {
                        None => row["error"] = json!("sin ~/.config/blackbox/ntfy_url"),
                        Some(url) => match send_ntfy(&url, &msg) {
                            Ok(ok) => row["enviado"] = json!(ok),
                            Err(err) => row["error"] = json!(err),
                        },
                    }
                }
                if let Err(err) = registra_switch(SWITCH_NAME, row, None) {
                    eprintln!("aviso-earlyoom: failed to write log: {err}");
                }
            }
        }
    }
}
