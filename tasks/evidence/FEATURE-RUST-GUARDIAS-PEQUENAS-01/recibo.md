# Recibo, ronda 2

Dictámenes A y B sobre `a0539b22`. Código corregido en `7d05a157`; el commit que trae este recibo añade una prueba, la
ficha y la comprobación de la vuelta atrás. Los módulos de prueba citados están en `rust/watch/`.

## Hallazgos

A = dictamen A (su ID). B = filas del dictamen B en su orden. «D1» a «D5» = decisiones de la ficha.

| Hallazgo | Nivel | Corrección, o descarte con motivo | Prueba |
|---|---|---|---|
| A01 GPU detiene con población incompleta | P1 | D1 contradice la sonda: se detiene la mayor víctima verificada y se listan los huecos. Sin `nvidia-smi` o sin víctima verificada no hay paro. | `a_partial_inventory_stops_the_largest_verified_container_and_lists_the_gaps`, `without_the_trigger_or_victim_data_nothing_is_stopped` |
| A02 memavail detiene con PSI ausente o inventario parcial | P1 | D1: igual que A01; PSI corrobora. Los directorios ilegibles van a `no_colectado`. El origen es forense y no bloquea. | `a_partial_inventory_stops_the_largest_verified_unit_and_says_what_is_missing` |
| A03 patrones perdidos; rangos sustituidos; `comm` perdido | P1 | Clases `[...]` como `fnmatch` en rangos y protegidos. Un patrón inservible se salta y se avisa. Una sección o entrada rota no retira las demás. | `classes_are_honoured_like_the_legacy_readers`, `comm_rules_survive_a_broken_unit_section_or_entry`, `rank_patterns_take_classes_and_one_unusable_pattern_spares_the_rest` |
| A04, B12 la racha cruza huecos; se pierde el aviso | P1 | Hueco mayor de 120 s reinicia racha y base de crecimiento. Aviso al perder y al recuperar. | `a_gap_restarts_the_streak_and_the_loss_is_said_once_each_way` |
| A05, B5 el enmascarado deja credenciales; `lanzado_por` sin tope | P1 | D5: no se leen argv ni cwd; enmascarado retirado. Etiqueta, nombre y ejecutable acotados. | `act_stops_only_the_eligible_culprit_and_records_its_origin_and_map`, `a_label_is_bounded_in_length_and_characters` |
| A06 inválido confundido con `off` | P1 | D2: estado inválido distinto, aviso una vez por episodio. | `an_invalid_switch_is_not_off_and_warns_once_per_episode` |
| A06, B4 `actuar` revocado durante la recolección | P1 | D2: se relee antes del paro y antes del aviso. | `a_switch_revoked_during_collection_stops_nothing` (memavail), `..._and_retries_soon` (GPU) |
| A07, B6 lecturas y subprocesos sin plazo ni tope | P1 | Plazo desde el lanzamiento con stdin, 64 KiB por salida, grupo propio, salida cortada es error, hijo recogido. Sin hilos lectores. `cmdline`, la lectura que toma `mmap_lock`, ya no se hace. Riesgo residual: las lecturas de `/proc` y cgroup siguen síncronas. | `the_deadline_covers_stdin_and_a_descendant_that_keeps_the_pipe`, `a_killed_child_and_its_group_are_collected`, `output_over_the_cap_is_an_error_not_a_short_answer` |
| A08 activación desarma las dos guardias | P1 | Una guardia por intento, la otra en `actuar`, 10 minutos como máximo, criterios por `MainPID`; la línea `armed:` de GPU lee la cadena entera; el modo seco pasa todas las guardas. | `the_armed_line_reads_the_whole_chain_without_effects`, `the_checks_run_after_the_pin_and_cover_live_memory` |
| A09 vuelta atrás repone de más o a medias | P1 | Directorio nuevo por intento, lista exacta, sólo la clave tocada, resultado comprobado. | `rollback-check.sh` (abajo) |
| B1 señal tras verificar por pid | P1 | D3: pidfd primero; verificaciones después; señal por el pidfd. `exec` final: residual declarado. | `the_checks_run_after_the_pin_and_cover_live_memory`, `the_real_signal_reaches_only_our_own_child` |
| B2 RSS y nombre sólo del JSON | P1 | El RSS vivo debe seguir sobre el umbral que disparó. Protección por unidad: descartada, dejaría sin caso a la guardia (ficha). | `the_checks_run_after_the_pin_and_cover_live_memory`, `the_floor_is_the_threshold_that_fired` |
| B3 ID de 12 hex sin corroborar | P1 | D3: componente entero de 64 hex, `.Id` igual, y el proceso debe ser anterior a la consulta de GPU. | `docker_id_is_a_whole_component_with_sixty_four_hex_digits`, `a_container_that_docker_does_not_confirm_by_full_id_is_not_a_victim`, `boot_ticks_orders_real_processes_as_their_starttime_does` |
| B4 memavail no verifica la invocación de la unidad | P1 | D3: riesgo residual declarado. | sin prueba |
| B7 registro posterior al paro; reintentos sin límite | P1 | D4: intención y resultado, respaldo en el journal, 30 s tras un fallo. Límite acumulado: descartado; cada paro con éxito retira su unidad y los fallidos esperan. | `a_failed_stop_waits_thirty_seconds_before_the_same_unit`, `a_log_that_refuses_the_row_does_not_stop_the_intervention`, `a_row_the_file_refuses_goes_to_the_journal_whole` |
| B8 cola sin tope; fechas que desbordan | P1 | `take` sobre el tamaño medido; año 1 a 9999 y día del calendario. | `a_half_written_row_waits_and_the_read_is_capped`, `impossible_dates_are_refused_without_overflow` |
| A10 desempate GPU | P2 | Corregido: orden de aparición y ordenación estable. | cubierto sólo por inspección |
| A10 stdout con código no cero, redondeo, texto de error, `curl` | P2 | Descartado: un `nvidia-smi` fallido es señal ilegible (D1); redondeo y texto no cambian decisiones; `curl` evita añadir una dependencia de TLS. | n. a. |
| A11 detalles de captura de memavail | P2 | Descartado: el kernel no duplica claves en `meminfo` ni `memory.stat`; el mapa usa la misma lectura que decidió. | n. a. |
| A12, B9 gramática de entorno y de muestras | P2 | Arranque rechazado con no UTF-8, cero KiB, fuera de rango o desorden; seco salvo ausencia o `0`; muestra sin `rss_kb` o `comm` descartada; fechas como en B8. | `thresholds_come_from_the_environment_and_nonsense_refuses_to_start` |
| A13 estado operativo publicado | P2 | `host.md` retirado y la ficha sin datos del equipo. El historial de `a0539b22` aún lo contiene: ver «Integrador». | guarda de datos privados (abajo) |
| B10 temporal de estado fijo | P2 | Nombre nuevo con `create_new`. | `the_state_file_never_follows_a_planted_link` |
| B10 JSONL sin cuota | P2 | Descartado: igual que Python; rotación fuera de este encargo. | n. a. |
| B11 listas relativas, `PATH`, lista reducida válida | P2 | Descartado: igual que Python; las unidades fijan `WorkingDirectory` y la línea `armed:` dice qué lista usa. | n. a. |
| B12 memavail decide con una lectura | P2 | Descartado: es `FEATURE-MEMAVAIL-CULPABLE-CON-GPU-01`. | n. a. |
| A14, B13 diagnósticos nuevos en español | P3 | Traducidos; las claves y textos heredados se conservan. | n. a. |

