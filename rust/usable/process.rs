//! Children with one deadline over launch, output and exit, a capped output and their own
//! process group, which is always killed and collected.

use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long a killed child may take to die before it is left to be collected later.
const COLLECT_S: Duration = Duration::from_millis(500);

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The previous child has not died yet; nothing new is launched on top of it.
    Stuck,
    Timeout,
    OverCap,
    Io(String),
}

#[derive(Default)]
pub struct Bounded {
    stuck: Option<Child>,
}

impl Bounded {
    /// `command` keeps its own stdout choice: piped output is captured up to `cap` bytes.
    pub fn run(
        &mut self,
        command: &mut Command,
        deadline: Duration,
        cap: usize,
    ) -> Result<(ExitStatus, Vec<u8>), Failure> {
        if let Some(child) = self.stuck.as_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                return Err(Failure::Stuck);
            }
            self.stuck = None;
        }
        let limit = Instant::now() + deadline;
        let mut child = command
            .process_group(0)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .current_dir("/")
            .spawn()
            .map_err(|e| Failure::Io(e.to_string()))?;
        let output = drain(&mut child, limit, cap);
        // The leader is not collected yet, so its pid still names the group: descendants die too.
        // SAFETY: plain system call on the group this function created.
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
        let status = self.collect(child);
        let output = output?;
        status
            .map(|status| (status, output))
            .ok_or(Failure::Timeout)
    }

    fn collect(&mut self, mut child: Child) -> Option<ExitStatus> {
        let limit = Instant::now() + COLLECT_S;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) if Instant::now() < limit => thread::sleep(Duration::from_millis(5)),
                _ => {
                    // Uninterruptible sleep: keep the handle and collect it before the next launch.
                    self.stuck = Some(child);
                    return None;
                }
            }
        }
    }
}

/// Reads until the output closes and the leader has exited, without collecting it.
fn drain(child: &mut Child, limit: Instant, cap: usize) -> Result<Vec<u8>, Failure> {
    let failed = |e: io::Error| Failure::Io(e.to_string());
    let mut pipe = child.stdout.take();
    if let Some(pipe) = &pipe {
        // SAFETY: the descriptor is open and owned by `pipe`.
        let ok = unsafe {
            let flags = libc::fcntl(pipe.as_raw_fd(), libc::F_GETFL);
            flags >= 0
                && libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
        };
        if !ok {
            return Err(failed(io::Error::last_os_error()));
        }
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if pipe.is_none() && exited(child) {
            return Ok(out);
        }
        let left = limit.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Failure::Timeout);
        }
        let Some(open) = pipe.as_mut() else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        let mut fd = libc::pollfd {
            fd: open.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let wait = i32::try_from(left.as_millis() + 1).unwrap_or(i32::MAX);
        // SAFETY: one live pollfd.
        unsafe { libc::poll(&mut fd, 1, wait) };
        match open.read(&mut chunk) {
            Ok(0) => pipe = None,
            Ok(n) if out.len() + n > cap => return Err(Failure::OverCap),
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(failed(e)),
        }
    }
}

fn exited(child: &Child) -> bool {
    // SAFETY: `info` is plain data that waitid fills; WNOWAIT leaves the child to be collected.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let rc = libc::waitid(
            libc::P_PID,
            child.id(),
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        );
        rc == 0 && info.si_pid() != 0
    }
}
