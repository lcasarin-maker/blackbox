---
id: FEATURE-RUST-TIMERS-LOTE-2-01
kind: task
domain: RUST
title: "Absorber huella, reloj, estado externo y monitor de distros en bb-ops, sin activarlos"
status: open
severity: P2
origin: decision
created: 2027-01-01
efecto: codigo
tipo_tarea: delicado
madurez: lista
depende_de: []
owns: ["rust/ops/**", "systemd/bb-huella.service", "systemd/bb-reloj-arranque.service", "systemd/bb-estado-externo.service", "systemd/bb-monitor-distros.service", "tasks/backlog/FEATURE-RUST-TIMERS-LOTE-2-01.md", "tasks/evidence/FEATURE-RUST-TIMERS-LOTE-2-01/**"]
close_check: {"cmd": "cargo test --locked --bin bb-ops", "expect": "exit_zero", "porque": "Exige las pruebas del reemplazo; la activación en vivo se acredita aparte."}
consulta_mapa: "no crea pieza nueva: amplía un binario existente de rust/ o sólo dictamina"
---

Luis pidió el 2027-01-01 atender las cuatro olas de paso a Rust. Esta ficha no activa nada en el host: instalar binarios,
cambiar unidades vivas y retirar Python requieren su propio paso con permiso y vuelta atrás.

## Qué sustituye y qué se descarta (declarado antes de escribir)

| Python (parte periódica) | Subcomando de `bb-ops` | Unidad |
| --- | --- | --- |
| `tools/huella_host.py --paso` (18 sondas, diferencias, registro) | `huella --paso` | `bb-huella.service` |
| `tools/reloj_atascado.py --arranque` | `reloj --arranque` | `bb-reloj-arranque.service` |
| `tools/estado_externo.py --traer` | `estado-externo --traer CFG [--destino RUTA]` | `bb-estado-externo.service` |
| `tools/monitor_distros.py --paso` | `monitor-distros --paso` | `bb-monitor-distros.service` |

Sigue en Python y se reutiliza:

- `reloj --arranque` lanza `python3 -m tools.reloj_atascado --prueba` como hijo acotado. La carga PyTorch, `decide`,
  `ocupantes`, `firmware` y `captura_incidente` siguen vivos para `bb reloj`; portarlos ahora dejaría dos copias.
  Rust hace la parte que sólo tenía `--arranque`: copiar episodios de la telemetría, interruptor, registro, aviso y
  código de salida. Como en Python, la prueba corre aunque el interruptor esté en `off`.
- `bb huella`, `bb reloj`, `bb distros` (incluido `--forzar` y `--ab`) quedan en Python sin cambios.

Se descarta del port:

- `construir_estado_externo`, `medir_deriva_despliegue` y `_percentil`: arman el documento, no lo traen; fuera de sus
  pruebas nadie los importa (el testigo construye su propio documento).
- La salida `desde` en hora local de `inicio()`: sólo se imprimía; la entrega el hijo `--prueba`.
- La validación genérica `hallazgo.valida`: el texto lo genera este binario; una prueba lo compara byte a byte con el
  fixture dorado `tests/fixtures/contrato/bb_hallazgo_2.md`.

## Diferencias declaradas frente a Python

Comunes a los cuatro subcomandos:

- El plazo de un hijo cubre también su stdin; su grupo de procesos muere al terminar la llamada, acabe bien o mal, y una
  salida por encima del tope es un error. Un descendiente que cambia de sesión queda fuera del grupo; lo recoge el cgroup
  de la unidad.
- Un reemplazo conserva los permisos del archivo; uno nuevo sale 0644. El append de `.jsonl` no sigue un enlace final.
- `notify-send` tiene 10 s (afecta también a `aviso-gpu-reset`).
- `-h` o `--help` en cualquier posición imprime la ayuda y sale 0, en todos los subcomandos (antes algunos daban su uso
  con 2, y `aviso-gpu-reset --boot --help` tomaba `--help` como valor). Un subcomando desconocido con `--help` también
  sale 0. `dmem-monitor` y `aviso-earlyoom` rechazan argumentos.
- El `ts` de las filas de interruptor es UTC con segundos y `Z` (Python: microsegundos y `+00:00`).
- Los diagnósticos nuevos van en inglés.

`huella`:

- Estado ilegible, JSON roto o tipo equivocado: rc 1, no se sobrescribe (Python lo trataba como primera lectura).
- Las claves de sonda dicen lo leído ahora. Lo que una pasada no pudo leer conserva su último valor en la clave
  `ultima_valida`, ausente cuando todo se leyó; la fila de diferencia lo incluye. Volver a Python da una diferencia de
  esa clave, una vez.
