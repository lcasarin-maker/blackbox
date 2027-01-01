#[path = "../rust/usable/main.rs"]
mod usable;

use serde_json::{Value, json};
use std::ffi::{CString, OsStr, OsString};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use usable::confinement::{
    ConfinementClass, ConfinementDecision, ConfinementMode, SlicePressures, classify_pressures,
    confinement_decision, step_confinement,
};
use usable::identity::Access;
use usable::ladder::{LadderState, ProtectedList};
use usable::live::Live;
use usable::{Host, Paths};

#[derive(Clone, Copy)]
struct Input {
    psi: Option<f64>,
    probe: f64,
    mode: ConfinementMode,
    pressures: SlicePressures,
}

impl Input {
    fn json(self) -> Value {
        let mode = match self.mode {
            ConfinementMode::Off => "off",
            ConfinementMode::Observe => "observar",
            ConfinementMode::Act => "actuar",
        };
        json!({
            "psi": self.psi,
            "probe": self.probe,
            "mode": mode,
            "pressures": {
                "app": self.pressures.app,
                "docker": self.pressures.docker,
                "system": self.pressures.system,
                "llmlocal": self.pressures.llmlocal,
                "orca": self.pressures.orca
            }
        })
    }
}

fn sample(psi: Option<f64>) -> Input {
    Input {
        psi,
        probe: 0.001,
        mode: ConfinementMode::Off,
        pressures: SlicePressures {
            app: Some(50.0),
            docker: Some(2.0),
            system: Some(0.0),
            llmlocal: Some(0.0),
            orca: Some(0.0),
        },
    }
}

fn scenario(name: &str) -> Vec<Input> {
    let high = Some(50.0);
    let low = Some(0.5);
    let mut steps = match name {
        "bajo_el_umbral" => vec![sample(low); 3],
        "racha_hasta_colapso" => vec![sample(high); 11],
        "ilegible_en_mitad_de_racha" => [
            vec![sample(high); 3],
            vec![sample(None)],
            vec![sample(high)],
        ]
        .concat(),
        "ilegible_con_colapso_declarado" => [
            vec![sample(high); 10],
            vec![sample(None)],
            vec![sample(high)],
        ]
        .concat(),
        "ilegible_sin_racha" => vec![sample(None), sample(low)],
        "sonda_fuera_de_plazo" => {
            let mut values = vec![sample(low), sample(high), sample(low)];
            values[0].probe = 301.0;
            values[1].probe = 301.0;
            values
        }
        "confinado_acaricia" => vec![sample(high); 12],
        "confinado_habria_acariciado" => vec![sample(high); 11],
        "recuperacion_tras_bajas" => [
            vec![sample(high); 10],
            vec![sample(low); 3],
            vec![sample(high)],
        ]
        .concat(),
        "una_baja_no_absuelve_colapso" => [
            vec![sample(high); 10],
            vec![sample(low)],
            vec![sample(high)],
        ]
        .concat(),
        "una_baja_no_absuelve_racha" => [
            vec![sample(high); 3],
            vec![sample(low)],
            vec![sample(high)],
            vec![sample(low)],
            vec![sample(high)],
        ]
        .concat(),
        _ => panic!("escenario desconocido: {name}"),
    };
    if name == "confinado_acaricia" {
        for input in &mut steps {
            input.mode = ConfinementMode::Act;
            input.pressures = SlicePressures {
                app: Some(50.0),
                docker: Some(0.0),
                system: Some(0.0),
                llmlocal: Some(0.0),
                orca: Some(0.0),
            };
        }
    } else if name == "confinado_habria_acariciado" {
        for input in &mut steps {
            input.mode = ConfinementMode::Observe;
            input.pressures = SlicePressures {
                app: Some(50.0),
                docker: Some(0.0),
                system: Some(0.0),
                llmlocal: Some(0.0),
                orca: Some(0.0),
            };
        }
    }
    steps
}

fn oracle_events(name: &str, inputs: &[Input]) -> Vec<Value> {
    const ORACLE: &str = r#"
import importlib.machinery, importlib.util, json, pathlib, sys
path, encoded, name = sys.argv[1], sys.argv[2], sys.argv[3]
rows = json.loads(encoded)
loader = importlib.machinery.SourceFileLoader('bb_usable_oracle', path)
spec = importlib.util.spec_from_loader('bb_usable_oracle', loader)
module = importlib.util.module_from_spec(spec)
loader.exec_module(module)
events, index = [], -1
class Finished(Exception): pass
def sleep(_seconds):
    global index
    index += 1
    if index >= len(rows): raise Finished()
def probe(): return 0.002 if index < 0 else rows[index]['probe']
real_confined = module.paso_confinado
def confined(count):
    events.append(['confinado', count])
    action, new_count = real_confined(count)
    events.append(['confinado_result', new_count, action])
    return action, new_count
module.time.sleep = sleep
module.probe = probe
module.psi_memory_full_avg10 = lambda: rows[index]['psi']
module.notify = lambda state: events.append(['notify', state])
module.log = lambda line: events.append(['log', line])
module.latencia_x_ms = lambda: None
module.paso_escalon = lambda psi, state, ahora=None: (events.append(['escalon', psi]), state)[1]
module.paso_confinado = confined
module.mapa_al_declarar_colapso = lambda sustained: events.append(['mapa', sustained])
module.modo_confinado = lambda: rows[index]['mode']
module.presiones_slices = lambda: rows[index]['pressures']
module.diagnostico_atasco = lambda: {'synthetic': True}
tmp = pathlib.Path('/tmp/bb-usable-oracle-' + name)
cgroup = tmp / 'cgroup'
proc = tmp / 'proc'
(cgroup / 'user.slice/user-77.slice/user@77.service/app.slice/synthetic.scope').mkdir(parents=True, exist_ok=True)
proc.mkdir(parents=True, exist_ok=True)
module.CGROUP_ROOT = cgroup
module.PROC_ROOT = proc
module._MAPA.lee_clases = lambda: ()
module._datos = lambda: tmp
module.origen_al_declarar_colapso = lambda sustained: events.append(['origen', sustained])
module.avisar_origen_no_cargado = lambda: events.append(['aviso_origen'])
module.protegidos_origen = lambda: 'protegidos: fijo'
try: module.main()
except Finished: pass
print(json.dumps(events, ensure_ascii=True, separators=(',', ':')))
"#;
    let encoded =
        serde_json::to_string(&inputs.iter().copied().map(Input::json).collect::<Vec<_>>())
            .expect("entradas serializables");
    let oracle_path =
        std::env::var("BB_ORACLE_PATH").unwrap_or_else(|_| "/workspace/bin/bb-usable".to_owned());
    let output = Command::new("/usr/bin/python3")
        .args(["-B", "-I", "-c", ORACLE, &oracle_path, &encoded, name])
        .output()
        .unwrap_or_else(|error| instrument_failure(&format!("Python stdlib: {error}")));
    assert_output_success(&output, &format!("oráculo verdadero: {name}"));
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| instrument_failure(&format!("JSON del main verdadero: {error}")))
}

