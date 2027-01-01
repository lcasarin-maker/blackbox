---
id: FEATURE-RUST-BB-USABLE-CORTE-01
kind: task
domain: RUST
title: "Acreditar la paridad de bb-usable en Rust y preparar el cambio de su unidad, sin activarlo"
status: open
severity: P2
origin: decision
created: 2027-01-01
efecto: codigo
tipo_tarea: delicado
madurez: lista
depende_de: []
owns: ["rust/usable/**", "tests/usable_paridad.rs", "systemd/bb-usable.service", "tasks/backlog/FEATURE-RUST-BB-USABLE-CORTE-01.md", "tasks/evidence/FEATURE-RUST-BB-USABLE-CORTE-01/**"]
close_check: {"cmd": "cargo test --locked --bin bb-usable --test usable_paridad", "expect": "exit_zero", "porque": "Exige las pruebas del reemplazo; la activación en vivo se acredita aparte."}
consulta_mapa: "no crea pieza nueva: amplía un binario existente de rust/ o sólo dictamina"
---

Luis pidió el 2027-01-01 atender las cuatro olas de paso a Rust. Esta ficha no activa nada en el host: instalar binarios,
cambiar unidades vivas y retirar Python requieren su propio paso con permiso y vuelta atrás.

## Decisiones

Del coordinador (2026-12-31 / 2027-01-01, ronda 2, tras dos revisiones que rechazaron `ff3c8266`). Premisa corregida:
el hilo del latido hacía además trabajo que puede colgarse, y todo corría como root sobre archivos del usuario.

1. Hilo del latido: sólo PSI, sonda, decisión y `sd_notify`. Latencia de X, escalón, origen, mapa y escritura de JSONL
   van a hilos auxiliares con cola acotada que el latido no espera. Única excepción: en `actuar`, la caricia por atasco
   confinado exige el registro confirmado en 1 s; si no llega, se retiene. Un auxiliar atascado se anuncia en el journal
   y no cambia el latido.
2. El código del checkout no corre como root: el recolector de origen y `xset` (ruta absoluta) se lanzan con uid, gid y
   grupos del dueño del directorio de datos y entorno mínimo. Lo que ese usuario no puede leer queda sin recoger. Los
   hilos que escriben adoptan `setfsuid`/`setfsgid`; se retira la cesión de propiedad. `O_NOFOLLOW`, `O_NONBLOCK` y
   archivo regular.
3. La lista de protegidos incorporada rige siempre; el archivo del checkout sólo añade.
4. Señales por pidfd, revalidando inicio, UID completo, nombre, cgroup y protección. Grupo miembro a miembro, sin
   `killpg`. Inventario incompleto no señala a nadie. El mapa previo tiene 1 s; sin él la señal procede.
5. Subprocesos con plazo sobre lanzamiento, salida y terminación, salida con tope y grupo propio terminado y recogido.
   El JSON de origen se valida antes de guardarlo.
6. PSI de slices estricta: ausente, ilegible y cero son distintos.
7. El presupuesto de la vuelta cabe en `WatchdogSec` (abajo). `BB_USABLE_X_TIMEOUT_S` se limita a 5 s.
8. `ExecCondition` con `--self-check`: si el binario no corre o PSI y notificación no son utilizables, la unidad se
   omite con diagnóstico y sin reiniciar. Un fallo después de `READY` sigue reiniciando, como antes.
9. Ninguna prueba lee `/proc`, cgroups ni datos del host: bwrap o raíz sintética.
10. Activación con corte al primer error, respaldo nuevo por intento, mensajes del arranque actual, rearme acreditado y
    vuelta atrás sin sesión gráfica. El instalador no activa la unidad.

Del ejecutor, para reconfirmar:

- **Desviación de la 8.** La línea no es `ExecCondition=/usr/local/bin/bb-usable --self-check` sino
  `ExecCondition=/bin/sh -c '/usr/bin/timeout -s KILL 30 /usr/local/bin/bb-usable --self-check || exit 1'`. Medido con
  unidades de usuario: la forma literal deja la unidad **fallida** (y por tanto reiniciaría la máquina) si la condición
  muere por señal, sale 255 o agota el plazo. Reversión: quitar el envoltorio en la unidad y en la prueba.
- Dos auxiliares en vez de uno (`observer`: latencia, escalón, origen; `recorder`: atasco y mapa de colapso), para que
  una vuelta lenta del escalón no haga vencer el segundo de confirmación.
- El latido espera hasta 1 s al registro en los tres modos una vez alcanzado el corte; en `off` y `observar` no había
  caricia que retrasar.
- Quién es el dueño de los datos se pregunta en cada auxiliar, no en el hilo del latido: la base de usuarios y la ruta
  pueden colgarse.

## Presupuesto de la vuelta del latido

