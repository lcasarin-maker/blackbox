# Ronda 2: respuesta a los dictámenes A y B sobre `13f235ec`

Rojo de base: las sondas de ambos dictámenes, ejecutadas por los revisores contra `13f235ec` (salidas literales en cada
dictamen). Verde: `cargo test --locked --bin bb-ops` (`test.txt`). Control causal: `mutants.txt`, 70 mutantes, ninguno
sobrevive; incluye los dos supervivientes de B (`comun: grupo muere siempre` y `distros: curl redirige`).

Los nombres de prueba son de `rust/ops/<módulo>.rs`; los de huella, de `huella_tests.rs`.

## P1

| Hallazgo | Corrección | Prueba |
| --- | --- | --- |
| A1, B2: reloj acepta salida parcial, truncada o con código incompatible | Salida entera, evidencia por estado y par estado/código; truncamiento es error; el perdón por GPU ocupada sólo tras un rc 2 válido | `reloj::probe_rejects_anything_but_a_whole_verdict_with_its_evidence_and_code` |
| A2: la fila de reloj se expone al plazo de la unidad; aviso sin límite ni registro | Fila, después aviso (10 s, fallo en fila propia), después episodios; telemetría con tope | `reloj::boot_records_by_switch_and_alerts_only_when_stuck`, `reloj::episodes_are_kept_once_and_survive_rotation`, `common::a_notification_is_bounded_and_its_failure_is_returned` |
| A3: documento parcial sustituye al último válido | Campos comunes a los dos productores exigidos y opcionales con tipo, antes de publicar | `estado_externo::only_a_complete_valid_document_replaces_the_previous_one`, `::both_producer_shapes_pass_and_any_common_field_missing_keeps_the_previous_file`, `::fields_of_one_producer_are_optional_but_typed` |
| B1: el remitente gobierna la vigencia y `vigente` | Intervalo local 1 a 120 s; `vigente` calculado aquí | `estado_externo::freshness_is_computed_here_and_never_copied`, `::the_remote_interval_and_types_are_bounded` |
| A4: estado ilegible se trata como primera lectura y se sobrescribe; se pierde la línea base | Error sin tocar el archivo; `ultima_valida` en huella, marca conservada en distros | `huella::step_records_first_and_changes_only_and_off_touches_nothing`, `::the_last_read_value_survives_a_failed_reading`, `distros::an_unusable_state_is_an_error_and_stays_as_it_was` |
| A5: `listo` y `disponible` sin evidencia; APT parcial, byte de Secure Boot, módulo no regular | Evidencia positiva exigida en cada caso | `huella::gsp_verdict_has_three_states`, `::ready_to_reboot_blocks_on_initrd_modules_dpkg_and_follows_grub`, `::hardware_trees_keep_the_python_shapes` |
| B3: hostname y UUID en huella y registro | Claves permitidas de `dgx-release`, términos del journal, sin `usuario@equipo` del controlador; se depura el estado anterior | `huella::every_probe_reports_without_inventing_and_serial_never_enters`, `::gsp_verdict_has_three_states`, `::free_text_from_an_earlier_pass_never_reaches_the_log` |
| Hallado al verificar en el host (no venía en los dictámenes): `driver_nvidia` lleva `usuario@equipo` | Igual que la fila anterior | las mismas |
| A6: respuesta de Git incompleta, lista vacía, duplicada o mal formada | Sólo `SHA<TAB>HEAD`; lista entera validada antes de leer | `distros::marks_come_only_from_valid_answers`, `::the_whole_list_is_checked_before_the_first_reading` |
| B4: dos pasadas pierden una marca; hallazgo no exclusivo | Candado de lectura a publicación; creación exclusiva | `distros::one_pass_at_a_time`, `common::writes_keep_permissions_never_follow_and_clean_only_their_own` |
| A7: el reemplazo amplía permisos | Conserva el modo existente | `common::writes_keep_...`, `distros::an_unusable_state_...`, `estado_externo::only_a_complete_...` |
| A8: activación y vuelta atrás siguen tras un fallo | Receta reescrita en la ficha: respaldo por intento, comprobado, corte al primer error | Sin prueba: no se ejecutó (requiere permiso de activación) |