- `disponible` exige una fila de `nvidia-smi` con nombre y versión numérica y al menos una línea `kernel: ` en el journal.
  `listo_para_reiniciar` exige imagen de kernel e initrd que sean archivos regulares no vacíos, módulo NVIDIA que sea archivo regular y `dpkg --audit`
  recogido. Un byte de Secure Boot distinto de 0 o 1 no es `false`. Una fuente APT ilegible deja la sonda sin recoger.
- `kernel_gsp.ultima` guarda los términos mencionados (`nvrm`, `gsp`, `rpc`, `timeout`, `fail`, `error`), no la línea.
  De `/etc/dgx-release` entran sólo las claves de producto y versión. De `/proc/driver/nvidia/version` sale el
  `usuario@equipo` que firma un módulo compilado en la máquina (visto en este host; la huella de Python lo guarda).
  Lo que una pasada anterior guardó se depura antes de comparar, así que no se copia al registro.

`reloj`:

- Sólo vale la salida entera de `--prueba` con su código: `SANO`/0 y `ATASCADO`/1 con `reloj_mediano_mhz`,
  `muestras_con_carga`, `tflops` y `tflops_valido`; `INDETERMINADO`/2 con `motivo`. Lo demás sale 2. La excepción de GPU
  ocupada (rc 0) se aplica después de validar ese rc 2.
- Orden: fila, aviso, copia de episodios. Un aviso fallido añade otra fila con `aviso: COULD_NOT_NOTIFY: ...`.
  `episodios_reloj.jsonl` ilegible convierte un rc 0 en 2.
- La telemetría se lee sólo en sus últimos 512 MiB (medida: 235 MB), en trozos de 64 KiB como máximo.
- `bb-reloj-arranque.service`: `TimeoutStartSec` 180 → 240 para que el envoltorio sobreviva al hijo (plazo 200 s).

`estado-externo`:

- Se aceptan las dos formas de `bb-estado-externo/1`; claves de más se aceptan. Si falta un campo común, el documento se
  rechaza y el archivo anterior se conserva:
  - la del testigo desplegado (`tools/testigo/bb_testigo.py`), que es la común: `esquema`, `ts`, `epoch`, `intervalo_s`,
    `procesos` (`testigo`, `alarma`, `receptor_netconsole`); `alarma_caminos` (`ssh_casa`,
    `ssh_tailscale`, `rustdesk`, `completa`); `netconsole` (`edad_s`, `tamano_bytes`); `sondeos_5m.tcp|icmp.muestras`;
    `enchufe` (`ok`, `potencia_w`, `voltaje_v`, `corriente_a`); `disco` (`ok`, `volumenes`); `enlaces`;
    `deriva_despliegue` (`divergente`, `archivos`);
  - la de `tools/estado_externo.py`, que añade campos opcionales con tipo validado si aparecen:
    `enchufe.energia_dia_wh` y `sondeos_5m.tcp|icmp.ok_pct|rtt_p50_ms|rtt_p95_ms` (número o `NOT_COLLECTED`),
    `enchufe.energia_fuente` (texto) y `deriva_despliegue.edad_s` (número, `null` o `NOT_COLLECTED`).
- `intervalo_s` fuera de 1 a 120 s o de otro tipo rechaza el documento. El `vigente` y el `motivo_vigencia` que traiga el
  documento se ignoran siempre: se calculan aquí.
- Tope de 1 MiB en la descarga, `origen` que empiece por `-` rechazado, `--destino` absoluto, `ruta_estado` de tipo
  equivocado rechazada. El orden de las banderas es fijo: `--traer CFG [--destino RUTA]`.

`monitor-distros`:

- La lista se valida entera antes de leer: no vacía, `id` único de `[a-z0-9-]` (40 como máximo), `tipo` y `url` https.
- De Git sólo vale la línea `SHA<TAB>HEAD`. Git y curl no siguen redirecciones y curl ignora `.curlrc`.
- Un candado (`monitor_distros_estado.lock`) cubre leer, actualizar y publicar; una segunda pasada simultánea sale 1.
- El hallazgo se crea en exclusiva. Las lecturas suman 240 s como máximo (la unidad permite 300); lo no leído queda en
  `no_recogidas`.
- Estado ilegible, que no sea un objeto o con una marca inválida: rc 1, intacto, sin lecturas.
- Con el interruptor en `off` no se lee ni la lista. Si falla publicar un hallazgo, esa fuente conserva su marca.
  `prov:wasGeneratedBy` pasa a `bb-ops monitor-distros`.

`huella_host.json` y el estado de distros salen con las claves ordenadas.

## Decisiones

