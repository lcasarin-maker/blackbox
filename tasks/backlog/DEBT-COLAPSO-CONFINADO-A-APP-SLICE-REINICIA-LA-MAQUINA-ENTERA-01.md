---
id: DEBT-COLAPSO-CONFINADO-A-APP-SLICE-REINICIA-LA-MAQUINA-ENTERA-01
kind: debt
domain: GPU
title: "El 16-oct un atasco de memoria confinado a app.slice reinicio la maquina entera, motor incluido"
status: open
etapa: "4"
severity: P1
origin: detected
detector: {"rule": "bb reboot: el arranque 934fa20f termino con etiqueta COLAPSO_MEMORIA (bb-usable COLAPSO sostenido 300s, watchdog 6 min) mientras las muestras de bb dan PSI full 0.0 en docker.slice y system.slice y 45-57 solo en app.slice", "confidence": 0.9}
satd_family: BLIND_INSTRUMENT
created: 2026-10-16
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_atasco_confinado.py && grep -q '\"atasco_confinado\": \"actuar\"' ~/.local/share/blackbox/interruptores.json && grep -q '\"modo\": \"actuar\", \"clase\": \"confinado\"' ~/.local/share/blackbox/interruptores/atasco_confinado.jsonl", "expect": "exit_zero", "porque": "Todavia no existe: el arreglo debe agregar una prueba con control negativo de que bb-usable distingue un atasco confinado a una slice (PSI de app.slice alto, docker.slice y system.slice en ~0) de uno del host, y no deja de acariciar el watchdog de systemd por el primero. Hoy el selector no recoge ninguna prueba y pytest sale distinto de 0. REAPUNTADO 2026-10-21 (voto de Luis, boleta /cerrar-deuda): el check original apuntaba a tests/test_bb_usable.py y daba rc=5 (27 deselected), sin poder pasar nunca; las pruebas con control negativo viven en tests/test_atasco_confinado.py (28 passed). Ahora exige ademas modo `actuar` en interruptores.json y al menos una fila real en modo actuar con clase confinado: pasar a `actuar` cambia cuando reinicia la maquina y lo decide Luis."}
---

## Hueco
El 2026-10-16 a las 10:54:27 el watchdog de `bb-usable` (limite de 6 min) reinicio la maquina. El motor vLLM (contenedor del servidor local, hoy `llmlocal`) y todo lo demas cayeron con ella, y `bb` lo clasifico `COLAPSO_MEMORIA`. El atasco de memoria duraba 17 minutos (desde 10:37) y estaba **confinado a `app.slice`**: el motor y el sistema no tenian presion.

## Medido (evidencia: `tasks/evidence/DEBT-COLAPSO-CONFINADO-A-APP-SLICE-REINICIA-LA-MAQUINA-ENTERA-01/evidencia.txt`)
- Muestras de `bb sample` cada minuto, 10:37 a 10:55: `app.slice` con `memory.pressure full_avg10` de 25.8 a 56.0; `docker.slice` (el motor) y `system.slice` en 0.0 en TODAS. El PSI del host (`mem_full` 39 a 51) es el de `app.slice`.
- Hasta las 10:36 el PSI era ~0 con `app.slice` ya en ~38 GiB de su `memory.max` de 42 GiB (45097156608 B). El uso se quedo plano en ~38 GiB durante el atasco: no crecio.
- Los contadores `max` (5166044) y `oom_kill` (195) de `app.slice` NO cambiaron durante el atasco (son acumulados desde el arranque): no toco su tope en esa ventana.
- Al mismo tiempo el host marcaba `cpu_some` 31 a 71 % e `io_some` 23 a 37 %.
- `MemAvailable` del host 20 a 24 GB todo el rato (telemetria): la maquina no se quedo sin memoria.
- Lo que arranco justo antes (journal): 10:35:11 un `liberation_job` de la carga externa (`local_llm_grill_me.py`, usa el motor local); 10:35:21 la suite `pre-push` completa de otro proyecto privado (B); 10:43 trabajos `nice -n 10` de otro proyecto y de `_consolidacion` (jueces). Tres sesiones de otros proyectos figuraban `busy`. Ninguno era de blackbox: el push 70 de esta sesion habia terminado antes de las 10:33.
- `ESCALON` de `bb-usable` mato procesos python3 de scopes Claude a las 10:37:55, 10:42:56 y 10:47:56; el PSI no bajo.
- Los datos de esa madrugada: el archivo de muestras trae 377 bytes NUL (el corte abrupto).