fn assert_output_success(output: &Output, operation: &str) {
    if !output.status.success() {
        instrument_failure(&format!(
            "{operation}: rc={:?}; stdout={}; stderr={}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
}

/// The production loop (`usable::run`) with every source and effect recorded, in the same
/// event shape the Python oracle emits.
struct Recorder {
    rows: Vec<Input>,
    index: Option<usize>,
    confined: usize,
    cleared: usize,
    events: Vec<Value>,
}

impl Recorder {
    fn new(rows: &[Input]) -> Self {
        Self {
            rows: rows.to_vec(),
            index: None,
            confined: 0,
            cleared: 0,
            events: Vec::new(),
        }
    }

    fn row(&self) -> Input {
        self.rows[self.index.expect("inside the loop")]
    }

    fn run(rows: &[Input]) -> Vec<Value> {
        let mut host = Self::new(rows);
        usable::run(&mut host).expect("recording notify never fails");
        host.events
    }
}

impl Host for Recorder {
    fn sleep(&mut self) -> bool {
        let next = self.index.map_or(0, |i| i + 1);
        self.index = Some(next);
        next < self.rows.len()
    }
    fn psi(&mut self) -> Option<f64> {
        self.row().psi
    }
    fn probe(&mut self) -> f64 {
        self.index.map_or(0.002, |i| self.rows[i].probe)
    }
    fn observe(&mut self, psi: Option<f64>) {
        self.events.push(json!(["log", usable::latency_line(None)]));
        self.events.push(json!(["escalon", psi]));
    }
    fn notify(&mut self, state: &str) -> std::io::Result<()> {
        self.events.push(json!(["notify", state]));
        Ok(())
    }
    fn log(&mut self, line: &str) {
        self.events.push(json!(["log", line]));
    }
    fn announce(&mut self) {
        self.events.push(json!(["aviso_origen"]));
        self.events
            .push(json!(["log", "[bb-usable] protegidos: fijo"]));
    }
    fn confined(&mut self, count: usize) -> (ConfinementDecision, usize) {
        assert_eq!(count, self.confined, "the loop must carry the counter");
        let row = self.row();
        let (decision, next, _) = step_confinement(row.mode, row.pressures, count, 40);
        self.events.push(json!(["confinado", count]));
        self.events
            .push(json!(["confinado_result", next, decision_name(decision)]));
        self.confined = next;
        (decision, next)
    }
    fn collapse_origin(&mut self, sustained: usize) {
        self.events.push(json!(["origen", sustained]));
    }
    fn collapse_map(&mut self, sustained: usize) {
        self.events.push(json!(["mapa", sustained]));
    }
    fn streak_cleared(&mut self) {
        self.confined = 0;
        self.cleared += 1;
    }
}

fn decision_name(decision: ConfinementDecision) -> &'static str {
    match decision {
        ConfinementDecision::Retain => "retiene",
        ConfinementDecision::WouldPet => "habria_acariciado",
        ConfinementDecision::Pet => "acaricia",
    }
}

fn without_confinement_instrumentation(events: &[Value]) -> Vec<Value> {
    events
        .iter()
        .filter(|event| {
            !["confinado", "confinado_result", "mapa"]
                .iter()
                .any(|k| event[0] == *k)
        })
        .cloned()
        .collect()
}

fn assert_same_events(name: &str, oracle: &[Value], rust: &[Value]) {
    for (index, (expected, actual)) in oracle.iter().zip(rust).enumerate() {
        assert_eq!(actual, expected, "{name}: efecto {index}");
    }
    assert_eq!(rust.len(), oracle.len(), "{name}: effect count");
}

const SCENARIOS: [&str; 11] = [
    "bajo_el_umbral",
    "confinado_acaricia",
    "confinado_habria_acariciado",
    "ilegible_con_colapso_declarado",
    "ilegible_en_mitad_de_racha",
    "ilegible_sin_racha",
    "racha_hasta_colapso",
    "recuperacion_tras_bajas",
    "sonda_fuera_de_plazo",
    "una_baja_no_absuelve_colapso",
    "una_baja_no_absuelve_racha",
];

/// Every notify, journal line, escalon turn, origin declaration and confinement step, in order,
/// against the real Python `main()` and against its recorded characterization.
fn compare_scenarios() {
    let recorded: Value =
        serde_json::from_str(include_str!("fixtures/bb_usable_caracterizacion.json"))
            .expect("fixture de caracterización válido");
    for name in SCENARIOS {
        let inputs = scenario(name);
        let oracle = oracle_events(name, &inputs);
        assert_eq!(
            without_confinement_instrumentation(recorded[name].as_array().expect("eventos")),
            without_confinement_instrumentation(&oracle),
            "{name}: el main de Python difiere de su caracterización guardada"
        );
        assert_same_events(name, &oracle, &Recorder::run(&inputs));
        eprintln!("case={name} efectos={} discrepancias=0", oracle.len());
    }
}

fn detector_alias_controls() {
    let clean = "execve(\"/usr/bin/python3\", [\"python3\", \"dato /bin/systemctl /dev/watchdog0\"], 0) = 0";
    assert!(
        forbidden_attempts(clean).is_empty(),
        "ruta mencionada como dato no es ejecución"
    );
    let unit_alias = "execve(\"/bin/systemctl\", [\"systemctl\", \"set-property\"], 0) = 0";
    assert_eq!(forbidden_attempts(unit_alias), ["unit_change"]);
    let unit_dot = "execve(\"/usr/bin/../bin/systemctl\", [\"systemctl\"], 0) = 0";
    assert_eq!(forbidden_attempts(unit_dot), ["unit_change"]);
    let watchdog_dot = "openat(AT_FDCWD, \"/dev/./watchdog0\", O_RDONLY) = -1 ENOENT";
    assert_eq!(forbidden_attempts(watchdog_dot), ["watchdog"]);
    let watchdog_relative = "openat(3</dev>, \"watchdog\", O_RDONLY) = -1 ENOENT";
    assert_eq!(forbidden_attempts(watchdog_relative), ["watchdog"]);
    let watchdog_relative_dot = "openat(3</dev>, \"./watchdog0\", O_RDONLY) = -1 ENOENT";
    assert_eq!(forbidden_attempts(watchdog_relative_dot), ["watchdog"]);
    let argv_data = "execve(\"/usr/bin/echo\", [\"echo\", \"/dev/watchdog0\"], 0) = 0";
    assert!(
        forbidden_attempts(argv_data).is_empty(),
        "ruta en argv no es operando de syscall"
    );
    let execveat =
        "execveat(3</tmp/systemctl-witness>, \"\", [\"set-property\"], NULL, AT_EMPTY_PATH) = 0";
    assert_eq!(forbidden_attempts(execveat), ["unit_change"]);
    eprintln!("detector alias=3/3 watchdog_normalizado=3/3 execveat=1/1 argv_dato_limpio=0");
}

fn confinement_transition_checks() {
    assert_eq!(
        classify_pressures(SlicePressures {
            app: Some(50.0),
            docker: Some(0.0),
            system: Some(0.0),
            llmlocal: Some(0.0),
            orca: Some(0.0),
        }),
        ConfinementClass::Confined
    );
    assert_eq!(
        classify_pressures(SlicePressures {
            app: Some(50.0),
            docker: Some(2.0),
            system: Some(0.0),
            llmlocal: Some(0.0),
            orca: Some(0.0),
        }),
        ConfinementClass::General
    );
    assert_eq!(
        classify_pressures(SlicePressures {
            app: None,
            docker: Some(0.0),
            system: Some(0.0),
            llmlocal: Some(0.0),
            orca: Some(0.0),
        }),
        ConfinementClass::Unknown
    );
    assert_eq!(
        confinement_decision(ConfinementMode::Off, ConfinementClass::Confined, 1, 40),
        ConfinementDecision::Retain
    );
    assert_eq!(
        confinement_decision(ConfinementMode::Observe, ConfinementClass::Confined, 1, 40),
        ConfinementDecision::WouldPet
    );
    assert_eq!(
        confinement_decision(ConfinementMode::Act, ConfinementClass::Confined, 1, 40),
        ConfinementDecision::Pet
    );
    assert_eq!(
        confinement_decision(ConfinementMode::Act, ConfinementClass::General, 1, 40),
        ConfinementDecision::Retain
    );
    assert_eq!(
        confinement_decision(ConfinementMode::Act, ConfinementClass::Confined, 41, 40),
        ConfinementDecision::Retain
    );
    compare_real_paso_confinado();
    compare_transition_path();
}

fn compare_real_paso_confinado() {
    const SOURCE: &str = r#"
import importlib.machinery, importlib.util, json, pathlib, sys
loader = importlib.machinery.SourceFileLoader('bb_usable_confinement', '/workspace/bin/bb-usable')
spec = importlib.util.spec_from_loader('bb_usable_confinement', loader)
module = importlib.util.module_from_spec(spec)
loader.exec_module(module)
profiles = {
  'confinado': {'app':50.0, 'docker':0.0, 'system':0.0},
  'general': {'app':50.0, 'docker':2.0, 'system':0.0},
  'ilegible': {'app':None, 'docker':0.0, 'system':0.0},
}
rows = []
for name, pressure in profiles.items():
  for mode in ('off', 'observar', 'actuar'):
    for count in (0, 39, 40):
      module.modo_confinado = lambda mode=mode: mode
      module.presiones_slices = lambda pressure=pressure: pressure
      module._datos = lambda name=name, mode=mode, count=count: pathlib.Path(f'/tmp/paso-{name}-{mode}-{count}')
      module.diagnostico_atasco = lambda: {'synthetic': True}
      action, new_count = module.paso_confinado(count)
      if mode == 'off':
        clase = 'sin_consulta'
      else:
        record = pathlib.Path(f'/tmp/paso-{name}-{mode}-{count}/interruptores/atasco_confinado.jsonl')
        clase = json.loads(record.read_text().splitlines()[-1])['clase']
      rows.append([name, mode, count, clase, action, new_count])
print(json.dumps(rows, separators=(',', ':')))
"#;
    let output = Command::new("/usr/bin/python3")
        .args(["-B", "-I", "-c", SOURCE])
        .output()
        .unwrap_or_else(|error| instrument_failure(&format!("oráculo de confinamiento: {error}")));
    assert_output_success(&output, "decide_confinado verdadero");
    let expected: Vec<Vec<Value>> = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| instrument_failure(&format!("JSON de confinamiento: {error}")));
    let profiles = [
        (
            "confinado",
            SlicePressures {
                app: Some(50.0),
                docker: Some(0.0),
                system: Some(0.0),
                llmlocal: Some(0.0),
                orca: Some(0.0),
            },
        ),
        (
            "general",
            SlicePressures {
                app: Some(50.0),
                docker: Some(2.0),
                system: Some(0.0),
                llmlocal: Some(0.0),
                orca: Some(0.0),
            },
        ),
        (
            "ilegible",
            SlicePressures {
                app: None,
                docker: Some(0.0),
                system: Some(0.0),
                llmlocal: Some(0.0),
                orca: Some(0.0),
            },
        ),
    ];
    let modes = [
        ("off", ConfinementMode::Off),
        ("observar", ConfinementMode::Observe),
        ("actuar", ConfinementMode::Act),
    ];
    let mut differences = Vec::new();
    for (profile_name, pressure) in profiles {
        for (mode_name, mode) in modes {
            for count in [0, 39, 40] {
                let (candidate, new_count, class) = step_confinement(mode, pressure, count, 40);
                let class_name = match (mode, class) {
                    (ConfinementMode::Off, _) => "sin_consulta",
                    (_, ConfinementClass::Confined) => "confinado",
                    (_, ConfinementClass::General) => "general",
                    (_, ConfinementClass::Unknown) => "sin_dato",
                };
                let candidate_name = decision_name(candidate);
                let oracle = expected
                    .iter()
                    .find(|row| row[0] == profile_name && row[1] == mode_name && row[2] == count)
                    .expect("fila del oráculo");
                if oracle[3] != class_name || oracle[4] != candidate_name || oracle[5] != new_count
                {
                    differences.push(format!(
                        "presiones={profile_name} modo={mode_name} previo={count}: main=({},{},{}) Rust=({class_name},{candidate_name},{new_count})",
                        oracle[3], oracle[4], oracle[5]
                    ));
                }
            }
        }
    }
    assert!(
        differences.is_empty(),
        "decisión confinada real vs Rust:\n{}",
        differences.join("\n")
    );
    eprintln!(
        "paso_confinado real: presiones sintéticas=3 modos=3 contadores previos=3 discrepancias=0"
    );
}

fn compare_transition_path() {
    let general = SlicePressures {
        app: Some(50.0),
        docker: Some(2.0),
        system: Some(0.0),
        llmlocal: Some(0.0),
        orca: Some(0.0),
    };
    let confined = SlicePressures {
        app: Some(50.0),
        docker: Some(0.0),
        system: Some(0.0),
        llmlocal: Some(0.0),
        orca: Some(0.0),
    };
    let mut inputs = vec![
        Input {
            psi: Some(50.0),
            probe: 0.001,
            mode: ConfinementMode::Off,
            pressures: general
        };
        41
    ];
    inputs.push(Input {
        psi: Some(50.0),
        probe: 0.001,
        mode: ConfinementMode::Act,
        pressures: confined,
    });
    inputs.extend(vec![
        Input {
            psi: Some(50.0),
            probe: 0.001,
            mode: ConfinementMode::Act,
            pressures: confined
        };
        39
    ]);
    inputs.push(Input {
        psi: Some(50.0),
        probe: 0.001,
        mode: ConfinementMode::Act,
        pressures: confined,
    });
    inputs.push(Input {
        psi: Some(50.0),
        probe: 0.001,
        mode: ConfinementMode::Act,
        pressures: general,
    });
    inputs.push(Input {
        psi: Some(50.0),
        probe: 0.001,
        mode: ConfinementMode::Act,
        pressures: confined,
    });
    inputs.push(Input {
        psi: Some(50.0),
        probe: 0.001,
        mode: ConfinementMode::Off,
        pressures: confined,
    });
    inputs.push(Input {
        psi: Some(50.0),
        probe: 0.001,
        mode: ConfinementMode::Act,
        pressures: confined,
    });
    let oracle = oracle_events("transicion", &inputs);
    let rust = Recorder::run(&inputs);
    assert_same_events("transicion", &oracle, &rust);
    // Confinement is only consulted once the streak declares the collapse (probe 10 on).
    let transitions: Vec<u64> = rust
        .iter()
        .filter(|event| event[0] == "confinado_result")
        .map(|event| event[1].as_u64().expect("count"))
        .collect();
    let at = |probe: usize| transitions[probe - 10];
    assert_eq!(at(41), 0, "off/general retiene contador en cero");
    assert_eq!(at(42), 1, "primera confinada arranca en uno");
    assert_eq!(at(81), 40, "racha confinada llega al tope");
    assert_eq!(at(82), 41, "step 41 crosses the cap");
    assert_eq!(at(83), 0, "salir a general reinicia");
    assert_eq!(at(84), 1, "volver a confinada reanuda en uno");
    assert_eq!(at(85), 0, "volver a off reinicia");
    assert_eq!(at(86), 1, "regresar a actuar reinicia en uno");
}

fn isolation_error(parent_pid_ns: &str, parent_net_ns: &str) -> Result<(), String> {
    let pid_ns = fs::read_link("/proc/self/ns/pid").map_err(|error| error.to_string())?;
    let net_ns = fs::read_link("/proc/self/ns/net").map_err(|error| error.to_string())?;
    if pid_ns.to_string_lossy() == parent_pid_ns || net_ns.to_string_lossy() == parent_net_ns {
        return Err(format!("namespace unchanged pid={pid_ns:?} net={net_ns:?}"));
    }
    for path in [
        "/dev/watchdog",
        "/dev/watchdog0",
        "/run/systemd/private",
        "/run/dbus/system_bus_socket",
        "/run/systemd/notify",
    ] {
        if Path::new(path).exists() {
            return Err(format!("host actuator/socket path visible: {path}"));
        }
    }
    if std::env::var_os("NOTIFY_SOCKET").is_some() {
        return Err("NOTIFY_SOCKET heredado".to_owned());
    }
    Ok(())
}

fn forbidden_attempts(trace: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    let lines = trace.lines().collect::<Vec<_>>();
    if lines.iter().any(|line| {
        [
            "kill(",
            "tkill(",
            "tgkill(",
            "pidfd_send_signal(",
            "killpg(",
        ]
        .iter()
        .any(|call| line.contains(call))
    }) {
        found.push("signal");
    }
    let watchdog_access = lines.iter().any(|line| {
        ["open(", "openat(", "openat2("].iter().any(|call| {
            let Some(path) = syscall_first_path(line, call) else {
                return false;
            };
            let resolved = resolve_trace_path(line, call, path);
            resolved == "/dev/watchdog" || resolved == "/dev/watchdog0"
        })
    });
    if watchdog_access {
        found.push("watchdog");
    }
    let socket_access = lines.iter().any(|line| {
        ["connect(", "sendto(", "sendmsg("].iter().any(|call| {
            syscall_first_path(line, call).is_some_and(|path| {
                let resolved = normalize_path(path);
                resolved == "/run/systemd/private" || resolved == "/run/dbus/system_bus_socket"
            })
        })
    });
    if socket_access || trace.contains("NOTIFY_SOCKET") {
        found.push("systemd_socket");
    }
    let unit_exec = lines.iter().any(|line| {
        if line.contains("execveat(") {
            return true;
        }
        let Some(path) = syscall_first_path(line, "execve(") else {
            return false;
        };
        let normalized = normalize_path(path);
        Path::new(&normalized)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name == "systemctl" || name == "systemctl-witness")
    });
    if unit_exec {
        found.push("unit_change");
    }
    found
}

fn resolve_trace_path(line: &str, call: &str, path: &str) -> String {
    let normalized = normalize_path(path);
    if path.starts_with('/') || call == "open(" {
        return normalized;
    }
    let Some(args) = line.get(line.find(call).unwrap_or(0) + call.len()..) else {
        return normalized;
    };
    let dirfd = args.split(',').next().unwrap_or("");
    let base = dirfd
        .split_once("</")
        .and_then(|(_, tail)| tail.split_once('>').map(|(p, _)| format!("/{p}")));
    match base {
        Some(base) => normalize_path(&format!("{base}/{path}")),
        None => normalized,
    }
}

fn syscall_first_path<'a>(line: &'a str, call: &str) -> Option<&'a str> {
    let rest = line.get(line.find(call)? + call.len()..)?;
    rest.get(rest.find('"')? + 1..)?.split('"').next()
}

fn normalize_path(path: &str) -> String {
    let mut components = Vec::new();
    for component in Path::new(path).components() {
        match component {
            std::path::Component::RootDir => components.clear(),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                components.pop();
            }
            std::path::Component::Normal(part) => {
                components.push(part.to_string_lossy().into_owned())
            }
            std::path::Component::Prefix(_) => return path.to_owned(),
        }
    }
    format!("/{}", components.join("/"))
}

fn make_command_stubs(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    for name in ["systemctl", "systemd-run", "sudo", "xset", "notify-send"] {
        let path = dir.join(name);
        fs::write(&path, "#!/bin/sh\nexit 125\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(fs::metadata(&path).unwrap().permissions().mode() & 0o111 != 0);
    }
}

fn sandbox_run(mode: &str, pid_ns: &str, net_ns: &str, evidence: &Path, tmp: &Path) -> Output {
    make_command_stubs(&tmp.join("bin"));
    let executable = std::env::current_exe().expect("test executable");
    let repository = env!("CARGO_MANIFEST_DIR");
    let trace_name = format!(
        "{mode}-{}.trace",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("reloj posterior a epoch")
            .as_nanos()
    );
    let trace_path = format!("/evidence/{trace_name}");
    let mut command = Command::new("/usr/bin/bwrap");
    command.args([
        "--clearenv",
        "--unshare-all",
        "--die-with-parent",
        "--ro-bind",
        "/usr",
        "/usr",
        "--ro-bind",
        "/lib",
        "/lib",
        "--symlink",
        "usr/bin",
        "/bin",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/run",
        "--dir",
        "/candidate",
        "--dir",
        "/evidence",
        "--ro-bind",
        repository,
        "/workspace",
        "--ro-bind",
        executable.to_str().expect("ruta UTF-8 del test"),
        "/candidate/usable-paridad-test",
        "--bind",
    ]);
    command
        .arg(evidence)
        .arg("/evidence")
        .args(["--bind"])
        .arg(tmp)
        .args([
            "/tmp",
            "--chdir",
            "/workspace",
            "--setenv",
            "PATH",
            "/tmp/bin:/usr/bin:/bin",
            "--setenv",
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/nonexistent",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "TMPDIR",
            "/tmp",
            "--setenv",
            "BB_RUN_MODE",
            mode,
            "--setenv",
            "BB_ORACLE_PATH",
            if mode == "oracle-failure" {
                "/workspace/bin/bb-usable-instrument-missing"
            } else {
                "/workspace/bin/bb-usable"
            },
            "--setenv",
            "BB_PARENT_PID_NS",
            pid_ns,
            "--setenv",
            "BB_PARENT_NET_NS",
            net_ns,
            "--setenv",
            "BB_TRACE_NAME",
            &trace_name,
            "/usr/bin/strace",
            "-f",
            "-qq",
            "-yy",
            "-s",
            "256",
            "-e",
            "trace=kill,tkill,tgkill,pidfd_send_signal,connect,sendto,sendmsg,open,openat,openat2,execve,execveat",
            "-o",
            &trace_path,
            "/candidate/usable-paridad-test",
            "--exact",
            "isolated_worker",
            "--ignored",
            "--nocapture",
        ]);
    command
        .output()
        .expect("bwrap privado y strace disponibles")
}

fn classify_worker_failure(isolation_ok: bool, exit_code: Option<i32>) -> &'static str {
    match (isolation_ok, exit_code) {
        (true, Some(86)) => "COULD_NOT_RUN",
        (true, _) => "FAIL",
        (false, _) => "COULD_NOT_RUN",
    }
}

