//! `estado-externo --traer`: pulls the witness document `bb-estado-externo/1` (`tools/estado_externo.py --traer`).
//!
//! The document is remote and untrusted: bounded in time and size, checked in full, then published
//! atomically with its freshness computed here.

use crate::common::{Bounded, now_epoch_secs, run_bounded, unique_suffix, write_atomic};
use serde_json::{Value, json};
use std::fs::{self, DirBuilder};
use std::ops::RangeInclusive;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SCHEMA: &str = "bb-estado-externo/1";
/// Local bounds for the remote interval, which sets the freshness window; producers send 30.
const INTERVAL_RANGE_S: RangeInclusive<f64> = 1.0..=120.0;
const SCP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BYTES: u64 = 1 << 20;

/// Runs the copy; the last argument is the local destination. `Ok` carries the exit code.
type Copy<'a> = dyn Fn(&[&str]) -> Result<i32, String> + 'a;

/// `user@host` or `user@[v6]`, never something `scp` would read as an option.
fn valid_origin(origin: &str) -> bool {
    let plain = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let Some((user, host)) = origin.split_once('@') else {
        return false;
    };
    let bracketed = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit() || b == b':'));
    !origin.starts_with('-') && plain(user) && (plain(host) || bracketed)
}

/// A document older than three intervals, or dated in the future, is never shown as current. The
/// verdict is computed here; whatever the sender claimed is dropped.
fn evaluate_freshness(doc: &mut Value, interval: f64, epoch: f64, now: f64) {
    let age = now - epoch;
    let reason = if age > 3.0 * interval {
        format!("archivo vencido ({age:.1}s > {:.1}s)", 3.0 * interval)
    } else if age < -interval {
        "epoch en el futuro".to_string()
    } else {
        "vigente".to_string()
    };
    doc["vigente"] = json!(reason == "vigente");
    doc["motivo_vigencia"] = json!(reason);
}