## Quien estaba corriendo (medido: registros de origen de bb-usable, 10:42:26 y 10:48:57)
Mayores RSS por scope: `pytest` de un proyecto privado (A) bajo el portero (`bb-portero-suite-91364.scope`, 3 procesos) 6.9 a 5.8 GiB; `liberation_job.scope` del consumidor de conocimiento (`python3`, usa el motor local) 3.1 a 5.8 GiB; `un servicio de otro proyecto privado (C)` 3.8 GiB; un job de otro proyecto 2.7 GiB; el motor (`VLLM::EngineCore`, en docker.slice) 5.3 GiB. Suma de RSS de los mayores: ~15 a 20 GiB; el resto de los ~38 GiB de `app.slice` es cache de archivos (hoy: anon 16.7 GiB, file 20.8 GiB con `app.slice` en 40.3 de 43.0 GiB).
El portero SI vio y congelo una suite (raiz 91364, 10:34:57, `holgura de app.slice 3936744 kB < 4194304 kB`) y la dejo pasar ~27 s despues; su puerta mide la holgura con `memory.current`, que cuenta la cache, y por eso `app.slice` vive casi siempre a 1-4 GiB del tope.

## Inferido (NO medido)
Que el atasco fue contencion por jobs paralelos pesados dentro de `app.slice` (reclamo/swap/IO) y no por llegar al tope. No se capturo que tarea estaba atascada ni `memory.stat` (anon/file/shmem) ni la lectura de swap de `app.slice`.

## Por que importa
La respuesta (reinicio de toda la maquina) es desproporcionada a un atasco confinado: el motor llevaba horas sano y no tenia presion. `bb-usable` decide por el PSI GLOBAL de `/proc/pressure/memory`, que incluye el de `app.slice`.

## Que podria cerrarlo (decision de Luis, en boleta)
1. Que `bb-usable` compare el PSI por slice y, si el atasco esta confinado a `app.slice`, actue sobre `app.slice` (congelar o matar al mayor consumidor con senales ya probadas) en vez de dejar de acariciar el watchdog que reinicia todo.
2. Bajar la concurrencia de trabajos pesados en `app.slice` (el portero ya admite suites; aqui entraron jobs de otros proyectos).
3. Cambiar `app.slice` `memory.max`/`memory.high` para que reclame antes.
Cada una exige una prueba con control negativo antes de tocar el watchdog, porque un cambio ahi falla en silencio.

## Voto de Luis 2026-10-16 (las tres, multiseleccion)
1. `bb-usable` mira el PSI por slice. Se implementa tras el interruptor `atasco_confinado` (off/observar/actuar), empieza en `observar`: registra la clase del atasco y que habria hecho, y captura `memory.stat`, swap y presion de IO/CPU, SIN cambiar cuando se reinicia. `actuar` acaricia el watchdog solo mientras el atasco sea confinado y dure menos de `CONFINADO_MAX_S`; docker.slice o system.slice con presion lo devuelven al comportamiento de siempre. Limite declarado: sin una accion de alivio que funcione, `actuar` solo retrasa el reinicio (el ESCALON de bb-usable mato 3 procesos de 0.4-0.5 GiB sin bajar el PSI).
2. Frenar jobs pesados de otros proyectos. El portero ya gobierna las suites; lo que no gobierna son `liberation_job` (el consumidor de conocimiento), `otro proyecto privado (C)` y los jobs `nice` de otro proyecto, y su puerta usa `memory.current` (con cache). Cambiar la metrica exige recalibrar `HOLGURA_MIN_KB` contra las muestras: pendiente.
3. Bajar `memory.high` de `app.slice`: aplicado en caliente (`systemctl --user set-property --runtime`, no sobrevive al reinicio) como prueba reversible; ver el avance.

