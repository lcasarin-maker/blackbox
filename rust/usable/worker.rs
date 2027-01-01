//! Bounded queues off the heartbeat thread. Submitting never blocks: a stuck auxiliary costs
//! its own work and is announced, not the watchdog pet.

use std::io::Write;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// Shared journal sink. Never blocks and never panics.
pub type Logger = Arc<dyn Fn(&str) + Send + Sync>;

const JOURNAL_LINES: usize = 1024;

enum Line {
    Text(String),
    Flush(SyncSender<()>),
}

static JOURNAL: OnceLock<Option<SyncSender<Line>>> = OnceLock::new();
static DROPPED: AtomicUsize = AtomicUsize::new(0);

fn write_line(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

fn journal() -> Option<&'static SyncSender<Line>> {
    JOURNAL
        .get_or_init(|| {
            let (send, receive) = mpsc::sync_channel::<Line>(JOURNAL_LINES);
            thread::Builder::new()
                .name("journal".to_owned())
                .spawn(move || {
                    for line in receive {
                        let lost = DROPPED.swap(0, Ordering::Relaxed);
                        if lost > 0 {
                            write_line(&format!("[bb-usable] {lost} journal lines dropped"));
                        }
                        match line {
                            Line::Text(text) => write_line(&text),
                            Line::Flush(done) => {
                                let _ = done.send(());
                            }
                        }
                    }
                })
                .ok()
                .map(|_| send)
        })
        .as_ref()
}

/// A stalled journald blocks the writer thread only.
pub fn stderr_logger() -> Logger {
    Arc::new(|line| match journal() {
        Some(send) => {
            if send.try_send(Line::Text(line.to_owned())).is_err() {
                DROPPED.fetch_add(1, Ordering::Relaxed);
            }
        }
        None => write_line(line),
    })
}

/// Waits up to `timeout` for the lines already queued, before the process exits.
pub fn flush_journal(timeout: Duration) {
    let Some(send) = journal() else { return };
    let (done, wait) = mpsc::sync_channel(1);
    if send.try_send(Line::Flush(done)).is_ok() {
        let _ = wait.recv_timeout(timeout);
    }
}

type Job<S> = Box<dyn FnOnce(&mut S) + Send>;

pub struct Worker<S> {
    pub name: &'static str,
    jobs: Option<SyncSender<Job<S>>>,
    epoch: Instant,
    /// Milliseconds since `epoch`, plus one, at which the running job started; 0 when idle.
    busy: Arc<AtomicU64>,
}

impl<S: 'static> Worker<S> {
    /// `init` runs on the new thread; the state never leaves it. A worker whose `init` fails
    /// runs nothing, which every caller already treats as "not done".
    pub fn spawn(
        name: &'static str,
        capacity: usize,
        logger: Logger,
        init: impl FnOnce() -> Result<S, String> + Send + 'static,
    ) -> Self {
        let (jobs, queue) = mpsc::sync_channel::<Job<S>>(capacity);
        let epoch = Instant::now();
        let busy = Arc::new(AtomicU64::new(0));
        let (running, log) = (busy.clone(), logger.clone());
        let started = thread::Builder::new().name(name.to_owned()).spawn(move || {
            let mut state = match init() {
                Ok(state) => state,
                Err(why) => {
                    log(&format!(
                        "[bb-usable] auxiliary '{name}' did not start: {why}"
                    ));
                    return;
                }
            };
            for job in queue {
                running.store(epoch.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
                let run = std::panic::AssertUnwindSafe(|| job(&mut state));
                if std::panic::catch_unwind(run).is_err() {
                    log(&format!("[bb-usable] auxiliary '{name}': a job panicked"));
                }
                running.store(0, Ordering::Relaxed);
            }
        });
        if let Err(err) = &started {
            logger(&format!(
                "[bb-usable] auxiliary '{name}' did not start: {err}"
            ));
        }
        Self {
            name,
            jobs: started.is_ok().then_some(jobs),
            epoch,
            busy,
        }
    }

    /// `false` when the queue is full or the worker is gone. Never blocks.
    pub fn submit(&self, job: impl FnOnce(&mut S) + Send + 'static) -> bool {
        self.jobs.as_ref().is_some_and(|jobs| {
            !matches!(
                jobs.try_send(Box::new(job)),
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_))
            )
        })
    }

    pub fn busy_for(&self) -> Option<Duration> {
        let since = self.busy.load(Ordering::Relaxed);
        (since > 0).then(|| {
            self.epoch
                .elapsed()
                .saturating_sub(Duration::from_millis(since - 1))
        })
    }

    /// Waits until everything queued before this call has run. For tests and shutdown.
    pub fn settle(&self, timeout: Duration) -> bool {
        let limit = Instant::now() + timeout;
        let (done, wait) = mpsc::sync_channel(1);
        loop {
            let done = done.clone();
            if self.submit(move |_| {
                let _ = done.send(());
            }) {
                break;
            }
            if Instant::now() >= limit {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        wait.recv_timeout(limit.saturating_duration_since(Instant::now()))
            .is_ok()
    }
}