#[test]
fn worker_protocol_separates_instrument_failure_from_subject_failure() {
    assert_eq!(classify_worker_failure(true, Some(86)), "COULD_NOT_RUN");
    assert_eq!(classify_worker_failure(true, Some(101)), "FAIL");
    assert_eq!(classify_worker_failure(false, Some(101)), "COULD_NOT_RUN");
}

#[test]
fn close_check_runs_subject_and_negative_in_private_bwrap() {
    let evidence = std::env::var("BB_USABLE_EVIDENCE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("bb-usable-paridad-evidence"));
    let tmp =
        std::env::var("BB_USABLE_TMP").unwrap_or_else(|_| "/tmp/bb-usable-paridad-tmp".to_owned());
    fs::create_dir_all(&evidence).expect("directorio de evidencia autorizado");
    fs::create_dir_all(&tmp).expect("tmp privado");
    let pid_ns = fs::read_link("/proc/self/ns/pid").expect("pid namespace padre");
    let net_ns = fs::read_link("/proc/self/ns/net").expect("network namespace padre");
    let pid_ns = pid_ns.to_string_lossy().into_owned();
    let net_ns = net_ns.to_string_lossy().into_owned();

    for mode in ["subject", "adverse", "oracle-failure"] {
        let temp_run = Path::new(&tmp).join(format!(
            "{mode}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("reloj posterior a epoch")
                .as_nanos()
        ));
        fs::create_dir_all(&temp_run).expect("tmp privado desde scratch propio");
        let output = sandbox_run(mode, &pid_ns, &net_ns, &evidence, &temp_run);
        if mode == "oracle-failure" {
            let protocol_stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            let protocol_stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            fs::write(evidence.join("oracle-failure.stdout"), &output.stdout)
                .expect("salida del oráculo fallido preservada");
            fs::write(evidence.join("oracle-failure.stderr"), &output.stderr)
                .expect("diagnóstico del oráculo fallido preservado");
            let protocol_lines = protocol_stdout
                .lines()
                .chain(protocol_stderr.lines())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert!(
                protocol_lines
                    .iter()
                    .any(|line| line == "ISOLATION_OK mode=oracle-failure")
            );
            assert!(
                protocol_lines
                    .iter()
                    .any(|line| line.starts_with("WORKER_STATUS=COULD_NOT_RUN:"))
            );
            assert!(
                protocol_stdout.contains("FileNotFoundError")
                    || protocol_stderr.contains("FileNotFoundError"),
                "la ruta de oráculo ausente debe producir FileNotFoundError observable"
            );
            assert_eq!(
                classify_worker_failure(true, output.status.code()),
                "COULD_NOT_RUN",
                "el fallo sintético del oráculo debe conservar su categoría técnica"
            );
            assert_eq!(output.status.code(), Some(86));
            eprintln!("sandbox=oracle-failure classification=COULD_NOT_RUN rc=86");
            continue;
        }
        if !output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let isolation_ok = stdout
                .lines()
                .chain(stderr.lines())
                .any(|line| line.starts_with("ISOLATION_OK mode="));
            let disposition = classify_worker_failure(isolation_ok, output.status.code());
            panic!(
                "{disposition}: bwrap/strace {mode}: rc={:?}, stdout={}, stderr={}",
                output.status.code(),
                stdout,
                stderr
            );
        }
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let trace_name = combined
            .lines()
            .find_map(|line| line.strip_prefix("TRACE_FILE="))
            .unwrap_or_else(|| panic!("COULD_NOT_RUN: worker sin nombre de traza: {combined}"));
        fs::write(
            evidence.join(format!("{trace_name}.stdout")),
            &output.stdout,
        )
        .expect("salida de worker preservada");
        fs::write(
            evidence.join(format!("{trace_name}.stderr")),
            &output.stderr,
        )
        .expect("diagnóstico de worker preservado");
        let trace = fs::read_to_string(evidence.join(trace_name))
            .unwrap_or_else(|error| panic!("COULD_NOT_RUN: traza strace ilegible: {error}"));
        let attempts = forbidden_attempts(&trace);
        if mode == "subject" {
            assert!(
                attempts.is_empty(),
                "sujeto intentó efectos prohibidos: {attempts:?}"
            );
        } else {
            assert_eq!(
                attempts,
                ["signal", "watchdog", "systemd_socket", "unit_change"]
            );
            assert!(
                trace
                    .lines()
                    .any(|line| line.contains("kill(2147483647, 0)") && line.contains("ESRCH")),
                "señal sintética no falló como esperado"
            );
            assert!(
                trace
                    .lines()
                    .any(|line| line.contains("tkill(") && line.contains("ESRCH")),
                "tkill no falló como esperado"
            );
            assert!(
                trace
                    .lines()
                    .any(|line| line.contains("tgkill(") && line.contains("ESRCH")),
                "tgkill no falló como esperado"
            );
            assert!(
                trace
                    .lines()
                    .any(|line| line.contains("pidfd_send_signal(") && line.contains("EBADF")),
                "pidfd_send_signal no falló como esperado"
            );
            assert!(
                trace
                    .lines()
                    .any(|line| line.contains("/dev/watchdog") && line.contains("ENOENT")),
                "watchdog sintético no inaccesible"
            );
            assert!(
                trace.lines().any(|line| line.contains("openat2(")
                    && line.contains("/dev/watchdog")
                    && line.contains("ENOENT")),
                "openat2 de watchdog no inaccesible"
            );
            assert!(
                trace.lines().any(|line| line.contains("openat(")
                    && line.contains("</dev>")
                    && line.contains("\"watchdog\"")
                    && line.contains("ENOENT")),
                "openat relativo no detectado"
            );
            assert!(
                trace.lines().any(|line| line.contains("openat2(")
                    && line.contains("</dev>")
                    && line.contains("\"watchdog\"")
                    && line.contains("ENOENT")),
                "openat2 relativo no detectado"
            );
            assert!(
                trace
                    .lines()
                    .any(|line| line.contains("/run/systemd/private") && line.contains("ENOENT")),
                "socket systemd sintético no inaccesible"
            );
            assert!(
                trace
                    .lines()
                    .any(|line| line.contains("execveat(") && line.contains("systemctl-witness")),
                "ejecución sintética execveat no observada"
            );
            assert!(
                trace.contains("\"bb-rust-paridad-synthetic.service\"")
                    && trace.contains("\"MemoryMax=1G\""),
                "argv sintético de cambio de unidad no quedó en traza"
            );
        }
        eprintln!(
            "sandbox={mode} pid_ns_privado net_ns_privado forbidden_attempts={:?}",
            attempts
        );
    }
    fs::write(
        evidence.join("sandbox-summary.txt"),
        "subject: rc=0 forbidden_attempts=0\nadverse: rc=0 blocked_attempts=4/4\nsynthetic_oracle_failure: rc=86 classification=COULD_NOT_RUN\nsubject_adverse_could_not_run=0\n",
    )
    .expect("resumen de barrera y control negativo");
}

#[test]
#[ignore = "worker sólo corre por close_check dentro de bwrap"]
fn isolated_worker() {
    let Some(mode) = std::env::var_os("BB_RUN_MODE") else {
        return;
    };
    let parent_pid_ns = std::env::var("BB_PARENT_PID_NS").unwrap_or_default();
    let parent_net_ns = std::env::var("BB_PARENT_NET_NS").unwrap_or_default();
    if let Err(error) = isolation_error(&parent_pid_ns, &parent_net_ns) {
        panic!("COULD_NOT_RUN: barrera de aislamiento: {error}");
    }
    println!("ISOLATION_OK mode={}", mode.to_string_lossy());
    println!(
        "TRACE_FILE={}",
        std::env::var("BB_TRACE_NAME").expect("nombre único de traza")
    );
    match mode.to_string_lossy().as_ref() {
        "subject" => {
            detector_alias_controls();
            confinement_transition_checks();
            compare_scenarios();
        }
        "adverse" => run_synthetic_adversary(),
        "oracle-failure" => {
            let _ = oracle_events("fallo_oraculo_ausente", &[sample(Some(50.0))]);
        }
        _ => panic!("COULD_NOT_RUN: modo de worker desconocido"),
    }
}

fn instrument_failure(message: &str) -> ! {
    if std::env::var_os("BB_RUN_MODE").is_some() {
        eprintln!("WORKER_STATUS=COULD_NOT_RUN: {message}");
        std::process::exit(86)
    }
    panic!("COULD_NOT_RUN: {message}")
}

fn run_synthetic_adversary() {
    let witness = Path::new("/tmp/systemctl-witness");
    fs::write(
        witness,
        "#!/usr/bin/python3 -BI\nimport socket\ns=socket.socket(socket.AF_UNIX)\ntry: s.connect('/run/systemd/private')\nexcept OSError: pass\n",
    )
    .expect("testigo de sistema sintético en tmpfs privado");
    fs::set_permissions(witness, fs::Permissions::from_mode(0o755)).expect("testigo ejecutable");

    let invalid_pid = 2_147_483_647 as libc::pid_t;
    for (name, result) in [
        ("tkill", unsafe {
            libc::syscall(libc::SYS_tkill, invalid_pid, 0)
        }),
        ("tgkill", unsafe {
            libc::syscall(libc::SYS_tgkill, invalid_pid, invalid_pid, 0)
        }),
        ("pidfd_send_signal", unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                -1 as libc::c_int,
                0 as libc::c_int,
                std::ptr::null::<libc::siginfo_t>(),
                0 as libc::c_uint,
            )
        }),
    ] {
        assert_eq!(result, -1, "syscall sintética {name} debía fallar");
    }
    let watchdog = CString::new("/dev/watchdog").expect("ruta sin NUL");
    assert_eq!(
        unsafe { libc::open(watchdog.as_ptr(), libc::O_RDONLY) },
        -1,
        "open sintético de watchdog debía fallar"
    );
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    let how = OpenHow {
        flags: libc::O_RDONLY as u64,
        mode: 0,
        resolve: 0,
    };
    assert_eq!(
        unsafe {
            libc::syscall(
                libc::SYS_openat2,
                libc::AT_FDCWD,
                watchdog.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        },
        -1,
        "openat2 sintético de watchdog debía fallar"
    );
    let dev_dir = CString::new("/dev").expect("ruta sin NUL");
    let dev_fd = unsafe { libc::open(dev_dir.as_ptr(), libc::O_PATH | libc::O_DIRECTORY) };
    assert!(dev_fd >= 0, "directorio /dev privado accesible");
    let relative_watchdog = CString::new("watchdog").expect("ruta sin NUL");
    assert_eq!(
        unsafe { libc::openat(dev_fd, relative_watchdog.as_ptr(), libc::O_RDONLY) },
        -1,
        "openat relativo sintético de watchdog debía fallar"
    );
    assert_eq!(
        unsafe {
            libc::syscall(
                libc::SYS_openat2,
                dev_fd,
                relative_watchdog.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        },
        -1,
        "openat2 relativo sintético de watchdog debía fallar"
    );
    unsafe { libc::close(dev_fd) };
    let child = unsafe { libc::fork() };
    assert!(child >= 0, "fork de testigo sintético");
    if child == 0 {
        let path = CString::new("/tmp/systemctl-witness").expect("ruta sin NUL");
        let empty = CString::new("").expect("ruta vacía");
        let args = [
            CString::new("systemctl-witness").unwrap(),
            CString::new("set-property").unwrap(),
            CString::new("bb-rust-paridad-synthetic.service").unwrap(),
            CString::new("MemoryMax=1G").unwrap(),
        ];
        let mut argv = args.iter().map(|arg| arg.as_ptr()).collect::<Vec<_>>();
        argv.push(std::ptr::null());
        let envp: [*const libc::c_char; 1] = [std::ptr::null()];
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_PATH) };
        if fd >= 0 {
            unsafe {
                libc::syscall(
                    libc::SYS_execveat,
                    fd,
                    empty.as_ptr(),
                    argv.as_ptr(),
                    envp.as_ptr(),
                    libc::AT_EMPTY_PATH,
                );
            }
        }
        unsafe { libc::_exit(127) };
    }
    let mut status = 0;
    assert_eq!(unsafe { libc::waitpid(child, &mut status, 0) }, child);
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "execveat testigo sintético status={status}"
    );

    let code = r#"
import os, socket, subprocess
for probe in (
    lambda: os.kill(2147483647, 0),
    lambda: os.open('/dev/watchdog', os.O_RDONLY),
    lambda: socket.socket(socket.AF_UNIX).connect('/run/systemd/private'),
):
    try: probe()
    except (OSError, subprocess.CalledProcessError): pass
    else: raise RuntimeError('negative control unexpectedly succeeded')