Entre una caricia y la siguiente, con todos los máximos:

| Tramo | Máximo | Cómo se acota |
|---|---|---|
| pausa | 30 s | `sleep` fijo |
| lectura de PSI | sin plazo propio | fichero del kernel, `O_NONBLOCK`, tope de 4 MiB |
| sonda de 64 MiB | 300 s | pasado ese valor no hay caricia; colgada, reinicia (es su función) |
| entregar trabajo a los auxiliares | 0 | `try_send` |
| confirmación del atasco confinado | 1 s | `recv_timeout` |
| líneas de journal | 0 | cola de 1024 con descarte contado |
| `sd_notify` | 5 s | plazo de escritura; si vence, se omite esa caricia |

30 + 300 + 1 + 5 = **336 s < `WatchdogSec=360`**: quedan 24 s para PSI y planificación
(`the_heartbeat_budget_fits_inside_the_watchdog`). La primera sonda tras `READY` no tiene plazo, como en Python.

## Qué sustituye y qué se descarta

Sustituye el demonio `bin/bb-usable` (1196 líneas) en `bb-usable.service` por el binario `bb-usable`. El `.py` no se
borra ni se edita: se retira después de la activación. En la ronda 1 la declaración se escribió al cerrar y sin
`/ponytail`; en la ronda 2 se corrió sobre `rust/usable/` antes de crear módulos.

Retirado en la ronda 2 dentro de `rust/usable/`: el comparador de patrones propio (ahora `fnmatch` de glibc), la cesión
de propiedad con `chown`, `killpg` y su señalador (ahora pidfd), la cola propia del mapa (ahora un auxiliar acotado) y
los dos bucles de espera de hijos (ahora uno). Los módulos pasan a nombres en inglés.

Descartado en la ronda 1, y por qué:

- La máquina paralela `step`/`Sample`/`Outcome` del prototipo: las pruebas la ejercitaban y `main` nunca la llamó.
- `default_protected_path`: instalado en `/usr/local/bin` no encontraba el fichero; la unidad fija `BB_USABLE_REPO`.
- La simulación: `PetInSimulation` pasa a `Pet`.
- No se porta `tools/origen_proceso.py`: el binario lo ejecuta por su CLI con plazo de 5 s. Ese módulo define el
  formato `bb-origen/1` y el enmascarado de secretos que lee `bb origen`. Consecuencia: el demonio necesita
  `/usr/bin/python3` y el checkout en ejecución.
- `tools/mapa_memoria.py` sí se porta (`rust/usable/memory_map.rs`); el `.py` sigue porque lo usan otras guardias.

Diferencias deliberadas con Python:

- `--help` y un argumento desconocido salen sin arrancar. `--self-check` es nuevo.
- `BB_USABLE_X_TIMEOUT_S` inválido vale 5 s y el máximo es 5 s. `xset` es `/usr/bin/xset` salvo ruta absoluta.
- Un `avg10` no finito cuenta como ilegible; la PSI de slices se rechaza entera si un campo está roto o repetido.
- La latencia y el escalón se escriben desde un auxiliar: su línea puede salir después de la de racha, y falta si la
  vuelta anterior no terminó. `bb status` daría FALTA con el auxiliar atascado aunque el latido siga.
- `sd_notify` que vence su plazo omite la caricia en vez de terminar el demonio.
- El grupo se señala miembro a miembro: un proceso que entre al grupo después del inventario no recibe señal.
- Origen y `xset` corren como el usuario: lo que él no pueda leer queda sin recoger; con datos de root no se lanzan.
- Cambian diagnósticos de origen y escalón y aparecen líneas nuevas (`auxiliary ...`, `stale PSI sample`,
  `journal lines dropped`). Los prefijos que otros leen se conservan literales.

## Consumidores de lo que escribe o lee

| Dato | Consumidores |
|---|---|
| journal `latencia del escritorio` | `bin/bb` (`status_usable`), `tools/verifica_bb_usable_mide_latencia.sh` |
| journal `[bb-usable] COLAPSO:` y resto de líneas | `tools/calibra_psi.py`, `tools/hitos_incidente.py` |
| `$BLACKBOX_DATA/origen/<día>.jsonl` | `tools/origen_proceso.py leer` (`bb origen`), poda de `bb sample` |
| `$BLACKBOX_DATA/escalon/<día>.jsonl` | poda de `bb sample`, lectura humana en fichas |
| `$BLACKBOX_DATA/interruptores/atasco_confinado.jsonl` | lectura humana y fichas de colapso |
| lee `interruptores.json`, `data/procesos_protegidos.json`, `data/rangos_memoria.json`, `tools/origen_proceso.py` | — |

