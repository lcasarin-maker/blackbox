# Paridad de `bin/bb-usable` con `rust/usable/`

Base `80c7c3fb`. Las pruebas viven en `tests/usable_paridad.rs`. «Oráculo» significa que la prueba ejecuta el módulo
Python real sobre las mismas entradas sintéticas y compara el resultado.

Abreviaturas: **LAZO** = `close_check_runs_subject_and_negative_in_private_bwrap` (11 escenarios y la transición
confinada; compara en orden cada `notify`, línea de journal, vuelta de escalón, origen, mapa y paso confinado contra
el `main()` de Python). **ESC** = `ladder_events_match_python_daemon_including_origin_map_and_group_kill`.

| # | Conducta | Ahora | Prueba |
|---|---|---|---|
| 1 | `--help`, `-h` y argumento desconocido | sale 0 o 2 sin notificar ni escribir | `help_and_unknown_arguments_exit_without_starting_the_daemon` |
| 2 | `--self-check` (nuevo) | 0 con PSI legible y socket alcanzable; 1 si no; no envía | `self_check_passes_only_with_readable_psi_and_a_reachable_socket` |
| 3 | Arranque: `READY=1`, sonda, `WATCHDOG=1`, lista protegida | igual que Python | `startup_announces_ready_then_pets_and_names_its_protected_list`, LAZO |
| 4 | `NOTIFY_SOCKET` ausente, vacío, ruta, abstracto, inalcanzable | ausente o vacío no envía; inalcanzable sale 1 | `notify_reaches_path_and_abstract_sockets_and_no_socket_is_silent`, `a_notify_socket_that_cannot_be_reached_exits_with_error` |
| 5 | Intervalo de 30 s y primera vuelta completa del binario | acaricia una vez pasados 30 s | `the_binary_pets_after_its_first_interval` |
| 6 | Sonda de 64 MiB; asignación imposible | sale 1 | `psi_probe_and_latency_probes` |
| 7 | Sonda fuera de 300 s o colgada | no acaricia; sin latido lateral | LAZO, `a_hung_or_late_probe_gets_no_pet` |
| 8 | PSI del sistema ausente o ilegible | `None`, nunca 0 | `psi_probe_and_latency_probes`, LAZO (`ilegible_*`) |
| 9 | Racha, corte a las 10 sondas y dos bajas para cortarla | igual | LAZO, `streak_hysteresis_requires_two_consecutive_lows` |
| 10 | Colapso: sin caricia y línea `[bb-usable] COLAPSO:` | línea idéntica en los tres modos | LAZO |
| 11 | Auxiliar bloqueado para siempre | el latido sigue; se anuncia; sin registro confirmado no hay caricia de atasco | `a_blocked_auxiliary_is_announced_and_leaves_the_heartbeat_intact` |
| 12 | Vuelta del latido dentro del watchdog | 336 s < 360 s | `the_heartbeat_budget_fits_inside_the_watchdog` |
| 13 | Latencia X: línea, sin `DISPLAY`, plazo (máx. 5 s), rechazo; no decide | línea idéntica, escrita por el auxiliar | `psi_probe_and_latency_probes`, `the_binary_pets_after_its_first_interval` |
| 14 | Interruptor `atasco_confinado` en sus seis estados; fallo al registrar | igual (oráculo); retiene | `confinement_switch_and_records_match_python_daemon` |
| 15 | PSI de slices: ausente, ilegible, cero | estricta; sólo ausencia acreditada o valor válido | `slice_pressure_keeps_absent_unreadable_and_zero_apart` |
| 16 | Tope de 40 sondas confinadas y contador | igual | LAZO (transición) |
| 17 | Escalón: 60 s, 90 %, enfriamiento de 300 s, mayor RSS | `escalon/<día>.jsonl` igual salvo `ts` (oráculo) | ESC, `ladder_selects_the_largest_unprotected_process_and_honours_the_cooldown` |
| 18 | Protegidos: PID 1, propio, root en cualquier UID, `comm`, fuera de `app.slice` | la lista incorporada rige siempre | `ladder_selects_...`, `the_checkout_list_can_only_add_protection` |
| 19 | Inventario o grupo incompleto | candidatos: no mata; grupo: sólo el objetivo | `an_incomplete_inventory_or_group_signals_nobody_it_did_not_verify` |
| 20 | Elegibilidad entre el inventario y la señal | pidfd y revalidación; miembro a miembro | `eligibility_is_checked_again_after_the_process_is_pinned`, ESC |
| 21 | `SIGKILL` real por pidfd | mata a su propio `sleep` | `the_signal_reaches_exactly_the_pinned_process` |
| 22 | Fallo o pánico en el escalón; fallo al escribir el origen | no actúa, conserva el enfriamiento | `ladder_panic_never_reaches_the_loop_and_keeps_the_cooldown`, `ladder_does_not_act_when_the_origin_cannot_be_written` |
| 23 | Origen al matar y una vez al declarar colapso | presente; fallos `NOT_COLLECTED` | ESC, `collapse_origin_is_recorded_once_and_every_failure_says_not_collected`, `the_real_origin_tool_accepts_the_daemon_command_line` |
| 24 | Hijo de origen: plazo total, tope, grupo, esquema, entorno | acotado y validado | `the_origin_child_cannot_outlive_its_deadline_or_overrun_its_output` |
| 25 | Mapa al matar y al declarar colapso (una vez por racha, 1 s) | igual (oráculo) | ESC, `collapse_map_is_published_once_per_streak_and_matches_python`, `a_map_that_never_returns_is_abandoned_and_not_stacked` |
| 26 | Patrones de clase del mapa | `fnmatch`, como Python | `map_classes_match_with_the_globs_python_uses` |
| 27 | Enlaces, FIFO y archivos no regulares | se rechazan sin bloquear | `reads_and_appends_refuse_links_and_fifos_without_blocking` |
| 28 | Identidad con la que se escribe y se lanzan hijos | dueño de los datos, o nada | `a_root_daemon_takes_the_data_owners_identity_or_none`, `a_root_owned_data_directory_runs_nothing_from_the_checkout` |
| 29 | Pánico en el lazo | el proceso termina | `a_panic_in_the_loop_ends_the_daemon` |
| 30 | Contrato de la unidad | `ExecCondition`, `ExecStart` instalado, reinicio conservado | `unit_runs_the_binary_and_keeps_the_reboot_contract` |

