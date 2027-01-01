"""Causal mutants for the guards of FEATURE-RUST-TIMERS-LOTE-2-01, on a disposable copy under target/.

Usage, from the worktree root: python3 tasks/evidence/FEATURE-RUST-TIMERS-LOTE-2-01/mutants.py
"""

import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

SRC = Path(__file__).resolve().parents[3]
WORK = SRC / "target" / "mutants-lote2"

M = [
    # common
    ("comun: truncamiento es error", "common", "    if truncated {\n        return Err(RunError::Truncated);", "    if false {\n        return Err(RunError::Truncated);"),
    ("comun: tope de archivo", "common", "if let Some(cap) = file_cap {", "if let Some(cap) = file_cap.filter(|_| false) {"),
    ("comun: plazo incluye stdin", "common", "        std::thread::spawn(move || {\n            let _ = pipe.write_all(&data);\n        });", "        let _ = pipe.write_all(&data);"),
    ("comun: grupo muere siempre (mutante B)", "common", "    kill_group();\n    let Ok((kept, truncated)) = received else {", "    let Ok((kept, truncated)) = received else {"),
    ("comun: conserva permisos", "common", "Ok(meta) => meta.permissions().mode() & 0o7777,", "Ok(_) => 0o644,"),
    ("comun: append sin seguir enlace", "common", "        .custom_flags(libc::O_NOFOLLOW)\n", ""),
    ("comun: solo temporal propio", "common", "    let mut fh = OpenOptions::new()\n        .write(true)\n        .create_new(true)", "    let _guard = fs::remove_file(tmp);\n    let mut fh = OpenOptions::new()\n        .write(true)\n        .create_new(true)"),
    ("comun: rc del aviso", "common", "Ok(ran) if ran.code == 0 => Ok(()),", "Ok(_) => Ok(()),"),
    # estado externo
    ("estado: tope 1 MiB", "estado_externo", "if meta.len() > MAX_BYTES {", "if false {"),
    ("estado: origen con guion", "estado_externo", "!origin.starts_with('-') && ", ""),
    ("estado: rc de scp", "estado_externo", "code == 0 && m.is_file()", "m.is_file()"),
    ("estado: esquema", "estado_externo", 'if doc["esquema"] != SCHEMA {', "if false {"),
    ("estado: forma completa", "estado_externo", ".find(|(path, fits)| !doc.pointer(path).is_some_and(fits))", ".find(|_| false)"),
    ("estado: opcionales con tipo", "estado_externo", ".find(|(path, fits)| doc.pointer(path).is_some_and(|v| !fits(v)));", ".find(|_| false);"),
    ("estado: opcionales admiten no leido", "estado_externo", 'value.is_number() || *value == "NOT_COLLECTED"', "value.is_number()"),
    ("estado: rango del intervalo", "estado_externo", "interval.filter(|v| INTERVAL_RANGE_S.contains(v))", "interval"),
    ("estado: vencido", "estado_externo", "if age > 3.0 * interval {", "if age > 30.0 * interval {"),
    ("estado: vigente no se copia", "estado_externo", '    doc["vigente"] = json!(reason == "vigente");\n', ""),
    ("estado: destino absoluto", "estado_externo", "if !destination.is_absolute() {", "if false {"),
    # distros
    ("distros: solo https", "distros", 'if !url.starts_with("https://") {', "if false {"),
    ("distros: solo foro NVIDIA", "distros", 'url.strip_prefix(FORUM)?.strip_prefix("/t/")?', 'url.split_once("/t/")?.1'),
    ("distros: solo SHA TAB HEAD", "distros", '.find_map(|line| line.strip_suffix("\\tHEAD"))', '.find_map(|line| line.split(\'\\t\').next())'),
    ("distros: lista validada", "distros", "    check_sources(sources)?;\n", ""),
    ("distros: ids unicos", "distros", "if !seen.insert(id) {", "if !seen.insert(id) && false {"),
    ("distros: marca guardada valida", "distros", "if marks.values().any(|v| !v.as_str().is_some_and(valid_mark)) {", "if false {"),
    ("distros: candado", "distros", "    file.try_lock().map_err(|e| failed(e.to_string()))?;\n", ""),
    ("distros: candado hasta publicar", "distros", "let _lock = lock_pass(state)?;", "let _ = lock_pass(state)?;"),
    ("distros: presupuesto", "distros", "if left.is_zero() {", "if false {"),
    ("distros: plazo recortado", "distros", "(env.ls_remote)(url, left.min(GIT_TIMEOUT))", "(env.ls_remote)(url, GIT_TIMEOUT)"),
    ("distros: hallazgo exclusivo", "distros", "match write_exclusive(&path, text.as_bytes()) {", "match crate::common::write_atomic(&path, text.as_bytes()) {"),
    ("distros: curl redirige (mutante B)", "distros", '"--disable", "--silent", "--fail",', '"--disable", "--silent", "--fail", "--location",'),
    ("distros: git redirige", "distros", '"-c", "http.followRedirects=false", "ls-remote"', '"ls-remote"'),
    ("distros: lectura fallida no pisa", "distros", 'if verdict != "no_recogido" {', "if true {"),
    ("distros: publica solo cambio", "distros", 'if verdict == "cambio" {', 'if verdict == "sin_cambio" {'),
    ("distros: fallo al publicar conserva marca", "distros", "continue; // keep", "// keep"),
    ("distros: off no lee", "distros", "if mode == Mode::Off {\n        return Ok(None);", "if false {\n        return Ok(None);"),
    # reloj
    ("reloj: par estado/codigo", "reloj", '(Some("SANO"), 0) | (Some("ATASCADO"), 1) => measured(),', '(Some("SANO"), _) | (Some("ATASCADO"), _) => measured(),'),
    ("reloj: rc 2 antes de perdonar", "reloj", '(Some("INDETERMINADO"), 2) =>', '(Some("INDETERMINADO"), _) =>'),
    ("reloj: evidencia", "reloj", '(Some("SANO"), 0) | (Some("ATASCADO"), 1) => measured(),', '(Some("SANO"), 0) | (Some("ATASCADO"), 1) => true,'),
    ("reloj: fila antes del aviso", "reloj", '    let recorded = registra_switch(NAME, boot_event(mode, result, boot_id), log_dir);\n    if result["estado"] == "ATASCADO" {', '    if result["estado"] == "ATASCADO" {\n        let _ = notify("critical", "x", "x");\n    }\n    let recorded = registra_switch(NAME, boot_event(mode, result, boot_id), log_dir);\n    if result["estado"] == "ATASCADO" {'),
    ("reloj: fallo de aviso registrado", "reloj", "            registra_switch(NAME, row, log_dir)?;\n", "            let _ = row;\n"),
    ("reloj: tope de telemetria", "reloj", "if len > tail {", "if false {"),
    ("reloj: aviso solo atascado", "reloj", 'if result["estado"] == "ATASCADO" {\n        let body', 'if result["estado"] != "ATASCADO" {\n        let body'),
    ("reloj: off no registra", "reloj", "if mode == Mode::Off {", "if false {"),
    ("reloj: episodios sin duplicar", "reloj", "if !seen.contains(&episode_key(episode)) {", "if true {"),
    ("reloj: episodios ilegibles intactos", "reloj", "Ok(row) if row.is_object() => seen.push(episode_key(&row)),", "Ok(row) if row.is_object() => seen.push(episode_key(&row)),\n                    Err(_) => {}"),
    ("reloj: episodios ilegibles dan rc 2", "reloj", "code = if code == 0 { 2 } else { code };", ""),
    ("reloj: exit 0 solo con ocupantes", "reloj", ".is_some_and(|o| !o.is_empty())", ".is_some()"),
    # huella
    ("huella: solo claves permitidas", "huella", ".is_some_and(|(key, _)| DGX_KEYS.contains(&key))", ".is_some()"),
    ("huella: journal sin linea", "huella", "last = Some(journal_terms(line));", "last = Some(json!(line));"),
    ("huella: sin usuario@equipo", "huella", ".filter(|token| !token.contains('@'))", ".filter(|_| true)"),
    ("huella: estado previo se depura", "huella", "    scrub(&mut probes);\n", ""),
    ("huella: GPU reconocible", "huella", "!recognized || kernel.is_empty()", "kernel.is_empty()"),
    ("huella: journal vacio", "huella", "!recognized || kernel.is_empty()", "!recognized"),
    ("huella: errores GSP", "huella", "smi.is_none() || errors > 0", "smi.is_none()"),
    ("huella: dpkg bloquea", "huella", "|| dpkg == no", ""),
    ("huella: dpkg sin recoger", "huella", "} else if dpkg != yes {", "} else if false {"),
    ("huella: initrd regular", "huella", "meta.is_file() && meta.len() > 0", "meta.len() > 0"),
    ("huella: modulo regular", "huella", "            found.retain(|ko| fs::metadata(ko).is_ok_and(|m| m.is_file()));\n", ""),
    ("huella: byte de Secure Boot", "huella", "bytes.len() >= 5 && bytes[4] <= 1", "bytes.len() >= 5"),
    ("huella: apt parcial", "huella", 'return json!(nc(&format!("{name}: {}", error_name(&err))));\n                }\n            }\n        }\n        if texts', '{ let _ = name; }\n                }\n            }\n        }\n        if texts'),
    ("huella: dkms sin firmar", "huella", "return json!(true);\n                }\n                Ok(_) => {}", "return json!(false);\n                }\n                Ok(_) => {}"),
    ("huella: estado roto es error", "huella", "    let previous = load_state(state)?;\n", "    let previous = load_state(state).unwrap_or(None);\n"),
    ("huella: ultima lectura valida", "huella", "if valid != *value {", "if false {"),
    ("huella: id de sesion", "huella", "|| !digits(fields[0].strip_prefix('c').unwrap_or(fields[0]))", ""),
    ("huella: off no lee", "huella", "if mode == Mode::Off {", "if false {"),
    ("huella: plazo de recogida", "huella", "(collect_deadline - now).min(QUERY_TIMEOUT_S)", "QUERY_TIMEOUT_S"),
    ("huella: diferencias", "huella", "if before == after {", "if before != after {"),
    # main
    ("main: --help no arranca", "main", 'rest.iter().any(|a| a == "-h" || a == "--help") || ', ""),
    ("main: demonio sin argumentos", "main", '("aviso-earlyoom", []) =>', '("aviso-earlyoom", _) =>'),
]