La tabla conducta por conducta y lo que hace systemd en cada fallo están en
[`paridad.md`](../evidence/FEATURE-RUST-BB-USABLE-CORTE-01/paridad.md); las salidas y el trato de cada hallazgo, en
[`recibo.md`](../evidence/FEATURE-RUST-BB-USABLE-CORTE-01/recibo.md).

`BB-USABLE-DEMORA-REINICIO-01` no queda contradicha: se conservan `WatchdogSec=360` y el reinicio por caricia
retenida, y no se envía `WATCHDOG=trigger`. Tras este corte, su cambio va en la rama `Retain` de `Streak::collapse`
(`rust/usable/main.rs`), no en el Python.

## Para el integrador

`Cargo.toml` no cambia. La integración necesita esto, fuera del OWNS de la ficha, en el mismo lote:

1. Copia adoptada y su prueba (sin esto `test_drift_bb_usable_rinde_igual_que_enable_privileged` queda rojo):

   ```bash
   cp systemd/bb-usable.service adopted/system-config/etc_systemd_system_bb-usable.service
   sed -i 's|and f"ExecStart={home}/projects/blackbox/bin/bb-usable" in instalada|and "ExecStart=/usr/local/bin/bb-usable" in instalada|' tests/test_bb_bash.py
   ```

   Hasta la activación, `bb drift` marcará esta unidad como divergente: es el estado real.

2. `enable-privileged.sh`, sección 5: **no activa** la unidad, no la instala sin un binario idéntico al compilado del
   candidato y no pisa la unidad anterior. Esto último importa: la unidad ya está `enabled`, así que reemplazar el
   archivo la activaría en el siguiente arranque. Sustituir el bloque `if [ "$DRY" = 0 ] … fi` y sus dos `echo` por:

   ```bash
   destino=/etc/systemd/system/bb-usable.service
   if [ "$DRY" != 0 ]; then
     echo "  [dry-run] instalaria $destino sin activarlo"
   elif ! cmp -s "$SELF_DIR/target/release/bb-usable" /usr/local/bin/bb-usable; then
     echo "  bb-usable: /usr/local/bin/bb-usable no es el compilado de este checkout: no se instala la unidad" >&2
   elif [ -e "$destino" ] && ! grep -q '^ExecStart=/usr/local/bin/bb-usable$' "$destino"; then
     echo "  bb-usable: sigue la unidad anterior; el cambio se hace con la activacion de su ficha" >&2
   else
     sed -e "s|@BB_HOME@/projects/blackbox|$SELF_DIR|g" -e "s|@BB_HOME@|$HOME_DUENO|g" \
         "$SELF_DIR/systemd/bb-usable.service" > "$destino"
     systemctl daemon-reload
     echo "  bb-usable: unidad instalada, sin activar"
   fi
   ```

   Consecuencia a decidir: en una máquina nueva la sección deja de armar el vigilante; se arma con la activación.

3. `SPEC.md`, fila de `rust/usable/main.rs` en el inventario:

   ```
   | `rust/usable/main.rs` | Vigilante de usabilidad en Rust (binario `bb-usable`): PSI sostenida, sonda, escalón, atasco confinado, origen y mapa de memoria; retira el latido del watchdog. Activación pendiente. | `tests/usable_paridad.rs` |
   ```

   y en la tabla de despliegue:

   ```
   | `rust/usable/` en `/usr/local/bin/bb-usable` | el binario que ejecuta `bb-usable.service` tras activarlo. Cuelgue. |
   ```

## Activación

No ejecutada. Con el candidato integrado, la activación y su vuelta atrás automática están en
[`activate.sh`](../evidence/FEATURE-RUST-BB-USABLE-CORTE-01/activate.sh). Comprueba el SHA completo,
el árbol íntegro limpio y la misma invocación al rearmar; una falla dentro de la ventana intenta restaurar
y acreditar la vigilancia anterior. Ejecutar desde una consola de texto o SSH:

```bash
bash tasks/evidence/FEATURE-RUST-BB-USABLE-CORTE-01/activate.sh <SHA-integrado-completo>
```

Para restaurar después una copia anunciada por el guion: `bash tasks/evidence/FEATURE-RUST-BB-USABLE-CORTE-01/activate.sh --rollback <respaldo>`.

El arranque reintenta `READY` sin plazo cuando la cola está llena; `TimeoutStartSec=infinity` evita que
systemd falle la unidad antes de que el vigilante esté listo. El self-check conserva su plazo propio.
Un error previo a `READY` que no sea saturación, si aparece después del self-check, termina el proceso
y provoca el reinicio por `FailureAction`, igual que antes. El guion limita la espera de arranque y, si
sigue `activating`, pide detener la unidad antes de restaurar el respaldo. La activación toma el candado
sin espera; la vuelta atrás espera hasta 50 s por una orden con efectos pendiente y avisa antes de esperar.

