//! `bb-watch guardia-gpu`: port of `tools/guardia_gpu.py` (switch `guardia_gpu`).
//!
//! With MemAvailable low for three readings it names the largest labelled GPU container and,
//! only in `actuar`, stops it. A container without a `lanzado_por` label is never touched.

use crate::gpuoom::Mode;
use crate::host::{self, Host, Switch, bounded};
use serde_json::{Value, json};
use std::thread;
use std::time::{Duration, Instant};

const SWITCH: &str = "guardia_gpu";
const LINE_MB: u64 = 20_000;
const SAMPLES: u32 = 3;
const MIN_GPU_GIB: f64 = 8.0;
const COOLDOWN_SECS: f64 = 300.0;
const RETRY_SECS: f64 = 30.0;
const TEXT_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub gib: f64,
    pub launched_by: String,
}

#[derive(Debug, Default)]
pub struct GpuReading {
    /// Largest first.
    pub containers: Vec<Container>,
    /// What could not be read; recorded with the row.
    pub missing: Vec<String>,
}

/// The 64-hex id of the outermost `docker-<id>.scope` component.
fn docker_id(cgroup: &str) -> Option<&str> {
    cgroup.split(['/', '\n']).find_map(|part| {
        part.strip_prefix("docker-")?
            .strip_suffix(".scope")
            .filter(|id| id.len() == 64)
            .filter(|id| id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    })
}

/// The container of a process that `nvidia-smi` listed, `None` outside Docker. A process younger
/// than the query reused the pid, so its cgroup says nothing about that GPU memory.
fn container_of(host: &Host, pid: i32, queried: u64) -> Result<Option<String>, String> {
    let cgroup = host
        .proc_cgroup(pid)
        .ok_or_else(|| format!("cgroup of pid {pid} unreadable"))?;
    let Some(id) = docker_id(&cgroup) else {
        return if cgroup.contains("docker") {
            Err(format!("invalid Docker cgroup for pid {pid}"))
        } else {
            Ok(None)
        };
    };
    match host.proc_stat(pid) {
        Some(stat) if stat.starttime <= queried => Ok(Some(id.to_string())),
        Some(_) => Err(format!("pid {pid} was reused after the GPU query")),
        None => Err(format!("starttime of pid {pid} unreadable")),
    }
}

/// Name and label, accepted only when Docker answers for exactly that id.
fn inspect(host: &Host, id: &str, timeout: Duration) -> Option<(String, String)> {
    let out = host::run(
        &host.docker,
        &[
            "inspect",
            "--format",
            "{{.Id}}|{{.Name}}|{{index .Config.Labels \"lanzado_por\"}}",
            id,
        ],
        None,
        timeout.min(Duration::from_secs(20)),
    )
    .ok()
    .filter(|o| o.code == Some(0))?;
    let mut fields = out.stdout.trim().splitn(3, '|');
    let (answered, name, label) = (fields.next()?, fields.next()?, fields.next()?);
    let name = name.trim_start_matches('/');
    (answered == id && !name.is_empty())
        .then(|| (bounded(name, TEXT_CHARS), bounded(label.trim(), TEXT_CHARS)))
}

/// GPU memory per Docker container. `Err` means `nvidia-smi` gave no reading at all; anything
/// else that could not be verified leaves that container out and is listed in `missing`.
fn read_gpu(host: &Host) -> Result<GpuReading, String> {
    read_gpu_with_budget(host, Duration::from_secs(30))
}

fn read_gpu_with_budget(host: &Host, budget: Duration) -> Result<GpuReading, String> {
    let queried = host::boot_ticks().ok_or("boot clock unreadable")?;
    let (apps, bad, bad_pids) = host.gpu_compute_apps()?;
    let deadline = Instant::now() + budget;
    let mut out = GpuReading::default();
    if bad > 0 {
        out.missing
            .push(format!("{bad} unparsable nvidia-smi rows"));
    }
    // In the order `nvidia-smi` lists them, which is also how ties are broken.
    let mut used: Vec<(String, u64)> = Vec::new();
    for (pid, mib) in apps {
        match container_of(host, pid, queried) {
            Ok(Some(id)) => match used.iter_mut().find(|(known, _)| *known == id) {
                Some((_, total)) => *total = total.saturating_add(mib),
                None => used.push((id, mib)),
            },
            Ok(None) => {}
            Err(why) => out.missing.push(why),
        }
    }
    let mut invalid_ids = Vec::new();
    for pid in bad_pids {
        match host.proc_cgroup(pid) {
            Some(cgroup) => match docker_id(&cgroup) {
                Some(id) => invalid_ids.push(id.to_string()),
                None if cgroup.contains("docker") => out
                    .missing
                    .push(format!("invalid Docker cgroup for pid {pid}")),
                None => {}
            },
            None => out.missing.push(format!("cgroup of pid {pid} unreadable")),
        }
    }
    for (id, mib) in used {
        if invalid_ids.contains(&id) {
            out.missing
                .push(format!("GPU memory unreadable for container {id}"));
            continue;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            out.missing
                .push(format!("inspect budget exhausted for {id}"));
            continue;
        }
        match inspect(host, &id, remaining) {
            Some((name, launched_by)) => out.containers.push(Container {
                name,
                launched_by,
                gib: mib as f64 / 1024.0,
                id,
            }),
            None => out.missing.push(format!("docker inspect {id} unverified")),
        }
    }
    out.containers.sort_by(|a, b| b.gib.total_cmp(&a.gib));
    Ok(out)
}

fn choose(containers: &[Container]) -> Option<&Container> {
    containers
        .iter()
        .find(|c| !c.launched_by.is_empty() && c.gib >= MIN_GPU_GIB)
}

#[derive(Debug, Default)]
pub struct State {
    low: u32,
    last_stop: Option<f64>,
}

impl State {
    /// Counts consecutive low readings; true when it is time to look at the GPU.
    fn observe(&mut self, mem_avail_mb: u64, now: f64) -> bool {
        self.low = if mem_avail_mb < LINE_MB {
            self.low.saturating_add(1)
        } else {
            0
        };
        let cooling = self.last_stop.is_some_and(|t| now - t < COOLDOWN_SECS);
        self.low >= SAMPLES && !cooling
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// One stop, or its simulation. Records unless the switch is off; an attempt writes one row before
/// the effect and one with its outcome.
fn act(
    host: &Host,
    switch: &mut Switch,
    mode: Mode,
    mem_avail_mb: u64,
    gpu: Result<GpuReading, String>,
) -> Value {
    let (reading, failure) = match gpu {
        Ok(reading) => (reading, None),
        Err(err) => (GpuReading::default(), Some(err)),
    };
    let target = choose(&reading.containers);
    let listed: Vec<Value> = reading
        .containers
        .iter()
        .take(4)
        .map(|c| json!([c.name, round1(c.gib), c.launched_by]))
        .collect();
    let mut row = json!({"modo": mode.as_str(), "mem_avail_mb": mem_avail_mb,
        "contenedores": listed, "habria_actuado": target.is_some()});
    if !reading.missing.is_empty() {
        row["no_colectado"] = json!(reading.missing);
    }
    match target {
        None => {
            row["motivo"] = match failure {
                Some(err) => json!(format!("NOT_COLLECTED: {err}")),
                None => json!("ningun contenedor con lanzado_por y GPU suficiente"),
            };
        }
        Some(c) => {
            row["objetivo"] = json!({"id": c.id, "nombre": c.name, "gib": c.gib,
                "lanzado_por": c.launched_by});
        }
    }
    match target {
        Some(c) if mode == Mode::Actuar => {
            let mut intent = row.clone();
            intent["phase"] = json!("intent");
            host.record_switch(SWITCH, intent);
            let mut result = json!({"modo": mode.as_str(), "phase": "result",
                "objetivo": row["objetivo"], "paro": false});
            let (state, warning) = switch.read(host, SWITCH);
            if let Some(warning) = warning {
                eprintln!("bb-watch guardia-gpu: {warning}");
            }
            if state == Ok(Mode::Actuar)
                && host
                    .meminfo_available_kib()
                    .is_some_and(|v| v / 1024 < LINE_MB)
            {
                stop(host, switch, c, mem_avail_mb, &mut result);
            } else {
                result["skipped"] = json!(if state.is_err() {
                    "invalid switch"
                } else if state != Ok(Mode::Actuar) {
                    "the switch is no longer actuar"
                } else {
                    "trigger no longer present"
                });
            }
            host.record_switch(SWITCH, result.clone());
            for key in ["paro", "error", "skipped", "avisado", "error_aviso"] {
                if let Some(value) = result.get(key) {
                    row[key] = value.clone();
                }
            }
        }
        _ => {
            row["paro"] = json!(false);
            if mode != Mode::Off {
                host.record_switch(SWITCH, row.clone());
            }
        }
    }
    row
}

fn stop(host: &Host, switch: &mut Switch, c: &Container, mem_avail_mb: u64, row: &mut Value) {
    // By id, not by name: a name can be taken by a new container between inspect and stop.
    let result = host::run(
        &host.docker,
        &["stop", "-t", "15", &c.id],
        None,
        Duration::from_secs(60),
    );
    let stopped = match result {
        Ok(out) if out.code == Some(0) => true,
        Ok(out) => {
            row["error"] = json!(format!("docker stop rc={:?}", out.code));
            false
        }
        Err(err) => {
            row["error"] = json!(err);
            false
        }
    };
    row["paro"] = json!(stopped);
    let Some(url) = host.ntfy_url() else { return };
    let message = format!(
        "bb detuvo {} ({:.1} GiB de GPU, lanzado_por={}): MemAvailable {mem_avail_mb} MB < {LINE_MB} MB. Resultado: {}.",
        c.name,
        c.gib,
        c.launched_by,
        if stopped {
            "detenido"
        } else {
            "NO se pudo detener"
        }
    );
    let (state, warning) = switch.read(host, SWITCH);
    if let Some(warning) = warning {
        eprintln!("bb-watch guardia-gpu: {warning}");
    }
    if state != Ok(Mode::Actuar) {
        row["avisado"] = json!(false);
        row["error_aviso"] = json!(if state.is_err() {
            "invalid switch"
        } else {
            "the switch is no longer actuar"
        });
        return;
    }
    match host.send_ntfy(&url, "bb-earlyoom", &message) {
        Ok(sent) => row["avisado"] = json!(sent),
        Err(err) => {
            row["avisado"] = json!(false);
            row["error_aviso"] = json!(err);
        }
    }
}

pub struct Guard {
    pub host: Host,
    state: State,
    switch: Switch,
    blind: bool,
}

impl Guard {
    pub fn new(host: Host) -> Self {
        Self {
            host,
            state: State::default(),
            switch: Switch::default(),
            blind: false,
        }
    }

    /// One reading at monotonic second `now`. Returns the row when the GPU was looked at.
    pub fn pass(&mut self, now: f64) -> Option<Value> {
        let (mode, warning) = self.switch.read(&self.host, SWITCH);
        if let Some(warning) = warning {
            eprintln!("bb-watch guardia-gpu: {warning}");
        }
        let mode = mode.unwrap_or(Mode::Off);
        let available = self.host.meminfo_available_kib();
        if available.is_none() && !self.blind {
            eprintln!("bb-watch guardia-gpu: NOT_COLLECTED: MemAvailable; not acting");
        }
        self.blind = available.is_none();
        let (Some(kib), false) = (available, mode == Mode::Off) else {
            // "Consecutive" readings: a gap or an off period starts the count again.
            self.state.low = 0;
            return None;
        };
        let mb = kib / 1024;
        if !self.state.observe(mb, now) {
            return None;
        }
        let row = act(&self.host, &mut self.switch, mode, mb, read_gpu(&self.host));
        // After a stop (or its simulation) wait the whole cooldown; otherwise look again in 30 s.
        let done = row["habria_actuado"] == true && row.get("skipped").is_none();
        self.state.last_stop = Some(if done {
            now
        } else {
            now - COOLDOWN_SECS + RETRY_SECS
        });
        Some(row)
    }

    /// The journal line of a new instance. Outside `off` it reads the whole chain once, without
    /// effects, so that activation can check it before memory is ever low.
    fn armed_line(&self) -> String {
        let mode = self.host.switch_mode(SWITCH);
        let chain = match &mode {
            Ok(Mode::Off) | Err(_) => "not probed".to_string(),
            Ok(_) => match read_gpu(&self.host) {
                Ok(gpu) => format!(
                    "containers={} labelled={} missing={:?}",
                    gpu.containers.len(),
                    gpu.containers
                        .iter()
                        .filter(|c| !c.launched_by.is_empty())
                        .count(),
                    gpu.missing
                ),
                Err(err) => format!("NOT_COLLECTED: {err}"),
            },
        };
        let mode = match mode {
            Ok(mode) => mode.as_str().to_string(),
            Err(why) => format!("invalid ({why})"),
        };
        format!(
            "armed: mode={mode} line={LINE_MB}MB mem_avail_kib={:?} gpu_chain: {chain}",
            self.host.meminfo_available_kib()
        )
    }
}

pub fn run(mut guard: Guard) -> ! {
    eprintln!("bb-watch guardia-gpu: {}", guard.armed_line());
    let start = Instant::now();
    loop {
        guard.pass(start.elapsed().as_secs_f64());
        thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::testing;
    use std::fs;
    use std::path::PathBuf;

    const BIG: &str = "c992f7c4438ec992f7c4438ec992f7c4438ec992f7c4438ec992f7c4438eaaaa";
    const CHAT: &str = "3be89e9310fe3be89e9310fe3be89e9310fe3be89e9310fe3be89e9310fecccc";

    fn inspect_as(cases: &[(&str, &str)]) -> String {
        let arms: String = cases
            .iter()
            .map(|(id, rest)| format!("\"inspect {id}\") echo '{id}|{rest}';; "))
            .collect();
        format!("case \"$1 $4\" in {arms}esac")
    }

    struct World {
        guard: Guard,
        dir: PathBuf,
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    impl World {
        fn new(mode: &str) -> Self {
            let (dir, mut host) = testing::host("gpu");
            testing::switch(&host, SWITCH, mode);
            testing::write(
                &host.proc_root.join("meminfo"),
                "MemAvailable: 12288000 kB\n",
            );
            for (pid, id) in [(100, BIG), (101, BIG), (200, CHAT)] {
                testing::write(
                    &host.proc_root.join(format!("{pid}/cgroup")),
                    &format!("0::/system.slice/docker-{id}.scope\n"),
                );
                testing::write(
                    &host.proc_root.join(format!("{pid}/stat")),
                    &testing::stat_line(pid, "worker", 1, 5),
                );
            }
            testing::write(
                &host.proc_root.join("300/cgroup"),
                "0::/user.slice/app.scope\n",
            );
            host.nvidia_smi = testing::script(
                &dir,
                "nvidia-smi",
                "printf '100, 80000\\n101, 9577\\n200, 35000\\n300, 500\\n'",
            );
            host.docker = testing::script(
                &dir,
                "docker",
                &inspect_as(&[(BIG, "/gpt-runtime|launcher"), (CHAT, "/llmlocal|")]),
            );
            testing::write(
                &host.home.join(".config/blackbox/ntfy_url"),
                "https://ntfy.invalid/topic\n",
            );
            host.curl = testing::script(&dir, "curl", "cat > \"$0.stdin\"; printf 200");
            Self {
                guard: Guard::new(host),
                dir,
            }
        }

        /// Three readings one second apart, starting at `t`.
        fn three(&mut self, t: f64) -> Option<Value> {
            assert_eq!(self.guard.pass(t), None);
            assert_eq!(self.guard.pass(t + 1.0), None);
            self.guard.pass(t + 2.0)
        }

        fn stops(&self) -> Vec<String> {
            testing::calls(&self.guard.host.docker)
                .into_iter()
                .filter(|c| c.starts_with("stop"))
                .collect()
        }

        fn notices(&self) -> usize {
            testing::calls(&self.guard.host.curl).len()
        }

        fn log(&self) -> Vec<Value> {
            testing::rows(
                &self
                    .guard
                    .host
                    .data_dir
                    .join("interruptores/guardia_gpu.jsonl"),
            )
        }
    }

    #[test]
    fn unreadable_gpu_row_excludes_its_whole_container() {
        let mut w = World::new("actuar");
        w.guard.host.nvidia_smi =
            testing::script(&w.dir, "bad-gpu", "printf '100, 9000\\n100, [N/A]\\n'");
        let row = w.three(1.0).unwrap();
        assert_eq!(row["paro"], false);
        assert!(!row["no_colectado"].as_array().unwrap().is_empty());
        assert!(w.stops().is_empty());
    }

    #[test]
    fn unreadable_row_excludes_a_container_even_when_pid_stat_is_unreadable() {
        let mut w = World::new("actuar");
        fs::remove_file(w.guard.host.proc_root.join("101/stat")).unwrap();
        w.guard.host.nvidia_smi =
            testing::script(&w.dir, "bad-stat", "printf '100, 9000\\n101, [N/A]\\n'");
        let row = w.three(1.0).unwrap();
        assert_eq!(row["paro"], false);
        assert!(w.stops().is_empty());
    }

    #[test]
    fn unreadable_row_without_cgroup_does_not_exclude_a_verified_container() {
        let mut w = World::new("actuar");
        w.guard.host.nvidia_smi =
            testing::script(&w.dir, "unattributed", "printf '100, 9000\\n201, [N/A]\\n'");
        let row = w.three(1.0).unwrap();
        assert_eq!(row["paro"], true);
        assert!(
            row["no_colectado"]
                .to_string()
                .contains("cgroup of pid 201 unreadable")
        );
        assert_eq!(w.stops(), [format!("stop -t 15 {BIG}")]);
    }

    #[test]
    fn unreadable_row_outside_docker_does_not_exclude_a_verified_container() {
        let mut w = World::new("actuar");
        w.guard.host.nvidia_smi =
            testing::script(&w.dir, "non-docker", "printf '100, 9000\\n300, [N/A]\\n'");
        let row = w.three(1.0).unwrap();
        assert_eq!(row["paro"], true);
        assert_eq!(w.stops(), [format!("stop -t 15 {BIG}")]);
    }

    #[test]
    fn invalid_final_switch_and_recovered_memory_block_stop() {
        for invalid in [true, false] {
            let mut w = World::new("actuar");
            let changed = if invalid {
                format!(
                    "printf '{{invalid' > '{}'",
                    w.guard.host.data_dir.join("interruptores.json").display()
                )
            } else {
                format!(
                    "printf 'MemAvailable: 30000000 kB\\n' > '{}'",
                    w.guard.host.proc_root.join("meminfo").display()
                )
            };
            w.guard.host.nvidia_smi = testing::script(
                &w.dir,
                "changed",
                &format!("{changed}; printf '100, 9000\\n'"),
            );
            let row = w.three(1.0).unwrap();
            assert!(w.stops().is_empty());
            assert_eq!(
                row["skipped"],
                if invalid {
                    "invalid switch"
                } else {
                    "trigger no longer present"
                }
            );
            if invalid {
                assert!(w.guard.switch.read(&w.guard.host, SWITCH).1.is_none());
            }
        }
    }

    #[test]
    fn an_exhausted_inspect_budget_excludes_remaining_containers() {
        let w = World::new("actuar");
        let reading = read_gpu_with_budget(&w.guard.host, Duration::ZERO).unwrap();
        assert!(reading.containers.is_empty());
        assert!(
            reading
                .missing
                .iter()
                .any(|s| s.contains("inspect budget exhausted"))
        );
        assert!(testing::calls(&w.guard.host.docker).is_empty());
    }

    #[test]
    fn malformed_docker_component_is_reported() {
        let w = World::new("observar");
        testing::write(
            &w.guard.host.proc_root.join("100/cgroup"),
            "0::/docker-bad.scope\n",
        );
        assert!(
            read_gpu(&w.guard.host)
                .unwrap()
                .missing
                .iter()
                .any(|s| s.contains("invalid Docker"))
        );
    }

    #[test]
    fn act_stops_the_largest_labelled_container_records_and_notifies() {
        let mut w = World::new("actuar");
        let row = w.three(100.0).expect("row");
        assert_eq!(w.stops(), [format!("stop -t 15 {BIG}")]);
        assert_eq!(row["paro"], true);
        assert_eq!(row["avisado"], true);
        assert_eq!(row["objetivo"]["nombre"], "gpt-runtime");
        assert_eq!(
            row["contenedores"],
            json!([["gpt-runtime", 87.5, "launcher"], ["llmlocal", 34.2, ""]])
        );
        assert!(row.get("no_colectado").is_none(), "{row}");
        assert_eq!(row["objetivo"]["id"], BIG);
        let config = fs::read_to_string(format!("{}.stdin", w.guard.host.curl[1])).unwrap();
        assert!(config.contains("url = \"https://ntfy.invalid/topic\""));
        assert!(config.contains("header = \"Title: bb-earlyoom\""));
        assert!(config.contains("gpt-runtime") && config.contains("Resultado: detenido."));
        assert!(!testing::calls(&w.guard.host.curl)[0].contains("ntfy"));
        let log = w.log();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0]["phase"], "intent");
        assert!(log[0].get("paro").is_none());
        assert_eq!(log[1]["phase"], "result");
        assert_eq!(log[1]["paro"], true);
        assert_eq!(log[1]["objetivo"]["id"], BIG);
    }

    #[test]
    fn observe_records_what_it_would_stop_without_stopping_or_notifying() {
        let mut w = World::new("observar");
        let row = w.three(100.0).expect("row");
        assert_eq!(row["habria_actuado"], true);
        assert_eq!(row["paro"], false);
        assert!(w.stops().is_empty());
        assert_eq!(w.notices(), 0);
        assert_eq!(w.log().len(), 1);
    }

    #[test]
    fn off_reads_nothing_and_resets_the_count() {
        let mut w = World::new("off");
        for t in 0..5 {
            assert_eq!(w.guard.pass(f64::from(t)), None);
        }
        assert!(testing::calls(&w.guard.host.nvidia_smi).is_empty());
        assert!(w.log().is_empty());
        testing::switch(&w.guard.host, SWITCH, "actuar");
        assert!(w.three(10.0).is_some());
    }

    #[test]
    fn healthy_or_unreadable_memory_breaks_the_streak() {
        for gap in [
            Some("MemAvailable: 30000000 kB\n"),
            Some("MemAvailable: junk\n"),
            None,
        ] {
            let mut w = World::new("actuar");
            let path = w.guard.host.proc_root.join("meminfo");
            let low = fs::read_to_string(&path).unwrap();
            w.guard.pass(1.0);
            w.guard.pass(2.0);
            match gap {
                Some(text) => testing::write(&path, text),
                None => fs::remove_file(&path).unwrap(),
            }
            assert_eq!(w.guard.pass(3.0), None);
            testing::write(&path, &low);
            assert_eq!(w.guard.pass(4.0), None, "{gap:?}");
            assert!(w.stops().is_empty());
        }
    }

    #[test]
    fn cooldown_after_a_stop_and_short_retry_without_a_target() {
        let mut w = World::new("actuar");
        assert!(w.three(100.0).is_some());
        assert_eq!(w.guard.pass(102.0 + COOLDOWN_SECS - 1.0), None);
        assert!(w.guard.pass(102.0 + COOLDOWN_SECS).is_some());
        assert_eq!(w.stops().len(), 2);

        let mut w = World::new("actuar");
        w.guard.host.nvidia_smi = testing::script(&w.dir, "empty", "true");
        assert!(w.three(100.0).is_some());
        assert_eq!(w.guard.pass(102.0 + RETRY_SECS - 1.0), None);
        assert!(w.guard.pass(102.0 + RETRY_SECS).is_some());
    }

    #[test]
    fn unlabelled_or_small_containers_are_never_chosen() {
        let c = |name: &str, gib: f64, label: &str| Container {
            id: name.into(),
            name: name.into(),
            gib,
            launched_by: label.into(),
        };
        let list = [
            c("llmlocal", 90.0, ""),
            c("job", 8.0, "x"),
            c("tiny", 7.9, "y"),
        ];
        assert_eq!(choose(&list).map(|c| c.name.as_str()), Some("job"));
        assert_eq!(choose(&list[..1]), None);
        assert_eq!(choose(&list[2..]), None);
    }

    #[test]
    fn without_the_trigger_or_victim_data_nothing_is_stopped() {
        let cases = [
            ("nvidia-smi", "exit 9", "NOT_COLLECTED: nvidia-smi"),
            ("docker", "exit 1", "ningun contenedor"),
        ];
        for (program, body, reason) in cases {
            let mut w = World::new("actuar");
            let fake = testing::script(&w.dir, &format!("broken-{program}"), body);
            if program == "docker" {
                w.guard.host.docker = fake;
            } else {
                w.guard.host.nvidia_smi = fake;
            }
            let row = w.three(1.0).expect("row");
            assert!(row["motivo"].as_str().unwrap().starts_with(reason), "{row}");
            assert_eq!(row["habria_actuado"], false);
            assert!(w.stops().is_empty());
            assert_eq!(w.notices(), 0);
        }
    }

    #[test]
    fn a_partial_inventory_stops_the_largest_verified_container_and_lists_the_gaps() {
        let mut w = World::new("actuar");
        // The bigger container's processes cannot be verified: one has no cgroup, one a reused pid.
        fs::remove_file(w.guard.host.proc_root.join("100/cgroup")).unwrap();
        testing::write(
            &w.guard.host.proc_root.join("101/stat"),
            &testing::stat_line(101, "worker", 1, u64::MAX),
        );
        w.guard.host.nvidia_smi = testing::script(
            &w.dir,
            "partial",
            "printf '100, 80000\\n101, 9577\\n200, 35000\\n201, [N/A]\\n'",
        );
        w.guard.host.docker = testing::script(
            &w.dir,
            "docker-labelled",
            &inspect_as(&[(BIG, "/gpt-runtime|launcher"), (CHAT, "/job|me")]),
        );
        let row = w.three(1.0).expect("row");
        assert_eq!(w.stops(), [format!("stop -t 15 {CHAT}")]);
        assert_eq!(
            row["no_colectado"],
            json!([
                "1 unparsable nvidia-smi rows",
                "cgroup of pid 100 unreadable",
                "pid 101 was reused after the GPU query",
                "cgroup of pid 201 unreadable"
            ])
        );
    }

    #[test]
    fn a_container_that_docker_does_not_confirm_by_full_id_is_not_a_victim() {
        for answer in [
            format!("echo '{CHAT}|/other|me'"),
            format!("echo '{}|/other|me'", &BIG[..12]),
            "echo '/legacy-shape|me'".to_string(),
        ] {
            let mut w = World::new("actuar");
            let body = format!("case $1 in inspect) {answer};; esac");
            w.guard.host.nvidia_smi = testing::script(&w.dir, "one", "echo '100, 80000'");
            w.guard.host.docker = testing::script(&w.dir, "docker-other", &body);
            let row = w.three(1.0).expect("row");
            assert!(w.stops().is_empty(), "{answer}");
            assert!(
                row["no_colectado"][0]
                    .as_str()
                    .unwrap()
                    .ends_with("unverified")
            );
        }
    }

    #[test]
    fn a_switch_revoked_during_collection_stops_nothing_and_retries_soon() {
        let mut w = World::new("actuar");
        let switches = w.guard.host.data_dir.join("interruptores.json");
        w.guard.host.nvidia_smi = testing::script(
            &w.dir,
            "revoking",
            &format!(
                "printf '%s' '{{\"modos\":{{\"guardia_gpu\":\"off\"}}}}' > '{}'; echo '100, 80000'",
                switches.display()
            ),
        );
        let row = w.three(100.0).expect("row");
        assert!(w.stops().is_empty());
        assert_eq!(w.notices(), 0);
        assert_eq!(row["paro"], false);
        assert_eq!(w.log()[1]["skipped"], "the switch is no longer actuar");
        testing::switch(&w.guard.host, SWITCH, "actuar");
        assert!(w.guard.pass(102.0 + RETRY_SECS - 1.0).is_none());
        assert!(
            w.guard.pass(102.0 + RETRY_SECS).is_some(),
            "no full cooldown"
        );
    }

    #[test]
    fn a_label_is_bounded_in_length_and_characters() {
        let mut w = World::new("observar");
        let long = format!("/job|a\"b{}", "c".repeat(200));
        w.guard.host.docker = testing::script(&w.dir, "docker-long", &inspect_as(&[(BIG, &long)]));
        let row = w.three(1.0).expect("row");
        let label = row["objetivo"]["lanzado_por"].as_str().unwrap();
        assert_eq!(label.len(), TEXT_CHARS);
        assert!(label.starts_with("a?bc"), "{label}");
    }

    #[test]
    fn the_armed_line_reads_the_whole_chain_without_effects() {
        let w = World::new("observar");
        let line = w.guard.armed_line();
        assert!(
            line.contains("containers=2 labelled=1 missing=[]"),
            "{line}"
        );
        assert!(w.stops().is_empty() && w.log().is_empty());
        let off = World::new("off");
        assert!(off.guard.armed_line().contains("not probed"));
        assert!(testing::calls(&off.guard.host.nvidia_smi).is_empty());
    }

    #[test]
    fn a_failed_stop_or_notice_is_recorded_as_such() {
        let mut w = World::new("actuar");
        w.guard.host.docker = testing::script(
            &w.dir,
            "docker-fail",
            "case $1 in inspect) echo \"$4|/job|me\";; stop) exit 1;; esac",
        );
        w.guard.host.curl = testing::script(&w.dir, "curl-fail", "cat >/dev/null; exit 22");
        let row = w.three(1.0).expect("row");
        assert_eq!(row["paro"], false);
        assert_eq!(row["error"], "docker stop rc=Some(1)");
        assert_eq!(row["avisado"], false);
        assert!(row["error_aviso"].as_str().unwrap().starts_with("curl"));
    }

    #[test]
    fn docker_id_is_a_whole_component_with_sixty_four_hex_digits() {
        let path = |tail: &str| format!("0::/system.slice/{tail}\n");
        assert_eq!(docker_id(&path(&format!("docker-{BIG}.scope"))), Some(BIG));
        let nested = path(&format!("docker-{BIG}.scope/x/docker-{CHAT}.scope"));
        assert_eq!(docker_id(&nested), Some(BIG), "the one the host can stop");
        for tail in [
            "docker-proxy.service".to_string(),
            format!("docker-{}.scope", &BIG[..12]),
            format!("docker-{BIG}ab.scope"),
            format!("docker-{BIG}"),
            format!("x-docker-{BIG}.scope"),
            format!("docker-{}.scope", BIG.to_uppercase()),
        ] {
            assert_eq!(docker_id(&path(&tail)), None, "{tail}");
        }
    }
}
