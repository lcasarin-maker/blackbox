# Regulador térmico de trabajos

El regulador lee `bb-estado-termico/2` y la atribución top-10 de CPU de `atom-gpu-telemetry`; no consulta sysfs. Para decidir se basa en el estado `sostenida`/`sobre_100` del productor y exige `zonas_en_sostenida`. Baja `CPUQuota` de `app-bb-trabajo.slice` por pasos de 400 %, 200 % y 100 %, con 30 segundos entre cambios; vuelve a subir cuando el estado vuelve a `normal`. Ese estado depende de la ventana térmica y de la ausencia de una alerta absoluta, no de estar por debajo de 80 °C; 80 °C sólo gobierna la salida de la histéresis inmediata de `load_hot`. La atribución CPU y la allow-list se muestran como diagnóstico, pero no bloquean la reducción cuando la temperatura está sostenida.

`app-bb-trabajo.slice` queda dentro de `app.slice`; systemd crea `app-bb.slice` como segmento intermedio de la jerarquía. Así conserva los límites del slice padre y el ámbito del portero. `heavy_job.py` coloca cada carga en un scope de ese slice con `CPUQuota=400%` y `MemoryMax=16G`; el regulador cambia el tope agregado del slice. Los descendientes siguen dentro del mismo cgroup aunque llamen `setsid()` o `setpgid()`, así que el límite también cubre herramientas que crean grupos de procesos propios. Ningún proceso se pausa ni termina. Si el estado térmico falta, está vencido o no se puede interpretar durante más de dos minutos, el regulador restaura 400 % y espera telemetría utilizable. `SIGTERM`, `SIGINT`, el arranque y `ExecStopPost` también restauran 400 %.

## Qué cargas entran en el slice

El parche separado de Delfos cambia `tools/heavy_job.py` para ejecutar cada comando con `systemd-run --user --scope --slice=app-bb-trabajo.slice -p CPUQuota=400% -p MemoryMax=16G -- ...`. No usa `--wait` ni `--collect`, que son incompatibles con `--scope`. El parche está en `~/scratch/delfos/thermal-quota/heavy-job-slice.patch`; no se ha aplicado ni commiteado en Delfos.

Orca crea sesiones mediante `orca-agents`; no encontré una opción soportada por sesión para asignarlas a otro slice. Un comando de agente lanzado manualmente puede usar `systemd-run --user --scope --slice=app-bb-trabajo.slice -p CPUQuota=400% -p MemoryMax=16G -- <comando>`. Esto no mueve sesiones existentes ni cambia el launcher de Orca; hasta que Orca exponga esa opción, el slice cubre los trabajos que pasan por `heavy_job.py` y los comandos que se lancen explícitamente en él.

## Instalación

Luis puede instalar y activar ambas unidades así:

```sh
cd ~/projects/blackbox
mkdir -p ~/.config/systemd/user
cp adopted/systemd-user/app-bb-trabajo.slice ~/.config/systemd/user/
cp adopted/systemd-user/bb-regulador-termico.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now app-bb-trabajo.slice bb-regulador-termico.service
systemctl --user status app-bb-trabajo.slice bb-regulador-termico.service
systemctl --user show app-bb-trabajo.slice -p CPUQuotaPerSecUSec
```

Se espera que el slice muestre `Active: active` y `CPUQuotaPerSecUSec=4s`; el servicio debe mostrar `Active: active (running)`. En calor sostenido la cuota agregada pasa a 200 % (`2s`) y luego a 100 % (`1s`).

## Inspección sin cambios

`--dry-run` no invoca `systemctl` ni escribe el registro. La salida contiene el estado térmico, las raíces atribuidas y la cuota que se aplicaría; por ejemplo:

```json
{"candidates": [], "mode": "dry-run", "reason": "thermal_step_down", "slice": "app-bb-trabajo.slice", "temp_c": 90.0, "thermal_state": "sostenida", "would_set_cpu_quota_percent": 200}
```

La recuperación también admite simulación segura:

```sh
python3 tools/regulador_termico.py --dry-run --recover
```

Salida esperada:

```json
{"mode": "dry-run", "reason": "recovery", "slice": "app-bb-trabajo.slice", "would_set_cpu_quota_percent": 400}
```

## Reversión

Primero detén la regulación y restaura la cuota completa. Espera a que terminen los scopes de trabajo antes de detener el slice:

```sh
systemctl --user disable --now bb-regulador-termico.service
systemctl --user set-property --runtime app-bb-trabajo.slice CPUQuota=400%
systemctl --user list-units --type=scope --all
systemd-cgls app.slice
# Confirma que no haya scopes activos en app-bb-trabajo.slice antes de detenerlo:
systemctl --user stop app-bb-trabajo.slice
rm ~/.config/systemd/user/bb-regulador-termico.service
rm ~/.config/systemd/user/app-bb-trabajo.slice
systemctl --user daemon-reload
systemctl --user reset-failed
systemctl --user is-enabled bb-regulador-termico.service
```

No detengas el slice mientras `list-units` o `systemd-cgls` muestren scopes activos dentro de `app-bb-trabajo.slice`; espera a que todos terminen para evitar interrumpir trabajos. Después de borrar el archivo de la unidad, `systemctl --user is-enabled bb-regulador-termico.service` responde `not-found` (código de salida 4), y `systemctl --user is-active app-bb-trabajo.slice` responde `inactive` (código 3). Los trabajos vuelven al comportamiento del slice padre `app.slice` al terminar.

El estado `sostenida` exige una ventana completa de 60 muestras y una fracción caliente de al menos 80 %. La ventana cuenta lecturas desde 5 °C por debajo del umbral (89.8 °C con el umbral de 94.8 °C): el calor entre 88 y 89.8 °C nunca produce `sostenida`; bastan 48 lecturas calientes de las 60 de la ventana (80 %) para activarla. Una ventana vacía tarda aproximadamente cinco minutos en llenarse. Durante ese tiempo, `_motivo_estado_termico` admite carga si el estado sigue normal; la vía de temperatura absoluta sigue aplicando. `presupuesto_termico` no bloquea por sí solo toda lectura de 94.8 °C o más: si `_corroboracion` devuelve `descarta`, devuelve vacío. Por eso, con una zona `acpitz` caliente cuando el historial clasifica al GPU como ocioso (`gpu_power_w` < 60 W; lectura de zonas y tipo `acpitz`: `tools/atom_gpu_telemetry.py:452-463`; umbral y clasificación de GPU ocioso: `tools/atom_gpu_telemetry.py:199, 1103, 1183-1185`), la admisión puede seguir abierta sobre 94.8 °C hasta que cambie el estado térmico.