## Avance 2026-10-16 (misma tarde del reinicio)
- (1) `bin/bb-usable`: clasificacion por slice tras el interruptor `atasco_confinado`, `off` por defecto. `observar` registra en `$BLACKBOX_DATA/interruptores/atasco_confinado.jsonl` la clase, las presiones, que habria hecho y (cada 5 min) `memory.stat`, swap y presion de IO/CPU; `actuar` acaricia solo con atasco confinado y menos de 1200 s (`CONFINADO_MAX_S`, sin medir: `ponytail`). 29 pruebas en `tests/test_atasco_confinado.py`, 6 mutantes muertos, bloque nuevo 100 % cubierto. NO esta desplegado: `bb-usable` es una unidad de sistema que corre este archivo; hace falta `sudo systemctl restart bb-usable.service` y poner `atasco_confinado` en `observar` en `interruptores.json`. Pasar a `actuar` es decision aparte, con un atasco confinado visto en el registro.
- (3) `memory.high` de `app.slice` en 38 GiB, EN CALIENTE y sin persistir (`systemctl --user set-property --runtime`): en 2 minutos el slice bajo de 38.9 a ~35 GiB (cache), `high` conto 9347 eventos y la presion se quedo en 0.00. Un solo ensayo corto con el motor cargando; no demuestra nada sobre el atasco. Se pierde al reiniciar. Para fijarlo hay que escribir un drop-in; no se hizo.
- (2) Sin cambios de codigo: el hallazgo (la puerta del portero mide con `memory.current`, que incluye ~20 GiB de cache) pide recalibrar `HOLGURA_MIN_KB` contra las muestras antes de cambiar la metrica.

## Avance 2026-10-16 13:20: desplegado
- `bb-usable` reiniciado con el codigo nuevo (13:15:42, PID 1497378, sonda de referencia 30 ms) y `atasco_confinado` en `observar` en `interruptores.json`; `bb-usable` lee el modo y las presiones por slice (app 0.0, docker 0.0, system 0.0 -> `general`, sin atasco). Desde ahora cualquier atasco deja fila en `$BLACKBOX_DATA/interruptores/atasco_confinado.jsonl` con `memory.stat`, swap y presion de IO/CPU; la decision de pasar a `actuar` sigue pendiente de ver uno.
- `memory.high` de `app.slice` = 38 GiB persistente: drop-in `~/.config/systemd/user/app.slice.d/memory-high.conf` (copia en `adopted/system-config/`), `systemctl --user show app.slice -p MemoryHigh` = 40802189312. Efecto medido solo 2 minutos con el motor cargando (presion 0.00); sigue sin medirse contra un atasco.

## 2026-10-16 13:55: SEGUNDO atasco confinado, a ~30 s de reiniciar; `memory.high` de 38G suspendido (revertido)
- **Medido (muestras de bb por minuto + journal de bb-usable):** de 13:45 a 13:50 `app.slice` tuvo `memory.pressure full avg10` entre 65.6 y 69.0 (docker.slice y system.slice en 0.0), con el slice PEGADO a 38.0-38.1 GiB, que era justo su `memory.high`. Los eventos `high` subieron 2 521 489, 613 915, 873 434, 649 519 y 655 326 por minuto (el resto del dia: 0 a 36 000 por minuto, con PSI <= 2.9). `bb-usable` declaro COLAPSO y llego a la racha 17/10 (510 s); a las 13:50:49 dos sondas bajas cortaron la racha, unos 30 s antes de que expirara el watchdog de 360 s y reiniciara la maquina. `atasco_confinado` en `observar` registro `clase: confinado`, app 66.2-67.1, docker 0.0, system 0.0, `habria_acariciado` (sondas 6, 7, 8 de 40).
- **Lo que NO se sabe:** si `memory.high` CAUSO el atasco o solo lo agravo (el primer colapso, 10:37, ocurrio sin `memory.high`, con el slice en ~38 GiB y los eventos `high` en 0). Lo medido es la asociacion: la tasa de eventos `high` fue ~100 veces mayor que en el resto del dia exactamente durante el atasco.
- **Accion (reversible, sin sudo):** `systemctl --user set-property --runtime app.slice MemoryHigh=infinity` y el drop-in persistente reescrito neutro (`MemoryHigh=infinity`, con el motivo en el propio archivo; copia del anterior en `/tmp/claude-1000/memory-high.conf.antes`). Verificado: `memory.high = max` y el contador `high` dejo de crecer. El techo duro `MemoryMax=42G` sigue. Suspension con caducidad 2026-10-23; para reponer hay que medir antes (por ejemplo con un valor mas alto y el atasco registrado).
- **Los 8 OOM kills de `app.slice` desde las 11:28 NO son de la maquina:** son procesos python de 1 GiB (`anon-rss` 1045888-1046240 kB) en scopes con tope propio de 1 GiB (`Memory cgroup out of memory`), es decir, los topes de los scripts de analisis de esta sesion; no hay victimas de otras sesiones.

