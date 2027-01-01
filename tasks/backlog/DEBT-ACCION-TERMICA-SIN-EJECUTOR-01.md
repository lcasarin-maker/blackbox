---
id: DEBT-ACCION-TERMICA-SIN-EJECUTOR-01
kind: task
domain: RUST
title: "bb-watch thermal no congela la carga pausable declarada ante calor sostenido"
status: open
severity: P1
origin: decision
created: 2027-01-01
efecto: codigo
tipo_tarea: delicado
madurez: lista
depende_de: []
owns: ["rust/watch/thermal.rs", "rust/watch/thermal_action.rs", "systemd/bb-watch-thermal.service", "tasks/backlog/DEBT-ACCION-TERMICA-SIN-EJECUTOR-01.md", "tasks/evidence/DEBT-ACCION-TERMICA-SIN-EJECUTOR-01/**"]
close_check: {"cmd": "cargo test --locked --bin bb-watch thermal && test -f rust/watch/thermal_action.rs", "expect": "exit_zero", "porque": "Falla hoy: bb-watch thermal no congela la carga declarada. Exige el módulo y sus pruebas; la activación en vivo se acredita aparte."}
consulta_mapa: "no crea pieza nueva: recupera en bb-watch la acción de tools/accion_termica.py"
---

Al pasar el vigilante térmico a `bb-watch`, `tools/accion_termica.py` quedó sin quien lo ejecute: sólo lo llama
`tools/aviso_termico.py`, que ninguna unidad corre. El productor sigue publicando `carga_pausable.json`.

## Decisiones vigentes

1. El productor vigente declara únicamente `app-bb-trabajo.slice`. La declaración `carga-pausable/1` autoriza sólo ese nombre exacto con `pausable: true` booleano. Las demás unidades se registran y se ignoran. El archivo debe ser regular, no enlazado y de hasta 64 KiB; un latido vencido se anota y no impide actuar.
2. El ejecutor guarda una intención en `accion_termica_intencion` bajo el directorio de datos antes de congelar. Contiene el `InvocationID`; el reemplazo es atómico. Si falla la escritura no congela y si el slice ya está congelado sin intención propia no lo adopta.
3. Con calor se comprueba que el slice esté activo y corriendo; se persiste la intención, se congela y se observa de nuevo. Con `normal` vigente se descongela si hay intención y se cierra sólo al confirmar que corre o desapareció. Un estado térmico inválido o vencido no cambia la congelación.
4. `--recover`, invocado por `ExecStopPost`, intenta descongelar la intención propia y restaurar la cuota, independientemente del estado térmico. Si falla la descongelación conserva la intención y devuelve error; el siguiente arranque vuelve a intentar conciliarla. Detener el servicio es el primer paso de la vuelta atrás.
5. El vigilante no congela si su cgroup está dentro del slice o no se puede leer. El registro admite sólo un archivo regular sin enlaces y con apertura no bloqueante; un fallo se informa en stderr y no bloquea la conciliación.
6. Cada comando tiene 3 s, un grupo de procesos propio y salida acotada. `TimeoutStopSec=60s` cubre aviso, cuota, cuatro llamadas calientes, espera y las recuperaciones de salida y de `ExecStopPost`, con tres llamadas de freezer y una de cuota cada una.
7. Se retiran la selección de scopes arbitrarios, las intenciones por unidad y su directorio, la rotación, el presupuesto por pasada, la limpieza de temporales abandonados y la validación de nombres ajenos. No se importan intenciones heredadas; la activación rechaza entradas anteriores pendientes.
8. Se conserva la condición de exclusividad sobre el slice: una congelación manual posterior a nuestra intención puede descongelarse al recuperar. La acción alcanza los procesos contenidos en el slice; no acredita el control de cargas ajenas.

## Activación y vuelta atrás

Tras integrar y obtener autorización de activación, compilar el binario de release y ejecutar `tasks/evidence/DEBT-ACCION-TERMICA-SIN-EJECUTOR-01/activation.sh activate <binario-nuevo> systemd/bb-watch-thermal.service`. El servicio debe estar en marcha: de su proceso se lee el directorio de datos, que queda guardado en el respaldo. Conserva la ruta del respaldo que imprime.

Para volver atrás, ejecutar el mismo guion con `rollback <directorio-de-respaldo>`, esté o no vivo el servicio. Salidas: 0, lo pedido quedó acreditado; 1, falló la activación y quedó acreditada la instalación anterior; 2, no acreditado, con órdenes manuales; 3, corte previo sin cambios; cualquier otra salida exige comprobar el servicio y usar el respaldo. Con una intención pendiente no repone el programa anterior y sale con 2. El detalle de la acreditación, el candado y las señales está en el README de la evidencia.

Los ensayos con sustitutos están en `tasks/evidence/DEBT-ACCION-TERMICA-SIN-EJECUTOR-01/test_activation.py`. No sustituyen la comprobación del efecto real ni autorizan activar, reiniciar o provocar calor.

## Cambios documentales para el integrador

Actualizar `SPEC.md` para atribuir la acción a `bb-watch thermal`, describir el slice exacto y su intención con `InvocationID`, el registro y el retiro del esquema y lista heredados. Actualizar `docs/OWNERSHIP.md` para asignar la acción al ejecutor Rust; `tools/accion_termica.py` queda como referencia no ejecutada por la unidad. Estas rutas quedan fuera del OWNS de esta ficha.

La acreditación supone que el entorno del servicio permanece estable entre la lectura y el arranque; un cambio externo en ese intervalo queda fuera de la activación supervisada.
La ejecución supervisada excluye escrituras simultáneas de terceros en archivos, interruptores y unidades.
El respaldo manipulado y el entorno hostil quedan fuera de esa ejecución.

## Límites conocidos y regla de uso

- El slice sigue congelado mientras la telemetría sea desconocida, por la decisión 3.
- Una descongelación fallida en el lazo seguida de pérdida de telemetría no se reintenta hasta que vuelva la telemetría o salga el servicio.
- La congelación y `ExecStopPost` con systemd real siguen sin probarse.
- Ejecutar el guion con stdout y stderr a un archivo regular.