Del coordinador (ronda 2, 2027-01-01), tras los dos rechazos de `13f235ec`:

1. Los defectos heredados de Python que sean P1 se corrigen aquí, y la ficha declara cada diferencia.
2. Archivo de estado: ausente es primera lectura. Ilegible, JSON roto o tipo equivocado es error: no se sobrescribe, rc
   distinto de 0 y diagnóstico. La última muestra válida de cada sonda se conserva para comparar, sin cambiar las claves
   que otros leen.
3. Estado externo: se valida la forma completa que emite `tools/estado_externo.py` antes de sustituir. El intervalo remoto
   se acota a un rango local fijo; fuera de rango o de tipo, el documento se rechaza. `vigente` se calcula aquí y nunca
   se copia.
4. Reloj: sólo vale una salida íntegra, con los campos de evidencia de su estado y el par estado/código del contrato (0,
   1, 2). La excepción de GPU ocupada se aplica después de validar un rc 2. La fila se registra antes de avisar; el aviso
   tiene plazo de 10 s y su fallo se registra. La telemetría se lee con tope.
5. Huella: un veredicto positivo exige evidencia positiva. Salida de `nvidia-smi` sin una GPU reconocible, journal vacío,
   initrd que no es archivo regular o `dpkg` sin recoger impiden `listo` y `disponible`. Del journal se guardan sólo
   campos extraídos, nunca la línea; ni hostname, ni UUID, ni número de serie.
6. Distros: la lista se valida entera (no vacía, IDs únicos, campos) antes de la primera lectura. De Git sólo vale
   `SHA<TAB>HEAD`. Sin redirecciones. Un candado cubre leer, actualizar y publicar; el hallazgo se crea en exclusiva. El
   presupuesto total queda por debajo del plazo de la unidad y lo no leído se registra como no recogido.
7. Comunes: el plazo incluye stdin; se termina el grupo también cuando el hijo directo acaba bien; quien llama recibe el
   truncamiento como error. El reemplazo conserva los permisos existentes. El append no sigue un enlace final. Sólo se
   limpia un temporal propio.
8. `--help` global con rc 0 en todos los subcomandos: se acepta y se declara.
9. Activación: respaldo en directorio nuevo por intento, comprobado antes de instalar; corte al primer error; build con
   `heavy_job.py`; tabla con todos los códigos de salida de reloj; qué hacer ante una restauración parcial.

Del ejecutor, al aplicarlas:

- Decisión 3: `tools/testigo/bb_testigo.py`, que produce el documento real, omite `energia_dia_wh` y `energia_fuente` y en
  `sondeos_5m` sólo manda `muestras`. Exigir la forma de `tools/estado_externo.py` rechazaría ese documento, así que se
  exige lo común a ambos y lo demás es opcional con tipo. El coordinador lo confirmó el 2027-01-01: el contrato lo fija el
  productor desplegado, no el módulo de referencia.
- Decisión 5: `nvidia-smi` y el journal deciden `disponible`; initrd y `dpkg` deciden `listo_para_reiniciar`.

## Consumidores de los archivos que se conservan

- `$BLACKBOX_DATA/huella_host.json`: `bin/bb status` (antigüedad) y la siguiente pasada (diferencias y
  `ultima_valida`).
- `$BLACKBOX_DATA/interruptores/{huella_host,reloj_arranque,monitor_distros}.jsonl`: `tools/interruptores.py resumen`.
- `$BLACKBOX_DATA/monitor_distros_estado.json`: `bin/bb status` y la siguiente pasada.
- `$BLACKBOX_DATA/hallazgos/bb-<fecha>-distros-<id>.md`: el consumidor de conocimiento (`bb-hallazgo/2`).
- `$BLACKBOX_DATA/episodios_reloj.jsonl`: `tools/reloj_atascado.py inicio()`.
- `/run/user/<uid>/bb-estado-externo/estado_externo.json`: sin lector en este repo; contrato `bb-estado-externo/1`.

## Cambio pendiente para el integrador (`SPEC.md`)

`Cargo.toml` no cambia. En `SPEC.md`, fila de `tools/estado_externo.py` (línea 265), sustituir
``(unidad de usuario `systemd/bb-estado-externo.service`)`` por
``(la descarga periódica la hace `bb-ops estado-externo --traer` desde `systemd/bb-estado-externo.service`; Python
conserva la publicación y la deriva)``, y añadir debajo:

```
| `rust/ops` (`bb-ops huella --paso`, `reloj --arranque`, `estado-externo --traer`, `monitor-distros --paso`) | Parte periódica de huella, reloj tras el arranque, estado externo y monitor de distros; `reloj` delega la carga de GPU en `bb reloj --prueba` | `cargo test --locked --bin bb-ops` |
```

