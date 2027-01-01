//! The production host: the heartbeat's own reads plus the two auxiliary threads.
//!
//! `observer` does what may take long or hang (X latency, ladder, origin). `recorder` does what
//! is short and time-bound (confined-stall record, collapse map), so a ladder turn in progress
//! cannot make it miss its second. The heartbeat thread waits for neither, except for the
//! confined-stall record.

use super::confinement::{Confinement, ConfinementDecision, parse_psi_full_avg10};
use super::files::format_time_iso_and_day;
use super::identity::Access;
use super::ladder::{Ladder, LadderState, Pin, ProtectedList, pin_process};
use super::memory_map::{self, MAP_DEADLINE_S, Mapper};
use super::origin::Origin;
use super::process::Bounded;
use super::worker::{Logger, Worker, flush_journal};
use super::{
    Desktop, Host, PROBE_BYTES, PROBE_INTERVAL_S, PSI_ACT_SONDAS, Paths, latency_line, notify_to,
    probe,
};
use serde_json::json;
use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// How long the heartbeat waits for the record that earns a confined-stall pet.
pub const CONFIRM_WAIT_S: f64 = 1.0;
/// A job running longer than this is announced as stuck.
pub const STUCK_AFTER_S: f64 = 60.0;
const QUEUE: usize = 4;
/// One sampling interval: older observations cannot establish current pressure.
pub const MAX_PSI_AGE_S: f64 = PROBE_INTERVAL_S;

pub struct Observer {
    pub paths: Paths,
    pub access: Access,
    pub logger: Logger,
    pub protected: ProtectedList,
    pub origin: Origin,
    pub desktop: Desktop,
    pub pin: Pin,
    pub ladder: LadderState,
    mapper: Mapper,
    xset: Bounded,
}

impl Observer {
    fn announce(&mut self) {
        let refused = self
            .access
            .apply(&mut std::process::Command::new("/usr/bin/true"))
            .err();
        if let Some(reason) = self.origin.unavailable().or(refused) {
            (self.logger)(&format!(
                "[bb-usable] ORIGEN NO CARGADO ({reason}): el escalon decide y actua igual, pero \
                 el origen de cada proceso queda NOT_COLLECTED"
            ));
        }
        (self.logger)(&format!("[bb-usable] {}", self.protected.origin_line));
        (self.logger)(&format!(
            "[bb-usable] auxiliary identity: {}",
            self.access.describe()
        ));
    }

    /// One turn of the ladder at `now` seconds since start.
    pub fn climb(&mut self, psi: Option<f64>, now: f64) {
        let mut ladder = Ladder {
            paths: &self.paths,
            protected: &self.protected,
            origin: &mut self.origin,
            mapper: &self.mapper,
            access: &self.access,
            logger: &self.logger,
            pin: self.pin,
        };
        self.ladder = ladder.step(psi, self.ladder, now);
    }

    fn turn(&mut self, psi: Option<f64>, taken: Instant, now: f64) {
        // Observation only: desktop latency takes part in no decision.
        let latency = self.desktop.latency_ms(&mut self.xset, &self.access);
        (self.logger)(&latency_line(latency));
        if taken.elapsed().as_secs_f64() > MAX_PSI_AGE_S {
            (self.logger)("[bb-usable] stale PSI sample: ladder turn skipped");
            return;
        }
        self.climb(psi, now);
    }

    fn collapse_origin(&mut self) {
        let record = self
            .origin
            .capture("colapso", &[], &self.paths.data, &self.access);
        if let Some(reason) = record.get("motivo_fallo_escritura") {
            (self.logger)(&format!(
                "[bb-usable] origen del COLAPSO no registrado: {reason}"
            ));
        }
    }
}

pub struct Recorder {
    paths: Paths,
    access: Access,
    logger: Logger,
    mapper: Mapper,
}

