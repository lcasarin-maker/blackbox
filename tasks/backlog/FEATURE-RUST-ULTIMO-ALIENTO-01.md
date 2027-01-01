---
id: FEATURE-RUST-ULTIMO-ALIENTO-01
kind: task
domain: RUST
title: "Terminar la captura en Rust para sustituir a ultimo_aliento.py, sin activarla"
status: open
severity: P2
origin: decision
created: 2027-01-01
efecto: codigo
tipo_tarea: delicado
madurez: lista
depende_de: []
owns: ["rust/captura/**", "tests/captura_observacion.rs", "tests/fixtures/captura_observacion/**", "systemd/bb-ultimo-aliento.service", "tools/ultimo_aliento.py", "tests/test_ultimo_aliento.py", "tasks/backlog/FEATURE-RUST-ULTIMO-ALIENTO-01.md", "tasks/evidence/FEATURE-RUST-ULTIMO-ALIENTO-01/**"]
close_check: {"cmd": "cargo test --locked --bin captura-observacion --test captura_observacion", "expect": "exit_zero", "porque": "Exige las pruebas del reemplazo; la activación en vivo se acredita aparte."}
consulta_mapa: "no crea pieza nueva: amplía un binario existente de rust/ o sólo dictamina"
---

Luis pidió el 2027-01-01 atender las cuatro olas de paso a Rust. Esta ficha no activa nada en el host: instalar binarios,
cambiar unidades vivas y retirar Python requieren su propio paso con permiso y vuelta atrás.

## Port: qué sustituye y qué se descarta (escrito antes del código)

