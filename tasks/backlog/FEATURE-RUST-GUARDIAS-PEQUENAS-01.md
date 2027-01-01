---
id: FEATURE-RUST-GUARDIAS-PEQUENAS-01
kind: task
domain: RUST
title: "Absorber memavail, guardia de GPU y guardia de proceso en bb-watch, sin activarlos"
status: open
severity: P2
origin: decision
created: 2027-01-01
efecto: codigo
tipo_tarea: delicado
madurez: lista
depende_de: []
owns: ["rust/watch/**", "systemd/bb-vigilante-memavail.service", "systemd/bb-guardia-gpu.service", "systemd/bb-guardia-proceso.service", "tasks/backlog/FEATURE-RUST-GUARDIAS-PEQUENAS-01.md", "tasks/evidence/FEATURE-RUST-GUARDIAS-PEQUENAS-01/**"]
close_check: {"cmd": "cargo test --locked --bin bb-watch", "expect": "exit_zero", "porque": "Exige las pruebas del reemplazo; la activación en vivo se acredita aparte."}
consulta_mapa: "no crea pieza nueva: amplía un binario existente de rust/ o sólo dictamina"
---

Luis pidió el 2027-01-01 atender las cuatro olas de paso a Rust. Esta ficha no activa nada en el host: instalar binarios,
cambiar unidades vivas y retirar Python requieren su propio paso con permiso y vuelta atrás.

## Estado

Código del encargo, pendiente de integrar y de nueva revisión. Nada activado: el host sigue
con los demonios Python. El encargo pedía declarar sustituciones y descartes antes de escribir; esta sección se redactó
después del código. Recibos en `tasks/evidence/FEATURE-RUST-GUARDIAS-PEQUENAS-01/`.

## Decisiones

Del coordinador, tras dos revisiones que rechazaron `a0539b22` (2027-01-01):

1. **Lecturas parciales.** Estas guardias son la última protección, así que una lectura ajena a la víctima no bloquea el
   paro. Sí lo bloquean la señal que dispara (MemAvailable o memoria de GPU) ausente o ilegible, y cualquier dato de la
   propia víctima sin verificar (identidad, etiqueta o patrón elegible, protección). Con inventario parcial se actúa
   sobre la mayor víctima verificada y se registra qué faltó. PSI en `memavail` sigue como corroboración registrada,
   igual que en Python.
2. **Interruptor.** Se relee justo antes de cada efecto; si ya no es `actuar`, no hay efecto. `off` explícito y valor
   ilegible o inválido son estados distintos: el segundo no actúa y se avisa una vez por episodio.
3. **Identidad.** Proceso: abre pidfd, verifica después starttime, UID, comm, protección y RSS leído de `/proc` contra el
   umbral, y señala por ese pidfd. GPU: ID completo de 64 hexadecimales, tomado del componente entero del cgroup y
   corroborado con `.Id`. Riesgos residuales declarados: un `exec` entre la verificación y la señal; en `memavail`, la
   sustitución de una unidad por otra del mismo nombre antes del paro (la nueva también cumple el patrón elegible).
4. **Registro.** Una fila de intención antes del efecto y otra con el resultado. Si el archivo no admite la fila, el
   mismo contenido va al journal por stderr y el paro procede. Tras un paro fallido, `memavail` espera 30 s antes de
   reintentar la misma unidad.
5. **Argumentos de procesos.** No se registran argv ni directorio de trabajo: comm, nombre del ejecutable, pid y unidad.
   El enmascarado se retiró. Ningún consumidor lee esos campos. `lanzado_por` se acota a 64 caracteres de un juego
   reducido.

Del ejecutor, al aplicar las anteriores:

- Una clave ausente en un `interruptores.json` legible vale `off` (el defecto documentado) sin aviso; un archivo ausente,
  ilegible, sin `modos` o con un valor desconocido es estado inválido y avisa.
- El aviso ntfy es un efecto: si el interruptor deja de ser `actuar` después del paro, no se envía y la fila lo dice.
- Los umbrales de racha deben crecer estrictamente (aviso < TERM < KILL); `BB_GUARDIA_POLL_S` admite de 1 a 120.
- Los patrones de unidad protegida admiten literales, `.`, clases `[...]`, puntuación escapada y `(?!a|b)` final.