## Comprobaciones

Rojo de base: las sondas de ambos dictámenes, ejecutadas por los revisores sobre `a0539b22`. No las repetí, y las
pruebas nuevas usan interfaces que no compilan contra la base.

Criterio, sobre el candidato:

```text
$ cargo test --locked --bin bb-watch
test result: ok. 77 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.67s
```

Formato y linter de los módulos tocados: `rustfmt --edition 2024 --check` sobre `host.rs`, `protected.rs`,
`memavail.rs`, `guardia_gpu.rs` y `guardia_proceso.rs` sale 0. `cargo clippy --locked --bin bb-watch --tests` deja los
mismos 4 avisos previos, en `gpuoom.rs` y `thermal.rs`.

Mutantes sobre una copia de `7d05a157`, uno por vez; la suite (76 pruebas entonces) debe fallar:

```text
KILLED  rc=101 memavail: switch not re-read: test result: FAILED. 75 passed; 1 failed
KILLED  rc=101 gpu: switch not re-read: test result: FAILED. 75 passed; 1 failed
KILLED  rc=101 gpu: reused pid accepted: test result: FAILED. 75 passed; 1 failed
KILLED  rc=101 gpu: .Id not corroborated: test result: FAILED. 75 passed; 1 failed
KILLED  rc=101 process: live RSS ignored: test result: FAILED. 75 passed; 1 failed
KILLED  rc=101 process: starttime ignored: test result: FAILED. 74 passed; 2 failed
KILLED  rc=101 process: live comm ignored: test result: FAILED. 75 passed; 1 failed
KILLED  rc=101 process: gap keeps streak: test result: FAILED. 75 passed; 1 failed
KILLED  rc=101 run: cut output accepted: test result: FAILED. 75 passed; 1 failed
KILLED  rc=101 protected: no fallback: test result: FAILED. 70 passed; 6 failed
mutants=10 survivors=0
```

