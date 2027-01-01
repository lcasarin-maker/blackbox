# blackbox

Prevention, diagnosis and recovery for NVIDIA GB10-class AI workstations — DGX
Spark, ASUS Ascent GX10, Gigabyte AI TOP ATOM, and the other partner boxes built
on the same chip. Born in response to crashes and hangs, `blackbox` aims to
prevent recurrence and resolve failures. It combines bounded interventions,
forensic capture and checks that show which instruments are armed before the
next incident. Each protection claim depends on the mechanism's verified
coverage. The CUDA containment gap described below now has a working, patched
mitigation with declared limits (pinned and managed memory are not charged).

This hardware class is new enough that a lot of the failure modes are still
being figured out in public, one NVIDIA forum thread at a time: silent
shutdowns under load, GPUs that fall back to CPU with no error, USB
controllers that die, unified memory that reports numbers `nvidia-smi`
can't explain. `blackbox` exists so the *next* failure on one of these boxes
leaves evidence, instead of another "it just turned off, no idea why" thread.

---

## Why this exists

On 2026-09-07 a GUI application on one of these machines hung: main process
alive, window on screen, **zero renderer processes**, and a stale
`SingletonLock` making every relaunch fail silently.

The post-mortem ruled out everything measurable — no RAM OOM, no segfault, no
thermal throttle, GPU responsive, temperatures at 62–79°C against a 104°C
trip point — and **never reached root cause**, because `ulimit -c` was 0 and
`systemd-coredump` wasn't installed. The renderer died and left nothing
behind.