Del coordinador, para la tercera ronda:

- El estado distingue TERM enviado de TERM simulado. El simulado sólo se fija en seco tras pasar las comprobaciones previas;
  KILL real exige TERM enviado y KILL simulado exige TERM simulado para la misma identidad. No se convierten entre sí.
  El modo seco se fija al arrancar, y el archivo de estado no recupera ningún TERM al reiniciar. Las filas y el estado
  identifican la variante para conservar la escalada completa durante la observación.

- GPU: una fila ilegible excluye al contenedor sólo si el cgroup del PID lo atribuye. Si el cgroup falta o es ilegible,
  el PID se registra en `no_colectado` y no se atribuye; un cgroup ajeno a Docker tampoco excluye a nadie. Se puede
  actuar sobre otra víctima verificada con al menos 8 GiB de filas legibles.

- Una regla que no se interpreta protege los nombres que empiezan por su prefijo literal; si el prefijo está vacío,
  ninguna víctima es seleccionable y se avisa al cargar la lista. Se admiten puntuación escapada en clases y `|`
  escapado en alternativas. Si falta el archivo o no se lee, se usa la lista incorporada, copia del archivo versionado.
- Interruptores, muestras, configuración y destinos de registro se abren sin seguir el enlace final, sin bloqueo y sólo
  si son regulares; las lecturas tienen tope. Los fallos del registro se desvían a stderr. Las lecturas de procfs,
  cgroupfs y sysfs siguen siendo síncronas y quedan como riesgo residual.
- La espera de 30 s tras un paro fallido empieza al conocer el fallo. Durante esa espera puede detenerse otra candidata
  verificada. En GPU los `inspect` comparten un presupuesto de 30 s y se relee MemAvailable antes del paro.
- Bajo presión sin paro, memavail escribe al cambiar la decisión o cada 30 s. Los `comm` enviados al journal se acotan
  y escapan. Una muestra existente al iniciar no cuenta, aunque su marca de tiempo esté en el futuro tolerado.

## Qué sustituye

| Python | Subcomando | Módulo | Unidad del repo |
|---|---|---|---|
| `tools/vigilante_memavail.py` | `bb-watch memavail` | `rust/watch/memavail.rs` | cambiada |
| `tools/guardia_gpu.py` | `bb-watch guardia-gpu` | `rust/watch/guardia_gpu.rs` | cambiada |
| `bin/bb-guardia-proceso` | `bb-watch guardia-proceso` | `rust/watch/guardia_proceso.rs` | **sin cambiar**, ver «Integrador» |

Lecturas y subprocesos compartidos en `rust/watch/host.rs`; `gpuoom` usa los mismos dos parsers de meminfo y PSI. La
lista de protegidos de `memavail` y `guardia-proceso` y el comparador de patrones viven en `rust/watch/protected.rs`.
`gpuoom` conserva su lista, más amplia. En `bb-watch thermal` y `gpuoom` sólo cambia que el parser de fechas compartido
rechaza fechas que no existen y años fuera de 1 a 9999.

## Qué se descarta y por qué

- Origen de proceso (`tools/origen_proceso.py`): quedan pid, comm, ejecutable, unidad y cadena de padres. Salen argv,
  cwd, ppid, uid, starttime, cgroup, la fuente tipo witr, rastros, advertencias, tty, RSS y `esquema`. Ningún código lee
  `origen` en `memavail.jsonl` (`bb origen leer` lee `origen/*.jsonl`).
- Seguimiento de offset, inode y prefijo de `bb-guardia-proceso`: se sustituye por la última fila completa y una marca
  de `ts`. Una fila anterior al arranque o ya vista no cuenta.
- Protección por unidad o cgroup en `guardia-proceso`: el contrato es por comm. Los incidentes que la crearon fueron
  procesos bajo el cgroup de una sesión protegida; protegerlos por unidad la dejaría sin su caso.

## Cambios de conducta frente a Python

1. `guardia-gpu` detiene por id completo confirmado por Docker, no por nombre. Un proceso sin cgroup o starttime legible,
   o más joven que la consulta a `nvidia-smi`, no se atribuye. Un `nvidia-smi` con código distinto de cero no da lectura.
