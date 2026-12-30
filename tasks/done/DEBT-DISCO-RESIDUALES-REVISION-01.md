---
id: DEBT-DISCO-RESIDUALES-REVISION-01
kind: debt
domain: DISCO
title: "Casos borde del vigilante de disco que dejó la revisión independiente"
status: closed
severity: P2
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-26
efecto: codigo
depende_de: ["FEATURE-VIGILANTE-DISCO-RUST-01"]
close_check: {"cmd": "test \"$(cargo test --locked --test disco_vigilante 2>/dev/null | grep -cE '^test (non_utf8_state_dir_is_rejected_before_notice|malformed_state_field_is_reported|only_own_temporary_is_removed|state_and_send_errors_are_both_reported|orphan_temporaries_are_cleaned|dry_run_does_not_announce_a_report|cachedir_tag_symlink_is_not_followed) \\.\\.\\. ok$')\" = 7", "expect": "exit_zero", "porque": "Hoy falla porque ninguna de las siete pruebas existe. Cada una debe verse roja contra el codigo de f0187c82 antes del arreglo."}
---

La revisión aprobó `f0187c82` sin hallazgos bloqueantes y dejó estos casos. Sólo el 1 se ejecutó; los demás son por lectura.

1. `rust/disco/main.rs:194`: un directorio de estado no UTF-8 provoca un panic (rc 101) después de enviar el aviso y antes de guardar el estado. Con el canal funcionando repetiría el aviso en cada corrida. La ruta por defecto no lo dispara salvo que `HOME` no sea UTF-8.
2. `main.rs:130-147`: un estado con esquema correcto y campos ausentes o de otro tipo se lee como 0 o falso sin declararlo; se pierde la memoria de avisos.
3. `tests/disco_vigilante.rs:238-241`: la prueba admite cualquier `remove_file` en `main.rs`. Debe exigir una sola llamada, sobre el temporal propio.
4. `main.rs:219`: un error de estado oculta un error de envío simultáneo.
5. Una muerte súbita entre crear y renombrar deja un `.tmp-*` que nadie limpia. Debe retirar sólo los propios.
6. `--dry-run` anuncia un informe que no escribe.
7. `rust/disco/review.rs:27` sigue un enlace llamado `CACHEDIR.TAG` al consultar su tipo.

Al trabajar esta ficha, decidir también dos comportamientos: cruzar 85 % con la alarma por días ya activa no envía aviso propio, y el `close_check` de `FEATURE-VIGILANTE-DISCO-RUST-01-ACTIVAR-01` no exige aviso si sólo está activa la alarma por días. El reloj anterior a 1970 tampoco se ha ejercitado.

## Evidencia de cierre (2026-12-30)

- `CARGO_BUILD_JOBS=4 cargo test --locked --test disco_vigilante`: `test result: ok. 28 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.48s` (incluye las 7 pruebas del `close_check`).
