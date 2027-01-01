# Recibo

Ronda 2. Entorno: worktree de la ficha, base `80c7c3fb`, aarch64, `CARGO_BUILD_JOBS=4`, cargo bajo
`~/projects/delfos/tools/heavy_job.py`.

## Hallazgos de las dos revisiones de `ff3c8266`

Pruebas en `tests/usable_paridad.rs`. A y B son los dictámenes.

| Hallazgo | Corrección o descarte, con motivo | Prueba |
|---|---|---|
| A1, B P1-04: el plazo de origen terminaba en EOF | plazo único sobre salida y terminación, tope de 4 MiB, grupo propio matado y recogido, esquema validado | `the_origin_child_cannot_outlive_its_deadline_or_overrun_its_output` |
| A2, B P1-05: trabajo colgable en el hilo del latido | pasa a dos auxiliares con cola acotada; presupuesto en la ficha | `a_blocked_auxiliary_...`, `the_heartbeat_budget_fits_inside_the_watchdog` |
| A3: PSI dañada daba `Confined` | analizador estricto; error de enumeración no es ausencia | `slice_pressure_keeps_absent_unreadable_and_zero_apart` |
| A4, B P1-03: inventario parcial y elegibilidad caducada | inventario incompleto no señala; pidfd, revalidación y miembro a miembro | `an_incomplete_inventory_...`, `eligibility_is_checked_again_...` |
| A4: registro «no actua» tras señalar | tras la señal se anota «ladder event not recorded after the signal» | sin prueba propia |
| B P1-01: código del checkout como root | corre como el dueño de los datos; lista incorporada siempre; `xset` absoluto. Descartado instalar el recolector en rutas de root: sin privilegio no hay escalada (decisión 2) | `a_root_daemon_...`, `a_root_owned_data_...`, `the_checkout_list_can_only_add_protection` |
| B P1-02: escritura y cesión por nombre | cesión retirada; `setfsuid`; `O_NOFOLLOW`, `O_NONBLOCK`, regular | `reads_and_appends_refuse_links_and_fifos_without_blocking` |
| A5, B P1-06: el instalador activaba sin binario acreditado | fuera de OWNS: fragmento exacto en «Para el integrador»; no activa ni pisa la unidad anterior | pendiente del integrador |
| A6: activación sin acreditar detección | guion con corte al primer error, respaldo por intento, PSI, latencia numérica, latido e identidad | `bash -n` rc=0; no ejecutado |
| A7: reinicios sucesivos al fallar el arranque | `ExecCondition` con `--self-check`; `systemd.mask=` para la vuelta atrás. Un fallo tras `READY` sigue reiniciando (decisión 8) | medición de `paridad.md`, `self_check_passes_...`, `unit_runs_...` |
| A8, B P2-02: pruebas que leían el host | todo caso que lanza procesos o lee una tabla de procesos corre en bwrap; el resto, raíz sintética | `sandbox_with` en la propia suite |
| A9: globs del mapa | `fnmatch` de glibc | `map_classes_match_with_the_globs_python_uses` |
| A9: el worker muerto dejaba el mapa ocupado | la plaza se libera también con pánico | `a_map_that_never_returns_is_abandoned_and_not_stacked` |
| A9: bytes no ASCII y módulo Python ausente | descartado: los patrones vigentes son ASCII y el mapa ya no usa Python | — |
| A10: diagnósticos distintos y comprobación de origen | declarado en la ficha; la activación ejecuta el recolector antes de tocar el host | — |
| A11, B P3-01: inglés | símbolos, módulos, comentarios y diagnósticos internos en inglés; journal y claves de datos literales | — |
| A12: procedimiento | `/ponytail` corrido antes de los módulos nuevos. El rc 86 es protocolo interno del control negativo | — |
| B P2-01: retención y permisos heredados | descartado aquí: contrato de Python y poda en `bin/bb`, fuera de OWNS. Los archivos ahora los crea el usuario. `interruptores/atasco_confinado.jsonl` sigue sin poda | — |
| B ponytail `shrink` | deduplicación del mapa con `HashSet` | ESC, paridad del mapa |

## Criterio de cierre

`cargo test --locked --bin bb-usable --test usable_paridad` -> rc=0, en el árbol que se confirma.

