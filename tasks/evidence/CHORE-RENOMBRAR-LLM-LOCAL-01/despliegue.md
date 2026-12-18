# CHORE-RENOMBRAR-LLM-LOCAL-01: comandos de despliegue para Luis

Orden obligatorio: integrar primero blackbox a `master` (el `bin/bb` y `bin/bb-vigilante-motor` nuevos
llaman a `ai-llmlocal.service`) y después ejecutar los pasos. Ningún paso requiere sudo: las units son de
usuario y `/srv/ai/gateway` pertenece a `@BB_USUARIO@`. Si `docker` pide sudo, usa `sudo` sólo en ese comando.

Variables (ejecutar una vez en la misma terminal):

```
BB=~/projects/blackbox/adopted
B=~/scratch/llmlocal-$(date +%F) && mkdir -p "$B/gateway" "$B/systemd-user"
```

## 1. Respaldo previo

```
cp -a /srv/ai/gateway/. "$B/gateway/"
cp -a ~/.config/systemd/user/ai-nemotron.service ~/.config/systemd/user/ai-nemotron-vigilante.service ~/.config/systemd/user/ai-nemotron-vigilante.timer "$B/systemd-user/"
docker inspect nemotron-server > "$B/docker-inspect-nemotron-server.json"
curl -s localhost:8000/v1/models > "$B/v1-models-antes.json"
```

Salida esperada: `ls "$B/gateway"` lista `active_engine.json`, `main.py`, `admission_check_wrapper.sh`, `README.md`
y todos los `active_engine.json.bak-*`; `ls "$B/systemd-user"` lista las tres units; `v1-models-antes.json`
contiene `"id": "nemotron-local"`.

## 2. Parar lo viejo

```
systemctl --user stop ai-nemotron-vigilante.timer ai-nemotron.service
docker rm -f nemotron-server
```

Salida esperada: sin mensajes de error. Después:
`systemctl --user is-active ai-nemotron.service` imprime `inactive`, y `docker ps -a --filter name=nemotron-server`
no imprime filas. El servicio de chat queda caído desde este punto hasta el paso 5.

## 3. Copiar el gateway versionado

```
cp "$BB/gateway/main.py" "$BB/gateway/active_engine.json" "$BB/gateway/admission_check_wrapper.sh" "$BB/gateway/README.md" /srv/ai/gateway/
chmod +x /srv/ai/gateway/admission_check_wrapper.sh
```

Salida esperada: `diff -r "$B/gateway" /srv/ai/gateway` sólo muestra diferencias de `nemotron`→`llmlocal`
(`served_model_name`, `CONTAINER_NAME`, `SERVICE_NAME`). `grep -n served_model_name /srv/ai/gateway/active_engine.json`
imprime `"served_model_name": "llmlocal"`.

## 4. Units: instalar las nuevas y retirar las viejas

```
cp "$BB/systemd-user/ai-llmlocal.service" "$BB/systemd-user/ai-llmlocal-vigilante.service" "$BB/systemd-user/ai-llmlocal-vigilante.timer" ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user disable ai-nemotron.service ai-nemotron-vigilante.timer
rm ~/.config/systemd/user/ai-nemotron.service ~/.config/systemd/user/ai-nemotron-vigilante.service ~/.config/systemd/user/ai-nemotron-vigilante.timer
systemctl --user daemon-reload
```

Salida esperada: `disable` imprime los enlaces retirados (o nada); `systemctl --user list-unit-files | grep -i nemotron`
no imprime nada.

## 5. Arrancar lo nuevo

```
systemctl --user enable --now ai-llmlocal.service ai-llmlocal-vigilante.timer
```

Salida esperada: `systemctl --user is-active ai-llmlocal.service` imprime `active` en menos de 600 s
(`TimeoutStartSec=600`; la carga del modelo puede tardar). `docker ps --filter name=llmlocal` lista el contenedor `llmlocal`.

## 6. Verificación

```
curl -sf localhost:8000/v1/models | grep '"id": *"llmlocal"'
systemctl --user is-active ai-llmlocal-vigilante.timer
bb drift
```

Salida esperada: la primera línea imprime `"id": "llmlocal"`; la segunda, `active`; `bb drift` sin divergencias
sobre el gateway y las units. El canario de blackbox: ejecutar el comando que Luis use para el canario y dejar su salida.

## 7. Retirada (sólo tras verificar)

Los respaldos de `$B` se conservan. No se borra nada más. Para volver atrás: parar `ai-llmlocal*`, copiar
`$B/gateway/*` a `/srv/ai/gateway/` (la copia de `active_engine.json` con `served_model_name` `nemotron-local`
es la que devuelve el nombre viejo), copiar `$B/systemd-user/*` a `~/.config/systemd/user/`, `daemon-reload`,
y arrancar `ai-nemotron.service`. Esa vuelta reintroduce el nombre viejo y no está prevista como camino normal.

## Pendiente fuera de este despliegue

- `docs/atenea/politica-2.0.0/politica-atenea.json` (`nombre_servido`, `alias_compat`): se cambia en `main`
  cuando integre ATENEA-RONDA-LIMPIEZA-01.
- aequitax: worktree pendiente de `/etc/temis/host-supervisor.json` (sudo, Luis).
