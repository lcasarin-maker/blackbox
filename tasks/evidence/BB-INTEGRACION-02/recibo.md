# Integración 3: recibo

La actualización de la unidad y su nueva validación figuran al final; esta primera sección conserva los resultados históricos.

Candidato probado: `084c9d7a8d7655d93fa93cd332c42fae358887e9`. Base de comparación: `80c7c3fbfb6b3df92f58632ca36f8541425b138f`. El árbol del candidato estaba limpio al iniciar las pruebas. Resultado: **no cumple el criterio de cero fallos nuevos**. Se conservan los logs completos de la ejecución fuera del repositorio; en este recibo se omiten las rutas personales.

## Aislamiento y cobertura

Las cuatro particiones y Rust se ejecutaron con `heavy_job.py`, `HEAVY_JOB_MAX_LINES=0` y `bwrap --unshare-all`, con repositorio y Git en solo lectura, `/run`, `/sys`, `/tmp` y `/home` vacíos, bus inexistente, y HOME, XDG, datos y temporales separados. `bwrap --clearenv` limita el entorno a las variables explícitas de la orden. Antes del primer caso, en el mismo aislamiento:

```text
$ systemctl --user show
Failed to connect to bus: No such file or directory
systemctl --user show rc=1
$ systemctl show
System has not been booted with systemd as init system (PID 1). Can't operate.
Failed to connect to bus: Host is down
systemctl show rc=1
```

La decisión de coordinación conservó sin sustitutos el PATH dentro de esas particiones para mantener la comparación con la base. Fuera de ese aislamiento se antepusieron sustitutos de `systemctl`, `systemd-run`, `systemd-analyze`, `journalctl`, `notify-send` y `sudo`; los ensayos crean y verifican además sus propios sustitutos por caso. Paridad y los tres ensayos se ejecutaron en paralelo con entornos vaciados; el ensayo térmico compiló el binario del candidato en un destino temporal. El ensayo de guardias usó una copia temporal de sus dos guiones.

Reconciliación de las listas con los archivos `tests/test_*.py` del candidato:

```text
partition sizes: 51 50 50 50
expected: 201 listed: 201 unique: 201 missing: 0 extra: 0 duplicates: 0
```

## Órdenes y resultados

Se repitieron los dos guiones de la ejecución anterior sustituyendo la carpeta de salida. Sus órdenes internas fueron, en cada partición, `/usr/bin/python3 -m pytest -q -p no:cacheprovider --basetemp /scratch/tmp/pytest` con su lista de archivos, y para Rust `cargo test --locked --no-fail-fast`. Los trabajos pasaron por `heavy_job.py`; paridad usó `cargo test --locked --test usable_paridad --no-run` y luego el binario con `--exact`, `--nocapture` y `--test-threads=1` para cada nombre. El regulador informó:

```text
heavy_job: systemd_bus_unavailable; running directly with nice -n 19 (threads<=4)
```

Salidas finales literales de Python:

```text
p0 rc=1: 8 failed, 1088 passed, 6 skipped in 77.04s (0:01:17)
p1 rc=1: 4 failed, 1022 passed, 9 skipped, 3 deselected in 25.04s
p2 rc=1: 14 failed, 1200 passed, 1 skipped, 6 xfailed in 149.80s (0:02:29)
p3 rc=1: 5 failed, 1156 passed, 4 skipped in 56.73s
```

En conjunto: 4466 aprobadas, 31 fallidas, 20 omitidas, 3 deseleccionadas y 6 xfailed. Salidas literales de Rust, incluidas dos ejecuciones internas que vuelven a correr una prueba:

```text
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 48 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.51s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 110 filtered out; finished in 0.02s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 110 filtered out; finished in 0.04s
test result: ok. 111 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.63s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 50 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 8.03s
test result: ok. 34 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.12s
test result: ok. 41 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 32.10s
```

Rust terminó con `rc=0`: 298 pruebas principales aprobadas, dos ignoradas y dos ejecuciones internas aprobadas. Paridad terminó con `rc=0`; sus 23 resultados individuales son:

```text
close_check_runs_subject_and_negative_in_private_bwrap 0
ladder_events_match_python_daemon_including_origin_map_and_group_kill 0
ladder_panic_never_reaches_the_loop_and_keeps_the_cooldown 0
ladder_does_not_act_when_the_origin_cannot_be_written 0
the_signal_reaches_exactly_the_pinned_process 0
confinement_switch_and_records_match_python_daemon 0
collapse_origin_is_recorded_once_and_every_failure_says_not_collected 0
the_origin_child_cannot_outlive_its_deadline_or_overrun_its_output 0
the_real_origin_tool_accepts_the_daemon_command_line 0
collapse_map_is_published_once_per_streak_and_matches_python 0
a_root_daemon_takes_the_data_owners_identity_or_none 0
a_root_owned_data_directory_runs_nothing_from_the_checkout 0
psi_probe_and_latency_probes 0
a_blocked_auxiliary_is_announced_and_leaves_the_heartbeat_intact 0
help_and_unknown_arguments_exit_without_starting_the_daemon 0
self_check_passes_only_with_readable_psi_and_a_reachable_socket 0
startup_announces_ready_then_pets_and_names_its_protected_list 0
a_notify_socket_that_cannot_be_reached_exits_with_error 0
the_binary_pets_after_its_first_interval 0
ready_retries_a_full_notification_queue 0
recovered_or_unreadable_pressure_does_not_consume_cooldown_or_signal 0
old_psi_read_before_slow_probe_cannot_start_ladder 0
ready_survives_a_full_queue_beyond_twenty_seconds 0
```

Órdenes de ensayos y salidas finales literales:

```text
$ /usr/bin/python3 -B tasks/evidence/FEATURE-RUST-BB-USABLE-CORTE-01/test_activate.py
PASS: isolation verified, activation, 66 command failures, 21 scenarios, ETXTBSY install/restore, write failures, 4 restore corruption checks, 18 signal-in-window cases, 3 repeated-signal rollback cases, 26 rollback failures, 10 recovery cases, 3 mutations
rc=0

$ /usr/bin/python3 -B tasks/evidence/DEBT-ACCION-TERMICA-SIN-EJECUTOR-01/test_activation.py
Ran 32 tests in 64.745s
OK
rc=0

$ bash tasks/evidence/FEATURE-GUARDIAS-RUST-ACTIVACION-01/rollback-check.sh
154 cases, 0 failed
activation and rollback cases passed
rc=0

$ /usr/bin/python3 -m pytest -q -p no:cacheprovider tests/test_sin_datos_privados.py
6 passed in 3.23s
rc=0

$ git diff --check 80c7c3fb...HEAD
rc=0, sin salida
```

## Comparación con la base

De los 31 nombres fallidos, 29 aparecen en la lista de 35 de la base y dos no aparecen. Ambos se repitieron individualmente en una copia desprendida de la base con `heavy_job.py` y el mismo aislamiento de `bwrap`:

```text
$ /usr/bin/python3 -m pytest -q -p no:cacheprovider --basetemp /scratch/tmp/pytest tests/test_cobertura_efectos_b.py::test_aviso_bucle_notifica_el_cambio_y_congela_en_cada_vuelta_caliente
1 passed in 0.05s
rc=0
$ /usr/bin/python3 -m pytest -q -p no:cacheprovider --basetemp /scratch/tmp/pytest tests/test_inventario.py::test_las_unidades_gemelas_de_systemd_y_adopted_son_identicas
1 passed in 0.03s
rc=0
```

Fallos nuevos respecto de la lista, sin atribución causal por esta comparación:

```text
tests/test_cobertura_efectos_b.py::test_aviso_bucle_notifica_el_cambio_y_congela_en_cada_vuelta_caliente
tests/test_inventario.py::test_las_unidades_gemelas_de_systemd_y_adopted_son_identicas
```

El primero observó `pausas == [0.001, 10.0]` frente a `[10.0, 10.0]`; el segundo informó `['bb-watch-thermal.service']` en lugar de `[]` al comparar unidades. La ejecución individual en base no demuestra que el primero sea determinista ni identifica la causa.

Nombres en la lista de base y ausentes de los fallos del candidato, sin afirmar por ello que estén corregidos:

