# AI TOP ATOM inference gateway — L3 contract

Formalizes the "remaining concrete Fase 2 step" from the architecture plan:
before this, `ai-llmlocal.service` ran `docker run vllm/vllm-openai ...` with
every flag hardcoded inline in the systemd unit — swapping engines meant
editing the unit file and knowing that engine's flag syntax by hand.

## The contract

- **Endpoint**: `http://127.0.0.1:8000/v1` — OpenAI-compatible (chat completions,
  models list). Loopback only, never `0.0.0.0` — fail-closed by construction
  (see H4 in the project plan: every AI service on this box binds to
  `127.0.0.1`, external reachability is Netbird's job, not this gateway's).
- **One model served at a time today.** `active_engine.json` names it.
- **Consumers never change.** Aequitas_OS, Office2Office, Antigravity,
  `ai_top_atom_dgxspark` itself — all point at `127.0.0.1:8000/v1` and a
  fixed `served_model_name`. Swapping the engine or model behind that address
  is this gateway's problem, not theirs.

## Superficie de red interna (H4 — hallazgo negativo documentado, 2026-07-30)

Dos cosas distintas escuchan en esta caja cuando corre vLLM. Solo una es
arreglable por configuración; la otra no lo es, y queda documentada aquí para
que nadie vuelva a gastar la investigación.

### 1. El servidor de API — ARREGLADO en config, pendiente de reinicio

`active_engine.json` traía `"host": "0.0.0.0"`, contradiciendo el contrato que
este mismo README declara arriba ("Loopback only, never `0.0.0.0`"). Medido el
2026-07-30: `ss -tlnp` mostraba `LISTEN 0.0.0.0:8000`. Cambiado a
`"host": "127.0.0.1"`. Evidencia de que es seguro: todas las conexiones
establecidas al puerto 8000 en ese momento venían de `127.0.0.1`, y ningún
consumidor del repo referencia `192.168.100.10:8000`.

### 2. `VLLM::EngineCore` en un puerto alto — NO tiene arreglo por configuración

Medido en vLLM 0.25.1 / torch 2.11.0: el proceso `VLLM::EngineCore` escucha en
`*:<puerto efímero>` (wildcard, dual-stack). El puerto cambia en cada arranque
— `33011` el 2026-07-30, `56431` el arranque anterior. **No es un socket de la
API ni de ZMQ**: es el `TCPStore` de `torch.distributed`. Traza exacta:

- `vllm/v1/executor/uniproc_executor.py:73` (la ruta de TP=1, la nuestra) hace
  `get_distributed_init_method(get_ip(), get_open_port())`.
- Eso produce `tcp://<IP>:<puerto>`, confirmado en el journal del servicio:
  `parallel_state.py:1607 ... distributed_init_method=tcp://192.168.100.10:33011`
  — puerto idéntico al listener wildcard del EngineCore.
- `torch.distributed.init_process_group(init_method=...)` levanta ahí un
  `TCPStore` maestro.

**Por qué `VLLM_HOST_IP` / `VLLM_LOOPBACK_IP` no lo resuelven** (probado, no
supuesto):

- `VLLM_LOOPBACK_IP` solo se lee desde `vllm/v1/executor/multiproc_executor.py`
  (TP>1). Con `tensor_parallel_size=1` ese código nunca corre.
- `VLLM_HOST_IP` sí cambia la dirección *anunciada* (verificado en la imagen:
  `get_ip() -> 127.0.0.1`, `distributed_init_method -> tcp://127.0.0.1:...`),
  pero **no cambia a qué interfaz bindea el `TCPStore`**. Prueba directa
  creando un `TCPStore(host, port, 1, True)`: con `host='127.0.0.1'` el socket
  resultante sigue siendo `::` (wildcard), tanto en torch 2.13 (host) como en
  torch 2.11 (imagen de producción). Corolario observado: el `TCPStore` levanta
  el servidor incluso pidiendo una IP que no existe en esa netns.
- Es comportamiento conocido y asumido upstream. La guía de seguridad de vLLM
  lo dice explícitamente: "When vLLM uses TCP initialization, PyTorch creates a
  `TCPStore` that, by default, listens on all network interfaces", y su única
  mitigación recomendada es firewall + segmentación de red + fijar
  `VLLM_HOST_IP`. No ofrece bind a loopback.
  Fuente: <https://docs.vllm.ai/en/stable/usage/security/>