/// A field that must exist and the shape it must have.
type Field = (&'static str, fn(&Value) -> bool);

fn bool_or_unread(value: &Value) -> bool {
    value.is_boolean() || *value == "NOT_COLLECTED"
}

fn number_or_unread(value: &Value) -> bool {
    value.is_number() || *value == "NOT_COLLECTED"
}

/// `medir_deriva_despliegue` sends `null` when it was given no reading age.
fn age_or_unread(value: &Value) -> bool {
    value.is_null() || number_or_unread(value)
}

/// `bb-estado-externo/1`: required, because both producers emit them (`tools/testigo/bb_testigo.py`,
/// the deployed one, and `tools/estado_externo.py`). Extra keys are allowed.
const SHAPE: [Field; 23] = [
    ("/ts", Value::is_string),
    ("/epoch", Value::is_number),
    ("/intervalo_s", Value::is_number),
    ("/procesos/testigo", Value::is_string),
    ("/procesos/alarma", Value::is_string),
    ("/procesos/receptor_netconsole", Value::is_string),
    ("/alarma_caminos/ssh_casa", bool_or_unread),
    ("/alarma_caminos/ssh_tailscale", bool_or_unread),
    ("/alarma_caminos/rustdesk", bool_or_unread),
    ("/alarma_caminos/completa", Value::is_boolean),
    ("/netconsole/edad_s", number_or_unread),
    ("/netconsole/tamano_bytes", number_or_unread),
    ("/sondeos_5m/tcp/muestras", Value::is_number),
    ("/sondeos_5m/icmp/muestras", Value::is_number),
    ("/enchufe/ok", bool_or_unread),
    ("/enchufe/potencia_w", number_or_unread),
    ("/enchufe/voltaje_v", age_or_unread),
    ("/enchufe/corriente_a", age_or_unread),
    ("/disco/ok", Value::is_boolean),
    ("/disco/volumenes", Value::is_array),
    ("/deriva_despliegue/divergente", Value::is_boolean),
    ("/deriva_despliegue/archivos", Value::is_object),
    ("/enlaces", Value::is_object),
];

/// Only `tools/estado_externo.py` emits these: optional, typed when present.
const OPTIONAL: [Field; 9] = [
    ("/enchufe/energia_dia_wh", number_or_unread),
    ("/enchufe/energia_fuente", Value::is_string),
    ("/sondeos_5m/tcp/ok_pct", number_or_unread),
    ("/sondeos_5m/tcp/rtt_p50_ms", number_or_unread),
    ("/sondeos_5m/tcp/rtt_p95_ms", number_or_unread),
    ("/sondeos_5m/icmp/ok_pct", number_or_unread),
    ("/sondeos_5m/icmp/rtt_p50_ms", number_or_unread),
    ("/sondeos_5m/icmp/rtt_p95_ms", number_or_unread),
    ("/deriva_despliegue/edad_s", age_or_unread),
];

/// Checks the whole document and stamps its freshness, or says what is wrong with it.
fn accept(doc: &mut Value, now: f64) -> Result<(), String> {
    if doc["esquema"] != SCHEMA {
        return Err("invalid external schema".to_string());
    }
    let missing = SHAPE
        .iter()
        .find(|(path, fits)| !doc.pointer(path).is_some_and(fits));
    let mistyped = OPTIONAL
        .iter()
        .find(|(path, fits)| doc.pointer(path).is_some_and(|v| !fits(v)));
    if let Some((path, _)) = missing.or(mistyped) {
        return Err(format!("external document: missing or mistyped {path}"));
    }
    let interval = doc["intervalo_s"].as_f64();
    let Some(interval) = interval.filter(|v| INTERVAL_RANGE_S.contains(v)) else {
        return Err("external document: intervalo_s out of range".to_string());
    };
    let epoch = doc["epoch"].as_f64().ok_or("missing or invalid epoch")?;
    evaluate_freshness(doc, interval, epoch, now);
    Ok(())
}

fn failed(reason: String) -> Value {
    json!({"estado": "COULD_NOT_RUN", "motivo": reason})
}

/// The previous good file stays in place unless a complete, valid document arrived.
pub fn fetch(config: &Path, destination: &Path, copy: &Copy<'_>, now: f64) -> Value {
    let name = config
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parsed = fs::read_to_string(config)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()));
    let cfg = match parsed {
        Ok(cfg) => cfg,
        Err(err) => return failed(format!("{name} unreadable: {err}")),
    };
    // A relative path with a colon would read as a remote spec to `scp`.
    if !destination.is_absolute() {
        return failed("destination must be an absolute path".to_string());
    }
    let Some(origin) = cfg["origen"].as_str().filter(|o| valid_origin(o)) else {
        return failed("invalid origin in configuration".to_string());
    };
    let remote = match &cfg["ruta_estado"] {
        Value::Null => cfg["ruta"].as_str(),
        Value::String(s) if s.is_empty() => cfg["ruta"].as_str(),
        other => other.as_str(),
    };
    let Some(remote) =
        remote.filter(|r| !r.trim().is_empty() && !r.contains(['\n', '\r', '"', '*', '?', '[']))
    else {
        return failed("invalid remote path".to_string());
    };

    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let staging = parent.join(format!(".trae-estado-{}", unique_suffix()));
    let made =
        fs::create_dir_all(parent).and_then(|()| DirBuilder::new().mode(0o700).create(&staging));
    if let Err(err) = made {
        return failed(format!("staging directory: {err}"));
    }
    let result = fetch_into(
        &format!("{origin}:{remote}"),
        &staging.join("estado_externo.json"),
        destination,
        copy,
        now,
    );
    let _ = fs::remove_dir_all(&staging);
    result
}

fn fetch_into(
    source: &str,
    download: &Path,
    destination: &Path,
    copy: &Copy<'_>,
    now: f64,
) -> Value {
    let target = download.to_string_lossy();
    let argv = [
        "scp",
        "-s",
        "-q",
        "-B",
        "-p",
        "-o",
        "ConnectTimeout=10",
        "--",
        source,
        &target,
    ];
    let code = match copy(&argv) {
        Ok(code) => code,
        Err(err) => return failed(format!("scp: {err}")),
    };
    let meta = fs::symlink_metadata(download);
    let Some(meta) = meta.ok().filter(|m| code == 0 && m.is_file()) else {
        return failed(format!("scp rc={code}"));
    };
    if meta.len() > MAX_BYTES {
        return failed(format!("external document over {MAX_BYTES} bytes"));
    }
    let parsed = fs::read_to_string(download)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()));
    let mut doc = match parsed {
        Ok(doc) => doc,
        Err(err) => return failed(format!("unreadable external JSON: {err}")),
    };
    if let Err(reason) = accept(&mut doc, now) {
        return failed(reason);
    }
    if let Err(err) = write_atomic(destination, format!("{doc:#}\n").as_bytes()) {
        return failed(format!("not published: {err}"));
    }
    json!({"estado": "OK", "vigente": doc["vigente"], "destino": destination.to_string_lossy()})
}