## P2 y P3 corregidos

| Hallazgo | Corrección | Prueba |
| --- | --- | --- |
| B: stdin bloquea antes del plazo | Escritura en otro hilo | `common::the_deadline_covers_a_child_that_never_reads_stdin` |
| B: descendientes sobreviven a un hijo que acaba bien | El grupo muere siempre | `common::nothing_of_the_process_group_outlives_the_call` |
| B: append sigue el enlace; se borra un temporal ajeno | `O_NOFOLLOW`; sólo se limpia el propio | `common::writes_keep_...` |
| B: redirecciones de curl (y de Git) | Ninguna; curl con `--disable` | `distros::the_real_commands_follow_no_redirect` |
| B: destino relativo leído como remoto por `scp` | Destino absoluto y `--` | `estado_externo::hostile_configuration_never_reaches_scp` |
| A: `ruta_estado` de tipo equivocado cae en `ruta` | Se rechaza, como Python | la misma |
| B: las lecturas suman más que el plazo de la unidad | Presupuesto de 240 s; lo demás `no_recogidas` | `distros::readings_fit_the_budget_and_the_rest_is_recorded_as_missed` |
| B: historial de reloj sin tope | Telemetría: últimos 512 MiB, líneas de 64 KiB | `reloj::episodes_are_kept_once_and_survive_rotation` |
| A: error de telemetría sin diagnóstico | Se informa; ausente sigue siendo normal | por inspección |
| A, B: diagnósticos nuevos en español; sufijo aleatorio | En inglés; sufijo retirado | por inspección |
| A: build sin `heavy_job`; tabla sin rc 2 ni GPU ocupada | Ficha corregida | no aplica |
| A: `--help` global | Aceptado y declarado (decisión 8) | `tests::help_and_unknown_arguments_start_nothing` |

## Descartados

| Hallazgo | Motivo |
| --- | --- |
| A: orden fijo de banderas de `estado-externo` y forma `--x=y` | El único consumidor es la unidad, que usa el orden aceptado; declarado |
| A: intervalo numérico en cadena | Ahora se rechaza por tipo (decisión 3); los dos productores mandan número |
| A: detalle distinto en diagnósticos de `scp` y publicación | Nadie los analiza |
| A: huella registra antes de publicar | Deliberado: si falla el registro, la siguiente pasada aún ve la diferencia |
| A: opciones de módulo tras puntuación; segundo `Linux ` en GRUB | La sintaxis de `modprobe.d` y cmdline separa por espacios; `GRUB_DEFAULT` nombra una sola entrada |
| A: decodificación con reemplazo y tope de 32 MiB | El tope ahora es error; un byte inválido no inventa un veredicto |
| A: interruptor y `boot_id` se leen antes de medir | Ventana de unos 15 s tras el arranque; el efecto es una fila con el modo anterior |
| A: marcas de tiempo de telemetría sin validar | Python las copia igual; sólo se guardan como texto en el episodio |
| A: ruta relativa de la lista de distros | La unidad fija `WorkingDirectory`; el error lo dice |
| A: `posts_count` como `u64`, dígitos ASCII | Un valor fuera de eso no es una lectura válida |
| A: el evento dice `cambio` aunque no se publicó | rc 1, diagnóstico, y la marca anterior hace que se repita |
| A: recorrido de telemetría repetido | Ya ocurre después de la fila y el aviso; sigue cubriendo el caso sano |
| A, B: formato del `ts` e identificador `registra_switch` | El `ts` no lo analiza nadie y queda declarado; el nombre es anterior a esta ficha |
| B: stderr del reloj sin tope; descendiente en otra sesión | Lo recibe el journal, que rota; el cgroup de la unidad recoge al descendiente |
| B: `.jsonl` sin rotación, marcas retiradas, JSON con sangría sobre 1 MiB | Crecen una fila por pasada o cambio; la descarga sigue acotada a 1 MiB |

## Pendiente

- `straylight-nixos` responde "Repository not found" (también con redirecciones). Queda en `no_recogidas`;
  `data/distros_alternas.json` está fuera de OWNS.
- `bb huella` en Python aún escribe `usuario@equipo` y las líneas del journal; fuera de OWNS.
