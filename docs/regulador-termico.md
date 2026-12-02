# Regulador térmico de trabajos

El regulador lee el estado `bb-estado-termico/2` y la atribución top-10 de CPU de `atom-gpu-telemetry`; no lee sysfs. Conserva la lista de raíces permitidas (`orca-agents`, PTY de agente y `tools/heavy_job.py`) y solo actúa cuando identifica una carga de trabajo permitida. El actuador es `systemctl --user set-property --runtime bb-trabajo.slice CPUQuota=...`; nunca detiene ni termina procesos.

La cuota normal es 400 %. Con calor sostenido y zonas por encima de 88 °C, reduce un paso cada 30 segundos: 400 %, 200 %, 100 %. Mantiene la cuota durante la banda de histéresis. Cuando el estado térmico compartido vuelve a `normal` (por debajo de 80 °C), recupera un paso cada 30 segundos. Si falta el estado o su latido vence durante más de dos minutos, restaura 400 % y no vuelve a ajustar hasta recibir telemetría fresca. `SIGTERM`, `SIGINT`, el arranque y `ExecStopPost` también restauran 400 %.

## Qué cargas entran en el slice

`tools/heavy_job.py` puede colocar sus comandos en `bb-trabajo.slice` con `systemd-run --user --scope --slice=bb-trabajo.slice`. El cambio correspondiente para Delfos está preparado como parche separado; no forma parte de este repositorio ni se aplicó a Delfos.

Las sesiones de Orca las crea el proceso `orca-agents`. En la instalación consultada no encontré una opción por sesión para asignar su scope a un slice. Una sesión lanzada directamente por un comando controlado por el usuario puede entrar con `systemd-run --user --scope --slice=bb-trabajo.slice -- <comando-de-agente>`, pero eso no mueve sesiones existentes ni cambia el launcher de Orca. Mientras Orca no exponga esa configuración, el límite cubre `heavy_job.py` y las cargas que este lance; el regulador conserva la allow-list para identificar solo ese trabajo.

## Instalación

Luis puede instalar y activar ambas unidades así:

```sh
cd ~/projects/blackbox
mkdir -p ~/.config/systemd/user
cp adopted/systemd-user/bb-trabajo.slice ~/.config/systemd/user/
cp adopted/systemd-user/bb-regulador-termico.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now bb-trabajo.slice bb-regulador-termico.service
systemctl --user status bb-trabajo.slice bb-regulador-termico.service
systemctl --user show bb-trabajo.slice -p CPUQuotaPerSecUSec
```

Se espera que `bb-trabajo.slice` muestre estado `active` con cuota equivalente a 400 % (`CPUQuotaPerSecUSec=4s`) y que `bb-regulador-termico.service` muestre `Active: active (running)`. En calor sostenido, la propiedad cambia a 200 % (`2s`) y después a 100 % (`1s`). La unidad del regulador no se instala ni activa automáticamente.

Para inspeccionar el estado y la cuota que ajustaría sin invocar `systemctl`:

```sh
cd ~/projects/blackbox
python3 tools/regulador_termico.py --dry-run
```