## Voto de Luis 2026-10-30 (boleta de /cerrar-deuda): mantener `observar`

- **Decidido:** `atasco_confinado` sigue en `observar`. No pasa a `actuar` hasta que exista una accion de alivio (rango de `FEATURE-ARBITRO-MEMORIA-UNIFICADA-POR-PRIORIDAD-01` y la escalera de `FEATURE-ESCALERA-CEDER-CONGELAR-DETENER-VERIFICADA-01`).
- **Por que:** sin alivio, `actuar` solo retrasa el reinicio (el escalon de `bb-usable` mato 3 procesos de 0.4 GiB sin bajar el PSI) y 1200 s (`CONFINADO_MAX_S`) no esta medido.
- **Descarta:** pasar a `actuar` ya (hasta 20 min de maquina inservible en vez de 6 si el atasco no se resuelve solo); cerrar como no se hara (cada atasco de `app.slice` reinicia la maquina con el motor dentro).
- **Efecto en esta ficha:** su `close_check` exige `"atasco_confinado": "actuar"` y por eso sigue fallando; queda bloqueada por las dos fichas de arriba.

## Voto de Luis 2026-12-01 (segunda ola de votos): mantener `observar`

- **Decidido:** `atasco_confinado` se mantiene en `observar` en `~/.local/share/blackbox/interruptores.json` hasta que Luis regrese.
- **Efecto en la cola:** se conserva el bloqueo de operador (`OPERADOR`) hasta que Luis vuelva y autorice el cambio de modo; su `close_check` sigue exigiendo `"atasco_confinado": "actuar"`.

## Medido 2026-12-25: el interruptor contradice el voto, sin efecto hoy

- `~/.local/share/blackbox/interruptores.json` (modificado por última vez el 2026-11-26) dice `"atasco_confinado": "actuar"`; los votos del 2026-10-30 y del 2026-12-01 mandan `observar`. No consta quién lo cambió. No se modificó.
- `bb-usable.service` está deshabilitado y es el lector de ese interruptor. **Antes de volver a habilitarlo hay que poner `atasco_confinado` en `observar`**, salvo voto nuevo de Luis.
- La parte del `close_check` que busca `actuar` en el archivo pasa por este desajuste y no acredita el cierre.

## Medido 2026-12-26 08:33-08:38: atasco sin reinicio que no cabe en `app.slice`

- PSI full del host por minuto: 12.96, 42.04, 32.16, 48.05, 50.73, 50.39; a las 08:39 bajó a 0.38. `app.slice` marcó 5.37 a 15.77; `docker.slice` y `system.slice`, 0.0.
- El swap libre llegó a 0 a las 08:34. `MemAvailable` se mantuvo en 32 GB o más, sin zombies, y el motor siguió vivo.
- `bb-usable` declaró COLAPSO a las 08:37:40 (clase `confinado`) y a las 08:38:10 lo clasificó `general`; dos lecturas bajas cortaron la racha a las 08:39:10. No hubo reinicio.
- La ventana queda en `FALSOS_POSITIVOS_CONOCIDOS`. El origen que los instrumentos no leen se sigue en `DEBT-PRESION-SLICE-ORCA-INVISIBLE-01`.
- El interruptor `atasco_confinado` está hoy en `observar`, conforme a los votos.