impl Recorder {
    fn confinement(&self, previous: usize, deadline: Instant) -> (ConfinementDecision, usize) {
        Confinement {
            data: &self.paths.data,
            cgroup_root: &self.paths.cgroup_root,
            proc_root: &self.paths.proc_root,
            access: &self.access,
            logger: &self.logger,
        }
        .step(previous, deadline)
    }

    /// One map per declared collapse; the deadline counts from the declaration.
    fn collapse_map(&self, ts: &str, declared: Instant) {
        let left = Duration::from_secs_f64(MAP_DEADLINE_S).saturating_sub(declared.elapsed());
        let (root, classes) = (
            self.paths.cgroup_root.clone(),
            self.paths.repo.join("data/rangos_memoria.json"),
        );
        let map = self
            .mapper
            .bounded(left, move || memory_map::for_collapse(&root, &classes));
        if map["estado"] == "NOT_COLLECTED" {
            (self.logger)(&format!(
                "[bb-usable] mapa de memoria del COLAPSO NOT_COLLECTED: {}",
                map["motivo"].as_str().unwrap_or("sin detalle")
            ));
        }
        let path = self
            .paths
            .data
            .join("escalon")
            .join(format!("{}.jsonl", ts.get(..10).unwrap_or("1970-01-01")));
        let row = json!({"ts": ts, "evento": "COLAPSO", "mapa_memoria": map});
        if let Err(err) = self.access.append(&path, &row) {
            (self.logger)(&format!(
                "[bb-usable] mapa de memoria del COLAPSO NOT_COLLECTED: publicación sin confirmar \
                 ({err})"
            ));
        }
    }
}

pub struct Live {
    pub paths: Paths,
    pub interval: Duration,
    pub notify_socket: Option<OsString>,
    pub logger: Logger,
    pub stuck_after: Duration,
    pub observer: Worker<Observer>,
    pub recorder: Worker<Recorder>,
    start: Instant,
    psi_taken: Option<Instant>,
    turn_queued: Arc<AtomicBool>,
    map_declared: bool,
    stuck: [bool; 2],
}

impl Live {
    /// Starts both auxiliaries. Who they run as is asked on their own threads: the user database
    /// and the data path may hang.
    pub fn new(paths: Paths, notify_socket: Option<OsString>, logger: Logger) -> Self {
        let observer = {
            let (paths, logger) = (paths.clone(), logger.clone());
            Worker::spawn("observer", QUEUE, logger.clone(), move || {
                let access = Access::resolve(&paths.data);
                access.adopt_on_this_thread()?;
                Ok(Observer {
                    protected: ProtectedList::load(
                        &paths.repo.join("data/procesos_protegidos.json"),
                    ),
                    origin: Origin::python(&paths),
                    desktop: Desktop::from_env(),
                    pin: pin_process,
                    ladder: LadderState::default(),
                    mapper: Mapper::default(),
                    xset: Bounded::default(),
                    paths,
                    access,
                    logger,
                })
            })
        };
        let recorder = {
            let (paths, logger) = (paths.clone(), logger.clone());
            Worker::spawn("recorder", QUEUE, logger.clone(), move || {
                let access = Access::resolve(&paths.data);
                access.adopt_on_this_thread()?;
                Ok(Recorder {
                    paths,
                    access,
                    logger,
                    mapper: Mapper::default(),
                })
            })
        };
        Self {
            paths,
            interval: Duration::from_secs_f64(PROBE_INTERVAL_S),
            notify_socket,
            logger,
            stuck_after: Duration::from_secs_f64(STUCK_AFTER_S),
            observer,
            recorder,
            start: Instant::now(),
            psi_taken: None,
            turn_queued: Arc::default(),
            map_declared: false,
            stuck: [false; 2],
        }
    }

    fn dropped(&self, worker: &str, job: &str) {
        (self.logger)(&format!(
            "[bb-usable] auxiliary '{worker}' cannot take work: {job} dropped"
        ));
    }