**Qué se hizo entonces**: se agregó el bloque `env` a `active_engine.json` (lo
traduce `build_env_args()` en `main.py`) con `VLLM_HOST_IP=127.0.0.1`, que es
la recomendación explícita de upstream y deja de anunciar la IP de LAN en el
rendezvous. **Esto NO cierra el socket wildcard** — la deuda de "engine-core en
loopback" no se cierra por configuración de vLLM; se cierra por aislamiento de
namespace de red (ver BACKLOG.md del repo `ai_top_atom_dgxspark`). Hoy la capa
que realmente contiene ese puerto sigue siendo `ufw` (default deny).

### 3. El campo `network` de `active_engine.json` (soporte listo, SIN adoptar)

`main.py` ya no hardcodea `--network host`: lo decide `build_network_args()`
a partir de `"network"`, con dos valores admitidos y fail-closed ante cualquier
otro (un valor mal escrito NO degrada a la red más permisiva, revienta).

| `network` | Flags de docker | Bind del motor (`host`) |
|---|---|---|
| `host` (**default**, lo que corre hoy) | `--network host` | `127.0.0.1` — loopback real del host |
| `bridge_loopback` | `-p 127.0.0.1:<port>:<port>` (sin `--network`) | **obligatorio** `0.0.0.0` |

El `0.0.0.0` de `bridge_loopback` está **validado, no reescrito solo**: la
publicación reenvía a la IP del contenedor en la bridge, no a su loopback, así
que bindear 127.0.0.1 adentro deja el endpoint muerto. Ese wildcard vive dentro
de una netns aislada cuya única puerta al host es el puerto publicado en
`127.0.0.1` — es justamente lo que dejaría el `TCPStore` del EngineCore
inalcanzable desde el host.

**Por qué el default sigue siendo `host`**: publicar un puerto levanta
`docker-proxy` en espacio de usuario, o sea un salto extra de copia para TODO
el tráfico de inferencia, y ese costo no está medido. La medición está encolada
como `50_network_isolation.json` en `tools/liberation_queue/` del repo
`ai_top_atom_dgxspark` (corre sola cuando la máquina se libera, mide host vs
bridge y **restaura** la config original; no adopta nada). Adoptar
`bridge_loopback` es decisión posterior a ese dato.

### Verificación después del próximo reinicio natural

```bash
# 1. API: debe decir 127.0.0.1:8000, ya no 0.0.0.0:8000
ss -tlnp | grep ':8000'

# 2. EngineCore: obtener el puerto de este arranque (cambia cada vez)
journalctl --user -u ai-llmlocal | grep distributed_init_method | tail -1
#    -> se espera tcp://127.0.0.1:<puerto>  (ya no la IP de LAN)

# 3. Ese puerto SEGUIRA en wildcard — es el hallazgo negativo, no una regresión
ss -tlnp | grep '<puerto>'
```

## Swapping the engine or model

1. Edit `active_engine.json` (model path, flags, `served_model_name`, etc).
2. `systemctl --user restart ai-llmlocal.service` (name is legacy — see below).

That's the whole procedure. No unit-file editing, no memorizing vLLM's CLI
flags each time.

## Why the systemd unit is still called `ai-llmlocal.service`

Renaming it to `ai-gateway.service` (the name in the original plan) would
require updating every reference across this session's history, docs, and
`gpu_governance` scripts for a cosmetic gain — the unit's actual behavior is
now generic (it execs whatever `active_engine.json` names via `main.py`),
the name just hasn't caught up. Not renamed yet; a real rename is a small,
low-risk follow-up if it ever actually causes confusion.

## Adding a new engine

`main.py`'s `ENGINE_BUILDERS` dict has one function per engine (`build_vllm_args`
is the only one implemented — sglang/ollama/trt-llm/nim-llm were bake-off
candidates but only vLLM was promoted to production in Fase 1). Add a builder
function with the same shape, register it in `ENGINE_BUILDERS`, and set
`"engine"` in `active_engine.json` to match — don't guess at another engine's
flag translation without testing it, same discipline as the original bake-off.

## Files

- `active_engine.json` — the swappable config (engine, model, flags).
- `main.py` — reads the config, `exec`s the right `docker run`. This is what
  `ai-llmlocal.service`'s `ExecStart` calls now, instead of a hardcoded
  `docker run` line.
- `configs/` — reserved for per-engine flag presets if/when a second engine
  is actually wired up (empty today, one engine doesn't need presets yet).
