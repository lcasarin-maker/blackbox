---
id: FEATURE-RELOJ-PRUEBA-CALENTAMIENTO-ANTES-DE-MEDIR-01
kind: task
domain: GPU
title: "bb reloj --prueba: calentar antes de contar TFLOP/s y medir si el sesgo existe"
status: open
etapa: "4"
severity: P3
origin: asserted
satd_family: BLIND_INSTRUMENT
created: 2026-10-26
efecto: real
owns: ["tools/reloj_atascado.py", "tests/test_reloj_atascado.py", "tasks/backlog/FEATURE-RELOJ-PRUEBA-CALENTAMIENTO-ANTES-DE-MEDIR-01.md", "tasks/evidence/FEATURE-RELOJ-PRUEBA-CALENTAMIENTO-ANTES-DE-MEDIR-01/**"]
close_check: {"cmd": "python3 -m pytest -q tests/test_reloj_atascado.py -k calentamiento && sed -n '/^{/,/^}/p' tasks/evidence/FEATURE-RELOJ-PRUEBA-CALENTAMIENTO-ANTES-DE-MEDIR-01/ab.txt | jq -es 'length == 1 and (.[0] | (.veredicto == \"SESGO_MEDIDO\" or .veredicto == \"DENTRO_DE_LA_DISPERSION\") and .could_not_run == 0 and .no_corrio == [] and .n >= 3 and (.n | floor == .) and .reposo_segundos == 30 and .orden == [range(0; .n) | if . % 2 == 0 then (\"sin\", \"con\") else (\"con\", \"sin\") end] and (.sin.incompleto // false) == false and (.con.incompleto // false) == false and (.sin.tflops | length) == .n and (.con.tflops | length) == .n)'", "expect": "exit_zero", "porque": "Exige las pruebas del instrumento y el A/B real: lee el unico bloque JSON de ab.txt (salida literal de `bb reloj --ab 5`) y pide veredicto SESGO_MEDIDO o DENTRO_DE_LA_DISPERSION, sin corridas fallidas y con n cifras por brazo. COULD_NOT_RUN, sin JSON o con dos bloques sale en rojo."}
---

## Origen

