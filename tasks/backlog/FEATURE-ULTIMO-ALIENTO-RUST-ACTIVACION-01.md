---
id: FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01
kind: task
domain: RUST
title: "Guion de activación de la captura en Rust, ensayado con sustitutos y sin ejecutar"
status: open
severity: P2
origin: decision
created: 2027-01-01
efecto: codigo
tipo_tarea: delicado
madurez: lista
depende_de: ["FEATURE-RUST-ULTIMO-ALIENTO-01"]
owns: ["tasks/backlog/FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01.md", "tasks/evidence/FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01/**", "tasks/backlog/FEATURE-RUST-ULTIMO-ALIENTO-01.md"]
close_check: {"cmd": "bash tasks/evidence/FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01/rehearsal.sh", "expect": "exit_zero", "porque": "Ejercita el mismo activate.sh contra órdenes sustitutas, fallo por fallo; la activación en vivo se acredita aparte."}
consulta_mapa: "no crea pieza nueva: guion de evidencia para activar un binario que ya existe"
---

El bloque de activación de `FEATURE-RUST-ULTIMO-ALIENTO-01` fue rechazado en revisión: podía salir sin restaurar el
escritor y no acotaba la interrupción. Esta ficha lo sustituye. **Nada se ha activado**: ejecutar el guion en el host
requiere integrar el port y permiso de Luis para `sudo`.

**Alcance (decisión de Luis, 2027-01-01):** el guion se ejecuta una sola vez, bajo supervisión de la coordinación, sin
que nadie más toque sus archivos, interruptores ni unidades, y después se borra.

## Cómo se usa

La coordinación ejecuta el guion con stdout y stderr dirigidos a un archivo regular: una terminal que deja de drenar puede impedir la vuelta atrás. Si el guion se cuelga, lo mata con SIGKILL y ejecuta `--rollback` con la ruta del respaldo.

Desde la raíz del checkout integrado, como usuario normal (el guion pide `sudo` y no se invoca con `sudo`):

```bash
bash tasks/evidence/FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01/activate.sh
```

Salida esperada, con rc 0:

```text
backup: /var/lib/blackbox/ultimo-aliento.XXXXXX (binary existed before: no)
if this run is killed: bash …/activate.sh --rollback /var/lib/blackbox/ultimo-aliento.XXXXXX
relief accepted: PID N, sequence S; capture gap X.XX s (monotonic, upper bound)
ring wall-clock difference: Y.YY s
```

| rc | Significado | Qué hacer |
|---|---|---|
| 0 | Relevo acreditado | Comprobaciones de abajo |
| 1 | Sólo la vuelta atrás acreditada; corre el escritor anterior | Leer los pasos fallidos y el motivo |
| 2 | Vuelta atrás **no** acreditada | Actuar ya: el guion imprime las órdenes manuales |
| otro | Corte previo, servicio intacto (3 en guardas, 64 en argumentos) | Corregir y repetir |

`--rollback <dir>` repite la vuelta atrás con las mismas comprobaciones: rc 1 es su éxito, rc 2 su fallo y 3 significa
que no se tocó nada (registro inservible o candado ocupado).

Los códigos de la tabla sólo valen junto al mensaje del guion. Dos casos salen por otra vía:

- rc 1 sin `ROLLBACK ACCREDITED` ni `relief accepted`: falló `sudo` antes de arrancar el proceso privilegiado y no se
  tocó nada.
- rc 137 (SIGKILL) o corte sin mensaje final: el estado es desconocido. Correr `--rollback` con la ruta de
  `/var/lib/blackbox/ultimo-aliento-last-backup`; si rechaza por candado, repetir a los pocos segundos.

## Qué hace

1. Se eleva con `sudo` a un solo proceso y toma un candado sin espera (`/run/bb-ultimo-aliento.activate.lock`). Sólo
   las órdenes que modifican archivos lo heredan y lo conservan mientras vivan: tras un SIGKILL, `--rollback` se
   rechaza hasta que termine la escritura pendiente. Los servicios no lo heredan.
2. Sin tocar el servicio: compila como el usuario, comprueba `--help`, verifica la unidad candidata sobre una copia,
   exige servicio activo y sello propio y fresco, y respalda unidad y binario verificando su contenido. Si el escritor
   ya es `captura-observacion`, respalda el ejecutable en marcha (`/proc/PID/exe`), no el archivo de su ruta.
3. Deja `record` (huellas y ejecutable anterior) en el respaldo y su ruta en
   `/var/lib/blackbox/ultimo-aliento-last-backup`.
4. Relevo: coloca binario y unidad (copia verificada y renombrado), `daemon-reload`, y toma el plazo único de **10 s**
   justo antes de `restart`. Acepta si el ejecutable, el sello propio y una secuencia que avanza se comprueban dentro
   del plazo. Tras leer el segundo sello comprueba otra vez que la unidad sigue activa con el mismo PID y ejecutable.
