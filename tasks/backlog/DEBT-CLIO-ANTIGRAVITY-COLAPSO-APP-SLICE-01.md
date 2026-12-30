---
id: DEBT-CLIO-ANTIGRAVITY-COLAPSO-APP-SLICE-01
kind: task
domain: MEMORY
title: "clio-rs de Antigravity llegó a 31.4 GiB, agotó app.slice y bb-usable reinició la ATOM; ninguna capa anterior lo mató"
status: open
severity: P1
origin: measured
satd_family: BLIND_INSTRUMENT
created: 2026-12-29
close_check: {"cmd": "python3 -m pytest -q tests/test_colapso_proceso_fuera_de_claude.py", "expect": "exit_zero", "ejercita": "real", "porque": "Falla hoy: la prueba no existe. Debe reproducir con datos sintéticos un proceso no protegido de más de 16 GiB en un scope que no es de Claude, con PSI alta y muestras atrasadas, y exigir que una capa lo elija antes del reinicio. Control negativo: un proceso protegido nunca se elige."}
---

## Medido, 2026-12-29 (boot e238372364b747b98387a914221b3c90, kernel 7.0.0-1025)

| Hora | Hecho | Fuente |
|---|---|---|
| ~13:19:50 | Antigravity lanza `clio-rs cli serve` (pid 1419965, padre `language_server`) | `starttime_ticks` en `origen/2026-12-29.jsonl` |
| 13:28 a 13:31 | Memoria disponible del host: de 59418 a 29208 MiB | earlyoom |
| 13:31:02 | `clio-rs` 29.2 GiB, racha 2, aviso | `guardia_proceso.jsonl` |
| 13:31:31 | PSI memory full 20.2, inicia la racha | `bb-usable` |
| 13:32:31 en adelante | `ESCALON no actua: solo procesos protegidos en los scopes Claude (0 vistos)` | `bb-usable` |
| 13:36:02 | `COLAPSO`, confinado a app.slice (docker, system y llmlocal en 0.0) | `bb-usable`, `atasco_confinado.jsonl` |
| 13:41:03 | `clio-rs` en 31.4 GiB, `anon` de app.slice en 41.4 GB, tope 45.1 GB | `origen`, `atasco_confinado.jsonl` |
| 13:41:32 | `Watchdog timeout (limit 6min)!` y reinicio inmediato | systemd |

El host conservaba ~27 GiB disponibles. No hubo Xid en ese arranque. La advertencia de `nvidia-drm` y la baja de la
Wi-Fi en los últimos segundos son parte del reinicio: la traza pasa por `kernel_restart` y `device_shutdown`.

## No es la primera vez

`guardia_proceso.jsonl` registra a `clio-rs` por encima de 16 GiB el 27-dic 00:31 (23.4 GiB) y 01:10 (28.6 GiB), y el
28-dic 01:53 (17.3 GiB). En las tres se envió SIGTERM en la racha 3.

El 26-dic a las 12:20:26 hubo otro atasco confinado a app.slice (sonda 11, `anon` 41.7 GB) y ese arranque terminó a
las 12:20:58. No se identificó qué proceso lo causó.

## Por qué ninguna capa lo frenó

1. **Escalón de `bb-usable`:** `ESCALON_SCOPE_GLOB = "app*com.anthropic.Claude-*.scope"`. El proceso estaba en
   `snap.antigravity.antigravity-*.scope`, fuera del patrón. Tampoco cubriría lo que corra bajo Orca u otra aplicación.
2. **`bb-guardia-proceso`:** llegó al aviso (racha 2) y no hay registro de racha 3 ni SIGTERM. HIPÓTESIS: necesita una
   muestra nueva y fresca de `blackbox-sample.timer`. Ambas son unidades de usuario y pudieron atorarse por la misma
   presión que debían resolver. Comprobar con `samples/2026-12-29.jsonl` entre 13:30 y 13:41 y el cgroup de ambas.
3. **earlyoom:** mira el total del host, que seguía en ~22 % disponible.
4. **Tope de app.slice:** con swap disponible, el grupo se quedó reclamando memoria en lugar de llegar a un OOM.

## Trabajo

1. Averiguar por qué crece `clio-rs cli serve` (corre con `--read-root` en todo el home). El arreglo es de Delfos: abrir allá
   su ficha y enlazarla. Sin eso, esto sólo contiene el síntoma.
2. Poner tope propio a `clio-rs`, para que muera solo él.
3. Proponer que el escalón considere cualquier scope de app.slice, conservando la lista de protegidos y el
   enfriamiento. Calibrar contra el corpus antes de activarlo: hoy el escalón mata procesos.
4. Resolver la hipótesis de la guardia y, si se confirma, sacarla junto con el muestreo de la presión de app.slice.
5. Revisar por qué la latencia del escritorio sale `sin DISPLAY` en cada vuelta: es la sonda que habría medido el
   congelamiento que vio Luis.

## Límites

- `bb-usable` puede reiniciar la máquina: cambio delicado, con suite completa, revisión independiente y permiso de Luis
  para desplegar.
- No subir el tope de app.slice como arreglo: sólo retrasa el colapso.
- No desactivar `bb-usable`: sin él la máquina se queda congelada.

Relacionada: `BB-USABLE-DEMORA-REINICIO-01`.