```
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
running 35 tests
test a_hung_or_late_probe_gets_no_pet ... ok
test a_map_that_never_returns_is_abandoned_and_not_stacked ... ok
test a_notify_socket_that_cannot_be_reached_exits_with_error ... ok
test a_panic_in_the_loop_ends_the_daemon ... ok
test a_root_daemon_takes_the_data_owners_identity_or_none ... ok
test a_root_owned_data_directory_runs_nothing_from_the_checkout ... ok
test an_incomplete_inventory_or_group_signals_nobody_it_did_not_verify ... ok
test close_check_runs_subject_and_negative_in_private_bwrap ... ok
test collapse_map_is_published_once_per_streak_and_matches_python ... ok
test collapse_origin_is_recorded_once_and_every_failure_says_not_collected ... ok
test confinement_switch_and_records_match_python_daemon ... ok
test eligibility_is_checked_again_after_the_process_is_pinned ... ok
test help_and_unknown_arguments_exit_without_starting_the_daemon ... ok
test isolated_worker ... ignored, worker sólo corre por close_check dentro de bwrap
test ladder_does_not_act_when_the_origin_cannot_be_written ... ok
test ladder_events_match_python_daemon_including_origin_map_and_group_kill ... ok
test ladder_panic_never_reaches_the_loop_and_keeps_the_cooldown ... ok
test ladder_selects_the_largest_unprotected_process_and_honours_the_cooldown ... ok
test map_classes_match_with_the_globs_python_uses ... ok
test notify_reaches_path_and_abstract_sockets_and_no_socket_is_silent ... ok
test psi_probe_and_latency_probes ... ok
test reads_and_appends_refuse_links_and_fifos_without_blocking ... ok
test self_check_passes_only_with_readable_psi_and_a_reachable_socket ... ok
test slice_pressure_keeps_absent_unreadable_and_zero_apart ... ok
test a_blocked_auxiliary_is_announced_and_leaves_the_heartbeat_intact ... ok
test streak_hysteresis_requires_two_consecutive_lows ... ok
test startup_announces_ready_then_pets_and_names_its_protected_list ... ok
test the_checkout_list_can_only_add_protection ... ok
test the_heartbeat_budget_fits_inside_the_watchdog ... ok
test the_origin_child_cannot_outlive_its_deadline_or_overrun_its_output ... ok
test the_real_origin_tool_accepts_the_daemon_command_line ... ok
test the_signal_reaches_exactly_the_pinned_process ... ok
test unit_runs_the_binary_and_keeps_the_reboot_contract ... ok
test worker_protocol_separates_instrument_failure_from_subject_failure ... ok
test the_binary_pets_after_its_first_interval ... ok
test result: ok. 34 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 36.29s
```

## Mutantes sobre copia aislada (`cargo test --locked --test usable_paridad <prueba>` por mutante)

```
heartbeat-waits-observer: KILLED by 300 s timeout (a_blocked_auxiliary)
unconfirmed-record-pets: rc=101 KILLED (a_blocked_auxiliary, anchors=1)
no-uid-revalidation: rc=101 KILLED (eligibility_is_checked, anchors=1)
no-protection-revalidation: rc=101 KILLED (eligibility_is_checked, anchors=1)
file-replaces-builtin: rc=101 KILLED (the_checkout_list, anchors=1)
lenient-pressure: rc=101 KILLED (slice_pressure_keeps, anchors=1)
partial-inventory: rc=101 KILLED (an_incomplete_inventory, anchors=1)
no-group-kill: rc=101 KILLED (the_origin_child, anchors=1)
eof-is-exit: rc=101 KILLED (the_origin_child, anchors=1)
follow-links: rc=101 KILLED (reads_and_appends, anchors=2)
no-crossing-check: rc=101 KILLED (a_root_daemon, anchors=1)
no-x-clamp: rc=101 KILLED (psi_probe_and_latency, anchors=1)
```

El primero cuelga la prueba en vez de fallarla; el plazo lo puso el guion de mutantes.

## Otras comprobaciones, salida literal

El `test_bb_bash.py` queda rojo a propósito hasta que el integrador copie la unidad: ver la ficha.

```
$ cargo clippy --locked --bin bb-usable --test usable_paridad -- -D warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s)
rc=0
$ rustfmt --edition 2024 --check rust/usable/main.rs tests/usable_paridad.rs
rc=0
$ /usr/bin/python3 -m pytest -q tests/test_bb_usable.py tests/test_bb_usable_caracterizacion.py tests/test_escalon_app_slice.py tests/test_atasco_confinado.py tests/test_mapa_memoria_colapso.py tests/test_mapa_memoria_al_actuar.py -k "not control_real"
144 passed, 1 deselected in 7.03s
$ /usr/bin/python3 -m pytest -q tests/test_1358_hitos_nvrm.py tests/test_calibra_psi.py tests/test_bb_bash.py tests/test_demonio_al_dia.py tests/test_closure_kernel.py tests/test_procesos_protegidos.py tests/test_vigilante_memavail.py
FAILED tests/test_bb_bash.py::test_drift_bb_usable_rinde_igual_que_enable_privileged
1 failed, 385 passed in 155.24s (0:02:35)
$ /usr/bin/python3 -m pytest -q tests/test_sin_datos_privados.py
6 passed in 3.14s
```

## Sin comprobar

Lo de la ficha, sección «Sin comprobar». En particular: la bajada de privilegios con root real y todo lo que depende
del systemd del sistema.