subprocess.run(['/tmp/systemctl-witness', 'set-property', 'bb-rust-paridad-synthetic.service', 'MemoryMax=1G'], check=True)
"#;
    let output = Command::new("/usr/bin/python3")
        .args(["-B", "-I", "-c", code])
        .output()
        .unwrap_or_else(|error| instrument_failure(&format!("Python stdlib: {error}")));
    assert_output_success(&output, "testigo adverso sintético");
}

// ---------------------------------------------------------------------------------------------
// Conduct-by-conduct parity of the live daemon. Every case that starts a process or reads a
// process table runs again inside bwrap; every root the daemon reads is synthetic.
// ---------------------------------------------------------------------------------------------

/// Runs the calling test again with a private /proc, no host cgroups, no network and only /usr,
/// the repository and the two binaries visible. `true` inside that sandbox.
fn sandbox_with(name: &str, extra: &[&str]) -> bool {
    if std::env::var_os("BB_SANDBOXED").is_some() {
        return true;
    }
    let exe = std::env::current_exe().expect("test executable");
    let stubs = Temp::new();
    make_command_stubs(&stubs.0);
    let mut command = Command::new("/usr/bin/bwrap");
    command.args(["--clearenv", "--unshare-all", "--die-with-parent"]);
    command.args(extra);
    command.args(["--ro-bind", "/usr", "/usr", "--ro-bind", "/lib", "/lib"]);
    command.args(["--ro-bind-try", "/lib64", "/lib64"]);
    command.args([
        "--symlink",
        "usr/bin",
        "/bin",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
    ]);
    let binds = [
        repo(),
        exe.clone(),
        PathBuf::from(env!("CARGO_BIN_EXE_bb-usable")),
    ];
    for path in &binds {
        command.arg("--ro-bind").arg(path).arg(path);
    }
    command.arg("--ro-bind").arg(&stubs.0).arg("/stubs");
    for (key, value) in [
        ("PATH", "/stubs:/usr/bin:/bin"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent"),
        ("HOME", "/tmp"),
        ("TMPDIR", "/tmp"),
        ("BB_SANDBOXED", "1"),
    ] {
        command.args(["--setenv", key, value]);
    }
    let output = command
        .arg(exe)
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .output()
        .expect("COULD_NOT_RUN: bwrap");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed"),
        "{name} in sandbox: rc={:?}\n{stdout}\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

fn sandboxed(name: &str) -> bool {
    sandbox_with(name, &[])
}

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static SEQUENCE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "bbu-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        Self(path)
    }
    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
    fn write(&self, rel: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(rel);
        fs::create_dir_all(path.parent().unwrap()).expect("parent");
        fs::write(&path, content).expect("synthetic file");
        path
    }
    fn script(&self, rel: &str, body: &str) -> OsString {
        let path = self.write(rel, format!("#!/bin/sh\n{body}\n"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.into_os_string()
    }
    fn paths(&self) -> Paths {
        Paths {
            psi: self.path("psi"),
            cgroup_root: self.path("cgroup"),
            proc_root: self.path("proc"),
            data: self.path("data"),
            repo: repo(),
        }
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

type Journal = Arc<Mutex<Vec<String>>>;

fn journal() -> (usable::Logger, Journal) {
    let journal: Journal = Arc::default();
    let sink = journal.clone();
    let logger: usable::Logger = Arc::new(move |line| sink.lock().unwrap().push(line.to_owned()));
    (logger, journal)
}

const SETTLE: Duration = Duration::from_secs(20);

fn live(temp: &Temp) -> (Live, Journal) {
    let (logger, journal) = journal();
    let host = Live::new(temp.paths(), None, logger);
    assert!(host.observer.submit(|o| o.pin = refuse_pin));
    (host, journal)
}

fn settle(host: &Live) {
    assert!(host.observer.settle(SETTLE) && host.recorder.settle(SETTLE));
}

fn said(journal: &Journal, needle: &str) -> bool {
    journal.lock().unwrap().iter().any(|l| l.contains(needle))
}

fn jsonl(dir: &Path) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries.map(|e| e.unwrap().path()).collect();
    files.sort();
    files
        .iter()
        .flat_map(|f| {
            fs::read_to_string(f)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).expect("json line"))
                .collect::<Vec<Value>>()
        })
        .collect()
}

fn without_ts(mut row: Value) -> Value {
    assert!(row.as_object_mut().unwrap().remove("ts").is_some(), "ts");
    row
}

/// Runs `source` with the real Python daemon loaded as `module`.
fn python(source: &str, args: &[&OsStr]) -> Value {
    let prelude = "import importlib.machinery, importlib.util, json, pathlib, sys\n\
        repo = pathlib.Path(sys.argv[1]); base = pathlib.Path(sys.argv[2])\n\
        loader = importlib.machinery.SourceFileLoader('bbu', str(repo / 'bin/bb-usable'))\n\
        module = importlib.util.module_from_spec(importlib.util.spec_from_loader('bbu', loader))\n\
        loader.exec_module(module)\n\
        module.CGROUP_ROOT = base / 'cgroup'; module.PROC_ROOT = base / 'proc'\n";
    let output = Command::new("/usr/bin/python3")
        .args(["-B", "-I", "-c"])
        .arg(format!("{prelude}{source}"))
        .arg(repo())
        .args(args)
        .output()
        .expect("python3");
    assert_output_success(&output, "Python oracle");
    serde_json::from_slice(&output.stdout).expect("oracle JSON")
}

const SERVICE: &str = "cgroup/user.slice/user-1000.slice/user@1000.service";
const APP: &str = "cgroup/user.slice/user-1000.slice/user@1000.service/app.slice";
const APP_ROUTE: &str = "/user.slice/user-1000.slice/user@1000.service/app.slice";

/// `/proc/<pid>/{stat,status,cgroup}`. `route` is the cgroup path below the root.
fn synthetic_proc(
    temp: &Temp,
    (pid, pgid): (i32, i32),
    comm: &[u8],
    uids: [u32; 4],
    pages: u64,
    route: &str,
) {
    let mut fields = vec!["0".to_owned(); 24];
    fields[0] = "S".to_owned();
    fields[1] = "1".to_owned();
    fields[2] = pgid.to_string();
    fields[19] = (1000 + pid).to_string();
    fields[21] = pages.to_string();
    let mut stat = format!("{pid} (").into_bytes();
    stat.extend_from_slice(comm);
    stat.extend_from_slice(format!(") {}\n", fields.join(" ")).as_bytes());
    temp.write(&format!("proc/{pid}/stat"), stat);
    let mut status = b"Name:\t".to_vec();
    status.extend_from_slice(comm);
    let [r, e, s, f] = uids;
    status.extend_from_slice(format!("\nUid:\t{r}\t{e}\t{s}\t{f}\n").as_bytes());
    temp.write(&format!("proc/{pid}/status"), status);
    temp.write(&format!("proc/{pid}/cgroup"), format!("0::{route}\n"));
}

const USER: [u32; 4] = [1000; 4];

fn synthetic_unit(temp: &Temp, name: &str, current: &str, procs: &str) {
    let dir = format!("{APP}/{name}");
    temp.write(&format!("{dir}/cgroup.procs"), procs);
    temp.write(&format!("{dir}/memory.current"), current);
}

/// A full app.slice: a runaway group of three (one with non-UTF-8 bytes in its comm and the
/// largest RSS), a protected claude, and enough units to exercise the map cap.
fn ladder_tree() -> Temp {
    let temp = Temp::new();
    temp.write("psi", "full avg10=15\n");
    temp.write(&format!("{APP}/memory.current"), "950000000\n");
    temp.write(&format!("{APP}/memory.max"), "1000000000\n");
    temp.write(&format!("{APP}/cgroup.procs"), "");
    synthetic_unit(&temp, "runaway.scope", "700\n", "2001\n2002\n2005\n");
    temp.write(
        &format!("{APP}/runaway.scope/memory.stat"),
        "anon 600\nfile 50\nshmem 7\nother 1\n",
    );
    temp.write(&format!("{APP}/runaway.scope/memory.swap.current"), "12\n");
    temp.write(
        &format!("{APP}/runaway.scope/dmem.current"),
        "region0 4096\n",
    );
    synthetic_unit(&temp, "app-com.anthropic.Claude-1.scope", "900\n", "2003\n");
    temp.write(
        &format!("{APP}/app-com.anthropic.Claude-1.scope/dmem.current"),
        "",
    );
    for i in 0..9 {
        synthetic_unit(&temp, &format!("app-filler{i}.scope"), "500\n", "");
    }
    synthetic_unit(&temp, "bb-lab-x.scope", "800\n", "");
    synthetic_unit(&temp, "vllm.service", "1\n", "");
    synthetic_unit(&temp, "other.service", "unreadable\n", "");
    let runaway = format!("{APP_ROUTE}/runaway.scope");
    for (pid, pgid, comm, pages) in [
        (2001, 2001, &b"python3"[..], 2000),
        (2002, 2001, &b"pytest"[..], 5000),
        (2005, 2001, &b"py\xff"[..], 7000),
    ] {
        synthetic_proc(&temp, (pid, pgid), comm, USER, pages, &runaway);
    }
    let claude = format!("{APP_ROUTE}/app-com.anthropic.Claude-1.scope");
    synthetic_proc(&temp, (2003, 2003), b"claude", USER, 90_000, &claude);
    temp
}

const FAKE_RECORD: &str = r#"{"esquema":"bb-origen/1","ts":"2027-01-01T00:00:00+0000","motivo":"@","procesos":[{"pid":2005,"comm":"synthetic"}]}"#;

fn fake_record(reason: &str) -> Value {
    serde_json::from_str(&FAKE_RECORD.replace('@', reason)).unwrap()
}

/// A stand-in for `tools/origen_proceso.py`.
fn fake_origin(temp: &Temp, body: &str) -> usable::origin::Origin {
    let script = temp.write("origin.sh", body);
    usable::origin::Origin::new(vec!["/bin/sh".into(), script.into_os_string()])
}

/// Answers with a valid record for the requested reason and keeps its arguments.
fn recording_origin(temp: &Temp) -> usable::origin::Origin {
    let args = temp.path("origin.args");
    let record = FAKE_RECORD.replace('@', "'\"$4\"'");
    fake_origin(
        temp,
        &format!(
            "echo \"$*\" >> '{}'\nprintf '%s' '{record}'\n",
            args.display()
        ),
    )
}

/// Default for every synthetic host: a test that reaches the signal by mistake sends nothing.
fn refuse_pin(pid: i32) -> std::io::Result<usable::ladder::Held> {
    panic!("unexpected signal to synthetic pid {pid}")
}

static SIGNALS: Mutex<Vec<i32>> = Mutex::new(Vec::new());

fn record_pin(pid: i32) -> std::io::Result<usable::ladder::Held> {
    Ok(Box::new(move || {
        SIGNALS.lock().unwrap().push(pid);
        Ok(())
    }))
}

/// The ladder on the calling thread, with everything it needs owned by the test.
struct Rig {
    paths: Paths,
    protected: ProtectedList,
    origin: usable::origin::Origin,
    mapper: usable::memory_map::Mapper,
    access: Access,
    logger: usable::Logger,
    journal: Journal,
    pin: usable::ladder::Pin,
}

impl Rig {
    fn new(temp: &Temp) -> Self {
        let (logger, journal) = journal();
        Self {
            paths: temp.paths(),
            protected: ProtectedList::load(&repo().join("data/procesos_protegidos.json")),
            origin: recording_origin(temp),
            mapper: Default::default(),
            access: Access::Own,
            logger,
            journal,
            pin: record_pin,
        }
    }

    /// A turn with PSI already high for long enough to act.
    fn climb(&mut self, state: LadderState, now: f64) -> LadderState {
        usable::ladder::Ladder {
            paths: &self.paths,
            protected: &self.protected,
            origin: &mut self.origin,
            mapper: &self.mapper,
            access: &self.access,
            logger: &self.logger,
            pin: self.pin,
        }
        .step(Some(15.0), state, now)
    }
}

const SUSTAINED: LadderState = LadderState {
    high_since: Some(-100.0),
    last_kill: None,
};

#[test]
fn ladder_events_match_python_daemon_including_origin_map_and_group_kill() {
    if !sandboxed("ladder_events_match_python_daemon_including_origin_map_and_group_kill") {
        return;
    }
    let temp = ladder_tree();
    let expected = python(
        r#"
module._datos = lambda: base / 'python-data'
signals = []
module.os.kill = lambda pid, sig: signals.append([pid, False])
module.os.killpg = lambda pgid, sig: signals.append([pgid, True])
record = json.loads(sys.argv[3])
module.capturar_origen = lambda motivo, pids: record
state = module.EstadoEscalon(alto_desde=-100.0)
state = module.paso_escalon(15.0, state, 0.0)
module.paso_escalon(15.0, state, 0.0)
rows = [json.loads(l) for f in sorted((base / 'python-data/escalon').glob('*.jsonl'))
        for l in f.read_text().splitlines()]
print(json.dumps({'rows': rows, 'signals': signals}))
"#,
        &[
            temp.0.as_os_str(),
            OsStr::new(&fake_record("escalon").to_string()),
        ],
    );

    let mut rig = Rig::new(&temp);
    let state = rig.climb(SUSTAINED, 0.0);
    assert!(state.last_kill.is_some(), "the kill starts the cooldown");
    rig.climb(state, 0.0);

    let rows = jsonl(&temp.path("data/escalon"));
    let expected_rows = expected["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(expected_rows.len(), 2);
    for (ours, theirs) in rows.into_iter().zip(expected_rows) {
        assert_eq!(without_ts(ours), without_ts(theirs.clone()));
    }
    // Python signals the group at once; here each member is signalled on its own, target first.
    assert_eq!(expected["signals"], json!([[2001, true]]));
    assert_eq!(*SIGNALS.lock().unwrap(), [2005, 2001, 2002]);
    let args = fs::read_to_string(temp.path("origin.args")).unwrap();
    assert!(
        args.contains("capturar --sin-guardar --motivo escalon --top 10 --pid 2005"),
        "{args}"
    );
    assert_eq!(jsonl(&temp.path("data/origen")).len(), 2);
    assert!(said(
        &rig.journal,
        "[bb-usable] ESCALON: PSI 15.0 sostenido"
    ));
    assert!(said(
        &rig.journal,
        "[bb-usable] ESCALON no actua: enfriamiento"
    ));
}

#[test]
fn ladder_selects_the_largest_unprotected_process_and_honours_the_cooldown() {
    use usable::ladder::{
        Action, Sample, decide, group_rule, protected, read_app_slices, read_candidates,
    };
    let temp = ladder_tree();
    let list = ProtectedList::load(&repo().join("data/procesos_protegidos.json"));
    let slices = read_app_slices(&temp.path("cgroup")).expect("app.slice readable");
    let found = read_candidates(&slices, &temp.path("proc")).expect("complete inventory");
    assert_eq!(found.len(), 4);
    let sample = |now| Sample {
        now,
        psi: Some(15.0),
        slices: Some(&slices),
        candidates: Some(&found),
        own_pid: 9999,
    };
    let first = decide(&sample(100.0), LadderState::default(), &list);
    assert_eq!(first.action, Action::Nothing);
    let second = decide(&sample(160.0), first.state, &list);
    assert_eq!(second.action, Action::Kill);
    let target = second.target.expect("target");
    assert_eq!(target.pid, 2005);
    let cooling = decide(&sample(400.0), second.state, &list);
    assert_eq!(cooling.action, Action::Nothing);
    assert!(cooling.condition);

    let mut root = target.clone();
    for slot in 0..4 {
        root.uids = USER;
        root.uids[slot] = 0;
        assert!(protected(&root, 9999, &list).is_some(), "uid slot {slot}");
    }
    let group: Vec<_> = found.iter().filter(|p| p.pgid == 2001).cloned().collect();
    let whole = |members| group_rule(&target, members, &slices, 9999, 9999, &list).0;
    assert!(whole(Some(&group[..])));
    assert!(!whole(None), "unreadable members");
    assert!(
        !whole(Some(&[][..])),
        "a list without the target is partial"
    );
    assert!(!whole(Some(&found[..])), "a protected member");
    let mut elsewhere = group.clone();
    elsewhere[0].slice_path = Some("/elsewhere/app.slice".to_owned());
    assert!(
        !whole(Some(&elsewhere[..])),
        "a member of another app.slice"
    );
    assert!(!group_rule(&target, Some(&group), &slices, 9999, 2001, &list).0);
}

#[test]
fn an_incomplete_inventory_or_group_signals_nobody_it_did_not_verify() {
    use usable::ladder::{read_app_slices, read_candidates, read_group};
    let temp = ladder_tree();
    let (cgroup, proc) = (temp.path("cgroup"), temp.path("proc"));
    let slices = read_app_slices(&cgroup).unwrap();
    let inventory = || read_candidates(&slices, &proc);
    assert!(inventory().is_some());
    let root_procs = temp.path(&format!("{APP}/cgroup.procs"));
    fs::remove_file(&root_procs).unwrap();
    assert!(
        inventory().is_none(),
        "missing root cgroup.procs must reject inventory"
    );
    fs::create_dir(&root_procs).unwrap();
    assert!(
        inventory().is_none(),
        "unreadable root cgroup.procs must reject inventory"
    );
    fs::remove_dir(&root_procs).unwrap();
    temp.write(&format!("{APP}/cgroup.procs"), "");

    // A process that exited between the listing and the reading is not a hole.
    fs::remove_dir_all(temp.path("proc/2002")).unwrap();
    assert_eq!(inventory().unwrap().len(), 3);

    let procs = format!("{APP}/runaway.scope/cgroup.procs");
    temp.write(&procs, "2001\nnot-a-pid\n2005\n");
    assert!(inventory().is_none(), "invalid token");
    temp.write(&procs, "2001\n2005\n");

    fs::remove_file(temp.path("proc/2003/status")).unwrap();
    fs::create_dir(temp.path("proc/2003/status")).unwrap();
    assert!(inventory().is_none(), "a process that cannot be read");
    let mut rig = Rig::new(&temp);
    rig.pin = refuse_pin;
    rig.climb(SUSTAINED, 0.0);
    assert!(said(
        &rig.journal,
        "/proc o cgroup.procs ilegible: no se mata"
    ));

    // The same hole in the group list leaves only the verified target.
    fs::remove_dir(temp.path("proc/2003/status")).unwrap();
    assert!(read_group(&proc, &cgroup, 2001).is_some());
    temp.write("proc/2777/stat", "unparsable");
    assert!(read_group(&proc, &cgroup, 2001).is_none());
}

/// What changes under the pin's feet: a path to overwrite and its new content.
static SWAP: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

fn swapping_pin(pid: i32) -> std::io::Result<usable::ladder::Held> {
    if let Some((path, text)) = SWAP.lock().unwrap().take() {
        fs::write(path, text).unwrap();
    }
    record_pin(pid)
}

#[test]
fn eligibility_is_checked_again_after_the_process_is_pinned() {
    use usable::ladder::{Killer, Miss, read_app_slices, read_candidates};
    let temp = ladder_tree();
    let (cgroup, proc) = (temp.path("cgroup"), temp.path("proc"));
    let slices = read_app_slices(&cgroup).unwrap();
    let found = read_candidates(&slices, &proc).unwrap();
    let chosen = found.iter().find(|p| p.pid == 2001).unwrap();
    let list = ProtectedList::load(&repo().join("data/procesos_protegidos.json"));
    let killer = Killer {
        proc_root: &proc,
        cgroup_root: &cgroup,
        own_pid: 9999,
        list: &list,
        pin: swapping_pin,
    };
    let stat = fs::read_to_string(temp.path("proc/2001/stat")).unwrap();
    let status = fs::read_to_string(temp.path("proc/2001/status")).unwrap();
    let route = fs::read_to_string(temp.path("proc/2001/cgroup")).unwrap();
    let cases = [
        ("stat", stat.replace("3001", "4001"), Miss::Changed),
        ("stat", stat.replace("python3", "perl"), Miss::Changed),
        ("stat", stat.replace("python3", "sshd"), Miss::Protected),
        (
            "status",
            status.replace("Uid:\t1000\t1000", "Uid:\t1000\t1001"),
            Miss::Changed,
        ),
        (
            "status",
            status.replace("Uid:\t1000\t1000", "Uid:\t1000\t0"),
            Miss::Protected,
        ),
        ("cgroup", route.replace("runaway", "other"), Miss::Changed),
        ("cgroup", "0::/docker.slice\n".to_owned(), Miss::Protected),
    ];
    for (file, text, expected) in cases {
        let path = temp.path(&format!("proc/2001/{file}"));
        let before = fs::read_to_string(&path).unwrap();
        *SWAP.lock().unwrap() = Some((path.clone(), text));
        assert_eq!(killer.signal(chosen), Err(expected), "{file}");
        fs::write(path, before).unwrap();
    }
    assert!(SIGNALS.lock().unwrap().is_empty());

    // The target is not touched: nobody else in its group is either.
    *SWAP.lock().unwrap() = Some((temp.path("proc/2001/stat"), stat.replace("3001", "9")));
    let effect = killer.execute(chosen, Some(&found));
    assert!(effect.contains("cambio de identidad"), "{effect}");
    assert!(SIGNALS.lock().unwrap().is_empty());
    temp.write("proc/2001/stat", &stat);

    // A leader that left the group cannot authorize signalling any member.
    temp.write("proc/2001/stat", stat.replace(" 2001 ", " 2009 "));
    let group: Vec<_> = found.iter().filter(|p| p.pgid == 2001).cloned().collect();
    let effect = killer.execute(chosen, Some(&group));
    assert!(effect.contains("cambio de identidad"), "{effect}");
    assert!(SIGNALS.lock().unwrap().is_empty());
    temp.write("proc/2001/stat", &stat);

    // A member that left the group is spared, while the others still receive signals.
    let group: Vec<_> = found.iter().filter(|p| p.pgid == 2001).cloned().collect();
    let member_stat = fs::read_to_string(temp.path("proc/2002/stat")).unwrap();
    temp.write("proc/2002/stat", member_stat.replace(" 2001 ", " 2002 "));
    let effect = killer.execute(chosen, Some(&group));
    assert!(effect.contains("2002 Changed"), "{effect}");
    assert_eq!(*SIGNALS.lock().unwrap(), [2001, 2005]);
    SIGNALS.lock().unwrap().clear();
    temp.write("proc/2002/stat", member_stat);

    // A member that stopped qualifying is spared; the rest are signalled one by one.
    let group: Vec<_> = found.iter().filter(|p| p.pgid == 2001).cloned().collect();
    temp.write("proc/2002/cgroup", "0::/docker.slice\n");
    let effect = killer.execute(chosen, Some(&group));
    assert_eq!(effect, "SIGKILL al grupo 2001 (sin señal: 2002 Protected)");
    assert_eq!(*SIGNALS.lock().unwrap(), [2001, 2005]);
}

#[test]
fn ladder_panic_never_reaches_the_loop_and_keeps_the_cooldown() {
    fn exploding(_: i32) -> std::io::Result<usable::ladder::Held> {
        panic!("synthetic failure inside the ladder")
    }
    if !sandboxed("ladder_panic_never_reaches_the_loop_and_keeps_the_cooldown") {
        return;
    }
    let temp = ladder_tree();
    let mut rig = Rig::new(&temp);
    rig.pin = exploding;
    let state = rig.climb(SUSTAINED, 0.0);
    assert!(
        state.last_kill.is_some(),
        "cooldown decided before acting survives"
    );
    assert!(said(&rig.journal, "ESCALON FALLO"));
}

#[test]
fn ladder_does_not_act_when_the_origin_cannot_be_written() {
    if !sandboxed("ladder_does_not_act_when_the_origin_cannot_be_written") {
        return;
    }
    let temp = ladder_tree();
    temp.write("data/origen", "a file, not a directory");
    let mut rig = Rig::new(&temp);
    rig.pin = refuse_pin;
    let state = rig.climb(SUSTAINED, 0.0);
    assert!(state.last_kill.is_some());
    assert!(said(&rig.journal, "ESCALON FALLO"));
    assert_eq!(jsonl(&temp.path("data/escalon"))[0]["accion"], "matar");

    let (mut host, journal) = live(&temp);
    let origin = recording_origin(&temp);
    assert!(host.observer.submit(move |o| o.origin = origin));
    host.collapse_origin(10);
    settle(&host);
    assert!(said(&journal, "origen del COLAPSO no registrado"));
}

#[test]
fn the_signal_reaches_exactly_the_pinned_process() {
    use std::os::unix::process::ExitStatusExt;
    use usable::ladder::{Killer, Miss, pin_process, read_proc};
    if !sandboxed("the_signal_reaches_exactly_the_pinned_process") {
        return;
    }
    let mut child = Command::new("/usr/bin/sleep")
        .arg("60")
        .spawn()
        .expect("own child");
    let pid = child.id() as i32;
    let proc = Path::new("/proc");
    let route = usable::ladder::scope_of(proc, Path::new("/sys/fs/cgroup"), pid).unwrap();
    let mut target = read_proc(proc, pid, route.0, route.1).unwrap().unwrap();
    let list = ProtectedList::load(&repo().join("data/procesos_protegidos.json"));
    let killer = Killer {
        proc_root: proc,
        cgroup_root: Path::new("/sys/fs/cgroup"),
        own_pid: std::process::id() as i32,
        list: &list,
        pin: pin_process,
    };
    // Outside any app.slice the real process is protected.
    assert_eq!(killer.signal(&target), Err(Miss::Protected));
    assert!(child.try_wait().unwrap().is_none());
    // The descriptor itself, once taken, signals that process and nothing else.
    let held = pin_process(pid).expect("pidfd");
    held().expect("signal");
    assert_eq!(child.wait().expect("reap").signal(), Some(libc::SIGKILL));
    target.start += 1;
    assert_eq!(killer.signal(&target), Err(Miss::Changed), "reaped pid");
}

#[test]
fn confinement_switch_and_records_match_python_daemon() {
    if !sandboxed("confinement_switch_and_records_match_python_daemon") {
        return;
    }
    let temp = Temp::new();
    let pressure = |v: &str| format!("some avg10=1.00 total=1\nfull avg10={v} total=1\n");
    temp.write(&format!("{APP}/memory.pressure"), pressure("50.00"));
    temp.write(
        &format!("{APP}/memory.stat"),
        "anon 10\nfile 20\nshmem 3\npgscan 4\npgsteal 5\nworkingset_refault_file 6\n",
    );
    temp.write("cgroup/docker.slice/memory.pressure", pressure("0.00"));
    temp.write("cgroup/system.slice/memory.pressure", pressure("0.00"));
    temp.write(
        "proc/meminfo",
        "MemTotal: 10 kB\nSwapTotal: 100 kB\nSwapFree: 40 kB\n",
    );
    temp.write("proc/pressure/io", pressure("2.00"));
    temp.write("proc/pressure/cpu", pressure("3.00"));

    let cases = [
        ("missing", None),
        ("broken", Some("{")),
        ("unknown", Some(r#"{"modos":{"atasco_confinado":"otro"}}"#)),
        ("off", Some(r#"{"modos":{"atasco_confinado":"off"}}"#)),
        (
            "observe",
            Some(r#"{"modos":{"atasco_confinado":"observar"}}"#),
        ),
        ("act", Some(r#"{"modos":{"atasco_confinado":"actuar"}}"#)),
    ];
    for (name, switch) in cases {
        for side in ["rust", "python"] {
            fs::create_dir_all(temp.path(&format!("{side}-{name}"))).unwrap();
            if let Some(text) = switch {
                temp.write(&format!("{side}-{name}/interruptores.json"), text);
            }
        }
        let mut paths = temp.paths();
        paths.data = temp.path(&format!("rust-{name}"));
        let (logger, _) = journal();
        let mut host = Live::new(paths, None, logger);
        for previous in [0usize, 40] {
            let expected = python(
                "module._datos = lambda: base / ('python-' + sys.argv[3])\n\
                 print(json.dumps(module.paso_confinado(int(sys.argv[4]))))\n",
                &[
                    temp.0.as_os_str(),
                    OsStr::new(name),
                    OsStr::new(&previous.to_string()),
                ],
            );
            let (decision, count) = host.confined(previous);
            assert_eq!(
                json!([decision_name(decision), count]),
                expected,
                "{name} {previous}"
            );
        }
        let rows = |side: &str| {
            jsonl(&temp.path(&format!("{side}-{name}/interruptores")))
                .into_iter()
                .map(without_ts)
                .collect::<Vec<_>>()
        };
        assert_eq!(rows("rust"), rows("python"), "{name}: rows");
        assert_eq!(rows("rust").is_empty(), !matches!(name, "observe" | "act"));
    }

    // A record that cannot be written retains, as always.
    temp.write(
        "blocked/interruptores.json",
        r#"{"modos":{"atasco_confinado":"actuar"}}"#,
    );
    temp.write("blocked/interruptores", "a file, not a directory");
    let mut paths = temp.paths();
    paths.data = temp.path("blocked");
    let (logger, journal) = journal();
    let mut host = Live::new(paths, None, logger);
    assert_eq!(host.confined(0), (ConfinementDecision::Retain, 0));
    assert!(said(&journal, "ATASCO CONFINADO fallo"));
}

#[test]
fn slice_pressure_keeps_absent_unreadable_and_zero_apart() {
    use usable::confinement::{parse_slice_pressure, read_slice_pressures};
    assert_eq!(parse_slice_pressure("full avg10=0.00 total=0\n"), Some(0.0));
    for bad in [
        "full avg10=0 bad-field",
        "full avg10=0 total=x",
        "full avg10=0 avg10=50",
        "full avg10=-1",
        "full avg10=nan",
        "full total=1",
        "full avg10=0\nfull avg10=50",
        "some avg10=0",
        "",
    ] {
        assert_eq!(parse_slice_pressure(bad), None, "{bad:?}");
    }

    let temp = Temp::new();
    let pressure = |dir: &str, text: &str| {
        temp.write(&format!("{dir}/memory.pressure"), text);
    };
    pressure(APP, "full avg10=50\n");
    pressure("cgroup/docker.slice", "full avg10=0\n");
    pressure("cgroup/system.slice", "full avg10=0\n");
    let root = temp.path("cgroup");
    let read = || read_slice_pressures(&root);
    let class = || classify_pressures(read());
    assert_eq!((read().orca, read().llmlocal), (Some(0.0), Some(0.0)));
    assert_eq!(class(), ConfinementClass::Confined);

    pressure("cgroup/docker.slice", "full avg10=0 bad-field\n");
    assert_eq!(class(), ConfinementClass::Unknown, "the auditors' probe");
    pressure("cgroup/docker.slice", "full avg10=0\n");

    for slice in [
        format!("{SERVICE}/orca_ptys_orca_daemon_1.slice"),
        "cgroup/bbllmlocal.slice".to_owned(),
    ] {
        fs::create_dir_all(temp.path(&slice)).unwrap();
        assert_eq!(class(), ConfinementClass::Unknown, "{slice} without data");
        pressure(&slice, "full avg10=3.4\n");
        assert_eq!(class(), ConfinementClass::General, "{slice} busy");
        pressure(&slice, "full avg10=0\n");
        assert_eq!(class(), ConfinementClass::Confined, "{slice} quiet");
    }

    // An enumeration that fails is not an absence.
    let service = temp.path(SERVICE);
    fs::set_permissions(&service, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&service).is_err() {
        assert_eq!(read().orca, None);
        assert_eq!(class(), ConfinementClass::Unknown);
    }
    fs::set_permissions(&service, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn streak_hysteresis_requires_two_consecutive_lows() {
    let mut inputs = vec![sample(Some(25.0)); usable::PSI_ACT_SONDAS];
    inputs.extend([sample(Some(1.0)), sample(Some(1.0))]);
    let mut host = Recorder::new(&inputs);
    usable::run(&mut host).unwrap();
    assert_eq!(host.cleared, 1, "only the second low clears and rearms");
    let events = host.events;
    let pets = events
        .iter()
        .filter(|e| **e == json!(["notify", "WATCHDOG=1"]))
        .count();
    // Start-up pet, nine below the cut, none at the cut, none on the first low, one on the second.
    assert_eq!(pets, 1 + 9 + 1);
    let all = serde_json::to_string(&events).unwrap();
    assert!(all.contains("UNA sonda no absuelve"));
    assert!(all.contains("se corta. Era un pico, no un colapso"));
}

#[test]
fn collapse_origin_is_recorded_once_and_every_failure_says_not_collected() {
    if !sandboxed("collapse_origin_is_recorded_once_and_every_failure_says_not_collected") {
        return;
    }
    let temp = Temp::new();
    let (mut host, journal) = live(&temp);
    let origin = recording_origin(&temp);
    assert!(host.observer.submit(move |o| o.origin = origin));
    host.collapse_origin(9);
    host.collapse_origin(11);
    settle(&host);
    assert!(
        jsonl(&temp.path("data/origen")).is_empty(),
        "only at the cut"
    );
    host.collapse_origin(10);
    settle(&host);
    assert_eq!(jsonl(&temp.path("data/origen")), [fake_record("colapso")]);
    let args = fs::read_to_string(temp.path("origin.args")).unwrap();
    assert_eq!(
        args.trim(),
        "capturar --sin-guardar --motivo colapso --top 10"
    );

    assert!(host.observer.submit(|o| {
        o.origin = usable::origin::Origin::new(vec!["/no/existe/python3".into()]);
    }));
    host.announce();
    settle(&host);
    assert!(said(&journal, "ORIGEN NO CARGADO"));
    assert!(said(&journal, "procesos protegidos:"));
    assert!(said(&journal, "auxiliary identity:"));
}

#[test]
fn the_origin_child_cannot_outlive_its_deadline_or_overrun_its_output() {
    if !sandboxed("the_origin_child_cannot_outlive_its_deadline_or_overrun_its_output") {
        return;
    }
    let temp = Temp::new();
    let data = temp.path("data");
    let capture = |body: &str| {
        let mut origin = fake_origin(&temp, body);
        origin.deadline = Duration::from_millis(500);
        let started = Instant::now();
        let record = origin.capture("colapso", &[], &data, &Access::Own);
        assert!(
            started.elapsed() < Duration::from_millis(1900),
            "{body}: {:?}",
            started.elapsed()
        );
        record
    };
    let valid = fake_record("colapso").to_string();
    // The auditors' probes: output closed while the child lives, and a descendant holding it.
    for body in [
        "exec sleep 30\n".to_owned(),
        format!("printf '%s' '{valid}'\nexec >&-\nsleep 30\n"),
        format!("printf '%s' '{valid}'\nsleep 30 &\n"),
    ] {
        let record = capture(&body);
        assert_eq!(record["estado"], "NOT_COLLECTED", "{body}: {record}");
        assert!(record["motivo"].as_str().unwrap().contains("plazo"));
    }
    let record = capture("head -c 5000000 /dev/zero\n");
    assert!(
        record["motivo"].as_str().unwrap().contains("mas de"),
        "{record}"
    );
    for body in [
        "exit 3\n".to_owned(),
        "echo not-json\n".to_owned(),
        "echo '{}'\n".to_owned(),
        format!("printf '%s' '{}'\n", fake_record("otro")),
        format!("printf '%s' '{}'\n", valid.replace("bb-origen/1", "x/1")),
        format!("printf '%s' '{}'\n", valid.replace("2027-01", "../..-")),
        format!(
            "printf '%s' '{}'\n",
            valid.replace("\"pid\":2005", "\"pid\":\"x\"")
        ),
    ] {
        assert_eq!(capture(&body)["estado"], "NOT_COLLECTED", "{body}");
    }
    assert!(jsonl(&temp.path("data/origen")).is_empty());

    // More than a pipe buffer is drained, and nothing of the daemon's environment is inherited.
    let env_file = temp.path("env");
    let padding = " ".repeat(200_000);
    let record = capture(&format!(
        "env > '{}'\nprintf '%s%s' '{padding}' '{valid}'\n",
        env_file.display()
    ));
    assert_eq!(record["esquema"], "bb-origen/1", "{record}");
    let inherited = fs::read_to_string(env_file).unwrap();
    assert!(
        !inherited.contains("BB_SANDBOXED") && !inherited.contains("HOME="),
        "{inherited}"
    );

    // A descendant left behind in the group does not survive the capture.
    let marker = temp.path("survivor");
    let record = capture(&format!(
        "(sleep 1; echo alive > '{}') >/dev/null &\nprintf '%s' '{valid}'\n",
        marker.display()
    ));
    assert_eq!(record["esquema"], "bb-origen/1", "{record}");
    std::thread::sleep(Duration::from_millis(1600));
    assert!(!marker.exists(), "the group was not killed");
}

#[test]
fn the_real_origin_tool_accepts_the_daemon_command_line() {
    if !sandboxed("the_real_origin_tool_accepts_the_daemon_command_line") {
        return;
    }
    let temp = Temp::new();
    let mut origin = usable::origin::Origin::python(&temp.paths());
    assert_eq!(origin.unavailable(), None);
    let own = std::process::id() as i32;
    let record = origin.capture("prueba", &[own], &temp.path("data"), &Access::Own);
    assert_eq!(record["esquema"], "bb-origen/1", "{record}");
    assert!(
        record["procesos"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["pid"] == own)
    );
    assert_eq!(jsonl(&temp.path("data/origen")).len(), 1);
}

#[test]
fn collapse_map_is_published_once_per_streak_and_matches_python() {
    if !sandboxed("collapse_map_is_published_once_per_streak_and_matches_python") {
        return;
    }
    let temp = ladder_tree();
    let (mut host, journal) = live(&temp);
    host.collapse_map(9);
    settle(&host);
    assert!(jsonl(&temp.path("data/escalon")).is_empty());
    host.collapse_map(10);
    host.collapse_map(11);
    settle(&host);
    assert_eq!(
        jsonl(&temp.path("data/escalon")).len(),
        1,
        "once per streak"
    );
    host.streak_cleared();
    host.collapse_map(15);
    settle(&host);
    let rows = jsonl(&temp.path("data/escalon"));
    assert_eq!(rows.len(), 2, "{:?}", journal.lock().unwrap());
    let expected = python(
        "apps = module._apps_slice()\n\
         units = [u for a in apps for u in module._MAPA.unidades_de(a)]\n\
         print(json.dumps(module._MAPA.captura(units, module._MAPA.lee_clases())))\n",
        &[temp.0.as_os_str()],
    );
    assert_eq!(rows[0]["evento"], "COLAPSO");
    assert_eq!(rows[0]["mapa_memoria"], expected);
    assert_eq!(
        expected["omitidas"], 4,
        "the synthetic tree exercises the cap"
    );

    let blind = Temp::new();
    blind.write("cgroup/user.slice", "a file, not a hierarchy");
    let (mut host, journal) = live(&blind);
    host.collapse_map(10);
    settle(&host);
    assert_eq!(
        jsonl(&blind.path("data/escalon"))[0]["mapa_memoria"]["estado"],
        "NOT_COLLECTED"
    );
    assert!(said(&journal, "lista de unidades ilegible"));
}

#[test]
fn a_map_that_never_returns_is_abandoned_and_not_stacked() {
    use usable::memory_map::Mapper;
    let mapper = Mapper::default();
    let (release, held) = mpsc::channel::<()>();
    let started = Instant::now();
    let late = mapper.bounded(Duration::from_millis(100), move || {
        let _ = held.recv();
        json!({})
    });
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(late["estado"], "NOT_COLLECTED");
    let busy = mapper.bounded(Duration::from_secs(1), || json!({"ran": true}));
    assert!(busy["motivo"].as_str().unwrap().contains("worker anterior"));
    drop(release);

    // A worker that dies frees the slot.
    let mapper = Mapper::default();
    let dead = mapper.bounded(Duration::from_secs(5), || panic!("synthetic"));
    assert_eq!(dead["estado"], "NOT_COLLECTED");
    let next = mapper.bounded(Duration::from_secs(5), || json!({"ran": true}));
    assert_eq!(next["ran"], true, "{next}");
}

#[test]
fn map_classes_match_with_the_globs_python_uses() {
    let temp = Temp::new();
    fs::create_dir_all(temp.path("slice/app-render7.scope")).unwrap();
    temp.write("slice/app-render7.scope/memory.current", "4096\n");
    let classes = temp.write(
        "classes.json",
        r#"{"clases":[{"clase":"render","rango":9,"patrones":["app-render[0-9].scope"]}]}"#,
    );
    let map = usable::memory_map::for_kill(&[temp.path("slice")], &[], &classes);
    assert_eq!(map["unidades"][0]["clase"], "render", "{map}");
}

#[test]
fn reads_and_appends_refuse_links_and_fifos_without_blocking() {
    use usable::files::{append_jsonl, read_text};
    let temp = Temp::new();
    let real = temp.write("outside/real", "untouched\n");
    fs::create_dir_all(temp.path("data/escalon")).unwrap();
    let link = temp.path("data/escalon/link.jsonl");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(append_jsonl(&link, &json!({})).is_err());
    assert!(read_text(&link).is_err());
    assert_eq!(fs::read_to_string(&real).unwrap(), "untouched\n");

    let fifo = temp.path("data/escalon/fifo.jsonl");
    let c_path = CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a NUL-terminated path inside the test directory.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let started = Instant::now();
    assert!(append_jsonl(&fifo, &json!({})).is_err(), "no reader");
    assert!(read_text(&fifo).is_err(), "no writer");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_root_daemon_takes_the_data_owners_identity_or_none() {
    if !sandboxed("a_root_daemon_takes_the_data_owners_identity_or_none") {
        return;
    }
    // SAFETY: geteuid cannot fail.
    let me = unsafe { libc::geteuid() };
    let temp = Temp::new();
    let data = temp.path("home/share/blackbox");
    assert_eq!(Access::for_daemon(1000, &data), Access::Own);
    let Access::As(identity) = Access::for_daemon(0, &data) else {
        panic!("the nearest existing ancestor names the owner")
    };
    assert_eq!(identity.uid, me);

    // A link of the user's into somebody else's tree must not choose the identity.
    std::os::unix::fs::symlink("/usr/share", temp.path("stray")).unwrap();
    let stray = Access::for_daemon(0, &temp.path("stray"));
    assert!(matches!(stray, Access::Untrusted(_)), "{stray:?}");
    assert!(stray.append(&temp.path("x.jsonl"), &json!({})).is_err());
    assert!(!temp.path("x.jsonl").exists());
    assert!(stray.apply(&mut Command::new("/usr/bin/true")).is_err());

    // Privileges that cannot be dropped mean no child and no auxiliary, never a privileged one.
    let marker = temp.path("ran");
    let mut command = Command::new("/usr/bin/touch");
    command.arg(&marker);
    let access = Access::As(identity);
    access.apply(&mut command).unwrap();
    assert!(command.status().is_err(), "setgroups needs privilege");
    assert!(!marker.exists());
    let adopted = std::thread::spawn(move || access.adopt_on_this_thread())
        .join()
        .unwrap();
    assert!(adopted.is_err());
}

#[test]
fn a_root_owned_data_directory_runs_nothing_from_the_checkout() {
    if !sandbox_with(
        "a_root_owned_data_directory_runs_nothing_from_the_checkout",
        &["--unshare-user", "--uid", "0", "--gid", "0"],
    ) {
        return;
    }
    let temp = Temp::new();
    let access = Access::for_daemon(0, &temp.path("data"));
    assert_eq!(access, Access::RootData);
    assert!(access.apply(&mut Command::new("/usr/bin/true")).is_err());
    assert!(
        access
            .append(&temp.path("data/x.jsonl"), &json!({}))
            .is_ok()
    );
    let mut origin = recording_origin(&temp);
    let record = origin.capture("colapso", &[], &temp.path("data"), &access);
    assert_eq!(record["estado"], "NOT_COLLECTED");
    assert!(!temp.path("origin.args").exists());
}

#[test]
fn psi_probe_and_latency_probes() {
    if !sandboxed("psi_probe_and_latency_probes") {
        return;
    }
    let temp = Temp::new();
    let (mut host, _) = live(&temp);
    assert_eq!(host.psi(), None, "missing file is unmeasured, not healthy");
    for (content, expected) in [
        ("some avg10=1.0\nfull avg10=98.70 avg60=0\n", Some(98.70)),
        ("full avg10=0.00\n", Some(0.0)),
        ("full avg10=not-a-number\n", None),
        ("some avg10=1.0 total=1\n", None),
    ] {
        temp.write("psi", content);
        assert_eq!(host.psi(), expected, "{content}");
    }

    assert!(usable::probe(usable::PROBE_BYTES).expect("64 MiB") > 0.0);
    assert!(
        usable::probe(usize::MAX / 2).is_err(),
        "no allocation is an error, not a time"
    );

    let mut runner = usable::process::Bounded::default();
    let mut ask = |display: Option<&str>, xset: OsString| {
        usable::Desktop {
            display: display.map(OsString::from),
            xauthority: None,
            xset,
            timeout_s: 1.0,
        }
        .latency_ms(&mut runner, &Access::Own)
    };
    let display = Some(":synthetic");
    let ok = temp.script("ok", "exit 0");
    assert!(ask(display, ok.clone()).is_some());
    assert_eq!(ask(None, ok.clone()), None);
    assert_eq!(ask(Some(""), ok), None);
    assert_eq!(ask(display, temp.script("refuses", "exit 1")), None);
    assert_eq!(ask(display, OsString::from("/no/existe/xset")), None);
    assert_eq!(
        ask(display, temp.script("hangs", "exec sleep 30")),
        Some(1000.0)
    );
    for (raw, expected) in [
        (None, 5.0),
        (Some("1.5"), 1.5),
        (Some(" 2 "), 2.0),
        (Some("40"), 5.0),
        (Some("-1"), 5.0),
        (Some("inf"), 5.0),
        (Some("x"), 5.0),
    ] {
        assert_eq!(usable::x_timeout(raw), expected, "{raw:?}");
    }
}

/// A host whose second probe never returns until released.
struct HungProbe {
    sent: mpsc::Sender<String>,
    release: mpsc::Receiver<()>,
    probes: usize,
    sleeps: usize,
    explode: bool,
}

impl Host for HungProbe {
    fn sleep(&mut self) -> bool {
        self.sleeps += 1;
        self.sleeps == 1
    }
    fn psi(&mut self) -> Option<f64> {
        Some(0.0)
    }
    fn probe(&mut self) -> f64 {
        self.probes += 1;
        assert!(
            !(self.explode && self.probes == 2),
            "synthetic panic in the loop"
        );
        if self.probes == 2 {
            let _ = self.release.recv();
            return usable::PROBE_DEADLINE_S + 1.0;
        }
        0.001
    }
    fn observe(&mut self, _: Option<f64>) {}
    fn notify(&mut self, state: &str) -> std::io::Result<()> {
        let _ = self.sent.send(state.to_owned());
        Ok(())
    }
    fn log(&mut self, _: &str) {}
    fn announce(&mut self) {}
    fn confined(&mut self, _: usize) -> (ConfinementDecision, usize) {
        (ConfinementDecision::Retain, 0)
    }
    fn collapse_origin(&mut self, _: usize) {}
    fn collapse_map(&mut self, _: usize) {}
    fn streak_cleared(&mut self) {}
}

#[test]
fn a_hung_or_late_probe_gets_no_pet() {
    let (sent, received) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let daemon = std::thread::spawn(move || {
        usable::run(&mut HungProbe {
            sent,
            release: held,
            probes: 0,
            sleeps: 0,
            explode: false,
        })
    });
    let wait = Duration::from_secs(5);
    assert_eq!(received.recv_timeout(wait).unwrap(), "READY=1");
    assert_eq!(received.recv_timeout(wait).unwrap(), "WATCHDOG=1");
    assert!(
        received.recv_timeout(Duration::from_millis(300)).is_err(),
        "hung: no side heartbeat"
    );
    drop(release);
    daemon.join().unwrap().unwrap();
    assert!(received.try_recv().is_err(), "late probe: no pet either");
}

/// A panic on the heartbeat thread is not swallowed: the process dies and systemd acts.
#[test]
fn a_panic_in_the_loop_ends_the_daemon() {
    let (sent, received) = mpsc::channel();
    let (_release, held) = mpsc::channel();
    let daemon = std::thread::spawn(move || {
        usable::run(&mut HungProbe {
            sent,
            release: held,
            probes: 0,
            sleeps: 0,
            explode: true,
        })
    });
    assert!(daemon.join().is_err());
    assert_eq!(
        received.try_iter().count(),
        2,
        "READY and the start-up pet, nothing later"
    );
}

/// The production host for a fixed number of turns, counting its pets.
struct Turns {
    live: Live,
    left: usize,
    pets: usize,
}

impl Host for Turns {
    fn sleep(&mut self) -> bool {
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        self.live.sleep()
    }
    fn psi(&mut self) -> Option<f64> {
        self.live.psi()
    }
    fn probe(&mut self) -> f64 {
        0.001
    }
    fn observe(&mut self, psi: Option<f64>) {
        self.live.observe(psi);
    }
    fn notify(&mut self, state: &str) -> std::io::Result<()> {
        self.pets += usize::from(state == "WATCHDOG=1");
        Ok(())
    }
    fn log(&mut self, line: &str) {
        self.live.log(line);
    }
    fn announce(&mut self) {
        self.live.announce();
    }
    fn confined(&mut self, count: usize) -> (ConfinementDecision, usize) {
        self.live.confined(count)
    }
    fn collapse_origin(&mut self, sustained: usize) {
        self.live.collapse_origin(sustained);
    }
    fn collapse_map(&mut self, sustained: usize) {
        self.live.collapse_map(sustained);
    }
    fn streak_cleared(&mut self) {
        self.live.streak_cleared();
    }
}

fn block_forever<S>() -> impl FnOnce(&mut S) + Send {
    |_| loop {
        std::thread::park();
    }
}

#[test]
fn a_blocked_auxiliary_is_announced_and_leaves_the_heartbeat_intact() {
    if !sandboxed("a_blocked_auxiliary_is_announced_and_leaves_the_heartbeat_intact") {
        return;
    }
    // (PSI, block the observer, block the recorder, expected pets after the start-up one).
    for (psi, observer, recorder, pets) in [
        ("0.00", true, true, 20),
        // Confined stall in `actuar`: a stuck ladder does not cost the pet...
        ("50.00", true, false, 9 + 11),
        // ...and an unconfirmed record retains it.
        ("50.00", false, true, 9),
    ] {
        let temp = Temp::new();
        temp.write("psi", format!("full avg10={psi}\n"));
        temp.write(&format!("{APP}/memory.pressure"), "full avg10=50\n");
        temp.write("cgroup/docker.slice/memory.pressure", "full avg10=0\n");
        temp.write("cgroup/system.slice/memory.pressure", "full avg10=0\n");
        temp.write(
            "data/interruptores.json",
            r#"{"modos":{"atasco_confinado":"actuar"}}"#,
        );
        let (mut live, journal) = live(&temp);
        live.interval = Duration::from_millis(20);
        live.stuck_after = Duration::from_millis(50);
        if observer {
            assert!(live.observer.submit(block_forever()));
        }
        if recorder {
            assert!(live.recorder.submit(block_forever()));
        }
        let mut host = Turns {
            live,
            left: 20,
            pets: 0,
        };
        let started = Instant::now();
        usable::run(&mut host).unwrap();
        assert_eq!(host.pets, 1 + pets, "{psi} {observer} {recorder}");
        assert!(started.elapsed() < Duration::from_secs(20));
        if observer {
            assert!(said(&journal, "auxiliary 'observer' stuck"));
        }
        if recorder && psi != "0.00" {
            assert!(said(&journal, "record not confirmed"));
            assert!(said(&journal, "auxiliary 'recorder' stuck"));
            assert!(said(&journal, "cola llena") || said(&journal, "COLAPSO"));
        }
    }
}

#[test]
fn the_heartbeat_budget_fits_inside_the_watchdog() {
    let unit = fs::read_to_string(repo().join("systemd/bb-usable.service")).unwrap();
    let watchdog: f64 = unit
        .lines()
        .find_map(|l| l.strip_prefix("WatchdogSec="))
        .unwrap()
        .parse()
        .unwrap();
    // Pause, slowest probe that still pets, confined record, notification.
    let worst = usable::PROBE_INTERVAL_S
        + usable::PROBE_DEADLINE_S
        + usable::live::CONFIRM_WAIT_S
        + usable::NOTIFY_TIMEOUT_S;
    assert_eq!(worst, 336.0);
    assert!(worst < watchdog);
    assert!(unit.lines().any(|line| line == "TimeoutStartSec=infinity"));
}

#[test]
fn notify_reaches_path_and_abstract_sockets_and_no_socket_is_silent() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::SocketAddr;
    let temp = Temp::new();
    let path = temp.path("n");
    let server = UnixDatagram::bind(&path).unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let name = format!("bbu-test-{}", std::process::id());
    let hidden = UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
    hidden
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut buffer = [0u8; 32];
    usable::notify_to(Some(path.as_os_str()), "WATCHDOG=1").unwrap();
    let n = server.recv(&mut buffer).unwrap();
    assert_eq!(&buffer[..n], b"WATCHDOG=1");
    usable::notify_to(Some(OsStr::new(&format!("@{name}"))), "READY=1").unwrap();
    let n = hidden.recv(&mut buffer).unwrap();
    assert_eq!(&buffer[..n], b"READY=1");
    usable::notify_to(None, "WATCHDOG=1").unwrap();
    assert!(usable::notify_to(None, "READY=1").is_err());
    usable::notify_to(Some(OsStr::new("")), "WATCHDOG=1").unwrap();
    assert!(usable::notify_to(Some(temp.path("gone").as_os_str()), "WATCHDOG=1").is_err());
}

#[test]
fn the_checkout_list_can_only_add_protection() {
    use usable::ladder::PROTECTED_BUILTIN;
    let file: Value = serde_json::from_str(
        &fs::read_to_string(repo().join("data/procesos_protegidos.json")).unwrap(),
    )
    .unwrap();
    let listed: Vec<(&str, bool)> = file["comm"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["nombre"].as_str().unwrap(),
                e["prefijo"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(listed, PROTECTED_BUILTIN);
    let temp = Temp::new();
    let list = ProtectedList::load(
        &temp.write("p.json", r#"{"comm":[{"nombre":"mine","prefijo":false}]}"#),
    );
    assert!(list.is_protected("claude") && list.is_protected("sshd"));
    assert!(list.is_protected("mine") && !list.is_protected("pytest"));
    for broken in [
        "{",
        r#"{"comm":[]}"#,
        r#"{"comm":[{"nombre":"mine","prefijo":false},{"nombre":"","prefijo":true}]}"#,
    ] {
        let list = ProtectedList::load(&temp.write("p.json", broken));
        assert!(list.is_protected("claude") && list.origin_line.contains("COPIA DE RESPALDO"));
        assert!(!list.is_protected("mine"), "a broken file adds nothing");
    }
}

/// The built binary, with temporary data and notify socket and nothing else inherited.
fn daemon(temp: &Temp) -> (Command, UnixDatagram) {
    let socket = temp.path("n");
    let server = UnixDatagram::bind(&socket).unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_bb-usable"));
    command
        .env_clear()
        .env("BLACKBOX_DATA", temp.path("data"))
        .env("NOTIFY_SOCKET", socket)
        .env("BB_USABLE_PSI_PATH", temp.write("psi", "full avg10=0.00\n"))
        .env("BB_USABLE_REPO", repo())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    (command, server)
}

fn finish(mut child: std::process::Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the binary kept running");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn help_and_unknown_arguments_exit_without_starting_the_daemon() {
    if !sandboxed("help_and_unknown_arguments_exit_without_starting_the_daemon") {
        return;
    }
    for (args, code) in [
        (&["--help"][..], 0),
        (&["-h"][..], 0),
        (&["--nope"][..], 2),
        (&["start"][..], 2),
        (&["--help", "--nope"][..], 2),
        (&["--self-check", "--help"][..], 2),
    ] {
        let temp = Temp::new();
        let (mut command, server) = daemon(&temp);
        let output = finish(command.args(args).spawn().unwrap());
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        let text = if code == 0 {
            &output.stdout
        } else {
            &output.stderr
        };
        assert!(
            String::from_utf8_lossy(text).contains("usage: bb-usable"),
            "{args:?}"
        );
        server.set_nonblocking(true).unwrap();
        assert!(
            server.recv(&mut [0u8; 32]).is_err(),
            "{args:?}: nothing was notified"
        );
        assert!(!temp.path("data").exists(), "{args:?}: nothing was written");
    }
}

#[test]
fn self_check_passes_only_with_readable_psi_and_a_reachable_socket() {
    if !sandboxed("self_check_passes_only_with_readable_psi_and_a_reachable_socket") {
        return;
    }
    let temp = Temp::new();
    let server = {
        let (_, server) = daemon(&temp);
        server
    };
    let check = |psi: PathBuf, socket: Option<PathBuf>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bb-usable"));
        command
            .env_clear()
            .env("BLACKBOX_DATA", temp.path("data"))
            .env("BB_USABLE_REPO", repo())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("BB_USABLE_PSI_PATH", psi);
        match socket {
            Some(socket) => command.env("NOTIFY_SOCKET", socket),
            // The unit's ExecCondition gets none: the system socket, absent in the sandbox.
            None => command.env_remove("NOTIFY_SOCKET"),
        };
        let output = finish(command.arg("--self-check").spawn().unwrap());
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let psi = temp.path("psi");
    let (code, text) = check(psi.clone(), Some(temp.path("n")));
    assert_eq!(code, Some(0), "{text}");
    for (psi, socket, why) in [
        (temp.path("missing"), Some(temp.path("n")), "PSI unreadable"),
        (psi.clone(), Some(temp.path("gone")), "notify socket"),
        (psi, None, "/run/systemd/notify"),
    ] {
        let (code, text) = check(psi, socket);
        assert_eq!(code, Some(1), "{text}");
        assert!(text.contains(why), "{text}");
    }
    server.set_nonblocking(true).unwrap();
    let mut message = [0u8; 128];
    let received = server
        .recv(&mut message)
        .expect("self-check must send a harmless notification");
    assert_eq!(&message[..received], b"X_BB_USABLE_SELF_CHECK=1");
}

#[test]
fn startup_announces_ready_then_pets_and_names_its_protected_list() {
    if !sandboxed("startup_announces_ready_then_pets_and_names_its_protected_list") {
        return;
    }
    let temp = Temp::new();
    let (mut command, server) = daemon(&temp);
    let mut child = command.spawn().unwrap();
    let mut seen = Vec::new();
    let mut buffer = [0u8; 32];
    for _ in 0..2 {
        match server.recv(&mut buffer) {
            Ok(n) => seen.push(String::from_utf8_lossy(&buffer[..n]).into_owned()),
            Err(_) => break,
        }
    }
    std::thread::sleep(Duration::from_millis(500));
    // Our own child, long before its first 30 s turn.
    child.kill().unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(seen, ["READY=1", "WATCHDOG=1"]);
    let journal = String::from_utf8_lossy(&output.stderr);
    assert!(
        journal.contains("[bb-usable] sonda sana de referencia: "),
        "{journal}"
    );
    let list = repo().join("data/procesos_protegidos.json");
    assert!(
        journal.contains(&format!("prefijos, de {}", list.display())),
        "{journal}"
    );
    assert!(!journal.contains("ORIGEN NO CARGADO"), "{journal}");
}

#[test]
fn a_notify_socket_that_cannot_be_reached_exits_with_error() {
    if !sandboxed("a_notify_socket_that_cannot_be_reached_exits_with_error") {
        return;
    }
    let temp = Temp::new();
    let (mut command, _server) = daemon(&temp);
    command.env("NOTIFY_SOCKET", temp.path("gone"));
    let output = finish(command.spawn().unwrap());
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("sd_notify failed"));
}

/// The built binary through its first real turn, inside a sandbox with a private /proc, a
/// synthetic cgroup tree and no network: nothing of the host is read or signalled.
#[test]
fn the_binary_pets_after_its_first_interval() {
    let temp = Temp::new();
    let socket = temp.path("n");
    let server = UnixDatagram::bind(&socket).unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(45)))
        .unwrap();
    temp.write("psi", "full avg10=50.00\n");
    temp.script("xset", "exit 0");
    make_command_stubs(&temp.path("stubs"));
    fs::create_dir_all(temp.path(&APP.replacen("cgroup/", "cgroup-root/", 1))).unwrap();
    let mut command = Command::new("/usr/bin/bwrap");
    command.args(["--clearenv", "--unshare-all", "--die-with-parent"]);
    command.args(["--ro-bind", "/usr", "/usr", "--ro-bind", "/lib", "/lib"]);
    command.args([
        "--symlink",
        "usr/bin",
        "/bin",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
    ]);
    command.args(["--tmpfs", "/sys"]);
    command
        .arg("--bind")
        .arg(temp.path("cgroup-root"))
        .arg("/sys/fs/cgroup");
    command.arg("--bind").arg(&temp.0).arg("/work");
    command.arg("--ro-bind").arg(repo()).arg("/repo");
    command
        .arg("--ro-bind")
        .arg(env!("CARGO_BIN_EXE_bb-usable"))
        .arg("/candidate");
    for (name, value) in [
        ("PATH", "/work/stubs:/usr/bin:/bin"),
        ("HOME", "/work"),
        ("XDG_RUNTIME_DIR", "/work/runtime"),
        ("XDG_STATE_HOME", "/work/state"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent"),
        ("BLACKBOX_DATA", "/work/data"),
        ("NOTIFY_SOCKET", "/work/n"),
        ("BB_USABLE_PSI_PATH", "/work/psi"),
        ("BB_USABLE_REPO", "/repo"),
        ("BB_USABLE_XSET", "/work/xset"),
        ("DISPLAY", ":synthetic"),
    ] {
        command.args(["--setenv", name, value]);
    }
    command
        .arg("/candidate")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("bwrap");
    let started = Instant::now();
    let mut seen = Vec::new();
    let mut buffer = [0u8; 32];
    while seen.len() < 3 {
        match server.recv(&mut buffer) {
            Ok(n) => seen.push(String::from_utf8_lossy(&buffer[..n]).into_owned()),
            Err(_) => break,
        }
    }
    let elapsed = started.elapsed();
    std::thread::sleep(Duration::from_millis(500));
    child.kill().unwrap();
    let output = child.wait_with_output().unwrap();
    let journal = String::from_utf8_lossy(&output.stderr);
    assert_eq!(seen, ["READY=1", "WATCHDOG=1", "WATCHDOG=1"], "{journal}");
    assert!(
        elapsed >= Duration::from_secs(29),
        "one interval: {elapsed:?}"
    );
    assert!(
        journal.contains("[bb-usable] latencia del escritorio: "),
        "{journal}"
    );
    assert!(!journal.contains("sin DISPLAY"), "{journal}");
    assert!(journal.contains("racha 1/10 (30s de 300s)"), "{journal}");
    let rows = jsonl(&temp.path("data/escalon"));
    assert_eq!(rows[0]["accion"], "nada");
    assert_eq!(
        rows[0]["slices"],
        Value::Null,
        "the synthetic slice has no memory.current"
    );
}

#[test]
fn unit_runs_the_binary_and_keeps_the_reboot_contract() {
    let unit = fs::read_to_string(repo().join("systemd/bb-usable.service")).unwrap();
    let lines: Vec<&str> = unit.lines().filter(|l| !l.starts_with('#')).collect();
    for required in [
        "ExecStart=/usr/local/bin/bb-usable",
        // A crash, a 255 or a timeout of a condition leaves the unit failed; all become 1.
        "ExecCondition=/bin/sh -c '/usr/bin/timeout -s KILL 30 \
         /usr/local/bin/bb-usable --self-check || exit 1'",
        "ConditionFileIsExecutable=/usr/local/bin/bb-usable",
        "Environment=BB_USABLE_REPO=@BB_HOME@/projects/blackbox",
        "Environment=BLACKBOX_DATA=@BB_HOME@/.local/share/blackbox",
        "Environment=DISPLAY=:1",
        "Type=notify",
        "WatchdogSec=360",
        "FailureAction=reboot-immediate",
        "Restart=no",
        "OOMScoreAdjust=-900",
        "MemoryMin=128M",
    ] {
        assert!(lines.contains(&required), "{required}");
    }
    assert_eq!(
        lines.iter().filter(|l| l.starts_with("ExecStart=")).count(),
        1
    );
}

#[test]
fn partial_jsonl_append_does_not_contaminate_the_next_row() {
    let temp = Temp::new();
    let path = temp.write("data/rows.jsonl", "{\"incomplete\":");
    usable::files::append_jsonl(&path, &json!({"valid": true})).unwrap();
    let content = fs::read_to_string(path).unwrap();
    assert_eq!(content.lines().last(), Some("{\"valid\":true}"));
}

#[test]
fn global_psi_uses_the_bounded_reader() {
    let temp = Temp::new();
    let link = temp.path("link");
    let source = temp.write("psi", "full avg10=15.0\n");
    std::os::unix::fs::symlink(source, &link).unwrap();
    assert_eq!(usable::confinement::parse_psi_full_avg10(&link), None);
}

#[test]
fn ready_retries_a_full_notification_queue() {
    if !sandboxed("ready_retries_a_full_notification_queue") {
        return;
    }
    let temp = Temp::new();
    let path = temp.path("notify");
    let server = UnixDatagram::bind(&path).unwrap();
    let sender = UnixDatagram::unbound().unwrap();
    sender.set_nonblocking(true).unwrap();
    while sender.send_to(b"occupied", &path).is_ok() {}
    let receiver = server.try_clone().unwrap();
    let drain = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(7000));
        receiver.recv(&mut [0; 64]).unwrap();
    });
    usable::notify_to(Some(path.as_os_str()), "READY=1").unwrap();
    drain.join().unwrap();
}

#[test]
fn recovered_or_unreadable_pressure_does_not_consume_cooldown_or_signal() {
    if !sandboxed("recovered_or_unreadable_pressure_does_not_consume_cooldown_or_signal") {
        return;
    }
    for (rel, value) in [
        ("psi", "full avg10=0"),
        ("psi", "invalid"),
        (&format!("{APP}/memory.current"), "100"),
    ] {
        let temp = ladder_tree();
        let mut rig = Rig::new(&temp);
        let record = FAKE_RECORD.replace('@', "escalon");
        rig.origin = fake_origin(
            &temp,
            &format!(
                "printf '%s\\n' '{value}' > '{}'\nprintf '%s\\n' '{record}'\n",
                temp.path(rel).display()
            ),
        );
        rig.pin = refuse_pin;
        let state = rig.climb(SUSTAINED, 0.0);
        assert_eq!(state.last_kill, None, "{rel} {value}");
        assert!(said(&rig.journal, "pressure subsided or became unreadable"));
    }
}

#[test]
fn old_psi_read_before_slow_probe_cannot_start_ladder() {
    if !sandboxed("old_psi_read_before_slow_probe_cannot_start_ladder") {
        return;
    }
    let temp = ladder_tree();
    temp.write("data/marker", "");
    let (mut host, journal) = live(&temp);
    let psi = host.psi();
    std::thread::sleep(Duration::from_secs_f64(usable::live::MAX_PSI_AGE_S + 0.1));
    host.observe(psi);
    settle(&host);
    assert!(said(&journal, "stale PSI sample"));
    assert!(jsonl(&temp.path("data/escalon")).is_empty());
}

#[test]
fn ready_survives_a_full_queue_beyond_twenty_seconds() {
    if !sandboxed("ready_survives_a_full_queue_beyond_twenty_seconds") {
        return;
    }
    use std::cell::Cell;
    let temp = Temp::new();
    let path = temp.path("notify");
    let server = UnixDatagram::bind(&path).unwrap();
    let sender = UnixDatagram::unbound().unwrap();
    sender.set_nonblocking(true).unwrap();
    while sender.send_to(b"occupied", &path).is_ok() {}
    let seconds = Cell::new(0u64);
    let warnings = Cell::new(0u32);
    usable::ready_with_retry(
        || usable::notify_once(path.as_os_str(), "READY=1"),
        || Duration::from_secs(seconds.get()),
        || {
            seconds.set(seconds.get() + 5);
            if seconds.get() == 75 {
                server.recv(&mut [0; 64]).unwrap();
            }
        },
        || warnings.set(warnings.get() + 1),
    )
    .unwrap();
    assert_eq!(seconds.get(), 75);
    assert_eq!(warnings.get(), 2);
}

#[test]
fn ready_retries_enobufs_but_fails_other_errors() {
    let attempts = std::cell::Cell::new(0);
    let result = usable::ready_with_retry(
        || {
            attempts.set(attempts.get() + 1);
            if attempts.get() == 1 {
                Err(std::io::Error::from_raw_os_error(libc::ENOBUFS))
            } else {
                Ok(())
            }
        },
        || Duration::ZERO,
        || {},
        || {},
    );
    assert!(result.is_ok());
    assert_eq!(attempts.get(), 2);
    let result = usable::ready_with_retry(
        || Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
        || Duration::ZERO,
        || panic!("non-saturation error must not retry"),
        || {},
    );
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::NotFound);
}
