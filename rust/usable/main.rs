pub mod confinado;
pub mod escalon;

pub use confinado::{
    ConfinementClass, ConfinementDecision, ConfinementMode, SlicePressures, classify_pressures,
    confinement_decision, step_confinement,
};

use confinado::{
    CONFINADO_MAX_SONDAS, PSI_ACT_FULL_AVG10, parse_psi_full_avg10, paso_confinado,
};
use escalon::{EstadoEscalon, ProtectedList, default_protected_path, paso_escalon};
use std::env;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub const PROBE_INTERVAL_S: f64 = 30.0;
pub const PROBE_DEADLINE_S: f64 = 300.0;
pub const PROBE_BYTES: usize = 64 * 1024 * 1024;
pub const PAGE_BYTES: usize = 4096;
pub const PSI_ACT_SOSTENIDO_S: f64 = 300.0;
pub const PSI_ACT_SONDAS: usize = 10;
pub const BAJAS_PARA_CORTAR: usize = 2;

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub psi_full_avg10: Option<f64>,
    pub probe_seconds: f64,
    pub confinement_mode: ConfinementMode,
    pub pressures: SlicePressures,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Healthy,
    HighPsi,
    LowPsiRetainsStreak,
    Recovery,
    UnreadablePsi,
    Collapse,
    ConfinedObserve,
    ConfinedActHypothetical,
    LateProbe,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StepResult {
    pub outcome: Outcome,
    pub simulated_watchdog_notification: bool,
    pub sustained_high: usize,
    pub consecutive_lows: usize,
    pub confined_steps: usize,
    pub confinement_decision: Option<ConfinementDecision>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    sustained_high: usize,
    consecutive_lows: usize,
    confined_steps: usize,
}

pub fn step(state: &mut State, sample: Sample) -> StepResult {
    let outcome;
    let mut notify = false;
    let mut confinement_decision = None;
    if sample.probe_seconds > PROBE_DEADLINE_S {
        outcome = Outcome::LateProbe;
    } else {
        match sample.psi_full_avg10 {
            None => {
                outcome = Outcome::UnreadablePsi;
                notify = state.sustained_high < PSI_ACT_SONDAS;
            }
            Some(psi) if psi >= PSI_ACT_FULL_AVG10 => {
                state.sustained_high += 1;
                state.consecutive_lows = 0;
                if state.sustained_high < PSI_ACT_SONDAS {
                    outcome = Outcome::HighPsi;
                    notify = true;
                } else {
                    let (decision, confined_steps, _class) = step_confinement(
                        sample.confinement_mode,
                        sample.pressures,
                        state.confined_steps,
                        CONFINADO_MAX_SONDAS,
                    );
                    state.confined_steps = confined_steps;
                    confinement_decision = Some(decision);
                    match decision {
                        ConfinementDecision::Retain => outcome = Outcome::Collapse,
                        ConfinementDecision::WouldPet => outcome = Outcome::ConfinedObserve,
                        ConfinementDecision::PetInSimulation => {
                            outcome = Outcome::ConfinedActHypothetical;
                            notify = true;
                        }
                    }
                }
            }
            Some(_) => {
                state.consecutive_lows += 1;
                if state.consecutive_lows >= BAJAS_PARA_CORTAR {
                    let recovering_streak = state.sustained_high > 0;
                    state.sustained_high = 0;
                    state.consecutive_lows = 0;
                    state.confined_steps = 0;
                    outcome = if recovering_streak {
                        Outcome::Recovery
                    } else {
                        Outcome::Healthy
                    };
                } else if state.sustained_high > 0 {
                    outcome = Outcome::LowPsiRetainsStreak;
                } else {
                    outcome = Outcome::Healthy;
                }
                notify = state.sustained_high < PSI_ACT_SONDAS;
            }
        }
    }
    StepResult {
        outcome,
        simulated_watchdog_notification: notify,
        sustained_high: state.sustained_high,
        consecutive_lows: state.consecutive_lows,
        confined_steps: state.confined_steps,
        confinement_decision,
    }
}