def main() -> int:
    for name in ("rust", "tests", "data"):
        shutil.rmtree(WORK / name, ignore_errors=True)
    WORK.mkdir(parents=True, exist_ok=True)
    for name in ("Cargo.toml", "Cargo.lock"):
        shutil.copy(SRC / name, WORK / name)
    for name in ("rust", "tests", "data"):
        shutil.copytree(SRC / name, WORK / name, ignore=shutil.ignore_patterns("__pycache__"))
    cmd = ["cargo", "test", "--locked", "--bin", "bb-ops"]
    env = {**os.environ, "CARGO_BUILD_JOBS": "4", "CARGO_TARGET_DIR": str(WORK / "target")}

    def run() -> tuple[int, str]:
        p = subprocess.run(cmd, cwd=WORK, env=env, capture_output=True, text=True, timeout=300, check=False)
        return p.returncode, p.stdout + p.stderr

    rc, out = run()
    print(f"sin mutar: rc={rc}", flush=True)
    if rc != 0:
        print(out[-3000:])
        return 1
    survivors = 0
    for label, module, old, new in M:
        path = WORK / "rust" / "ops" / f"{module}.rs"
        original = path.read_text(encoding="utf-8")
        count = original.count(old)
        if count != 1:
            print(f"{label}: COULD_NOT_RUN el patron aparece {count} veces", flush=True)
            survivors += 1
            continue
        path.write_text(original.replace(old, new), encoding="utf-8")
        try:
            rc, out = run()
        finally:
            path.write_text(original, encoding="utf-8")
        failed = re.findall(r"^test (\S+) \.\.\. FAILED", out, re.M)
        if rc != 0 and failed:
            print(f"{label}: rc={rc} FAILED {' '.join(failed)}", flush=True)
        else:
            survivors += 1
            why = "SOBREVIVE" if rc == 0 else "sin prueba fallida (no compila)"
            print(f"{label}: rc={rc} {why}", flush=True)
    print(f"mutantes={len(M)} no_atrapados={survivors}")
    return 1 if survivors else 0


if __name__ == "__main__":
    sys.exit(main())
