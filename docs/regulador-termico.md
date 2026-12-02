# Regulador térmico de procesos de agentes

El regulador consume el estado `bb-estado-termico/2` y la atribución top-10 de CPU que publica `atom-gpu-telemetry`; no lee sysfs por separado. Pausa un árbol permitido mientras el estado sea `sostenida` o `sobre_100`, y reanuda un árbol cada 30 segundos cuando Blackbox vuelva a `normal`. Los árboles con más de dos horas de pausa esperan a que la lectura compartida baje de 75 °C; un árbol bloqueado por ese tope no impide reanudar árboles más jóvenes.

Reconoce sesiones descendientes de `orca-agents`, PTY vinculados a una CLI agente o a una marca explícita de sesión, y procesos cuyo script ejecutado sea `tools/heavy_job.py`. Verifica la raíz, la pertenencia al árbol y el `starttime` antes de cada señal. Nunca señala los procesos protegidos por nombre o ejecutable exacto, incluidos el sistema gráfico y los componentes de control de Orca. También excluye las ramas descendientes de SSH, sudo, Tailscale, Docker, PostgreSQL, `retrieval_server.py` y vLLM. Registra las acciones en `~/.local/state/blackbox/thermal-governor.jsonl` y conserva PIDs, `starttime` y estado de señal en `~/.local/state/blackbox/thermal-governor.state.json`.

Si falta la telemetría térmica o vence su latido durante más de dos minutos, reanuda todo lo que había pausado y espera datos frescos antes de volver a pausar. No pausa shells interactivos ni grupos de procesos que estén en primer plano en un terminal; identifica el script Python después de sus opciones y resuelve el ejecutable y la ruta del script.

Cuando la raíz es `heavy_job.py`, el controlador y su carga se pausan y reanudan juntos; así su monitor no puede enviar un `SIGCONT` por su cuenta durante una pausa térmica.

`SIGTERM`, el arranque tras un fallo y `ExecStopPost` ejecutan la recuperación persistida. `--dry-run` muestra el estado compartido y los árboles que pausarían sin enviar señales ni escribir estado.

Para inspeccionar la selección antes de instalar:

```sh
cd ~/projects/blackbox
python3 tools/regulador_termico.py --dry-run
```

Para instalar y activar el servicio de usuario:

```sh
cd ~/projects/blackbox
mkdir -p ~/.config/systemd/user
cp adopted/systemd-user/bb-regulador-termico.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now bb-regulador-termico.service
systemctl --user status bb-regulador-termico.service
```

`enable` debe crear el enlace bajo `default.target.wants/`; `status` debe mostrar `Active: active (running)`. El servicio espera a `atom-gpu-telemetry.service`; si su estado térmico no está fresco, no inicia nuevas pausas. La unidad no se instala ni activa automáticamente por este cambio.