El escalón conserva la hora original de lectura de PSI, descarta muestras de
más de 30 s y vuelve a comprobar la PSI global y la ocupación de la slice después del mapa y la captura.
Si cedieron o son ilegibles, no señala ni consume el enfriamiento.

Hallazgos restantes de ronda 2: el límite de `spawn` y los descendientes que abandonan el grupo quedan
pendientes porque requieren rediseñar el aislamiento de subprocesos; la validación profunda del origen
queda pendiente porque no interviene en la selección; los diagnósticos heredados en español se conservan
por compatibilidad con consumidores y se revisarán por separado.

Condiciones de activación votadas (2027-01-01): la coordinación ejecutará `activate.sh` una sola vez,
bajo supervisión y sin que nadie más toque esos archivos, interruptores ni unidades; después el guion se
borra. Correcciones de ronda 4 en `activate.sh`: `HUP`, `INT` y `TERM` disparan la vuelta atrás automática
incluso en las esperas largas y se ignoran si se repiten durante ella; todo final con la ventana abierta
restaura o anuncia el fallo; la instalación y la reposición usan copia verificada en el mismo directorio y
renombrado atómico (`mv -Tf`); la vuelta atrás comprueba el contenido de unidad y binario y sólo retira
`00-activation.conf` tras acreditar la unidad anterior `active` con su `ExecStart`.

El muestreo de latido durante 45 s puede rechazar una ejecución sana: el presupuesto de vuelta alcanza 336 s.

Fuera del alcance de `activate.sh` (anotados sin código nuevo bajo las condiciones votadas):

- Escritura ajena simultánea sobre la unidad, el drop-in o el binario fuera del candado de activación.
- Respaldo en `/var/backups/bb-usable.*` manipulado, borrado o con `execstart` alterado externamente.
- Entorno hostil (sustitución de `PATH`, enlaces plantados en rutas privilegiadas o `SIGKILL` dirigido al guion durante la vuelta atrás).

## Seguimiento (P2 de código de ronda 3)

- **Condición previa destacada: corregir el tope de caricias confinadas antes de pasar `atasco_confinado` a `actuar`** (A-r3 P2-2, `rust/usable/live.rs:319-325`): una confirmación tardía (>1 s) devuelve `(Retain, 0)` y reinicia el contador de 40 caricias, alargando el tope de 20 min; sólo afecta al modo `actuar`.
- A-r3 P2-1 / B-r3 P2-1 (`rust/usable/live.rs:82-91, 281-283`, `rust/usable/ladder.rs:253-258`): descartar una muestra de PSI antigua o por cola ocupada no reinicia `high_since`, por lo que una bajada oculta durante un atasco >30 s permite completar los 60 s con la siguiente muestra alta (mismo hueco que Python).
- A-r3 P2-3 (`rust/usable/confinement.rs:316, 365`): el plazo de confirmación se comprueba antes de escribir el JSONL y no después, de modo que una escritura >1 s puede anotar `"accion":"acaricia"` aunque el latido haya retenido.
- A-r3 P2-4 (`rust/usable/worker.rs:98-109`, `rust/usable/live.rs:281-283`): un auxiliar colgado durante `init` informa `busy_for() == None` y omite turnos sin anunciarlo en el journal.
- A-r3 P2-5 (`tests/usable_paridad.rs:2639`): cuatro mutantes sobreviven a la suite (caricia vencida termina el demonio; caricia espera 400 s con cola llena; decisión tardía de confinamiento registra caricia; cola de turnos permitida).
- B-r3 P2-2 (`rust/usable/main.rs:301`): `eprintln!` puede entrar en pánico (salida 101) si stderr o journal fallan al avisar de cola llena antes de `READY`.

## Sin comprobar

- Nada corrió bajo el systemd del sistema: `READY`, watchdog, `FailureAction`, `ExecCondition` y
  `ConditionFileIsExecutable` en vivo. `ExecCondition` se midió con unidades de usuario inertes.
- La bajada real de root al usuario (`setuid` en hijos, `setfsuid` en hilos): sin privilegio sólo se comprobó que, si
  no puede bajar, no lanza nada ni escribe. La comprobación de hilos durante la activación la acredita.
- La rama que rechaza rutas que cruzan de usuario sólo se probó simulando euid 0.
- Ningún estancamiento real de memoria; el escalón no eligió un scope real (la señal real sólo mató a un hijo de la
  prueba).
- El mapa de memoria contra cgroupfs real y `xset` contra un servidor X real.
- La activación y vuelta atrás se ensayaron con sustitutos; no se ejecutaron en vivo. Queda sin acreditar
  si detener con SIGTERM una unidad `activating` evita el estado `failed` y su `FailureAction`. El fragmento
  del instalador no se ejecutó.
