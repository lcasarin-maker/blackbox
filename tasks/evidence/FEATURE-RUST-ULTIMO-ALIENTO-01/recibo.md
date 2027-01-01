# Recibo FEATURE-RUST-ULTIMO-ALIENTO-01, ronda 2

Base `80c7c3fb`, candidato rechazado `b726db03`, código corregido `8187d906` (el commit de este recibo sólo añade
evidencia). A y B son las dos revisiones independientes. Rutas personales redactadas como `$HOME`.

## Hallazgos

| Hallazgo | Defecto | Corrección o descarte | Prueba |
|---|---|---|---|
| A1 P1 | Escritura corta pasa por muestra | Corregido: `seq_end` al final físico, `seq_end:null` al inicio, invalidación inmediata | `a_short_write_invalidates_its_slot_at_once`, `a_mix_of_two_writes_is_never_read_as_data`, `a_slot_repeats_its_sequence…` |
| A2 P1 | Segundo arranque destruye `.previo` | Corregido: anillo construido aparte y renombrado; un archivo de ceros no rota | `an_interrupted_creation_never_replaces_the_previous_ring` |
| A3 P1 | Lectura lenta detiene captura y rejuvenece datos | Corregido: hilo de sensores, caducidad 2 s, `ts` de la muestra, parada ≤5 s | `a_hung_sensor_ages_into_absent…`, `the_last_snapshot_keeps_the_time_of_its_sample`, `a_stop_that_hangs_ends_within_its_deadline` |
| A4 P1 | meminfo truncado entra como dato | Corregido: exige `kB` y fin de línea | `a_meminfo_line_without_unit_or_newline_is_unreadable` |
| A5, B1 P1 | El modo de prueba no confina lecturas | Corregido: una sola apertura confinada para leer y enumerar | `the_daemon_reads_only_regular_files_inside_the_fixture` |
| A6, B4 P1 | Secuencia extrema aborta el arranque | Corregido: posición y límite; ilegible y sigue (debug y release) | `an_impossible_sequence_is_an_unreadable_slot…` |
| A7 P1 | La activación no acredita el relevo | Corregido: script con comprobación previa, respaldo por intento, relevo en ambos sentidos, límite 10 s y reversión | `bash -n`; hueco ensayado en fixture. **El script no se ejecutó** |
| B2 P1 | Salidas privilegiadas por nombres sin asegurar | Corregido: rutas fijas, `O_NOFOLLOW`, archivo regular, temporales exclusivos | `no_output_is_written_through_a_link` |
| B3 P1 | El sello puede reemplazar el anillo | Corregido al retirar las rutas configurables | `help_and_unknown_arguments…` (`--anillo`, `--estado-ruta` rechazados) |
| B5 P1 | Prueba Python de la unidad en rojo | Corregido y unificado: la unidad se comprueba sólo en Python | `test_la_unidad_declara_los_topes_y_la_prioridad` |
| A8 P2 | Orden forense depende del reloj civil | Descartado aquí: la regla está en `tools/reboot_verdict.py` (fuera de OWNS) y es anterior al port; las edades del demonio usan reloj monótono | — |
| A9 P2 | Formato de destino UDP más estricto | Descartado: la unidad viva no tiene drop-ins; formato declarado en la ficha | `udp_sends_each_sample_compressed…` |
| A10 P2 | Otras diferencias de paridad | `creado` redondeado a milésimas; el resto es deliberado y está declarado en la ficha | paridad: `snapshot_and_records_equal_the_python_daemon…` |
| A11, B8 P2/P3 | Diagnósticos y comentarios en español | Corregido en lo nuevo; claves y textos del contrato intactos | `help_and_unknown_arguments…` |
| A12 P2 | Docstring con instalación antigua | Corregido | lectura del diff |
| A13 P2 | El guion de mutantes sale 0 con supervivientes | Corregido: sale 1; muta en el worktree y restaura | ver abajo |
| A14 P3 | Comprobación de unidad duplicada | Corregido | ver B5 |
| B6 P2 | El plazo sólo cubre parte de la latencia | Corregido para la parada (plazo total). Descartado para `pwrite` y publicación en marcha: siguen síncronos, como en Python | `a_stop_that_hangs_ends_within_its_deadline` |
| B7 P2 | UDP heredado en modo de prueba | Corregido. Sin cifrado ni autenticación: descartado (voto #29 A, apagado por defecto) | `test_mode_does_not_inherit_the_udp_destination`, `an_oversized_udp_payload_is_counted_and_not_sent` |

## Notas para quien revise

- `seq_end:null` al inicio de la ranura amplía la decisión 2: sin él, una cabeza nueva cortada sobre una ranura antigua
  sin `seq_end` podía leerse como dato. JSON se queda con el último duplicado; los lectores quitan la clave.
- Dos cotas de secuencia: válida `< 2^53`, reanudable `< 2^52`.
- La unidad ya no se comprueba dentro del `close_check` de Cargo: la cubre la prueba Python.
- Una parada colgada termina por SIGALRM (salida no limpia).
- Rojo en la base: las pruebas nuevas usan la interfaz nueva y no compilan contra `b726db03`. El rojo sobre la base son
  las salidas de las sondas en los dos dictámenes; el control negativo de cada guarda son los mutantes.

## Criterio de cierre

```
$ CARGO_BUILD_JOBS=4 python3 $HEAVY_JOB cargo test --locked --bin captura-observacion --test captura_observacion
running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s


running 51 tests
test a_failed_fdatasync_is_recorded_and_the_last_one_covers_the_stop_event ... ok
test a_hung_fdatasync_is_noted_once_while_sampling_continues ... ok
test a_meminfo_line_without_unit_or_newline_is_unreadable ... ok
test a_mix_of_two_writes_is_never_read_as_data ... ok
test a_hung_sensor_ages_into_absent_while_ring_stamp_and_stop_go_on ... ok
test a_short_write_invalidates_its_slot_at_once ... ok
test a_slot_repeats_its_sequence_in_its_last_bytes_and_readers_hide_it ... ok
test a_second_instance_on_the_same_ring_leaves_without_touching_it ... ok
test a_truncated_or_foreign_ring_is_renamed_and_never_overwritten ... ok
test a_zone_that_appears_later_enters_the_inventory_and_the_samples ... ok
test an_impossible_sequence_is_an_unreadable_slot_and_never_stops_the_start ... ok
test an_interrupted_creation_never_replaces_the_previous_ring ... ok
test a_stop_that_hangs_ends_within_its_deadline ... ok
test an_oversized_udp_payload_is_counted_and_not_sent ... ok
test an_oversized_sample_is_trimmed_and_declared_and_missing_sources_are_named ... ok
test binary_calls_fdatasync_and_republishes_the_stamp_every_second ... ok
test default_paths_and_cadences_are_the_ones_consumers_expect ... ok
test derived_timestamp_overflow_is_rejected_before_evidence_creation ... ok
test daemon_ring_and_state_are_read_by_the_unchanged_python_readers ... ok
test existing_destination_is_preserved_and_refused ... ok
test fifo_fixture_source_is_rejected_without_waiting_for_a_writer ... ok
test full_disk_at_creation_exits_with_an_error_and_a_later_start_recovers ... ok
test help_and_unknown_arguments_leave_without_starting_the_daemon ... ok
test malformed_nonfinite_and_unbounded_arguments_are_rejected_before_opening_output ... ok
test marked_fixture_rejects_external_marker_symlink ... ok
test marked_fixture_rejects_external_psi_symlink ... ok
test missing_fixture_is_rejected_without_falling_back_to_live_proc ... ok
test missing_peak_rss_is_an_instrument_failure_not_zero ... ok
test mlockall_is_only_for_root_and_its_failure_is_reported ... ok
test no_output_is_written_through_a_link ... ok
test nonfinite_psi_is_declared_and_other_sources_survive ... ok
test output_open_failure_returns_partial_sample_and_declares_could_not_run ... ok
test oversized_source_is_declared_while_other_sources_survive ... ok
test real_host_sources_are_readable_through_the_confined_open ... ignored, reads the real /proc and /sys
test real_read_only_descriptor_write_failure_preserves_partial_record ... ok
test rejected_thermal_zone_is_reported_alongside_valid_zone ... ok
test restart_after_a_wrap_keeps_the_slot_of_each_sequence ... ok
test restart_continues_a_python_ring_counts_the_torn_slot_and_python_can_take_it_back ... ok
test ring_matches_authentic_python_reader_and_retains_every_sequence ... ok
test scratch_override_escape_is_rejected_before_ring_creation ... ok
test disk_filling_while_running_keeps_the_old_snapshot_and_counts_every_failure ... ok
test snapshot_is_replaced_by_rename_and_never_rewritten_in_place ... ok
test stale_source_is_declared_in_observe_mode_while_other_fields_survive ... ok
test test_mode_does_not_inherit_the_udp_destination ... ok
test test_root_needs_the_fixture_marker_and_a_place_under_scratch ... ok
test snapshot_and_records_equal_the_python_daemon_on_the_same_inputs ... ok
test the_daemon_reads_only_regular_files_inside_the_fixture ... ok
test thermal_root_symlink_is_rejected_before_enumeration ... ok
test the_last_snapshot_keeps_the_time_of_its_sample ... ok
test unreadable_psi_is_reported_and_other_fields_survive ... ok
test udp_sends_each_sample_compressed_and_a_bad_destination_does_not_stop_sampling ... ok

test result: ok. 50 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 23.42s

cargo rc=0
```

```
$ /usr/bin/python3 -m pytest -q -p no:cacheprovider tests/test_ultimo_aliento.py tests/test_sin_datos_privados.py
...............................                                          [100%]
31 passed in 5.61s
rc=0
$ git diff --check 80c7c3fb...HEAD
rc=0
```

## Otras comprobaciones

```
cargo test --release (mismo criterio): 50 passed; 0 failed; 1 ignored
cargo test --release real_host -- --ignored --nocapture (sin privilegios, sólo lectura):
  absent={"hwmon":"sin power/in/curr*_input en /sys/class/hwmon"} zones=7 age=0.242; 1 passed
leer_anillo del candidato sobre el anillo vivo: registros 4092 ilegibles 0
pytest tests/test_reboot_verdict.py tests/test_observadores_e2e.py: 74 passed, 3 deselected
cargo clippy (bin y prueba): 0 avisos
systemd-analyze verify sobre copia de la unidad con ExecStart=/bin/true: rc=0
relevo Python -> Rust en fixture: capture gap: 0.24 s; fresco True; ilegibles 0
```

## Memoria y CPU (guion en measure-rss.sh.txt; sin root ni mlockall; release, 20 s)

```
python run=1 VmRSS_kB=15744 VmHWM_kB=19684 threads=2 cpu_s=0.05 records=90
rust run=1 VmRSS_kB=2544 VmHWM_kB=2544 threads=3 cpu_s=0.06 records=90
python run=2 VmRSS_kB=15736 VmHWM_kB=19688 threads=2 cpu_s=0.07 records=90
rust run=2 VmRSS_kB=2524 VmHWM_kB=2524 threads=3 cpu_s=0.06 records=90
python run=3 VmRSS_kB=15740 VmHWM_kB=19548 threads=2 cpu_s=0.06 records=90
rust run=3 VmRSS_kB=2536 VmHWM_kB=2536 threads=3 cpu_s=0.06 records=91
```

0,3 % de un núcleo sobre el árbol sintético, frente a `CPUQuota=5%`.

## Consumidor externo del sello escrito por Rust (sólo lectura; guion en external-consumer.sh.txt)

```
$ bash external-consumer.sh.txt <consumidor> estado.json
memoria_gb 57.33 | fuente blackbox: True
termica_63C ''
termica_95C thermal_zone0 a 95.0°C, sobre el umbral de 79.8°C ([externo], fuente: blackbox $HOME
```

## Controles negativos (un mutante cada vez sobre el worktree limpio)

```
$ HEAVY_JOB=<delfos>/tools/heavy_job.py python3 -I mutants.py.txt "$PWD"; echo rc=$?
sequence not resumed on restart: caught by restart_continues_a_python_ring_counts_the_torn_slot_and_python_can_take_it_back,restart_after_a_wrap_keeps_the_slot_of_each_sequence (rc=101)
sequence reused after failed write: caught by disk_filling_while_running_keeps_the_old_snapshot_and_counts_every_failure (rc=101)
torn slots not counted: caught by restart_continues_a_python_ring_counts_the_torn_slot_and_python_can_take_it_back (rc=101)
slot head without seq_end null: caught by a_slot_repeats_its_sequence_in_its_last_bytes_and_readers_hide_it (rc=101)
restart ignores seq_end: caught by a_mix_of_two_writes_is_never_read_as_data (rc=101)
restart ignores the position: caught by an_impossible_sequence_is_an_unreadable_slot_and_never_stops_the_start (rc=101)
restart ignores the limit: caught by an_impossible_sequence_is_an_unreadable_slot_and_never_stops_the_start (rc=101)
reader ignores seq_end: caught by a_mix_of_two_writes_is_never_read_as_data (rc=101)
reader ignores the position: caught by an_impossible_sequence_is_an_unreadable_slot_and_never_stops_the_start (rc=101)
short write not invalidated: caught by a_short_write_invalidates_its_slot_at_once (rc=101)
ring built in place: caught by an_interrupted_creation_never_replaces_the_previous_ring (rc=101)
blank file rotated into .previo: caught by an_interrupted_creation_never_replaces_the_previous_ring (rc=101)
invalid ring deleted, not renamed: caught by a_truncated_or_foreign_ring_is_renamed_and_never_overwritten (rc=101)
no flock: caught by a_second_instance_on_the_same_ring_leaves_without_touching_it (rc=101)
outputs follow links: caught by no_output_is_written_through_a_link (rc=101)
output need not be regular: caught by no_output_is_written_through_a_link (rc=101)
linked output directory accepted: caught by no_output_is_written_through_a_link (rc=101)
snapshot temporary follows a link: caught by no_output_is_written_through_a_link (rc=101)
unconfined source reads: caught by the_daemon_reads_only_regular_files_inside_the_fixture (rc=101)
unconfined enumeration: caught by the_daemon_reads_only_regular_files_inside_the_fixture (rc=101)
meminfo unit not required: caught by a_meminfo_line_without_unit_or_newline_is_unreadable (rc=101)
meminfo truncated line accepted: caught by a_meminfo_line_without_unit_or_newline_is_unreadable (rc=101)
stale sensors never absent: caught by a_hung_sensor_ages_into_absent_while_ring_stamp_and_stop_go_on (rc=101)
stamp is publication time: caught by the_last_snapshot_keeps_the_time_of_its_sample (rc=101)
no total stop deadline: caught by a_stop_that_hangs_ends_within_its_deadline (rc=101)
test mode inherits UDP: caught by test_mode_does_not_inherit_the_udp_destination (rc=101)
production ignores the UDP variable: caught by test_mode_does_not_inherit_the_udp_destination (rc=101)
fixture marker not required: caught by test_root_needs_the_fixture_marker_and_a_place_under_scratch (rc=101)
test root may leave scratch: caught by test_root_needs_the_fixture_marker_and_a_place_under_scratch (rc=101)
default state path moved: caught by default_paths_and_cadences_are_the_ones_consumers_expect (rc=101)
trim order changed: caught by an_oversized_sample_is_trimmed_and_declared_and_missing_sources_are_named (rc=101)
temperature scale: caught by daemon_ring_and_state_are_read_by_the_unchanged_python_readers (rc=101)
snapshot written in place: caught by snapshot_is_replaced_by_rename_and_never_rewritten_in_place (rc=101)
temporary left behind: caught by disk_filling_while_running_keeps_the_old_snapshot_and_counts_every_failure (rc=101)
binary does not sync: caught by binary_calls_fdatasync_and_republishes_the_stamp_every_second (rc=101)
sync every 5 s: caught by binary_calls_fdatasync_and_republishes_the_stamp_every_second (rc=101)
stamp every 3 s: caught by binary_calls_fdatasync_and_republishes_the_stamp_every_second (rc=101)
hung sync never noted: caught by a_hung_fdatasync_is_noted_once_while_sampling_continues (rc=101)
hung sync noted every tick: caught by a_hung_fdatasync_is_noted_once_while_sampling_continues (rc=101)
sync error swallowed: caught by a_failed_fdatasync_is_recorded_and_the_last_one_covers_the_stop_event (rc=101)
no final sync: caught by a_failed_fdatasync_is_recorded_and_the_last_one_covers_the_stop_event (rc=101)
no stop event: caught by daemon_ring_and_state_are_read_by_the_unchanged_python_readers (rc=101)
SIGINT not handled: caught by restart_continues_a_python_ring_counts_the_torn_slot_and_python_can_take_it_back (rc=101)
inventory never refreshed: caught by a_zone_that_appears_later_enters_the_inventory_and_the_samples (rc=101)
hwmon device/ ignored: caught by daemon_ring_and_state_are_read_by_the_unchanged_python_readers (rc=101)
entries not in numeric order: caught by daemon_ring_and_state_are_read_by_the_unchanged_python_readers (rc=101)
snapshot loses the trips: caught by daemon_ring_and_state_are_read_by_the_unchanged_python_readers (rc=101)
missing sources not declared: caught by an_oversized_sample_is_trimmed_and_declared_and_missing_sources_are_named (rc=101)
root check dropped in mlockall: caught by mlockall_is_only_for_root_and_its_failure_is_reported (rc=101)
udp sent uncompressed: caught by udp_sends_each_sample_compressed_and_a_bad_destination_does_not_stop_sampling (rc=101)
--help ignored: caught by help_and_unknown_arguments_leave_without_starting_the_daemon (rc=101)
unknown argument accepted: caught by help_and_unknown_arguments_leave_without_starting_the_daemon (rc=101)
mutants=52 not_caught=0
rc=0
```

## Sin comprobar

Ver `## Sin comprobar` de la ficha: activación con `sudo`, `mlockall` real, aislamiento de la unidad, corte eléctrico,
`ENOSPC` real, hilo en estado D y testigo UDP físico.