That gap — instrumentation that isn't armed until after you needed it — is
what this repo closes. Not just for that one incident: browsing the NVIDIA
developer forum turns up the same shape of problem over and over on this
hardware class (see [Known failure classes](#known-failure-classes-in-the-wild)
below), usually closed as "reflash and hope" because nobody captured a core
dump, an Xid code, or a PCIe AER log at the moment it happened.

## Hardware this targets

Built and tested on a **Gigabyte AI TOP ATOM** (NVIDIA GB10, 20 aarch64
cores, 121 GB unified memory, Ubuntu 24.04) — the same chip shared by:

- NVIDIA DGX Spark
- ASUS Ascent GX10
- Gigabyte AI TOP ATOM
- other OEM boxes built on the same GB10 module

Most of the forensic logic (Xid codes, PCIe/AER, xHCI, unified-memory
quirks, PSI) is GB10-specific, not DGX-Spark-brand-specific — it should work
unmodified on any box built on this chip. Issues and PRs from other GB10
hardware are welcome; see [Contributing](#contributing).

---

## Usage

```
bb status              which instrument is armed and which isn't
bb status clock lock   check declared vs driver-confirmed GPU clock range
bb scan ["since X"]    failure report over a time window (default: "2 hours ago")
bb incident [boot]     per-incident report in the NVIDIA #1358 community format
bb reboots             cause of each reboot, one by one
bb snapshot [reason]   full forensic dump, right now
bb hw                  hardware inventory and applied limits
bb drift               diff between what's adopted in the repo and what's deployed (exit != 0 on drift; runs daily via blackbox-drift.timer)
bb protect             raise the core-dump limit on processes already running (prlimit)
bb who [pid]           which processes are heavy and WHO launched them (unit, parent, cwd)
bb sample              one sample (fired by the per-minute timer)
bb dmem-tope [--estado] evaluate or apply dmem.max + check memory.max isolation for engine vs user slice
bb gpumem [--cabe GiB] GPU memory per cgroup/container (needs the patched module); "does it fit?"
bb reloj [--prueba]    detects the stuck GPU clock (500-800 MHz, zero throttle reasons); also runs at boot (observe mode)
bb limita              launches a command under the HAMi-core CUDA limiter, refusing to start without a limit
bb huella              host fingerprint with change detection (OS/OTA, kernel, driver, CX7 firmware, apt sources, USB, watchdog); observe mode
bb canario             functional canary of the local inference engine (model name, strict JSON, tool call); observe mode
bb gpumem-historial    per-container GPU-memory history with peaks (needs the patched module); observe mode
bb install             install the user timers (per-minute sampling, daily drift check)
```

---

## Native Rust components

Critical collection and guard paths are implemented as standalone Rust binaries in
`Cargo.toml` (zero Python startup overhead when the host is already under memory
pressure):

| Binary | Role |
|---|---|
| `bb-usable` | Desktop/host usability watchdog with `escalon` (graduated response), `confinado` (confined `app.slice` stall detection that keeps petting the hardware watchdog instead of rebooting a healthy system), and systemd watchdog supervision. |
| `bb-sample` | Native `/proc` and cgroup v2 sampler with zero subprocess forks, appending JSONL samples atomically under `flock` to `$BLACKBOX_DATA/samples/YYYY-MM-DD.jsonl`. |
| `bb-disco` | Read-only disk capacity watchdog with hysteresis, lightweight disk-growth attribution (hot-directory deltas and `/proc/<pid>/io` net writes), `crash-trend` (accelerating reboot-streak detector over `reboots.jsonl`), and `wd-ttl` (read-only `EXPIRES` / TTL check for staging and quarantine directories). |
| `bb-gateway` | Local inference engine container launcher (`ai-llmlocal.service` via `bb-gateway serve`, isolating `llmlocal` under `bbllmlocal.slice` with JSON config validation and `--dry-run`) plus `canario` loopback health probe. |
| `bb-watch` | Consolidated guard combining `gpuoom` (non-blocking `/proc/meminfo` + memory PSI OOM guard with `interruptores.json` mode, JSONL audit log, `--daemon` 3s sustained debounce, and strict victim priority: labeled non-protected containers first, `llmlocal` only when critical, protected/desktop processes never) and `thermal` (`bb-watch-thermal.service`: unified reader over `atom_gpu_telemetry.jsonl` / `estado_termico.json` with `/sys/class/thermal` fallback, `notify-send` alerts with dedup/reminder, `app-bb-trabajo.slice` CPU quota throttling with hysteresis, `--recover`, and `--daemon`). |

An offline fixed-slot ring-buffer prototype (`captura-observacion`) also lives under `rust/captura/` for comparison testing; it does not replace the installed service.

## Hardware, drift, and privilege observability

- **External smart-plug power monitoring (`tools/medidor_energia.py`).** Reads local Shelly Gen2/3 or Tasmota power/voltage/current APIs into `$BLACKBOX_DATA/externo/energia.jsonl`. Designed to run on a *separate* host so it survives power loss and distinguishes a wall-power drop from an abrupt self-shutdown (`NOT_COLLECTED` for missing fields; unreachable plugs are never treated as lost voltage).
- **Repo-vs-host parity (`bb drift`).** Compares adopted repo artifacts (unit files, sysconfigs, allowlisted root scripts) against what is actually deployed on the host, exiting non-zero on drift (runs daily via `blackbox-drift.timer`).
- **Live instrument readiness (`bb status`).** Verifies which guards, timers, core-dump settings, `bb-usable` heartbeats, `dmem` caps, and clock locks are actually armed rather than trusting config files.
- **SHA-256 allowlisted privilege escalation (`tools/bb_root_run.py` / `bb-root-run`).** Installed root-owned at `/usr/local/sbin/bb-root-run` and executed via `python3 -I`. Runs only scripts listed in a root-owned manifest, reads bytes once with `O_NOFOLLOW`, verifies SHA-256 against the manifest, copies those verified bytes to a root-only `0700` temp directory before running `/bin/bash` with a sanitized environment and hard timeout, and logs every invocation and rejection to `auditoria.jsonl`.

`bb scan` applies its requested time bounds to JSONL evidence before analysis.
It validates timestamps and fields, orders records, and does not derive CPU or
network rates across boots or counter resets. Corrupt or insufficient input and
failed analyzers appear in `could_not_run`, so the report states when a section
could not reach a result.

Full install:

```bash
./bin/bb install              # no privileges needed
sudo ./enable-privileged.sh   # core dumps (see below)
```

`enable-privileged.sh` supports `--dry-run` and `--revert`.

---

## Incident reports

`bb scan` groups findings by symptom. Two units' reports cannot be compared that
way, so `bb incident` emits one report per incident in the format that the
[NVIDIA #1358](https://github.com/NVIDIA/open-gpu-kernel-modules/issues/1358)
thread converged on (the incident summary proposed in comment 12, plus the
timeline, control table and mitigation matrix other reporters added):

- an anonymised identity block (hash of the machine-id; no hostname, serial,
  GPU UUID or user name) and the platform tuple: OEM, DGX OS, kernel, driver,
  module size and licence, BIOS, Secure Boot;
- **six separate timestamps** with UTC offset, source and uncertainty: first
  relevant NVRM allocation error, first PSI stall, last application response,
  last telemetry sample, watchdog action or manual reset, next boot;
- unavailable measurements are `NOT_COLLECTED`, `UNSUPPORTED` or
  `COLLECTION_FAILED`; a zero is written only when observed, with the searched
  interval (`0 in journal of boot -1`);
- thermal **residence** (minutes above each threshold, longest streak) and the
  decoded `clocks_event_reasons` history of the boot, not only the throttle
  state at the moment of the scan;
- the signatures in `rules/firmas_gb10.json`, with known noise counted apart from
  incidents, and the state of each mitigation on this machine with a pointer to
  where the knowledge consumer documents its evidence.

`bb reboots` classifies every finished boot (`CIERRE_ORDENADO_*`,
`COLAPSO_MEMORIA`, `PANIC_KERNEL`, `CORTE_ABRUPTO`...). A silent cut with no
external observer stays `CORTE_ABRUPTO` with the cause reported as
undetermined: an in-OS tool cannot see a power loss, because the cut kills the
tool too.

Knowledge does not live here. The research behind these checks (423 NVIDIA forum
threads, NVIDIA issue 1358, official replies, mitigations with their evidence
level) is in the knowledge consumer, under an external reference.
`rules/firmas_gb10.json` lists only the signatures `bb incident` searches for;
each one points at the external document that backs it. Entries describe what other
operators measured on their own units: they are not recommendations for this one.

## Evidence for GB10 allocation failures

The follow-up to [NVIDIA #1358](https://github.com/NVIDIA/open-gpu-kernel-modules/issues/1358)
adds optional observations. None of these new signals triggers a reboot.

- `BB_SSH_PROBE_PORT=22 ./bin/bb sample` records `servicio_ssh`: a complete SSH
  identification line, an error, or a timeout. The probe is disabled by default,
  accepts loopback IPs only, and has a total deadline (`BB_SSH_PROBE_TIMEOUT_S`,
  default 2 seconds). A banner confirms that part of SSH responds, rather than
  the usability of the whole host.
- `./bin/bb status clock lock` checks the declared clock range against the
  driver's confirmation in the current boot and after the unit's last start.
  It verifies a recorded application of the range; later changes made elsewhere
  remain outside that evidence.
- GPU telemetry now records memory PSI alongside its existing five-second
  samples. The existing lightweight `bb sample` burst still provides two-second
  observations when its pressure trigger fires. A one-second GPU sampler
  requires incident measurements before changing the default cadence.
- Optional UDP export uses `BLACKBOX_UDP_DESTINATION=IP:PORT` on
  `tools/atom_gpu_telemetry.py`. IPv6 destinations
  can use `[IP]:PORT`. The operator supplies a receiver; export stays off by
  default. Packets contain selected signals, boot identity and up to eight
  thermal zones, with a 1,200-byte ceiling and a 100-ms send timeout. They omit
  hostnames and process lists. UDP delivery is unacknowledged and unencrypted;
  export errors are reported to stderr. `--dry-run` sends nothing. Export
  precedes the sample's local JSONL append, but earlier collection or mitigation
  work can still stall.

To examine separate incident milestones, export a journal window **including
systemd messages**, then pass it with the recorded samples:

```bash
journalctl --since '2026-09-24 13:50' --until '2026-09-24 14:15' -o json > /tmp/incident-journal.jsonl
python3 -m tools.hitos_incidente --journal /tmp/incident-journal.jsonl --samples /path/to/samples.jsonl
```

The report separates allocator errors, PSI observations, service observations,
watchdog actions and boot observations. It preserves boot identity and declares
missing evidence through `could_not_run` (exit 2). Observation timestamps do not
establish the physical onset of a failure or its cause. Allocator errors are
recognized independently of the source line number, and alone do not establish
that the host wedged.

---

## What it watches

`blackbox` doesn't duplicate telemetry that already exists on a healthy
Ubuntu box (`sar`, `journald`, `earlyoom`) — it reads those, and adds the
signals that a stock install doesn't produce on its own:

| Signal | Why it's not covered elsewhere |
|---|---|
| GPU Xid codes | `nvidia-smi`/dmesg carry them, but nothing greps for them by default — Xid is how the driver reports firmware faults and RPC timeouts, and it looks nothing like an OOM or a segfault |
| xHCI/USB controller death | Zero coverage in a stock install: no "HC died", no speed-fallback, no enumeration conflicts |
| PCIe power/AER events | Cross-referenced against OOM and thermal so a hard power-off gets one verdict instead of three unrelated logs |
| PCIe replay counters | NVML-level link retransmit counts, from `nvidia-smi -q`'s PCI section — a replay can happen without the kernel ever writing an AER log line, so this is a second, independent signal, not a duplicate of the AER grep above |
| GPU clock/pstate vs. throttle | Clock and pstate are cheap to sample every few seconds; almost nothing correlates them with the thermal trip point |
| GPU 0% with active load | Flags a possible CPU fallback only when requests are running and the same GPU process has positive CPU work in the same boot; missing correlation is reported as inconclusive, and an idle GPU is not called a fallback |
| Boot stuck in GDM | `journalctl -b -1` for "gdm started, no login followed" — a layer below the desktop-app checks |
| Kernel vs. userspace GUI hang | Two-probe check: is the NVIDIA kernel module loaded, is the display manager actually up |
| OCI/nvidia-container-runtime prestart hook | Catches the silent fallback to "legacy" mode with no real GPU, where the container still reports "Up" |
| NVIDIA's own Field Diagnostic results | If `dgx-spark-fieldiag` (NVIDIA's official RMA pre-check suite) was run in the scan window, its `summary.json` verdict is read and cross-referenced — blackbox never installs or runs it itself, since it's deliberately disruptive (kills the GUI, stops docker, 30–40 min). Issue [#1358](https://github.com/NVIDIA/open-gpu-kernel-modules/issues/1358) reports the diagnostic itself wedging at a `ThermalStress` transition with the clock cap active and 117 GiB free; its suite-level `FAIL` and error code survived while the per-test list was empty. BB now surfaces a global result when present and marks missing or empty per-test results as `COULD_NOT_RUN`, never as a clean zero-failure run. |
| kdump | Confirms it's actually installed and captured a crash, instead of trusting the unit's `enabled` state |
| PSI (`/proc/pressure`) | Neither `MemFree` nor `MemAvailable` says how much time was actually spent *stalled* waiting on memory — PSI does. During both 2026-09-22 freezes `kbavail` sat at 32–47 GB **free** while every task was stalled. The cut is on sustained duration (≥10 % for ≥5 min), not on level: six healthy spikes reached 98.53 % and one real freeze dipped to 48.80 %, so level alone is wrong in both directions |
| Named throttle reasons + lifetime counters | `nvidia-smi`'s binary throttle flag doesn't say *why* — `-q -d PERFORMANCE` separates SW power cap from HW/SW thermal slowdown from HW power-brake, plus how many seconds each has accumulated since the last driver reload |
| GPU processes that already exited | `--query-compute-apps` only sees what's running *now* — accounting mode (`bb`'s privileged setup step) keeps per-PID GPU usage around after the process is gone, for exactly the question a post-mortem actually asks |

Every check that can't run is counted and printed, never silently skipped.
**A report with `could_not_run > 0` is not a clean report**, however many
other rows pass.

### Lessons this hardware taught us the hard way

- **`OnBootSec`/`OnUnitActiveSec` user timers don't fire reliably** when the
  user manager starts late relative to boot. Use `OnCalendar` instead —
  measured: a monotonic timer produced zero triggers in 57 minutes on this
  box; `OnCalendar` didn't have the problem.
- **GPU memory doesn't read from `--query-gpu` on GB10.** `memory.total`,
  `memory.used`, `memory.free` all return `[N/A]`. What works is
  `--query-compute-apps=pid,process_name,used_memory`, summed. Because
  memory is unified (one NUMA node), those GB come out of the same pool the
  desktop uses.
- **Config saying "disabled" doesn't mean the collector isn't running.**
  `/etc/default/sysstat` can say `ENABLED="false"` while a drop-in timer
  fires `sar` every minute anyway. Check the data (file mtime), not the
  variable.
- **Arming capture doesn't protect what's already running.** Installing
  `systemd-coredump` isn't retroactive — a process keeps the core limit it
  inherited at start. `bb protect` fixes this live with `prlimit`, without
  restarting anything.
- **A logged event isn't a corroborated event.** One telemetry stream on
  this box logged 1223 "critical temperature" events; the same stream's own
  correlation logic discarded 1093 of them as isolated sensor spikes and
  corroborated 4. Aggregating by event name alone would have reported 1223
  thermal alarms where there were 4.

---

## Field notes, 2026-10: mechanisms you can repeat on your unit

[`docs/GB10-MECHANISMS-AND-METHOD-2026-10.md`](docs/GB10-MECHANISMS-AND-METHOD-2026-10.md) lists six mechanisms measured on one AI TOP
ATOM, each with the command, the output measured here, its negative control and its limit: the stuck GPU clock detector (`bb reloj`,
with a TFLOP/s axis and a busy-GPU guard), the per-boot firmware inventory (PD0, PD1, EC, BIOS), fan RPM through `acpi_fan`, the CX7
hotplug precondition on an uncabled single node, the growth of boot userspace time, and `io.max` for user scopes. Numbers taken from
forum threads are labeled as reported.

---

## Known failure classes in the wild

A sample of what other GB10 owners have hit and reported on the NVIDIA
developer forum — grouped by the failure class `blackbox` tries to catch
before it becomes an unsolved thread:

**Silent shutdown / power-off under load**
- [Shutting down under load, MODS 020000600139](https://forums.developer.nvidia.com/t/dgx-spark-shutting-down-under-load-mods-020000600139/372469)
- [Reproducibly hard powers off under GPU load, zero crash capture](https://forums.developer.nvidia.com/t/dgx-spark-gb10-reproducibly-hard-powers-off-under-gpu-load-fully-updated-zero-crash-capture/373251)
- [Sparks have recently powered off randomly](https://forums.developer.nvidia.com/t/sparks-have-recently-powered-off-randomly/376103)
- [Shut down without rebooting](https://forums.developer.nvidia.com/t/dgx-spark-shut-down-without-rebooting/369716)

**GPU faults / driver crashes**
- [GB10 GPU fails to initialize GSP firmware, SEC2 secure boot timeout](https://forums.developer.nvidia.com/t/dgx-spark-gb10-gpu-fails-to-initialize-gsp-firmware-sec2-secure-boot-timeout-rminitadapter-0x622028-rma/374016)
- [GB10 spontaneous reboots, GSP health check fail, NVRM assert flood](https://forums.developer.nvidia.com/t/gb10-spontaneous-reboots-after-july-2026-update-gsp-health-check-fail-nvrm-assert-flood-gpu-user-shared-data-c-373/379959)
- [Can not reset spark GPU](https://forums.developer.nvidia.com/t/can-not-reset-spark-gpu/354395)
- [DGX Spark GPU crash](https://forums.developer.nvidia.com/t/dgx-spark-gpu-crash/348223)

**USB / xHCI**
- [xHCI controller HC died, crashes with RealSense streaming](https://forums.developer.nvidia.com/t/dgx-spark-xhci-controller-hc-died-crashes-with-realsense-d435i-streaming-30fps-depth-rgb/355453)
- [All USB connections fall back to 480 Mbps (USB 2.0)](https://forums.developer.nvidia.com/t/all-usb-connections-fall-back-to-480-mbps-usb-2-0/362015)
- [USB-C enclosure always falls back to USB2.0 on soft replug](https://forums.developer.nvidia.com/t/asm2464pd-usb-c-3-2-2x2-enclosure-always-fall-back-to-usb2-0-480-mbps-soft-replug/380009)

**Thermal / fan**
- [Low fan speed, high temps, device very hot](https://forums.developer.nvidia.com/t/dgx-spark-low-fan-speed-high-temps-device-very-hot/348760)
- [Fan not spinning, 80°C at idle, 0% GPU utilization](https://forums.developer.nvidia.com/t/dgx-spark-gb10-fan-not-spinning-80-c-at-idle-with-0-gpu-utilization/370080)
- [What are normal temps under load — is 94.6°C too hot?](https://forums.developer.nvidia.com/t/what-are-normal-temps-under-load-is-94-6c-too-hot/377375)
- [Thermal throttling after EC/UEFI updates, fans not ramping](https://forums.developer.nvidia.com/t/dgx-spark-gb10-thermal-throttling-after-ec-uefi-updates-acpi-zones-96-97c-fans-not-ramping/377044)

**GPU stuck at 0% / silent CPU fallback**
- [GPU usage 0% after 24h, Open WebUI](https://forums.developer.nvidia.com/t/dgx-spark-gpu-usage-0-after-24-hours-open-webui/353683)
- [vLLM 100% CPU usage when idle, again](https://forums.developer.nvidia.com/t/vllm-100-cpu-usage-when-idle-again/362964)
- [GPU clock pinned at 721 MHz under full load, not liftable via nvidia-smi](https://forums.developer.nvidia.com/t/dgx-spark-gb10-gpu-clock-pinned-at-721-mhz-under-full-load-no-throttling-not-liftable-via-nvidia-smi/376039)

**Boot / kernel / driver install**
- [DGX won't boot, tried all documented methods](https://forums.developer.nvidia.com/t/dgx-wont-boot-tried-all-documented-methods-from-public-documentation-and-this-forum/373187)
- [Kernel panic](https://forums.developer.nvidia.com/t/kernel-panic/352519)
- [Boot failure after installing an LLM model](https://forums.developer.nvidia.com/t/dgx-spark-boot-failure-after-installing-llm-model/347951)
- [My GUI is gone and nvidia-smi is not working](https://forums.developer.nvidia.com/t/my-gui-is-gone-and-nvidia-smi-is-not-working/366211)

**Networking**
- [Ethernet connection unstable after Nov 2025 update (EEE workaround)](https://forums.developer.nvidia.com/t/dgx-spark-ethernet-connection-unstable-after-november-2025-update-eee-energy-efficient-ethernet-workaround/354764)
- [Ethernet port is not working](https://forums.developer.nvidia.com/t/ethernet-port-on-dgx-spark-is-not-working/366125)
- [Weird network behaviour](https://forums.developer.nvidia.com/t/weird-network-behaviour/351340)

None of these threads are ours — they're other owners of this hardware
class hitting the same blind spots `blackbox` is built to close. If your
report has the same shape ("it just died, nvidia-bug-report.sh didn't help,
no core dump, no clear Xid"), that's exactly the gap this project targets.

---

## Related work

`blackbox` isn't the only project reacting to this hardware class's rough
edges, and it isn't trying to duplicate what already exists elsewhere:

- **[sparkview](https://github.com/parallelArchitect/sparkview)** — a live
  TUI dashboard for GB10 boxes: GPU/CPU/PSI/clock-throttle state in real
  time, plus an anomaly auto-logger that starts recording *before* a human
  notices something is wrong. `blackbox`'s use of `/proc/pressure` (PSI) as
  the signal that catches what `MemFree`/`MemAvailable` miss was informed by
  sparkview's write-up on the same [forum thread](https://forums.developer.nvidia.com/t/sparkview-gpu-monitor-tool-with-gb10-aware-unified-memory-handling/366877)
  this repo cites above. The *mechanism* is still theirs; the *thresholds* are
  no longer — `blackbox` shipped sparkview's LOW/MODERATE/HIGH/CRITICAL bands
  until 2026-09-23, then replaced them with cuts measured on this machine's own
  freezes (`tools/calibra_psi.py`). That is not a defect in sparkview's scale:
  it is what any borrowed threshold earns once you have your own incident.
  The two tools are complementary, not overlapping:
  sparkview watches the machine *live*; `blackbox` is what you run *after*,
  to reconstruct a window of time nobody was staring at when it happened.
- **[nvml-unified-shim](https://github.com/parallelArchitect/nvml-unified-shim)**
  — fixes NVML memory reporting on unified-memory platforms. Independent
  confirmation of the same quirk this README documents above: on GB10,
  `nvmlDeviceGetMemoryInfo` reports `total ≈ MemTotal`, which is not
  allocatable memory, and both projects landed on the same workaround
  (derive used/available from the host side, not from NVML's own total).

- **[HAMi-core](https://github.com/Project-HAMi/HAMi-core)** (Apache-2.0) —
  the CUDA `LD_PRELOAD` limiter behind `bb limita`. Not bundled: you build it
  from your own clone. `bb limita` only refuses to launch when no limit is
  set, because HAMi-core fails open (measured 2026-10-12).
- **[Spark_Energy_Management](https://forums.developer.nvidia.com/t/spark-intelligent-energy-management/384499)**
  (djmad, CC BY-NC) and **[dgxtop](https://forums.developer.nvidia.com/t/385664)**
  (DennySORA, Apache-2.0) — ideas only, no code copied: the predictive thermal
  guard and the per-process GPU-memory gap. Full list of credits in `NOTICE`.

If you maintain a tool in this space and it belongs here, open a PR.

---

## A measured cgroup accounting gap on this GB10 stack

On our tested GB10 stack, a CUDA allocation escaped the workload's ordinary
memory accounting: holding 7 GiB through PyTorch increased the same process's
`memory.current` by only 15 MiB. The reproduction and original measurements
are in [our incident report](tasks/evidence/nvidia-1358-comment.md#the-cgroup-accounting-gap-measured).
That result establishes a containment gap for that allocation path and stack.
Identifying the responsible driver path remains part of the investigation.

Linux already provides two relevant mechanisms:

- The [`memory` controller](https://www.kernel.org/doc/html/v6.17/admin-guide/cgroup-v2.html#memory)
  accounts anonymous memory, page cache and supported kernel allocations.
  `MemoryMax=` / `memory.max` limits those charged allocations; its coverage
  extends beyond RSS. `/proc/pressure/memory` reports host task stalls and is
  distinct from a workload cgroup's memory accounting and pressure files.
- The [`dmem` controller](https://www.kernel.org/doc/html/v6.17/admin-guide/cgroup-v2.html#dmem)
  accounts and limits device-memory regions registered by participating drivers.
  On our host, kernel `6.17.0-1032-nvidia` exposes `dmem` and has
  `CONFIG_CGROUP_DMEM=y`. With NVIDIA `580.178.04`, the root
  `dmem.capacity` file was empty on 2026-10-02: no regions were registered.

The installed 580.178.04 source already has UVM memory-cgroup context helpers
and optional `__GFP_ACCOUNT` charging, used in some UVM allocation paths.
For example, `uvm_linux.c::uvm_memcg_context_start()` selects the address-space
owner's memcg, and `uvm_pmm_sysmem.c` selects accounting flags when requested.
The measured gap calls for tracing the allocation that bypasses accounting;
it does not establish that every NVIDIA allocation bypasses cgroups.

NVIDIA's open source release **615.71.09** includes
[`dmem` registration, charging and uncharging](https://github.com/NVIDIA/open-gpu-kernel-modules/blob/615.71.09/kernel-open/nvidia/os-interface.c#L3028),
with a charge call in
[`VideoMemory` construction](https://github.com/NVIDIA/open-gpu-kernel-modules/blob/615.71.09/src/nvidia/src/kernel/mem_mgr/video_mem.c#L626).
It also adds `__GFP_ACCOUNT` in
[`nv-vm.c`](https://github.com/NVIDIA/open-gpu-kernel-modules/blob/615.71.09/kernel-open/nvidia/nv-vm.c#L287).
These source observations establish existing mechanisms to investigate.
Their coverage of our GB10 CUDA allocations was tested with the patch described
below. The host measurements above used 580.178.04.

Blackbox owns the reproductions, captures and comparisons. A driver change
belongs in a fork of NVIDIA's module source, with an upstream patch and its
validation results. The investigation should distinguish `cudaMalloc`,
`cudaMallocManaged` and the allocation API actually used by PyTorch, then
check charging, limit rejection, sharing and release with two isolated cgroups.
Correct accounting and controlled allocation failure are separate acceptance
criteria from preventing the silent host wedges reported in issue #1358.

### A patched module that charges CUDA memory to the cgroup

`data/dmem/memacct-580.patch` ports NVIDIA's `memacct` from 615.71.09 to the
`580` open-kernel-module branch and adds what GB10 needs: on a chip without
dedicated video memory, `cudaMalloc` enters RM class `0x3e` (system memory), so
the charge is taken in `sysmemConstruct` and released in `sysmemDestruct`; the
hard-limit error (`0x8D`) is translated to `NV_ERR_NO_MEMORY`, because libcuda
580 would otherwise report `cudaErrorUnknown`; and early exits in
`vidmemConstruct_IMPL` release the charge to avoid accounting leaks (covered by
`tests/test_dmem_charge_release.py`).

#### Dynamic build, MOK signing, and install across kernels/drivers

- **`tools/dmem_reconstruye.sh`** builds the five patched modules (`nvidia`,
  `nvidia-modeset`, `nvidia-uvm`, `nvidia-drm`, `nvidia-peermem`) for any target
  kernel and matching open-kernel-module tag — not hardcoded to a single kernel
  or driver release. It checks `git apply --check` first (`--seco` dry-run
  mode), enforces a thermal guard before compiling, and builds inside a
  memory-capped transient systemd scope.
- **`tools/dmem_modulo.sh`** dynamically derives the expected driver version
  from the target kernel's packaged `nvidia.ko` (or `BB_DMEM_VER`), signs all
  five `.ko` modules with your enrolled MOK key for Secure Boot, installs them
  under `/lib/modules/<kernel>/updates/` with `depmod`, and arms
  `bb-dmem-guardia.service` to automatically roll back `updates/` on boot if
  `nvidia-smi -L` fails to respond within the bounded deadline. Use
  `retrocede [--kernel <version>]` to revert cleanly at any time.

#### Verified live state and `dmem` + `memory.max` isolation

- **Live verification (GB10, Secure Boot enabled):** loaded from
  `/lib/modules/7.0.0-1028-nvidia/updates/nvidia.ko` on driver `580.196.11`,
  MOK-signed, exposing a `53,794,045,952`-byte (**`50.1 GiB`**) `dmem` region
  (`nvidia/0000000F:01:00.0/vidmem`). `bb-dmem-guardia.service` verified GPU
  responsiveness on boot and kept the patched module active.
- **Measured per-class accounting (2026-10-16, driver API, 12 isolated user scopes):**
  device memory (`cuMemAlloc` / `cudaMalloc`) charges **`dmem.current`** and is
  enforced by **`dmem.max`** (not `memory.max`); managed (`cuMemAllocManaged`)
  and pinned (`cuMemHostAlloc`) memory charge **`memory.current`** and are
  enforced by **`memory.max`** (OOM kill, exit 137).
- **Previous container check (2026-10-12, 580.178.04):** vLLM container
  `dmem.current` read `19,483,439,376` B vs `19,482,542,080` B in `nvidia-smi`
  (0.005 % delta), over-limit allocations were rejected cleanly, and post-exit
  `dmem.current` returned to zero.
- **Policy enforcement (`bb dmem-tope` / `tools/dmem_tope.py`):** checks that
  live usage and the sum of configured caps (`40 GiB` for the inference engine
  scope + `8 GiB` for `user.slice`) fit inside the measured `dmem.capacity`
  before applying `dmem.max` via `sudo -n bb-root-run dmem-tope-aplicar`, and
  warns whenever `memory.max` is `max`/unreadable (which leaves `managed` and
  `pinned` allocations uncapped). On the tested host, `user.slice` enforces
  `8 GiB` `dmem.max` + `72 GiB` `memory.max` to isolate desktop/user workloads
  from the inference engine's dedicated `bbllmlocal.slice` scope.

Upstream tracking:
[NVIDIA #1620](https://github.com/NVIDIA/open-gpu-kernel-modules/issues/1620)
(580 backport request),
[PR #1621](https://github.com/NVIDIA/open-gpu-kernel-modules/pull/1621)
(`580` branch backport), and
[PR #1725](https://github.com/NVIDIA/open-gpu-kernel-modules/pull/1725)
(zero-FB `sysmem` charging on `main`).

The patch is **not** NVIDIA-supported and not yet merged upstream; you build it,
sign it with your own MOK key, and accept the risk of loading it. Files derived
from NVIDIA keep their MIT headers; see `NOTICE`.

### Reclaim and page migration remain hypotheses

Our sustained-PSI incidents establish prolonged task stalls. Reclaim and UVM
page-migration livelock are candidate mechanisms; attributing the stalls to
one of them requires allocation-path evidence. Other operators in
[NVIDIA issue #1358](https://github.com/NVIDIA/open-gpu-kernel-modules/issues/1358)
report silent prefill failures with available host memory and no allocator
error in their captures. Treat these as distinct observed failure patterns
while testing for a shared cause. Host `MemAvailable`, cgroup charges and PSI
measure different properties; together they help describe an incident.

The installed driver exposes `NV_ALLOC_PAGES_NODE_SKIP_RECLAIM` in
`os_alloc_pages_node()`. Our earlier report linked that branch to
`RmNumaAllocSkipReclaimPercent` through a disassembly-based interpretation.
The parameter's supported use, units and default on GB10 still require
confirmation from NVIDIA. Skipping reclaim changes allocation behavior;
charging an allocation to its owner is a separate mechanism.

Operator reports describe workload limits and clock caps as partial
mitigations. Their effects depend on the workload and platform. On this host,
a boot-time systemd unit applies `nvidia-smi -lgc 300,2100` (since 2026-10-11; before that `300,2800`, which never bound: the highest SM clock measured under load was 2567-2587 MHz in every boot); its driver
confirmation is checked by `bb status clock lock`, separately from the
current clock reading. The recorded power-limit query on this GB10 returned
`N/A` for current, requested, default, minimum and maximum limits. Captures
from other units should preserve their actual configuration, measurements
and observation windows rather than treating these settings as universal fixes.

---

## Install

```bash
git clone https://github.com/lcasarin-maker/blackbox.git
cd blackbox
./bin/bb install              # per-user timers: sampling (1 min) + drift check (daily), no privileges
sudo ./enable-privileged.sh   # systemd-coredump + core-dump disk cap
```

Everything blackbox writes lives under `$BLACKBOX_DATA`
(default: `~/.local/share/blackbox`). `enable-privileged.sh` is idempotent
and reversible (`--revert`, `--dry-run`).

No dependencies beyond what a stock Ubuntu install already has: coreutils,
procps, systemd, `nvidia-smi`. Python is used by the analysis tools in
`tools/` (covered by `pytest`) — the main tool, `bin/bb`, is plain bash.

## Hardening

`bin/bb` and `enable-privileged.sh` pass `shellcheck` with zero warnings
(a few `info`-level suggestions on `ls`/`ps` usage against
kernel/systemd-controlled paths are left as-is — not exploitable in this
context, and `find`/`pgrep` equivalents would be less readable for no real
gain here). Run it yourself before sending a PR:

```bash
shellcheck bin/bb enable-privileged.sh
```

Two things worth knowing if you're touching either script:

- **`bin/bb` deliberately does not use `set -e`** (only `set -uo pipefail`).
  A forensic scanner that dies on the first failing sub-check instead of
  counting it and moving on defeats its own purpose — `could_not_run > 0`
  has to survive to the final report, not abort it.
- **`$BLACKBOX_DATA` is `chmod 700` on every run**, not just at creation —
  it holds full command-lines of other processes (`bb who`/`scan`/`sample`),
  and an already-existing data directory from before this was added won't
  fix itself from an idempotent `mkdir -p` alone.

## Contributing

This started as instrumentation for one machine and is being opened up
because the failure modes above are clearly not specific to that one box.
Useful contributions:

- **Data from other GB10 hardware** (DGX Spark, ASUS Ascent GX10, Gigabyte
  AI TOP ATOM, other OEM boxes) — does a given check fire correctly on your
  unit? Different
  thermal trip points, different USB topology, different firmware revision
  are all useful data points, not just bug reports.
- **New forensic checks** for failure classes not yet covered — a PR should
  say what signal it reads, how it was verified to fire on a real case, and
  how it was verified to *stay silent* on a healthy one (`bb scan`/`bb
  status` report `could_not_run` explicitly; a check that can't fail is a
  defect in the check, not evidence the machine is fine).
- **Corrections** — anything above stated more confidently than the
  evidence supports. Everything in this README was measured on one unit;
  where it says "on this hardware" it means exactly that, not "on all GB10
  hardware."

Issues and PRs welcome. Open an issue first for anything that touches
`enable-privileged.sh` (root) or the systemd unit files, since those are
the parts with real blast radius on someone else's machine.

## License

MIT — see [LICENSE](LICENSE).