```text
tests/test_arbitro_prioridad_memoria.py::test_control_del_control_el_codigo_viejo_elige_la_unidad_equivocada
tests/test_cobertura_bash.py::test_control_negativo_la_llamada_DIRECTA_se_seguia_viendo
tests/test_cobertura_bash.py::test_control_negativo_suite_fallida_no_pasa_como_cobertura
tests/test_cobertura_bash.py::test_control_negativo_una_funcion_que_NADIE_llama_sale_SIN_cubrir
tests/test_cobertura_bash.py::test_una_funcion_llamada_desde_una_SUBSTITUCION_cuenta_como_cubierta
tests/test_mapa_memoria_al_actuar.py::test_f_control_del_control_el_codigo_viejo_no_deja_mapa
```

Los 31 nombres fallidos del candidato:

```text
tests/test_atom_gpu_telemetry_bb.py::test_correr_journalctl_devuelve_el_stdout_del_journal_de_verdad
tests/test_bb_bash.py::test_control_negativo_cap_deja_pasar_lo_que_cabe
tests/test_bb_bash.py::test_control_negativo_un_hueco_de_SEGUNDOS_no_levanta_el_aviso
tests/test_bb_bash.py::test_el_aviso_de_scope_captura_el_origen_del_sistema
tests/test_bb_bash.py::test_residuo_es_un_numero_y_CABE_en_la_maquina
tests/test_bb_bash.py::test_sigterm_DECLARA_la_ventana_que_el_anillo_cubre
tests/test_bb_bash.py::test_sigterm_distingue_armado_de_no_armado
tests/test_bb_root_manifest.py::test_el_comando_de_instalacion_instala_los_tres_con_sus_modos
tests/test_bb_root_manifest.py::test_sudoers_renderizado_pasa_visudo_y_el_control_negativo_falla
tests/test_cobertura_efectos_b.py::test_aviso_bucle_notifica_el_cambio_y_congela_en_cada_vuelta_caliente
tests/test_cobertura_piso.py::test_piso_de_cobertura_vuelve_a_100
tests/test_debt_registration_controls.py::test_debt_coverage_targets_bin_usable_01
tests/test_debt_registration_controls.py::test_debt_noqa_bb_usable_249
tests/test_debt_registration_controls.py::test_debt_skip_test_control_racha_118
tests/test_debt_registration_controls.py::test_debt_skip_test_control_racha_130
tests/test_debt_registration_controls.py::test_debt_skip_test_demonio_al_dia_52
tests/test_escalon_app_slice.py::test_control_real_elige_y_mata_al_acaparador_y_no_al_senuelo_protegido
tests/test_gateway_handoff.py::test_unit_parametrizada_y_sin_rutas_del_donante
tests/test_gateway_handoff.py::test_wrapper_requiere_configuracion_sin_tocar_admision
tests/test_inventario.py::test_las_unidades_gemelas_de_systemd_y_adopted_son_identicas
tests/test_io_delegado_al_usuario.py::test_control_negativo_el_instrumento_ve_io_donde_si_existe
tests/test_io_delegado_al_usuario.py::test_io_esta_delegado_al_manager_del_usuario
tests/test_memory_capture_and_cuda_integrity.py::test_live_profile_records_running_host_page_size
tests/test_observador_ping.py::test_script_nas_una_linea_por_segundo_ok_y_fail_con_rotacion
tests/test_portero_efectos.py::test_aplica_registra_el_arbol_no_observado_y_control_con_el_arbol_presente
tests/test_reclaim_app_slice.py::test_control_negativo_el_instrumento_lee_los_dos_contadores_vivos
tests/test_renderer_probe_sleep.py::test_renderer_probe_sin_sleeps_fijos
tests/test_ruff_gitleaks_controles_negativos.py::test_gitleaks_FALLA_sobre_una_clave_privada_pem
tests/test_ruff_gitleaks_controles_negativos.py::test_gitleaks_pasa_sobre_un_archivo_sin_secretos
tests/test_ruff_gitleaks_controles_negativos.py::test_ruff_FALLA_sobre_un_nombre_no_definido
tests/test_ruff_gitleaks_controles_negativos.py::test_ruff_pasa_sobre_codigo_limpio
```

## Omisiones y límites

Las pruebas dependientes de servicios y bus, journal, cgroups o sysfs reales, GPU/UVM, herramientas ausentes, corpus o evidencia inaccesible no acreditan esos comportamientos; sus fallos se cuentan como tales en pytest. Las causas de las 20 pruebas omitidas, 3 deseleccionadas y 6 xfailed no están individualizadas aquí. Rust ignoró `real_host_sources_are_readable_through_the_confined_open` e `isolated_worker`; este último se ejercitó como control de paridad. El `COULD_NOT_RUN` del modo `oracle-failure` corresponde al resultado esperado de un control negativo. La base histórica había terminado anticipadamente antes de la guarda de privacidad y se continuó aparte, por lo que la comparación por nombres con sus 35 fallos no demuestra igualdad completa de cobertura. No se activaron servicios ni se usó GPU. La activación y vuelta atrás reales permanecen sin comprobar.