Vuelta atrás, con las funciones de la ficha sobre un `HOME` desechable bajo `target/`:

```text
$ bash tasks/evidence/FEATURE-RUST-GUARDIAS-PEQUENAS-01/rollback-check.sh
card_shell_syntax=ok
backup_rc=0
during=observar,actuar
restore_rc=0
after=actuar,actuar
binary=old-binary unit=old-unit
dropin_left=no
unlisted_unit=changed-later
new_directory_per_attempt=yes
NO restaurado: .local/bin/bb-watch
broken_backup_restore_rc=1
```

Guarda de datos privados, sin cambiar la línea base:

```text
$ /usr/bin/python3 -m pytest -q tests/test_sin_datos_privados.py
6 passed in 3.17s
```

## No comprobado

- Activación y vuelta atrás en el equipo, con `systemctl` real.
- La cadena `nvidia-smi` → cgroup → Docker y un paro real de unidad o contenedor: las pruebas usan sustitutos.
- Reutilización real de un PID y un `exec` en el intervalo final.
- Un hijo en espera ininterrumpible: el camino que lo recoge después no tiene prueba.
- La suite Python del repositorio, salvo la guarda de datos privados.

## Tercera ronda: correcciones y controles

Base observada por ambas revisiones: `4ef3037c1d3b3173776cfe7840eb999da4c41ced`. Los resultados negativos que siguen
se transcriben de los dictámenes r2; no son una nueva ejecución de la base. Las sondas A eran instrumentos que
terminaban con rc 0 y mostraban el defecto en su salida; las dos sondas B indicadas terminaban con rc 101.

| Hallazgo | Corrección o descarte | Caso |
|---|---|---|
| A patrones; B protección | Prefijo literal conservador, prefijo vacío protege todo, escapes en clases y alternativas. Si no se puede leer el archivo se usa la copia incorporada versionada. | `unsupported_prefixes_fail_closed_and_escaped_punctuation_is_understood`, `real_file_parses_and_equals_the_fallback` |
| A lecturas lentas; B destino | Archivos del usuario regulares, apertura no bloqueante y sin seguir enlace final, lectura acotada; error de registro a stderr. Procfs, cgroupfs y sysfs permanecen síncronos y son riesgo residual. | `user_files_reject_fifos_symlinks_and_oversize_inputs`, `a_half_written_row_waits_and_the_read_is_capped` |
| A GPU; B relectura | Una fila ilegible excluye el contenedor atribuido; un PID sin cgroup se registra y no impide otra víctima verificada. El interruptor inválido es distinto del revocado y se relee MemAvailable. | `unreadable_gpu_row_excludes_its_whole_container`, `unreadable_row_excludes_a_container_even_when_pid_stat_is_unreadable`, `unreadable_row_without_cgroup_does_not_exclude_a_verified_container`, `unreadable_row_outside_docker_does_not_exclude_a_verified_container`, `invalid_final_switch_and_recovered_memory_block_stop` |
| A proceso | TERM enviado y simulado son estados separados; KILL requiere el TERM correspondiente y la misma identidad. No se recupera el estado del archivo al arrancar. | `failed_real_term_never_enables_kill`, `simulation_requires_checks_and_never_enables_real_kill_after_restart`, `observe_mode_records_but_never_signals` |
| A y B reintento | El reloj incluye la preparación hasta conocer el fallo; otra unidad puede pararse durante la espera. | `retry_clock_starts_after_preparation_and_failure`, `a_failed_stop_waits_thirty_seconds_before_the_same_unit` |
| A activación | Un único procedimiento detiene al primer error, limita el intento y restaura automáticamente; conserva el drop-in previo y exige contadores elegibles legibles. | `rollback-check.sh`, casos de fallo, plazo, éxito y proceso |
| A historial | Una fila anterior al arranque tampoco cuenta con marca futura tolerada. | `future_stamped_row_present_before_start_is_not_replayed` |
| A/B GPU | Presupuesto conjunto de `inspect`, cgroup Docker inválido declarado. | `an_exhausted_inspect_budget_excludes_remaining_containers`, `malformed_docker_component_is_reported` |
| B registro y `comm` | Una fila por cambio de decisión o 30 s sin paro; `comm` acotado antes del journal. | `unchanged_no_stop_decisions_are_recorded_at_most_every_thirty_seconds`, `user_files_reject_fifos_symlinks_and_oversize_inputs` |
| A rangos y captura forense | Descartado: la decisión conserva la configuración parcial; el mapa usa la lectura de decisión. Repetir y cambiar el respaldo amplía el diseño. | No aplica. |
| A bordes de etiqueta, nombre y transporte; B sensibilidad de etiqueta | Descartado: se conserva el límite anterior y el transporte aceptado; el texto alfanumérico elegido por terceros puede contener información privada. | No aplica. |
| B rotación, escritura parcial y varios escritores | Descartado: la cadencia acota el caso pedido; una cuota, rotación y serialización de múltiples escritores requiere diseño adicional. | No aplica. |
| B salida sostenida y cancelación de gestor | Descartado: la salida y duración están acotadas por el ejecutor de subprocesos, pero no se acredita cancelación de una solicitud ya entregada al gestor. | Pruebas de plazo ya existentes. |
| A/B idioma | Diagnósticos modificados traducidos; las claves de esquema y mensajes heredados de protocolo se conservan. | Inspección del diff. |
| A/B historial privado | Pendiente del coordinador: integrar con un solo commit sin arrastrar `host.md`. | No se reescribió la rama. |