pub fn notify(state: &str) -> std::io::Result<()> {
    let Some(addr) = env::var_os("NOTIFY_SOCKET") else {
        return Ok(());
    };
    let addr_str = addr.to_string_lossy();
    if addr_str.is_empty() {
        return Ok(());
    }
    let sock = UnixDatagram::unbound()?;
    if let Some(abstract_name) = addr_str.strip_prefix('@') {
        let sock_addr = SocketAddr::from_abstract_name(abstract_name.as_bytes())?;
        sock.connect_addr(&sock_addr)?;
    } else {
        sock.connect(&*addr_str)?;
    }
    sock.send(state.as_bytes())?;
    Ok(())
}

fn probe() -> f64 {
    let start = Instant::now();
    let mut buf = vec![0u8; PROBE_BYTES];
    for off in (0..PROBE_BYTES).step_by(PAGE_BYTES) {
        buf[off] = 1;
    }
    std::hint::black_box(&buf);
    drop(buf);
    start.elapsed().as_secs_f64()
}

fn latencia_x_ms() -> Option<f64> {
    let display = env::var_os("DISPLAY")?;
    if display.is_empty() {
        return None;
    }
    let xset = env::var("BB_USABLE_XSET").unwrap_or_else(|_| "xset".to_owned());
    let timeout_s = env::var("BB_USABLE_X_TIMEOUT_S")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(5.0);
    let deadline = Duration::from_secs_f64(timeout_s);
    let start = Instant::now();
    let mut child = Command::new(&xset)
        .arg("q")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return status
                    .success()
                    .then(|| start.elapsed().as_secs_f64() * 1000.0);
            }
            Ok(None) => {
                if start.elapsed() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Some(timeout_s * 1000.0);
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

fn data_dir() -> PathBuf {
    if let Ok(val) = env::var("BLACKBOX_DATA")
        && !val.is_empty()
    {
        return PathBuf::from(val);
    }
    let home = env::var("HOME").unwrap_or_else(|_| "/tmp".to_owned());
    PathBuf::from(home).join(".local/share/blackbox")
}

#[allow(dead_code)]
fn main() {
    if let Err(err) = notify("READY=1") {
        eprintln!("[bb-usable] sd_notify READY=1 failed: {err}");
        std::process::exit(1);
    }
    let first = probe();
    eprintln!(
        "[bb-usable] baseline healthy probe: {:.0} ms for {} MiB -- deadline {:.0}s ({:.0}x)",
        first * 1000.0,
        PROBE_BYTES / (1024 * 1024),
        PROBE_DEADLINE_S,
        PROBE_DEADLINE_S / first.max(1e-6)
    );
    if let Err(err) = notify("WATCHDOG=1") {
        eprintln!("[bb-usable] sd_notify WATCHDOG=1 failed: {err}");
        std::process::exit(1);
    }

    let protected = ProtectedList::load(&default_protected_path());
    eprintln!("[bb-usable] {}", protected.origin_line);

    let psi_path = env::var("BB_USABLE_PSI_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/proc/pressure/memory"));
    let cgroup_root = Path::new("/sys/fs/cgroup");
    let proc_root = Path::new("/proc");

    let start_instant = Instant::now();
    let mut sustained: usize = 0;
    let mut lows: usize = 0;
    let mut confined: usize = 0;
    let mut escalon_state = EstadoEscalon::default();

    loop {
        thread::sleep(Duration::from_secs_f64(PROBE_INTERVAL_S));
        let psi = parse_psi_full_avg10(&psi_path);
        let took = probe();
        let xms = latencia_x_ms();
        match xms {
            None => eprintln!(
                "[bb-usable] desktop latency: no DISPLAY (observation only)"
            ),
            Some(ms) => eprintln!(
                "[bb-usable] desktop latency: {ms:.0} ms (observation only)"
            ),
        }

        let now_s = start_instant.elapsed().as_secs_f64();
        let dd = data_dir();
        escalon_state = paso_escalon(
            psi,
            escalon_state,
            now_s,
            &protected,
            cgroup_root,
            proc_root,
            &dd,
        );

        if took > PROBE_DEADLINE_S {
            eprintln!(
                "[bb-usable] PROBE OVER DEADLINE: {took:.1}s > {PROBE_DEADLINE_S:.0}s (PSI={psi:?}) -- watchdog not petted"
            );
            continue;
        }

        let pet = match psi {
            None => {
                eprintln!(
                    "[bb-usable] PSI UNREADABLE -- streak remains {sustained}/{PSI_ACT_SONDAS}"
                );
                if sustained >= PSI_ACT_SONDAS {
                    eprintln!(
                        "[bb-usable] collapse remains declared and PSI unreadable -- watchdog not petted"
                    );
                    false
                } else {
                    true
                }
            }
            Some(val) if val >= PSI_ACT_FULL_AVG10 => {
                sustained += 1;
                lows = 0;
                if sustained >= PSI_ACT_SONDAS {
                    let (decision, new_confined) =
                        paso_confinado(confined, &dd, cgroup_root, proc_root);
                    confined = new_confined;
                    match decision {
                        ConfinementDecision::PetInSimulation => {
                            eprintln!(
                                "[bb-usable] CONFINED STALL in app.slice: PSI={val:.1} sustained {:.0}s -- petting watchdog ({confined}/{CONFINADO_MAX_SONDAS})",
                                sustained as f64 * PROBE_INTERVAL_S
                            );
                            true
                        }
                        ConfinementDecision::WouldPet => {
                            eprintln!(
                                "[bb-usable] CONFINED STALL in app.slice (observe): would have petted ({confined}/{CONFINADO_MAX_SONDAS}); NOT petting"
                            );
                            false
                        }
                        ConfinementDecision::Retain => {
                            eprintln!(
                                "[bb-usable] COLLAPSE: PSI={val:.1} >= {PSI_ACT_FULL_AVG10:.0} sustained {:.0}s >= {PSI_ACT_SOSTENIDO_S:.0}s (probe {:.0} ms) -- NOT petting watchdog",
                                sustained as f64 * PROBE_INTERVAL_S,
                                took * 1000.0
                            );
                            false
                        }
                    }
                } else {
                    eprintln!(
                        "[bb-usable] PSI={val:.1} >= {PSI_ACT_FULL_AVG10:.0} -- streak {sustained}/{PSI_ACT_SONDAS} ({:.0}s/{PSI_ACT_SOSTENIDO_S:.0}s), probe {:.0} ms",
                        sustained as f64 * PROBE_INTERVAL_S,
                        took * 1000.0
                    );
                    true
                }
            }
            Some(val) => {
                lows += 1;
                if lows >= BAJAS_PARA_CORTAR {
                    if sustained > 0 {
                        eprintln!(
                            "[bb-usable] PSI dropped to {val:.1} for {lows} probes ({:.0}s): streak of {:.0}s cleared",
                            lows as f64 * PROBE_INTERVAL_S,
                            sustained as f64 * PROBE_INTERVAL_S
                        );
                    }
                    sustained = 0;
                    lows = 0;
                    confined = 0;
                } else if sustained > 0 {
                    eprintln!(
                        "[bb-usable] PSI dropped to {val:.1}, single low probe does not clear streak {sustained}/{PSI_ACT_SONDAS} (need {BAJAS_PARA_CORTAR})"
                    );
                }
                sustained < PSI_ACT_SONDAS
            }
        };

        if pet {
            if let Err(err) = notify("WATCHDOG=1") {
                eprintln!("[bb-usable] sd_notify WATCHDOG=1 failed: {err}");
                std::process::exit(1);
            }
        }
    }
}