El script del post [387029](https://forums.developer.nvidia.com/t/387029/1) hace 10 matmuls de calentamiento con
sincronizacion antes de cronometrar, y espera 3 s antes de muestrear el reloj ("let clocks ramp under load first").

## Hueco

`prueba()` en `tools/reloj_atascado.py` cronometra desde el primer ciclo y cuenta `hechos` desde ahi, rampa de reloj
incluida; solo descarta 2 s de las muestras de reloj (`filas[2:]`), no del conteo de TFLOP/s. Con una ventana de 15 s los
TFLOP/s podrian quedar sesgados a la baja. **Es una hipotesis: no esta medido.**

## Alcance

1. Medir primero: `bb reloj --prueba` con la GPU libre, N corridas con el codigo actual y N con calentamiento, mediana y
   dispersion de cada grupo, literal. Si la diferencia queda dentro de la dispersion, cerrar la ficha como `void_wontfix`
   con esas cifras; no se agrega codigo por una hipotesis sin efecto.
2. Si el sesgo existe: calentamiento (matmuls + `torch.cuda.synchronize()`) antes de arrancar el cronometro y de contar.

## Control negativo exigido

El A/B con las cifras literales. Sin GPU libre la medicion es `could_not_run`, y la ficha sigue abierta.

## Limite

Hardware unico (AI TOP ATOM sana, 77.4 TFLOPS posterior al arreglo). No dice nada sobre unidades atascadas.

## Avance 2026-10-30 (sigue ABIERTA: falta el A/B real)

Escrito el instrumento del A/B, sin cambiar la medicion por defecto:

- `prueba(segundos, calentamiento=0)`: los `calentamiento` matmuls y su `torch.cuda.synchronize()` van antes del cronometro
  y fuera de `hechos`; la salida declara `calentamiento` (una medicion sin calentar se distingue de una calentada). Por
  defecto 0, la de siempre: el sesgo sigue siendo hipotesis.
- `ab(n)` y `bb reloj --ab N`: N corridas sin y N con `CALENTAMIENTO_MATMULS` (10, como el script del hilo 387029),
  alternando el orden en cada par; mediana y rango (max - min) literales por brazo. Solo cuentan las corridas `SANO` con TFLOP/s y
  `tflops_valido: true`; una corrida con la GPU ocupada o que no pudo cargar va a `no_corrio` y el veredicto es
  `COULD_NOT_RUN` (sale 2), nunca una cifra. Con todo valido: `SESGO_MEDIDO` si la diferencia de medianas supera el mayor
  rango, `DENTRO_DE_LA_DISPERSION` si no. N < 3 es `COULD_NOT_RUN`.
- Pruebas `-k calentamiento` (5), con sus controles negativos: sin calentamiento el primer matmul corre bajo el cronometro;
  brazos sin diferencia real dan `DENTRO_DE_LA_DISPERSION`; una corrida con GPU ocupada deja el A/B en `COULD_NOT_RUN`.
  Fallan las 5 contra el modulo anterior; la mutacion `hechos = calentamiento` (contar el calentamiento) rompe 1 y la que
  quita la guarda de `tflops_valido` rompe 1.

Lo que falta (could_not_run, no corrido por el agente: carga la GPU, prohibido en esa sesion): con la GPU libre (motor
parado), `bb reloj --ab 5` (~2.5 min de carga). Pegar la salida aqui. Si sale `DENTRO_DE_LA_DISPERSION`, cerrar como
`void_wontfix` con esas cifras y dejar `calentamiento=0`; si sale `SESGO_MEDIDO`, poner `calentamiento=CALENTAMIENTO_MATMULS`
como defecto de `prueba` y cerrar `fixed`. El close_check (`-k calentamiento`) ya sale 0, pero el "porque" del close_check y el
control negativo de esta ficha exigen el A/B real: con solo las pruebas la ficha no se cierra.

## Voto de Luis 2026-11-26 (/vote): ejecutar al cerrar la sesión actual de Orca

- **Decidido:** dejar los comandos listos para ejecutarlos al cerrar la sesión de Orca.
- **Motivo:** evitar matar la sesión actual de `orca-ide` mientras se trabaja; se ejecuta en el próximo cierre/reinicio.
- **Descartado:** posponer sin fecha conservando el uptime actual sin probar `netconsole`, `watchdog` ni `bb reloj --ab 3`.

## Revisión ciega 2026-12-03: pendientes al integrar el PR #9

Corregir antes de cerrar esta ficha (el A/B `bb reloj --ab 5` con GPU libre sigue sin correr):

- `close_check`: depende de la línea marcador `ab_calentamiento_medido` en `ab.txt`; debe validar el veredicto del JSON
  (`SESGO_MEDIDO` o `DENTRO_DE_LA_DISPERSION`, sin `COULD_NOT_RUN`).
- `tools/reloj_atascado.py`, `ab()`: el segundo `if n < AB_MINIMO` es inalcanzable.
- `ab()` con `n < 0` devuelve un `could_not_run` negativo.
- Falta prueba del preflight con `ocupantes()` igual a `None`.

## Correcciones 2026-12-25 (sigue ABIERTA: falta el A/B real)

Resueltos los pendientes de la revisión ciega 2026-12-03:

- `ab()`: retirado el segundo `if n < AB_MINIMO`, que era inalcanzable.
- `ab()` con `n < 0`: `could_not_run` es 0 y el veredicto sigue siendo `COULD_NOT_RUN`.
- Añadida la prueba del preflight con `ocupantes()` igual a `None`. La guarda ya existía, así que pasa en la base; su control
  negativo es la mutación que trata `None` como GPU libre.
- `close_check` endurecido: ya no usa la línea marcador. Lee el JSON de `ab.txt`. Para medir, reemplazar `ab.txt` con la
  salida de `bb reloj --ab 5` (un solo bloque JSON; puede llevar líneas de texto alrededor).

Límite: el `close_check` valida el contenido, no la procedencia; un JSON completo escrito a mano también pasaría.


## Corrección del A/B 2026-12-26 (sigue ABIERTA)

Cada corrida usa un proceso nuevo de `bb reloj --prueba`, con 30 segundos de reposo previos, incluida la primera. El JSON declara el reposo y el orden; sólo se aceptan corridas `SANO` con TFLOP/s válidos. Los fallos de proceso, plazo o JSON producen `COULD_NOT_RUN`.

Para `bb reloj --ab 5`, el reposo suma 5 minutos y la carga nominal 2.5 minutos: al menos ~7.5 minutos más arranque y sobrecarga. El plazo máximo de cada proceso es 120 segundos, por lo que diez plazos agotados sumarían hasta ~25 minutos más sobrecarga. No se midió cuánto reposo basta para volver al estado frío; 30 segundos es una elección del instrumento, no una garantía. El A/B real sigue pendiente y no debe ejecutarse durante este encargo.

Una corrida `ATASCADO` ejecuta la captura de incidente habitual de `bb reloj --prueba`; el plazo de 120 segundos puede interrumpirla y dejarla incompleta.

## Corrección posterior a revisión (sigue ABIERTA)

La limpieza del grupo atiende señales sin interrumpir el arranque ni la limpieza, conserva señales ignoradas y limita la espera tras SIGKILL. El A/B rechaza TFLOP/s no finitos y booleanos y se detiene si el hijo no termina tras SIGKILL. Las pruebas del A/B entran en el filtro del close_check. El A/B real sigue pendiente de Luis.

## Cobertura adicional 2026-12-26 (sigue ABIERTA)

La prueba del close_check busca una única ficha bajo `tasks/` desde la raíz del repositorio y verifica la ruta antes de sustituirla. Los procesos de prueba cubren SIGHUP heredado e ignorado y SIGINT durante la limpieza tras SIGTERM; comprueban salida, restauración y ausencia de procesos vivos.

El rojo registrado contra `6b6707b7` contiene 13 casos fallidos: los cinco valores inválidos, las cuatro señales durante arranque, SIGHUP ignorado simulado, el plazo tras SIGKILL y los dos escenarios de señales con procesos reales. La búsqueda de ficha y el close_check pasan en esa base como caracterización: ejercitan la prueba y la ficha, no un comportamiento del módulo anterior. El A/B real sigue pendiente de Luis.

Una corrida ATASCADO puede dejar viva la unidad del informe de fallo, pues está fuera del grupo de procesos del hijo.

## Revisión independiente 2026-12-26: aprobada, con pendientes menores antes de cerrar (sigue ABIERTA)

Sujeto `4954ea59`, sin defectos que impidan integrar. Corregir antes de cerrar esta ficha:

- Un JSON del hijo anidado miles de veces lanza `RecursionError` y un `motivo` con un sustituto suelto lanza `UnicodeEncodeError`: ambos deben dar `COULD_NOT_RUN` y conservar las demás lecturas. Medido con sondas; por lectura, el hijo real no emite esas salidas.
- El `close_check` acepta lecturas nulas o de texto y `SESGO_MEDIDO` con cifras idénticas en ambos brazos.
- `ab` descarta el stderr del hijo sin diagnóstico y no contrasta el calentamiento devuelto con el pedido.
- Por lectura, sin ejecutar: en una corrida `ATASCADO`, un proceso lanzado con `sudo -n bb-root-run` no recibe el SIGKILL del usuario y puede sobrevivir al plazo. La corrida `ATASCADO` nunca cuenta como válida.
