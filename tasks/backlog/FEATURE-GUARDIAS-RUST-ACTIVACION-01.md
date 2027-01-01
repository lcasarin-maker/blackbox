---
id: FEATURE-GUARDIAS-RUST-ACTIVACION-01
kind: task
domain: RUST
title: "Preparar activación de guardias con vuelta atrás cerrada"
status: open
severity: P1
origin: review
created: 2027-01-01
efecto: codigo
tipo_tarea: delicado
madurez: lista
depende_de: ["FEATURE-RUST-GUARDIAS-PEQUENAS-01"]
owns: ["tasks/backlog/FEATURE-GUARDIAS-RUST-ACTIVACION-01.md", "tasks/evidence/FEATURE-GUARDIAS-RUST-ACTIVACION-01/**", "tasks/evidence/FEATURE-RUST-GUARDIAS-PEQUENAS-01/activate.sh", "tasks/evidence/FEATURE-RUST-GUARDIAS-PEQUENAS-01/rollback-check.sh", "tasks/backlog/FEATURE-RUST-GUARDIAS-PEQUENAS-01.md", "rust/watch/guardia_proceso.rs"]
close_check: {"cmd": "bash tasks/evidence/FEATURE-GUARDIAS-RUST-ACTIVACION-01/rollback-check.sh", "expect": "exit_zero", "porque": "Comprueba precondiciones, activación y vuelta atrás en un entorno aislado."}
consulta_mapa: "no crea pieza nueva: corrige un guion existente"
---

La activación real requiere autorización independiente. El guion conserva otra guardia de memoria en actuar y comprueba sus precondiciones antes de desarmar. El ensayo usa sustitutos y no toca servicios reales. La racha de proceso tolera 150 segundos entre muestras.

## Uso

- Dirige stdout y stderr a un archivo regular.
- Anota los directorios de respaldo existentes antes de cada intento.
- Si el guion se cuelga, envía SIGKILL y ejecuta `--rollback`.
- Si `--rollback` sale 3, espera y repite hasta obtener 1 o 2, durante unos 610 s como máximo.

## Límites conocidos

- La publicación de ida no es atómica (`activate.sh:207`).
- Una caída independiente de la otra guardia durante la vuelta atrás puede dejar el equipo sin guardia que actúe, con aviso.
- El ensayo no distingue cuatro defectos plausibles.
- La activación real sigue sin probarse.

## Segunda ronda

Dos revisiones rechazaron `c2421fb1`. El guion y el ensayo se rehicieron; `rust/` no cambió. Códigos de salida, uso de
`--rollback` y condiciones previas, en la sección «Activación» de `FEATURE-RUST-GUARDIAS-PEQUENAS-01`.

| Hallazgo (dictamen) | Resultado |
|---|---|
| Vuelta atrás que da por buena una restauración fallida o borra por una copia ausente (A P1-1) | Corregido: manifiesto con sumas; sólo se borra lo declarado inexistente; la automática usa el manifiesto ya verificado en memoria. |
| Dos activaciones desarman ambas guardias; la segunda deja `observar` (B P1-1, P1-2) | Corregido: candado `flock -n` desde la primera comprobación hasta el final; los servicios no lo heredan. |
| El ensayo alcanza el `systemctl` real por entorno heredado (B P1-3) | Corregido: `env -i` por caso, sin `XDG_RUNTIME_DIR` real, con testigo de `BASH_ENV` y funciones exportadas. |
| `--kill-after` deja la guardia desarmada sin aviso (A P2-1) | Corregido: la vuelta atrás corre en el proceso principal, fuera del plazo exterior. |
| Una segunda señal interrumpe la vuelta atrás (A P2-2, B P2-2) | Corregido: INT, TERM, HUP y QUIT ignoradas; cada paso en su propio grupo. |
| Ensayo poco discriminante y lecturas sin límite (B P2-1, P3-1) | Corregido: casos por conducta exigida y lecturas acotadas. |
| Cambios ajenos del interruptor durante la observación (B P2-3) | La escritura condicionada detecta algunos cambios; una edición simultánea del JSON puede perderse (límite de la tercera ronda). |
| Si falla un archivo no se intenta el resto (B P2-4) | Corregido: se intentan todos los pasos y se acumulan los fallos. |
| La vuelta atrás no comprueba el servicio (B P2-5) | Corregido: unidad activa y ejecutable igual al de antes del intento. |
| Diario filtrado sólo por PID (A P3-3) | Corregido: arranque, unidad y PID. |
| Sangría (A P3-4, B P3-4) | Corregido. |
| Literal `150.0` en `guardia_proceso.rs` (A P3-1, B P3-2) | Descartado aquí: `rust/` queda fuera de este encargo y ya pasó revisión. El matiz de A (entre 121 y 150 s el diario puede decir «telemetry lost» y la racha seguir) queda sin corregir. |
| No se comprueba que la instancia haya leído `actuar` (A P3-2) | Descartado: la guardia relee el interruptor antes de cada efecto, así que no hay modo en memoria que acreditar. |
| `recibo.md` de la ficha anterior cita la ruta retirada (B P3-3) | Descartado: recibo histórico y fuera de este encargo. |

