---
id: CHORE-RENOMBRAR-LLM-LOCAL-01
kind: task
domain: GPU
title: "Renombrar el LLM local a «llmlocal» (contenedor, servicio y nombre de modelo), sin alias"
status: open
etapa: "4"
severity: P2
origin: asserted
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-11
close_check: {"cmd": "! grep -rIl --exclude-dir=.git -e nemotron-local -e nemotron-server -e ai-nemotron ~/projects/delfos ~/projects/blackbox ~/projects/aequitax /srv/ai/gateway ~/.config/systemd/user 2>/dev/null | grep -vE '/(tasks/(done|archive)|evidence)/|\\.bak|/DECISIONS\\.md$|/decisions\\.d/|/docs/atenea/(politica-[0-9]+\\.[0-9]+\\.[0-9]+/politica-atenea\\.json$|politica-1\\.[0-9]+\\.[0-9]+/|ESFUERZOS-2026-11-23\\.md$|PRECIOS-MODELOS-2026-11-23\\.json$)|/CHORE-RENOMBRAR-LLM-LOCAL-01\\.md$|/\\.temis/|/tests/test_llm_local_alias\\.py$' && curl -sf -m 5 localhost:8000/v1/models | grep -q '\"id\": *\"llmlocal\"'", "expect": "exit_zero", "porque": "Falla hoy: ~137 archivos citan los nombres viejos y el modelo se sirve como nemotron-local. Cierra cuando ningún consumidor vivo los cita y el gateway sirve llmlocal."}
---

## Decisión de Luis, 2026-12-11

Todo a `llmlocal` de golpe, sin alias. Descartado: renombrar con alias `nemotron-local` durante la
migración (era la opción recomendada) y renombrar sólo contenedor y servicio. Motivo: el modelo
actual es Inkling (`/models/llm/inkling-2-mini-nvfp4`, desde 2026-11-20); «nemotron» es un nombre
heredado.

## Nombres

| Hoy | Nuevo |
|---|---|
| contenedor `nemotron-server` | `llmlocal` |
| `ai-nemotron.service` (+ `ai-nemotron-vigilante.{service,timer}`) | `ai-llmlocal.service` (+ `ai-llmlocal-vigilante.*`) |
| `served_model_name` `nemotron-local` | `llmlocal` |

## Consumidores (grep -rIl, 2026-12-11, sin fichas cerradas ni evidencia)

`/srv/ai/gateway` 22, `aequitax/docs` 21, `blackbox/tests` 12, `delfos/docs` 10, `blackbox/tools` 9,
`delfos/tools` 8, `delfos/tests` 8, `blackbox/adopted` 8, `delfos/tasks` 3, systemd de usuario 2.
Incluye `bb-canario-motor`, `admission_check_wrapper.sh`, `active_engine.json` y `main.py` del gateway.

## Trabajo

1. Inventario exacto de consumidores por repo; cambiar todos en el mismo despliegue.
2. Repos (delfos, blackbox, aequitax): una rama por repo, integradas juntas.
3. `/srv/ai/gateway` y unidades systemd: versionadas en `adopted/`; los pasos con sudo los aplica Luis
   con comandos exactos y salida esperada (respaldo previo de cada archivo, sin sobrescribir a ciegas).
4. Reinicio del servicio y verificación: `/v1/models` devuelve `llmlocal`, canario en verde,
   `blackbox-drift` sin divergencias.

## Ajuste del criterio, 2026-12-11

El grep original no podía pasar nunca: cuenta registros históricos que la propia ficha manda conservar. Quedan fuera `DECISIONS.md`, `decisions.d/`, las políticas de Atenea 1.x (instantáneas versionadas con hash), las mediciones fechadas del 2026-11-23 y esta ficha. La política vigente `politica-2.0.0` sigue dentro: declara `nombre_servido` y es un consumidor vivo.

Corrección del mismo día: el ejecutor comprobó que ningún código lee `nombre_servido` ni `alias_compat` en tiempo de ejecución, y que el JSON está fijado por huella (`POLITICA_CANONICA_SHA256` en `tools/compuerta_t3.py` y `tests/test_politica_inmutable.py`). Por eso el JSON de la política queda fuera del grep como registro versionado. Un anexo en `docs/atenea/politica-2.0.0/` declara `nombre_servido: llmlocal` sin alias, y la próxima versión de la política lo incorpora al JSON. Los consumidores vivos (`tools/atenea_recorrido.py:71`, pruebas) sí cambian.

Segunda corrección (revisión ciega R1, 2026-12-11): también quedan fuera `.temis/` (logs de telemetría de los hooks, sin versionar) y `tests/test_llm_local_alias.py`, cuyo control negativo comprueba que el nombre retirado se rechaza y necesita el literal.

## Límites

- No cambiar modelo, motor ni parámetros: sólo nombres.
- Fichas cerradas y evidencia histórica conservan el nombre viejo.