## Activación

No ejecutado. Requiere permiso, la rama integrada y `~/projects/blackbox` en ese commit (es el `WorkingDirectory` de las
unidades). Arrancar `bb-reloj-arranque` carga la GPU unos 15 s; arrancar `bb-monitor-distros` y `bb-estado-externo`
usa la red. Al preparar esta ficha, las cuatro unidades instaladas eran idénticas a las de la base y los interruptores
`huella_host`, `reloj_arranque` y `monitor_distros` estaban en `observar`.

Cada intento respalda en un directorio nuevo y corta al primer error; la terminal sigue abierta porque todo corre en un
subshell. Apunta la ruta `respaldo:` que imprime.

```
cd ~/projects/blackbox
tasks/evidence/FEATURE-RUST-TIMERS-LOTE-2-01/activation.sh activate
```

Sin la línea `activado`, el intento falló: si ya había impreso `respaldo:`, corre la vuelta atrás con esa ruta; si no,
no se instaló nada.

### Comprobación en vivo

Por unidad: `systemctl --user start U.service`, después
`systemctl --user show U.service -p Result -p ExecMainStatus -p ExecStart` y `journalctl --user -u U.service -n 40`.
`ExecStart` debe nombrar `bb-ops`.

| Unidad | Salida esperada |
| --- | --- |
| `bb-huella` | `Result=success`; `huella_host.json` con fecha nueva; `interruptores/huella_host.jsonl` sin fila nueva salvo cambio real del host |
| `bb-estado-externo` | `{"estado":"OK",...}` y `/run/user/<uid>/bb-estado-externo/estado_externo.json` con fecha nueva |
| `bb-monitor-distros` | JSON con `veredictos`; guías, artículos y repositorios desaparecidos en `no_recogidas`; estado con fecha nueva |
| `bb-reloj-arranque` | veredicto JSON; fila nueva en `interruptores/reloj_arranque.jsonl` con `estado` y `boot_id`; salida según la tabla siguiente |

Salidas de `bb-ops reloj --arranque`:

| rc | Significado | systemd |
| --- | --- | --- |
| 0 | `SANO` | `success` |
| 0 | `INDETERMINADO` porque la carga no pudo correr con la GPU ocupada (el hijo salió 2) | `success` |
| 1 | `ATASCADO`: veredicto esperado de un host atascado; fila y aviso | `failed` |
| 2 | `INDETERMINADO`: medición insuficiente, salida inválida o plazo del hijo | `failed` |
| 2 | no se pudo registrar la fila, `episodios_reloj.jsonl` ilegible o `boot_id` ilegible | `failed` |

Un rc 1 o de registro tiene prioridad sobre el de episodios: éste sólo cambia un 0. `bb-arranque` informa como fallida la
unidad con 1 o 2.

Los demonios `bb-aviso-earlyoom` y `bb-dmem-monitor` siguen con el binario anterior hasta reiniciarse; sus líneas de
órdenes no llevan argumentos y el binario nuevo las acepta.

### Vuelta atrás

Sustituye `<respaldo>` por la ruta impresa. Restaura las unidades y recarga el gestor antes de restaurar el binario. Si falla la recarga, permanece el binario nuevo.

```
tasks/evidence/FEATURE-RUST-TIMERS-LOTE-2-01/activation.sh rollback <respaldo>
```

Sin la línea `restaurado`, la restauración quedó a medias: corrige la causa que muestra el error y repite el bloque
entero, que es idempotente. Mientras tanto no hagas `daemon-reload` a mano. Unidades anteriores con el binario nuevo
funcionan (llaman a Python); unidades nuevas con el binario anterior fallan con rc 2. Si el respaldo de una unidad falta,
recupérala con `git show 80c7c3fb:systemd/<unidad>.service`; el binario anterior sólo hace falta para volver al estado
exacto.

Los archivos de estado conservan nombre y claves de sonda: Python los lee sin migración. El retiro de los `.py` va en
otra ficha, después de la activación.

## Ronda 3: residuales y límites

- El delegado Python aún puede escribir episodios y sus defectos propios quedan fuera de esta ficha; requiere retirar la duplicidad al retirar el delegado.
- Límite de salida y descendientes fuera del grupo: se conserva el límite exterior de las unidades; resolver el ciclo de E/S exige alcance separado.
- Límites de archivos, enlaces, concurrencia de estado y retención: se dejan para una revisión conjunta de almacenamiento.
- Los valores locales potencialmente identificadores requieren una política de exportación separada; no son evidencia publicada por esta ficha.
- La activación y la restauración reales quedan pendientes de permiso y no se acreditan con sustitutos.