Salidas de las sondas de los dictámenes sobre `4ef3037c`:

```text
A patrones: Rust_protects=false protection_error=Some("unsupported unit pattern \"^bb-lab-critical[0-9]+[.]scope$\"")
A patrones: verdict="DETENER" action_rc=0
A lecturas: switch: external timeout, no writer; stdout=None; stderr=None
A lecturas: samples: external timeout, no writer; stdout=None; stderr=None
A lecturas: log: external timeout, no writer; stdout=None; stderr=None
A lecturas residual: meminfo y psi también agotaron el plazo; procfs sigue síncrono.
A GPU: part: no_colectado=["1 unparsable nvidia-smi rows"] paro=true skipped=null; stop=True; stderr=''
A GPU: bad-switch: no_colectado=null paro=false skipped="the switch is no longer actuar"; stop=False; stderr=''
A proceso: stub_signal=9
A proceso: stage="term" phase="result" action="bloqueado: live RSS unreadable"
A proceso: stage="kill" phase="result" action="SIGKILL"
A reintento: first_rc=1 declared_elapsed_after_failure=29.75s second_rc=1 waiting=null
A activación:
STUB install called
STUB install called
STUB systemctl --user daemon-reload
STUB systemctl --user restart bb-vigilante-memavail.service
mode=observar
B patrones: pattern: protected=false parse_diagnostic=true simulated_stop=true verdict="DETENER"
B patrones: test memavail::review_probe ... FAILED
B reintento: remaining_after_failed_stop_rounded_s=20 retry_at_t135=true required_until_t140=true
B reintento: test memavail::review_probe ... FAILED
B aviso: generic_skip=true result_phase="result"; test guardia_gpu::review_probe ... ok
```

El caso B de aviso no fue rojo en el dictamen: la sonda confirmó la abstención y expuso la clasificación genérica.
Los controles nuevos comprueban la clasificación. No se acreditaron activación real, GPU física, solicitudes ya
entregadas al gestor, ni latencia del kernel en procfs, cgroupfs o sysfs.

Controles de la tercera ronda sobre el árbol antes del commit:

```text
$ TMPDIR="$PWD/target/test-tmp" CARGO_BUILD_JOBS=4 python3 ~/projects/delfos/tools/heavy_job.py cargo test --locked --bin bb-watch
test result: ok. 92 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.63s
$ PYTHONDONTWRITEBYTECODE=1 CARGO_BUILD_JOBS=4 python3 ~/projects/delfos/tools/heavy_job.py /usr/bin/python3 -m pytest -q tests/test_sin_datos_privados.py
......                                                                   [100%]
6 passed in 3.14s
$ CARGO_BUILD_JOBS=4 python3 ~/projects/delfos/tools/heavy_job.py bash tasks/evidence/FEATURE-RUST-GUARDIAS-PEQUENAS-01/rollback-check.sh
backup_fail memavail: rc=1, expected=rollback
install_fail memavail: rc=1, expected=rollback
restart_fail memavail: rc=1, expected=rollback
verification_fail memavail: rc=1, expected=rollback
deadline memavail: rc=124, expected=rollback
success memavail: rc=0, expected=success
success process: rc=0, expected=success
verification_fail process: rc=1, expected=rollback
full activation and rollback cases passed
$ git diff --check
```

Los cuatro comandos anteriores terminaron con rc 0. El último no produjo salida. Las rutas de activación se ejercitaron
con archivos descartables y sustitutos de servicios; las pruebas de Rust no ejecutaron la guardia contra el host real.