## Qué hace systemd en cada caso

`Type=notify`, `WatchdogSec=360`, `FailureAction=reboot-immediate`, `Restart=no`.

### Antes de arrancar: `ExecCondition`, medido

Unidades transitorias de usuario `bb-test-usable-*` (systemd 255), inertes, sin `FailureAction`; `ExecStart=echo
started` y `ExecCondition` con la línea de la unidad (plazo de 3 s en vez de 30):

| Condición | Resultado |
|---|---|
| binario real, PSI legible | corre (`started`) |
| binario real, PSI ausente | omitida: `Skipped due to 'exec-condition'` |
| binario inexistente | omitida |
| ELF roto | omitida |
| muere por `SIGSEGV` | omitida |
| sale 255 | omitida |
| no termina | omitida |

Sin el envoltorio, medido antes: 1 a 254 y los ejecutables que no se pueden lanzar omiten; **255, muerte por señal y
plazo agotado dejan la unidad fallida**. Bajo `Type=notify` la condición no recibe `NOTIFY_SOCKET`.

### Después de arrancar: lectura de la unidad, sin ejercitar

| Caso | systemd |
|---|---|
| Salida por error (`sd_notify` falla, no se puede asignar la sonda) o pánico en el lazo | unidad fallida: reinicia |
| Auxiliar colgado, en pánico o sin arrancar; `sd_notify` que vence su plazo | nada; en el segundo caso se omite esa caricia |
| Sonda o lectura de PSI colgada | vence el watchdog: reinicia |
| Arranque que no llega a `READY` | vence el plazo de arranque: reinicia |
| `systemctl stop` | parada limpia: no reinicia |
| `--help` en `ExecStart` | inactiva sin reinicio: sin vigilancia (la unidad no lleva argumentos) |
| Binario ausente o sin permiso, o `--self-check` que no pasa | omitida: sin vigilancia; `bb status` da FALTA |