2. `guardia-gpu`: una lectura ausente o el interruptor en `off` reinician la cuenta de tres lecturas seguidas.
3. `guardia-proceso`: la racha se identifica por pid más starttime; un hueco de más de 120 s entre muestras la reinicia;
   la pérdida y la recuperación de la telemetría se dicen una vez cada una. Antes de señalar exige, sobre el pidfd,
   starttime, dueño, ambos comm y que el RSS vivo siga sobre el umbral que disparó. Sólo señala procesos del propio
   usuario y nunca pid <= 1. El modo seco hace todo menos enviar la señal.
4. `guardia-proceso`: no arranca con un valor no UTF-8, que trunque a cero, fuera de rango o con umbrales desordenados.
   El modo seco sólo se apaga si `BB_GUARDIA_DRY_RUN` falta o vale `0`.
5. Los JSONL añaden `phase` (`intent`, `result`) en cada intento de paro o señal; `memavail` y `guardia_gpu` añaden
   `no_colectado`, y `memavail`, `waiting_retry`. La fila `result` no lleva `habria_actuado`, así que
   `interruptores.resumen` sigue contando un disparo por intento.
6. Lectura ausente de MemAvailable: no actúa y lo escribe en el diario una vez por racha, no en el jsonl.
7. Las claves JSON salen en orden alfabético y los diagnósticos nuevos van en inglés.
8. Un subproceso tiene un plazo desde su lanzamiento, 64 KiB por salida y grupo propio; salida cortada o retenida por un
   descendiente es error.

## Archivos que se conservan y quién los lee

| Archivo (bajo `~/.local/share/blackbox`) | Escribe | Lee |
|---|---|---|
| `interruptores.json` | operador | `memavail`, `guardia-gpu`, `gpuoom`, térmico, `bin/bb status` |
| `interruptores/memavail.jsonl` | `memavail` | personas; `interruptores.resumen` (sólo pruebas lo llaman) |
| `interruptores/guardia_gpu.jsonl` | `guardia-gpu` | igual |
| `guardia_proceso.jsonl`, `guardia_proceso_estado.json` | `guardia-proceso` | personas; ningún código |
| `samples/<día>.jsonl` | `bb sample` | `guardia-proceso` (sólo lectura) |

Además: `data/procesos_protegidos.json`, `data/rangos_memoria.json` (relativos al `WorkingDirectory`) y
`~/.config/blackbox/ntfy_url`. Los nombres de las tres unidades no cambian (`bin/bb status`,
`adopted/boton-rojo-keep.txt`, `bb-parada-diagnostico`).

## Hallazgo previo, conservado sin corregir

`guardia-proceso` queda ciega durante una ráfaga de muestreo. `bb sample` escribe la muestra con `top_rss` y justo
después `burst_inicio` (`bin/bb`), y tanto el Python como el port miran sólo la fila más reciente. La ráfaga se dispara
con presión de memoria, que es cuando la guardia importa. El port lo hace visible: si dura más de 120 s avisa
«telemetry lost». Arreglarlo amplía cuándo actúa y necesita decisión propia; la vía corta es tomar la fila más reciente
que traiga `top_rss`.

`FEATURE-MEMAVAIL-CULPABLE-CON-GPU-01` no se amplía. Su `close_check` apunta a pruebas Python y habrá que llevarlo a
`rust/watch/memavail.rs`.

## Integrador

El commit `a0539b22` de esta rama incluye `tasks/evidence/FEATURE-RUST-GUARDIAS-PEQUENAS-01/host.md`, con estado
operativo del equipo. El repositorio es público: integrar con un solo commit aplastado (o reescribir la rama antes de
publicarla); borrar el archivo en un commit posterior no lo saca del historial.

`Cargo.toml` y `SPEC.md` no necesitan cambios para esta entrega.

La unidad de `guardia-proceso` no se cambió porque la fijan dos pruebas fuera de OWNS:
`tests/test_guardia_proceso_reinicio.py` (línea de `ExecStart`) y `tests/test_inventario.py` (gemela en `adopted/`
idéntica). Antes de activarla, en un mismo commit:

1. En `systemd/bb-guardia-proceso.service` y en `adopted/systemd-user/bb-guardia-proceso.service`:
   - `Documentation=file:%h/projects/blackbox/rust/watch/guardia_proceso.rs`
   - añadir bajo `Type=simple`: `WorkingDirectory=%h/projects/blackbox`
   - `ExecStart=%h/.local/bin/bb-watch guardia-proceso`
2. En `tests/test_guardia_proceso_reinicio.py`:
   `assert "ExecStart=%h/.local/bin/bb-watch guardia-proceso" in content`

## Activación

No ejecutado. Requiere permiso y el commit integrado en `~/projects/blackbox`. Reglas: una guardia por intento; las dos
guardias de memoria (`memavail`, GPU) nunca quedan desarmadas a la vez; la observación dura 10 minutos como máximo y
termina armando o volviendo atrás. La coordinación supervisa la ejecución y nadie más toca los archivos, interruptores ni unidades durante el intento;
al terminar se borra el guion.

Compilar:

```sh
cd ~/projects/blackbox && git log -1 --oneline
CARGO_BUILD_JOBS=4 python3 ~/projects/delfos/tools/heavy_job.py cargo build --release --locked --bin bb-watch
./target/release/bb-watch memavail --help    # sale 0 y lista memavail, guardia-gpu y guardia-proceso
```

Cada intento ejecuta la secuencia completa en `tasks/evidence/FEATURE-GUARDIAS-RUST-ACTIVACION-01/activate.sh`.

```sh
bash tasks/evidence/FEATURE-GUARDIAS-RUST-ACTIVACION-01/activate.sh memavail
# Después de acreditar memavail armada:
bash tasks/evidence/FEATURE-GUARDIAS-RUST-ACTIVACION-01/activate.sh gpu
# Sólo después del commit del integrador:
bash tasks/evidence/FEATURE-GUARDIAS-RUST-ACTIVACION-01/activate.sh process
```

Antes de cambiar nada toma un candado sin espera (un segundo intento, de cualquier guardia, se rechaza), comprueba el
binario, la unidad candidata y que la unidad a sustituir esté activa; para memoria, además, que la otra guardia esté
activa en `actuar` y que el modo propio sea `actuar`, `observar` u `off`. Respalda en
`~/scratch/delfos/rust-guardias-rollback.*` con un manifiesto (existencia y suma de cada archivo, modo previo y
ejecutable en marcha) y lo verifica completo. La unidad candidata de proceso debe apuntar a `bb-watch`. La fase de cambio tiene 600 s; al primer fallo, vencimiento o señal
empieza la vuelta atrás, que corre fuera de ese plazo, ignora señales repetidas e intenta todos sus pasos.

| Salida | Significado |
|---|---|
| 0 | Activación acreditada. |
| 1 | Sólo la vuelta atrás acreditada: archivos iguales al respaldo, modo previo y unidad activa con el ejecutable anterior. |
| 2 | Vuelta atrás no acreditada. Conserva la última guardia de memoria en `actuar` e imprime el estado, la ruta del respaldo y las órdenes manuales. |
| otra | Corte antes del primer cambio. |

Si el guion muere por SIGKILL o el equipo se apaga, se recupera con:

```sh
bash tasks/evidence/FEATURE-GUARDIAS-RUST-ACTIVACION-01/activate.sh --rollback <directorio del respaldo>
```

Usar sólo el respaldo del último intento: las tres guardias comparten `bb-watch`, y un respaldo anterior repondría un
binario anterior. Si muere sólo el proceso principal, la fase de cambio puede seguir hasta 600 s con el candado tomado;
`--rollback` se rechaza hasta que termine. Con el manifiesto dañado, `--rollback` sale 2 sin tocar nada.

Para acreditar, la instancia nueva debe estar activa, sin reinicios y con el binario esperado, y el diario de ese
arranque, unidad y PID debe mostrar la línea de armado. En memavail se requieren contadores `memory.current` legibles en
todas las unidades elegibles y al menos una elegible; en GPU, al menos un contenedor. La comprobación de proceso exige
telemetría y el estado posterior al arranque; repone el `observar.conf` anterior antes de armar y comprueba que no quede
en seco. No se ha ejecutado ninguna activación real.