5. Ante cualquier fallo, o INT, TERM y HUP, vuelve atrás ignorando más señales: intenta todos los pasos y sólo
   acredita si unidad y binario coinciden con el respaldo y el ejecutable anterior avanza, con la misma segunda
   comprobación. Plazo propio de 20 s, 8 s por paso y 2 s mínimos para que ninguno quede sin intentarse.
6. Si no logra acreditarla, imprime las órdenes manuales: huellas de las copias, restauración y dos lecturas del escritor
   recuperado (unidad activa, mismo PID en systemd, su ejecutable y un sello propio cuya secuencia avanza).

El hueco se mide con `/proc/uptime`, desde antes de detener al anterior hasta observar la primera muestra nueva; es una
cota superior. La diferencia de reloj civil del anillo sólo se informa.

## Después de activar

Sólo lectura:

```bash
jq '{pid,mlock,errores,atrasos,fsync,ausente:.ultima.ausente,edad:.ultima.sensors_age_s}' /run/bb-ultimo-aliento/estado_maquina.json
# mlock "ok"; errores 0/0; fsync.errores 0; ausente sólo hwmon si la máquina no expone power/in/curr
grep -E '^Vm(RSS|Lck|HWM)|^Threads' "/proc/$(systemctl show -p MainPID --value bb-ultimo-aliento.service)/status"
# 3 hilos; VmLck distinto de 0; VmRSS bajo MemoryMin=48M
journalctl -u bb-ultimo-aliento.service -n 20 --no-pager      # sin errores
```

El script Python sigue en `/usr/local/lib/blackbox/` y abre el mismo anillo. Después del siguiente reinicio, comprobar
que `tools/reboot_verdict.py` no declara `anillo_ultimo_aliento` en `no_se_pudo_leer`.

## Límites declarados

- Un proceso en espera ininterrumpible (estado D) no muere al vencer el plazo: el guion espera a que el kernel lo
  devuelva y ningún plazo de espacio de usuario lo evita.
- Matar `systemctl` al vencer el plazo no cancela el trabajo ya encolado en systemd; la vuelta atrás pide otro
  reinicio y comprueba el resultado.
- SIGKILL o un corte eléctrico no se atrapan: correr `--rollback` **antes** de repetir la activación, porque una nueva
  corrida respaldaría como anterior lo que quedó instalado.
- La acreditación vale para el instante comprobado: un escritor que caiga después no se detecta.
- Tras un SIGKILL, un `systemctl` pendiente no retiene el candado (no modifica archivos); la vuelta atrás pide su propio
  reinicio y comprueba el resultado.
- Con la terminal perdida no se ven los mensajes; el resultado queda en `<respaldo>/outcome`.
- La vuelta atrás reinicia el escritor anterior aunque no hubiera llegado a detenerse (hueco breve), y si falla su
  `daemon-reload` sale con 2 aunque el escritor esté bien.
- Del escritor Python no se copian intérprete ni script: la activación no los toca y tras volver atrás corre lo que
  haya en esas rutas.
- El guion no usa sustitución de órdenes: con bash 5.2.21, una señal atrapada dentro de `$(...)` puede dejar el shell
  girando sin ejecutar la vuelta atrás (medido en `bash-signal-hang.py.txt`).

Fuera del alcance votado, sin código:

- El candado excluye otra corrida del guion, no un `systemctl`, `install` o edición manual simultáneos.
- Quien altere a la vez una copia y su `record` engaña a la comprobación por huella.
- El guion no sanea un entorno de invocación hostil (`PATH`, `BASH_ENV`, funciones exportadas).
- Cambiar `target/` o `systemd/` del checkout durante la corrida instala lo que encuentre.

## Ensayo

`rehearsal.sh` ejecuta el mismo `activate.sh` con entorno vacío, `PATH` compuesto sólo de sustitutos y un testigo que
falla ante cualquier orden sin sustituto. Inyecta un fallo en cada orden posterior al inicio del relevo, también en la
vuelta atrás, y cubre sello, secuencia, plazo, reloj, respaldos, señales, SIGKILL con `--rollback`, escrituras
pendientes, cambios del escritor tras su segundo sello, órdenes manuales y candado. El bloque
anterior (`previous-block.sh`) queda como control negativo. Recibos en `recibo.md`.

## Sin comprobar

- Nada se ejecutó con `sudo`, `systemctl` ni `install` reales: la elevación, la compilación como el usuario desde el
  proceso root, la entrega de Ctrl-C y HUP a través de `sudo`, `timeout` sobre `systemctl`, la copia de
  `/proc/PID/exe`, el límite de reintentos de systemd y el comportamiento bajo carga.
- `systemd-analyze verify` sólo sin privilegios, sobre una copia.
- El cuelgue de `$(...)` se midió con un bucle mínimo y se vio una vez en una copia del guion. La prueba de señales al azar (`signal-stress.sh.txt`)
  tampoco lo reprodujo con la versión anterior, así que por sí sola no acredita la corrección.