**Sustituye** el modo demonio de `tools/ultimo_aliento.py` dentro del binario existente `captura-observacion`
(`--demonio`): anillo, `fdatasync` por hilo, sello `estado_maquina.json`, inventario de zonas y hwmon, eventos,
`mlockall`, parada por señal y envío UDP opcional (voto #29 A: el testigo vive en otro equipo).

**Se reutiliza** del binario: lectura de PSI, meminfo, temperaturas y carga, `write_record`, el anillo y la guarda de
fixture con marcador.

**Se descarta o se queda en Python:**

| Pieza Python | Motivo |
|---|---|
| `--volcar`, `--estado`, `leer_anillo`, `leer_estado` | Son lectores. `reboot_verdict.py` importa el módulo, así que siguen en Python hasta portar ese consumidor. |
| `BB_ULTIMO_ALIENTO_RAIZ` | `--raiz` queda como única costura de prueba; una variable heredada no debe cambiar la raíz de un demonio root. |
| Recuento `hwmon`/zonas por `glob` y clases auxiliares | Estructura, no conducta: se usa `read_dir`. |

**Añade:** `--raiz` sólo se acepta en modo de prueba (fixture con marcador bajo `$HOME/scratch/blackbox`; fuentes y
salidas cuelgan de él). El registro gana `seq_end` (ver Decisiones) y `sensors_age_s` (edad de térmica y hwmon).
Sin argumentos el binario sigue rechazando con `falta --fixture`; el demonio exige `--demonio`.

Diferencias deliberadas frente a Python:

- El sello sale cada 1,00 s (media vuelta de holgura) y lleva la hora de la última muestra, no la de publicación.
- Térmica, hwmon e inventario se leen en otro hilo; pasados 2 s sin pasada nueva quedan en `ausente`.
- Rutas fijas: sin `--anillo`, `--estado-ruta` ni sus variables.
- Más estricto con la entrada: rechaza PSI y carga no finitas, `loadavg` con menos de tres campos y líneas de
  meminfo sin `kB` o sin fin de línea. Lee UTF-8 con sustitución.
- `--udp` admite sólo `IP:PUERTO` o `[IPv6]:PUERTO`; `--intervalo` llega hasta una hora.
- Si no puede crear el directorio del sello, sigue con anillo y UDP (Python aborta).
- Los textos de error en `ausente` son los de Rust; un temporal que no se pudo escribir se borra.
El envío UDP comprime con la `libz` del sistema por FFI, sin tocar `Cargo.toml`; compilar exige `zlib1g-dev`.

## Decisiones

Del coordinador (2027-01-01), tras dos revisiones que rechazaron `b726db03`. La nota final de cada una dice cómo quedó.

1. **Rutas fijas.** Se retiran `BB_ULTIMO_ALIENTO_ANILLO`, `_ESTADO` y sus opciones; en prueba las rutas cuelgan de
   `--raiz`. Salidas con `O_NOFOLLOW`, sólo archivos regulares, temporales en creación exclusiva.
2. **Integridad de ranura.** La secuencia se repite en `seq_end`, última clave y final físico de la ranura. El lector
   Python rechaza la ranura si difiere de `seq`; si falta, es formato anterior. Una escritura corta o fallida invalida
   la ranura. *Implementación:* la ranura empieza además por `{"seq_end":null,"seq":N`; JSON se queda con el último
   duplicado, así que una cabeza nueva sin su cola no valida ni sobre una ranura antigua sin `seq_end`. Los lectores
   quitan la clave y entregan el registro de siempre.
3. **Creación del anillo.** Completo y sincronizado en `anillo.bin.new`; después se aparta el anterior, se renombra y
   se sincroniza el directorio. Un archivo vacío o de sólo ceros (creación interrumpida) no pasa a `.previo`.
4. **Secuencia.** Una ranura vale si `seq % ranuras` es su posición y `seq < 2^53`; el arranque sólo continúa desde
   `seq < 2^52`. Lo demás es ilegible y no detiene el arranque.
5. **Lecturas.** El hilo de captura lee PSI, memoria y carga; térmica, hwmon e inventario van en otro. Su valor lleva
   `sensors_age_s` y pasados 2 s queda ausente. El primer arranque espera 0,5 s como mucho. SIGTERM o SIGINT acaban el
   proceso en 5 s como mucho (`alarm`; un cierre forzado sale por SIGALRM).
6. **Frescura.** `ts` del sello es el de la última muestra; al parar no se vuelve a fechar.
7. **Memoria.** Una línea de meminfo sin `kB` o sin fin de línea es ilegible.
8. **Modo de prueba.** Toda lectura y enumeración usa la apertura confinada (también en producción, con raíz `/`);
   sólo archivos regulares, sin bloqueo. No hereda `BB_ULTIMO_ALIENTO_UDP`.
9. **UDP:** se conserva, apagado por defecto (voto #29 A).
10. **Activación:** ver `## Activación`.

## Archivos y consumidores

Rutas, nombres y formatos no cambian.

| Archivo o canal | Lectores |
|---|---|
| `/var/lib/bb-ultimo-aliento/anillo.bin` (`bb-ultimo-aliento-anillo/1`; `.previo` si estaba roto; `.new` mientras se crea) | `tools/reboot_verdict.py` (`aliento_en` con `leer_anillo`); `ultimo_aliento.py --volcar` y `--estado` |
| `/run/bb-ultimo-aliento/estado_maquina.json` (`bb-estado-maquina/1`) | `ultimo_aliento.py --estado`/`leer_estado`; el consumidor de conocimiento externo: admisión de memoria (`ultima.mem_kb.MemAvailable`) y térmica (`ultima.temp_c`, `zonas.*.trips[].temp_c`), con `formato` y `ts` |
| Datagrama UDP (`--udp` o `BB_ULTIMO_ALIENTO_UDP`) | Testigo externo (voto #29 A) |
| `BB_ULTIMO_ALIENTO_UDP` | Destino del testigo, para un drop-in. `_ANILLO` y `_ESTADO` se retiran en Rust: la unidad viva no las usa |

`tools/panic.py` y `tools/boton_rojo.py` **no abren** ninguno de estos archivos, al contrario de lo que decía el
encargo: `panic.py` sólo copia `ultimo_aliento.py` en su instalación porque `reboot_verdict.py` lo importa, y
`boton_rojo.py` lo cita en un comentario.

## Cambios fuera de OWNS, para el integrador

1. `SPEC.md`, fila `rust/captura/main.rs`:

   ```
   | `rust/captura/main.rs` | Con `--demonio` (`rust/captura/daemon.rs`), reemplazo de `tools/ultimo_aliento.py` en `systemd/bb-ultimo-aliento.service`: mismo anillo, sello `estado_maquina.json`, `fdatasync` por segundo y UDP opcional; sin `--demonio` sólo acepta un fixture con marcador. Sin activar en el host hasta `## Activación` de FEATURE-RUST-ULTIMO-ALIENTO-01. | `tests/captura_observacion.rs` |
   ```

2. `SPEC.md`, fila `tools/ultimo_aliento.py`: sustituir «demonio de sistema (`systemd/bb-ultimo-aliento.service`) que»
   por «demonio anterior, vigente en el host hasta la activación y como lector (`--volcar`, `--estado`, `leer_anillo`), que».

3. `README.md`, línea 97:

   ```
   `captura-observacion --demonio` (`rust/captura/`) is the replacement for the 250 ms capture daemon; see FEATURE-RUST-ULTIMO-ALIENTO-01 for activation.
   ```

`Cargo.toml` no necesita cambios. El retiro de `ultimo_aliento.py` queda bloqueado mientras `reboot_verdict.py`,
`panic.py` (lista `INSTALA`), tres módulos de prueba y el consumidor externo (una prueba lee sus constantes) dependan de él.

## Activación

Véase `FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01`.

## Sin comprobar

- El procedimiento de activación: nada se ejecutó con `sudo` (sólo `bash -n` y `systemd-analyze verify` sobre copia).
- `mlockall` real como root, y el RSS bloqueado con tres hilos.
- El demonio Rust bajo el aislamiento de la unidad. Las fuentes reales de la ATOM sólo se leyeron sin privilegios.
- Un corte eléctrico: las pruebas acreditan sincronizaciones, renombrados y relectura, no durabilidad.
- Disco lleno real: se simuló con el límite de tamaño de archivo del proceso (`EFBIG` y escritura corta), no `ENOSPC`.
- Un hilo en espera ininterrumpible (estado D) retrasa la salida del proceso hasta que el kernel lo devuelve; ningún
  plazo de espacio de usuario lo evita.
- El testigo UDP físico.