Conductas nuevas: la unidad que se sustituye debe estar activa antes de empezar; la vuelta atrás desarma la guardia de
memoria mientras repone el binario y sólo la rearma con el binario anterior acreditado.

Límites que quedan:

- El candado no lo usa quien edita `interruptores.json` a mano: entre leer y escribir queda una ventana de milisegundos,
  y un `observar` ajeno durante la observación no se distingue del propio.
- Si otro proceso desarma la otra guardia de memoria, el guion falla y repone la propia, pero no toca la ajena.
- Si la escritura del interruptor falla en la vuelta atrás y el binario no se puede reponer, la guardia puede quedar en
  `actuar` con el binario nuevo; sale 2, dice el valor leído y da las órdenes.
- El ensayo aísla por `PATH`, entorno y una búsqueda de rutas absolutas en el guion, no con espacios de nombres.
- No hay activación real: systemd, journald, Docker, `nvidia-smi` y el binario en marcha siguen sin acreditarse.

## Tercera ronda: condiciones y límites

Luis votó el 2027-01-01 una ejecución supervisada, sin escrituras ajenas de archivos, interruptores ni unidades; después se borra el guion.

- A P1-1: el respaldo copia y coteja el ejecutable vivo; si compartía la ruta del binario instalado, repone esa copia.
- A P1-2: la recuperación conserva la última guardia en `actuar` y devuelve 2 con ambos modos.
- A P1-3: prepara y verifica cada archivo en el directorio de destino antes del renombrado atómico.
- B P2-4: proceso exige la unidad candidata con `ExecStart` de `bb-watch`; el integrador debe modificarla.
- B P1-1: desarmar la otra guardia durante la ejecución exige una escritura ajena simultánea, excluida por el voto.
- B P1-2: una edición simultánea del JSON puede perderse; está excluida por el voto.
- B P1-3: un drop-in creado después del respaldo puede borrarse; se excluyen escrituras ajenas y se usa sólo el último respaldo.
- B P1-4: `BASH_ENV` afecta al primer Bash si el entorno es hostil; el ensayo debe lanzarse desde un entorno confiable.
- A P2-1 y B P2-1: un respaldo o manifiesto manipulado y un respaldo antiguo pueden engañar la recuperación; se usa el último respaldo sin manipulación.
- A P2-2 y B P2-2: la entrada interna y el reemplazo del candado requieren manipulación externa, excluida por el voto.
- A P2-3: GPU no exige contenedores etiquetados y proceso no acredita una muestra nueva tras armar.
- B P2-3: los espacios en rutas pueden causar rechazo; no se acreditan todos los metadatos ni los enlaces en directorios padre.
- SIGKILL, corte de energía y persistencia en disco no se ejercitan en todas las fronteras.
