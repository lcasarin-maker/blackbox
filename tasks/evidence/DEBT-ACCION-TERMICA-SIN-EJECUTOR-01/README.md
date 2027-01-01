# Evidencia de la acción térmica

La implementación limita la acción a `app-bb-trabajo.slice` y mantiene una intención bajo el directorio de datos. Las pruebas del módulo usan archivos y procesos sustitutos para distinguir la autorización por declaración, la persistencia anterior al `freeze`, la observación de las transiciones y la recuperación. También cubren un cgroup propio inaccesible, los registros enlazados o FIFO, el plazo por comando y la terminación del grupo de procesos.

El guion `activation.sh` activa una instalación o vuelve a un respaldo. Toma un candado exclusivo sin espera sobre el directorio de unidades de usuario antes de la primera comprobación y lo conserva hasta salir; `systemctl` no lo hereda. Antes de cambiar nada exige que el binario nuevo responda a `--help`, que `systemd-analyze` acepte la unidad y que el respaldo coincida por contenido con lo instalado. El respaldo guarda el directorio de datos del servicio y un manifiesto de sumas escrito al final.

La activación se acredita cuando el mismo PID sigue activo 8 s sin reinicios, ejecuta el binario instalado y su invocación registró un ciclo (`alert_state=` en el journal), con un plazo de 30 intentos. La restauración exige lo mismo salvo la línea del ciclo. Ante un fallo, o ante INT, TERM o HUP desde que detiene el servicio, restaura e ignora las señales repetidas. Nunca repone el programa anterior mientras quede una intención. Cada `systemctl` tiene plazo: 90 s para `stop` y 30 s para los demás.

| Salida | Significado |
|---|---|
| 0 | Lo pedido quedó acreditado: la activación o, con `rollback`, la vuelta atrás. |
| 1 | Falló la activación y quedó acreditada la instalación anterior. |
| 2 | No acreditado: avisa e imprime las órdenes manuales. |
| 3 | Corte previo sin cambios en binario, unidad ni servicio. |
| Otra | Comprueba el servicio y usa el respaldo para recuperar el estado. |

Tras un SIGKILL, `rollback <respaldo>` funciona con el servicio detenido y con el binario o la unidad dañados o ausentes. `rollback` restaura hacia el respaldo indicado y no crea otro.

## Ensayos

`/usr/bin/python3 -B test_activation.py` corre cada caso con `env -i`, un PATH que sólo contiene sustitutos y un proceso real de un programa de prueba compilado con `cc`; tarda cerca de medio minuto en paralelo. Aborta antes del primer caso si una orden peligrosa resuelve fuera de los sustitutos. El ensayo del demonio usa `target/debug/bb-watch`, que debe compilarse aparte antes de ejecutar la suite. Las cinco pruebas de `Defects` fallan contra el guion de `6098199a`; ese rojo se obtiene con `ACTIVATION_SCRIPT=<guion> ACTIVATION_BASE=1`.

No se instalaron unidades, no se reinició el servicio y no se ejercitó el freezer real. Quedan pendientes la revisión independiente, la integración y una activación autorizada. La comprobación con sustitutos no acredita el efecto real sobre systemd ni sobre una carga térmica.