fn run_scp(argv: &[&str]) -> Result<i32, String> {
    let mut spec = Bounded::new(argv, SCP_TIMEOUT, 4096);
    spec.max_file_size = Some(MAX_BYTES);
    run_bounded(spec)
        .map(|ran| ran.code)
        .map_err(|e| e.to_string())
}

pub fn run_estado_externo(config: &str, destination: Option<&str>) -> i32 {
    let destination = destination.map(PathBuf::from).unwrap_or_else(|| {
        // SAFETY: getuid never fails.
        let uid = unsafe { libc::getuid() };
        PathBuf::from(format!(
            "/run/user/{uid}/bb-estado-externo/estado_externo.json"
        ))
    });
    let result = fetch(Path::new(config), &destination, &run_scp, now_epoch_secs());
    println!("{result}");
    if result["estado"] == "OK" { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::test_dir;
    use std::os::unix::fs::PermissionsExt;

    const NOW: f64 = 1_764_192_000.0;

    /// A local stand-in for `scp`: writes `body` to the destination and exits with `code`.
    fn copy_of(body: String, code: i32) -> impl Fn(&[&str]) -> Result<i32, String> {
        move |argv| {
            fs::write(argv[argv.len() - 1], &body).unwrap();
            Ok(code)
        }
    }

    /// The shape the witness sends (`tools/testigo/bb_testigo.py`), with synthetic values.
    fn witness(epoch: f64) -> Value {
        let nc = "NOT_COLLECTED";
        json!({"esquema": SCHEMA, "ts": "2025-11-26T21:20:00+00:00", "epoch": epoch, "intervalo_s": 30.0,
            "vigente": true, "motivo_vigencia": "vigente",
            "procesos": {"testigo": "activo", "alarma": nc, "receptor_netconsole": "activo"},
            "alarma_caminos": {"ssh_casa": nc, "ssh_tailscale": nc, "rustdesk": nc, "completa": false},
            "netconsole": {"edad_s": nc, "tamano_bytes": nc},
            "sondeos_5m": {"tcp": {"muestras": 5}, "icmp": {"muestras": 5}},
            "enchufe": {"ok": true, "potencia_w": 60.5, "voltaje_v": 127.0, "corriente_a": 0.5},
            "disco": {"ok": false, "volumenes": []}, "enlaces": {"estado": nc},
            "deriva_despliegue": {"divergente": false, "archivos": {}}})
    }

    /// The shape `construir_estado_externo` builds (`tools/estado_externo.py`), with synthetic values.
    fn module(epoch: f64) -> Value {
        let mut doc = witness(epoch);
        let probes = json!({"ok_pct": 100.0, "rtt_p50_ms": 15.0, "rtt_p95_ms": "NOT_COLLECTED", "muestras": 1});
        doc["sondeos_5m"] = json!({"tcp": probes, "icmp": probes});
        doc["enchufe"]["energia_dia_wh"] = json!(12.5);
        doc["enchufe"]["energia_fuente"] = json!("integrada");
        doc["deriva_despliegue"] = json!({"divergente": false, "edad_s": null, "archivos": {}});
        doc
    }

    fn document(epoch: f64) -> String {
        witness(epoch).to_string()
    }

    #[test]
    fn only_a_complete_valid_document_replaces_the_previous_one() {
        let dir = test_dir("estado");
        let config = dir.join("testigo.json");
        let destination = dir.join("run/estado_externo.json");
        fs::write(
            &config,
            r#"{"origen":"user@witness","ruta_estado":"/srv/e.json"}"#,
        )
        .unwrap();
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&destination, "previous").unwrap();
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o600)).unwrap();

        // A whole and valid document: only its size is wrong.
        let mut huge = witness(NOW);
        huge["pad"] = json!("x".repeat(1 << 20));
        let huge = huge.to_string();
        for (body, code) in [
            (document(NOW), 1),
            ("{corrupt".to_string(), 0),
            (document(NOW).replace(SCHEMA, "other/1"), 0),
            (format!(r#"{{"esquema":"{SCHEMA}"}}"#), 0),
            (
                format!(r#"{{"esquema":"{SCHEMA}","epoch":{NOW},"vigente":true}}"#),
                0,
            ),
            ("[1]".to_string(), 0),
            (huge, 0),
        ] {
            let got = fetch(&config, &destination, &copy_of(body, code), NOW);
            assert_eq!(got["estado"], "COULD_NOT_RUN", "{got}");
            assert_eq!(fs::read_to_string(&destination).unwrap(), "previous");
        }
        let missing = fetch(&config, &destination, &|_| Err("timeout".to_string()), NOW);
        assert_eq!(missing["motivo"], "scp: timeout");

        let argv = std::cell::RefCell::new(Vec::new());
        let ok = copy_of(document(NOW - 15.0), 0);
        let spy = |a: &[&str]| {
            *argv.borrow_mut() = a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            ok(a)
        };
        let got = fetch(&config, &destination, &spy, NOW);
        assert_eq!(got["estado"], "OK");
        assert_eq!(got["vigente"], true);
        assert_eq!(
            argv.borrow()[argv.borrow().len() - 2],
            "user@witness:/srv/e.json"
        );
        let published: Value =
            serde_json::from_str(&fs::read_to_string(&destination).unwrap()).unwrap();
        assert_eq!(published["motivo_vigencia"], "vigente");
        let mode = fs::metadata(&destination).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // No staging directory or temporary file survives.
        assert_eq!(
            fs::read_dir(destination.parent().unwrap()).unwrap().count(),
            1
        );
        let _ = fs::remove_dir_all(dir);
    }

    /// Removes the field at a JSON pointer.
    fn without(mut doc: Value, path: &str) -> Value {
        let (parent, key) = path.rsplit_once('/').unwrap();
        let parent = doc.pointer_mut(parent).unwrap().as_object_mut().unwrap();
        assert!(parent.remove(key).is_some(), "{path} is not in the sample");
        doc
    }

    #[test]
    fn both_producer_shapes_pass_and_any_common_field_missing_keeps_the_previous_file() {
        let dir = test_dir("estado-shapes");
        let config = dir.join("testigo.json");
        let destination = dir.join("estado_externo.json");
        fs::write(&config, r#"{"origen":"user@witness","ruta":"/e.json"}"#).unwrap();
        let send = |doc: Value| {
            fs::write(&destination, "previous").unwrap();
            let got = fetch(&config, &destination, &copy_of(doc.to_string(), 0), NOW);
            (got, fs::read_to_string(&destination).unwrap())
        };
        let blocks = [
            "/esquema",
            "/procesos",
            "/alarma_caminos",
            "/netconsole",
            "/sondeos_5m",
            "/sondeos_5m/tcp",
            "/sondeos_5m/icmp",
            "/enchufe",
            "/disco",
            "/deriva_despliegue",
        ];
        for sample in [witness(NOW), module(NOW)] {
            let (got, published) = send(sample.clone());
            assert_eq!(got["estado"], "OK", "{got}");
            assert_ne!(published, "previous");
            for path in [
                "/ts",
                "/epoch",
                "/intervalo_s",
                "/procesos/testigo",
                "/procesos/alarma",
                "/procesos/receptor_netconsole",
                "/alarma_caminos/ssh_casa",
                "/alarma_caminos/ssh_tailscale",
                "/alarma_caminos/rustdesk",
                "/alarma_caminos/completa",
                "/netconsole/edad_s",
                "/netconsole/tamano_bytes",
                "/sondeos_5m/tcp/muestras",
                "/sondeos_5m/icmp/muestras",
                "/enchufe/ok",
                "/enchufe/potencia_w",
                "/enchufe/voltaje_v",
                "/enchufe/corriente_a",
                "/disco/ok",
                "/disco/volumenes",
                "/deriva_despliegue/divergente",
                "/deriva_despliegue/archivos",
                "/enlaces",
            ]
            .into_iter()
            .chain(blocks)
            {
                let (got, published) = send(without(sample.clone(), path));
                assert_eq!(got["estado"], "COULD_NOT_RUN", "{path}: {got}");
                assert_eq!(published, "previous", "{path}");
            }
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn producer_scalars_and_remote_freshness_contract() {
        let mut doc = witness(NOW);
        doc["enchufe"]["voltaje_v"] = Value::Null;
        doc["enchufe"]["corriente_a"] = Value::Null;
        doc.as_object_mut().unwrap().remove("vigente");
        doc["motivo_vigencia"] = json!({});
        assert!(accept(&mut doc, NOW).is_ok());
        for path in [
            "/procesos/testigo",
            "/procesos/alarma",
            "/procesos/receptor_netconsole",
            "/alarma_caminos/ssh_casa",
            "/alarma_caminos/ssh_tailscale",
            "/alarma_caminos/rustdesk",
            "/netconsole/edad_s",
            "/netconsole/tamano_bytes",
            "/enchufe/ok",
            "/enchufe/potencia_w",
            "/enchufe/voltaje_v",
            "/enchufe/corriente_a",
        ] {
            for bad in [json!({}), json!([])] {
                let mut doc = witness(NOW);
                *doc.pointer_mut(path).unwrap() = bad;
                assert!(accept(&mut doc, NOW).is_err(), "{path}");
            }
        }
    }

    #[test]
    fn fields_of_one_producer_are_optional_but_typed() {
        for (path, _) in OPTIONAL {
            accept(&mut without(module(NOW), path), NOW).unwrap();
            let mut unread = module(NOW);
            *unread.pointer_mut(path).unwrap() = json!("NOT_COLLECTED");
            accept(&mut unread, NOW).unwrap();
            for bad in [json!(true), json!({})] {
                let mut doc = module(NOW);
                *doc.pointer_mut(path).unwrap() = bad.clone();
                let got = accept(&mut doc, NOW);
                assert!(got.is_err_and(|e| e.ends_with(path)), "{path}={bad}");
            }
        }
    }

    #[test]
    fn the_remote_interval_and_types_are_bounded() {
        for (key, bad) in [
            ("intervalo_s", json!("30")),
            ("intervalo_s", json!(0)),
            ("intervalo_s", json!(-30)),
            ("intervalo_s", json!(121)),
            ("intervalo_s", json!(1.0e300)),
            ("epoch", json!(true)),
            ("alarma_caminos", json!([])),
            ("enlaces", json!("x")),
        ] {
            let mut doc = witness(NOW);
            doc[key] = bad.clone();
            assert!(accept(&mut doc, NOW).is_err(), "{key}={bad}");
        }
    }

    #[test]
    fn freshness_is_computed_here_and_never_copied() {
        let check = |epoch: f64, claimed: bool| {
            let mut doc = witness(epoch);
            doc["vigente"] = json!(claimed);
            doc["motivo_vigencia"] = json!("claimed by the sender");
            accept(&mut doc, NOW).unwrap();
            let reason = doc["motivo_vigencia"].as_str().unwrap().to_string();
            (doc["vigente"] == true, reason)
        };
        assert_eq!(check(NOW - 90.0, false), (true, "vigente".to_string()));
        let (current, reason) = check(NOW - 91.0, true);
        assert!(!current && reason.contains("vencido"), "{reason}");
        assert!(check(NOW + 30.0, false).0);
        assert_eq!(
            check(NOW + 31.0, true),
            (false, "epoch en el futuro".to_string())
        );
    }

    #[test]
    fn hostile_configuration_never_reaches_scp() {
        let dir = test_dir("estado-cfg");
        let config = dir.join("testigo.json");
        let never = |_: &[&str]| -> Result<i32, String> { panic!("scp must not run") };
        fs::write(&config, r#"{"origen":"user@host","ruta":"/e.json"}"#).unwrap();
        let got = fetch(&config, Path::new("out:1/e.json"), &never, NOW);
        assert_eq!(got["motivo"], "destination must be an absolute path");
        fs::write(
            &config,
            r#"{"origen":"user@host","ruta_estado":5,"ruta":"/e.json"}"#,
        )
        .unwrap();
        let got = fetch(&config, &dir.join("out.json"), &never, NOW);
        assert_eq!(got["motivo"], "invalid remote path");
        for (origin, path) in [
            ("-F@host", "/e.json"),
            ("user@host;rm", "/e.json"),
            ("user@-oX=y", "/e.json"),
            ("user", "/e.json"),
            ("user@host", "/e*.json"),
            ("user@host", "  "),
            ("user@host", "a\nb"),
        ] {
            fs::write(&config, json!({"origen": origin, "ruta": path}).to_string()).unwrap();
            let got = fetch(&config, &dir.join("out.json"), &never, NOW);
            assert_eq!(got["estado"], "COULD_NOT_RUN", "{origin} {path}");
        }
        assert!(valid_origin("u@[2001:db8::1]") && valid_origin("u.x@witness-1"));
        let got = fetch(&dir.join("absent.json"), &dir.join("out.json"), &never, NOW);
        assert!(
            got["motivo"]
                .as_str()
                .unwrap()
                .starts_with("absent.json unreadable")
        );
        let _ = fs::remove_dir_all(dir);
    }
}