## Actualización: copia adoptada y repetición de Python

La evidencia Rust y paridad corresponde al SHA `084c9d7a8d7655d93fa93cd332c42fae358887e9`. La repetición de las cuatro particiones corresponde al SHA `9c890d7621da02657e9edcbccb1b01599779fd84`, con árbol limpio. Entre ambos se actualizó `adopted/systemd-user/bb-watch-thermal.service` a la copia byte a byte de `systemd/bb-watch-thermal.service`; el coordinador indicó reutilizar Rust y paridad porque no dependen de esa copia. La comparación de archivos con `cmp -s` terminó con `rc=0`.

Se repitieron las cuatro particiones con `heavy_job.py`, `HEAVY_JOB_MAX_LINES=0` y la misma configuración `bwrap --unshare-all` de la sección anterior. Se verificó antes que ambos accesos al bus fallaban y que las listas cubrían cada archivo una sola vez:

```text
partition sizes: 51 50 50 50
expected: 201 listed: 201 unique: 201 missing: 0 extra: 0 duplicates: 0
Failed to connect to bus: No such file or directory
systemctl --user show rc=1
System has not been booted with systemd as init system (PID 1). Can't operate.
Failed to connect to bus: Host is down
systemctl show rc=1
```

Cada partición ejecutó `/usr/bin/python3 -m pytest -q -p no:cacheprovider --basetemp /scratch/tmp/pytest` con su lista de archivos. Salidas finales literales:

```text
p0 rc=1: 8 failed, 1088 passed, 6 skipped in 94.60s (0:01:34)
p1 rc=1: 3 failed, 1023 passed, 9 skipped, 3 deselected in 25.07s
p2 rc=1: 14 failed, 1200 passed, 1 skipped, 6 xfailed in 143.41s (0:02:23)
p3 rc=1: 4 failed, 1157 passed, 4 skipped in 56.21s
```

La suma es 4468 aprobadas, 29 fallidas, 20 omitidas, 3 deseleccionadas y 6 xfailed. Los 29 nombres fallidos aparecen en la lista histórica de 35 de la base `80c7c3fbfb6b3df92f58632ca36f8541425b138f`: cero nombres nuevos en esta ejecución, con las limitaciones de cobertura de esa lista señaladas antes. El fallo de unidades gemelas y el fallo de aviso no aparecen en esta ejecución de particiones.

La prueba `tests/test_cobertura_efectos_b.py::test_aviso_bucle_notifica_el_cambio_y_congela_en_cada_vuelta_caliente` se repitió individualmente cinco veces por SHA con `heavy_job.py` y el mismo aislamiento. Cada orden usó `/usr/bin/python3 -m pytest -q -p no:cacheprovider --basetemp /scratch/tmp/pytest` seguido del nombre completo anterior. Salidas finales literales:

```text
candidato 1 rc=0: 1 passed in 0.04s
candidato 2 rc=0: 1 passed in 0.04s
candidato 3 rc=1: 1 failed in 0.12s
candidato 4 rc=0: 1 passed in 0.04s
candidato 5 rc=0: 1 passed in 0.04s
base 1 rc=0: 1 passed in 0.05s
base 2 rc=0: 1 passed in 0.05s
base 3 rc=0: 1 passed in 0.05s
base 4 rc=0: 1 passed in 0.05s
base 5 rc=0: 1 passed in 0.05s
```

En la tercera repetición del candidato, pytest informó:

```text
assert pausas == [av.INTERVALO_S] * 2
E   assert [0.001, 0.002] == [10.0, 10.0]
E     At index 0 diff: 0.001 != 10.0
```

El fallo observado es intermitente en estas repeticiones del candidato; las cinco ejecuciones de base pasaron. La muestra no establece la causa ni demuestra que la base no pueda fallar. Los límites de las pruebas omitidas, las dependencias reales y la activación en vivo siguen siendo los indicados arriba.