    /// Once per episode, from the heartbeat thread, without waiting for anything.
    fn report_stuck(&mut self) {
        let busy = [
            (self.observer.name, self.observer.busy_for()),
            (self.recorder.name, self.recorder.busy_for()),
        ];
        for (seen, (name, busy)) in self.stuck.iter_mut().zip(busy) {
            match busy {
                Some(time) if time >= self.stuck_after && !*seen => {
                    *seen = true;
                    (self.logger)(&format!(
                        "[bb-usable] auxiliary '{name}' stuck for {:.0}s: its work is paused; the \
                         PSI and probe heartbeat goes on",
                        time.as_secs_f64()
                    ));
                }
                None if *seen => {
                    *seen = false;
                    (self.logger)(&format!("[bb-usable] auxiliary '{name}' is working again"));
                }
                _ => {}
            }
        }
    }
}

impl Host for Live {
    fn sleep(&mut self) -> bool {
        thread::sleep(self.interval);
        true
    }

    fn psi(&mut self) -> Option<f64> {
        self.psi_taken = Some(Instant::now());
        parse_psi_full_avg10(&self.paths.psi)
    }

    fn probe(&mut self) -> f64 {
        match probe(PROBE_BYTES) {
            Ok(seconds) => seconds,
            Err(err) => {
                self.log(&format!("[bb-usable] probe allocation failed: {err}"));
                flush_journal(Duration::from_secs(1));
                std::process::exit(1);
            }
        }
    }

    fn observe(&mut self, psi: Option<f64>) {
        self.report_stuck();
        // At most one turn waits behind the running one: a backlog would act on old samples.
        if self.turn_queued.swap(true, Ordering::SeqCst) {
            return;
        }
        let queued = self.turn_queued.clone();
        let taken = self.psi_taken.take().unwrap_or_else(Instant::now);
        let now = taken.duration_since(self.start).as_secs_f64();
        let accepted = self.observer.submit(move |observer| {
            queued.store(false, Ordering::SeqCst);
            observer.turn(psi, taken, now);
        });
        if !accepted {
            self.turn_queued.store(false, Ordering::SeqCst);
            self.dropped("observer", "latency and ladder turn");
        }
    }

    fn notify(&mut self, state: &str) -> std::io::Result<()> {
        notify_to(self.notify_socket.as_deref(), state)
    }

    fn log(&mut self, line: &str) {
        (self.logger)(line);
    }

    fn announce(&mut self) {
        if !self.observer.submit(Observer::announce) {
            self.dropped("observer", "start-up report");
        }
    }

    fn confined(&mut self, previous: usize) -> (ConfinementDecision, usize) {
        let wait = Duration::from_secs_f64(CONFIRM_WAIT_S);
        let deadline = Instant::now() + wait;
        let (send, receive) = mpsc::sync_channel(1);
        let accepted = self.recorder.submit(move |recorder| {
            let _ = send.send(recorder.confinement(previous, deadline));
        });
        let reply = accepted.then(|| receive.recv_timeout(wait).ok()).flatten();
        reply.unwrap_or_else(|| {
            self.log(
                "[bb-usable] ATASCO CONFINADO fallo (record not confirmed in 1s): se retiene como \
                 siempre",
            );
            (ConfinementDecision::Retain, 0)
        })
    }

    /// Whole-system origin once per declared collapse (the probe that reaches the cut).
    fn collapse_origin(&mut self, sustained: usize) {
        if sustained == PSI_ACT_SONDAS && !self.observer.submit(Observer::collapse_origin) {
            self.dropped("observer", "collapse origin");
        }
    }

    fn collapse_map(&mut self, sustained: usize) {
        if sustained < PSI_ACT_SONDAS || self.map_declared {
            return;
        }
        self.map_declared = true;
        let (ts, _) = format_time_iso_and_day();
        let declared = Instant::now();
        if !self
            .recorder
            .submit(move |recorder| recorder.collapse_map(&ts, declared))
        {
            self.log(
                "[bb-usable] mapa de memoria del COLAPSO NOT_COLLECTED: cola llena; recibo no \
                 persistido",
            );
        }
    }

    fn streak_cleared(&mut self) {
        self.map_declared = false;
    }
}
