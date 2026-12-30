---
id: DEBT-USABLE-PARIDAD-ENSUCIA-REPO-01
kind: debt
domain: PRUEBAS
title: "La prueba de paridad de bb-usable reescribe evidencia versionada en cada corrida"
status: closed
severity: P3
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-26
efecto: codigo
close_check: {"cmd": "test -z \"$(git status --porcelain -- tasks/evidence/BB-RUST-USABLE-PARIDAD-01)\" && cargo test --locked --test usable_paridad close_check_runs_subject_and_negative_in_private_bwrap 2>&1 | grep -q '1 passed' && test -z \"$(git status --porcelain -- tasks/evidence/BB-RUST-USABLE-PARIDAD-01)\"", "expect": "exit_zero", "porque": "Exige que la prueba corra de verdad y deje intacta la evidencia versionada. Hoy modifica sandbox-summary.txt y crea trazas nuevas."}
---

Medido el 2026-12-26 sobre `master`: `cargo test --test usable_paridad` modificó `sandbox-summary.txt` y dejó nueve archivos nuevos en `tasks/evidence/BB-RUST-USABLE-PARIDAD-01/ejecucion/`, porque ese es su destino por defecto (`tests/usable_paridad.rs:1004`).

En un árbol de sólo lectura, como el de los revisores, la prueba falla por la misma causa (`Read-only file system`) y su resultado queda sin medir.

Arreglo: usar un directorio temporal por defecto y escribir en el repositorio sólo cuando la variable existente lo pida. Va después de integrar `BB-USABLE-DEMORA-REINICIO-01`, que toca el mismo componente.

## Evidencia de cierre

- `tests/usable_paridad.rs`: `BB_USABLE_EVIDENCE` ahora toma por defecto `std::env::temp_dir().join("bb-usable-paridad-evidence")`.
- `close_check`:
  ```
  $ test -z "$(git status --porcelain -- tasks/evidence/BB-RUST-USABLE-PARIDAD-01)" && CARGO_BUILD_JOBS=4 cargo test --locked --test usable_paridad close_check_runs_subject_and_negative_in_private_bwrap 2>&1 | grep -q '1 passed' && test -z "$(git status --porcelain -- tasks/evidence/BB-RUST-USABLE-PARIDAD-01)"
  (exit 0)
  ```
- Salida literal de la prueba:
  ```
  test close_check_runs_subject_and_negative_in_private_bwrap ... ok
  test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 1.61s
  ```
