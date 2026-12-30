---
id: FEATURE-DISCO-ATRIBUCION-CRECIMIENTO-01
kind: feature
domain: DISCO
title: "Atribución ligera de crecimiento de disco en bb-disco (JSONL rotado)"
status: closed
created: 2026-12-30
efecto: codigo
dueno: "ejecutor de blackbox"
depende_de: ["FEATURE-VIGILANTE-DISCO-RUST-01"]
close_check: {"cmd": "CARGO_BUILD_JOBS=4 cargo test --locked --test disco_vigilante", "expect": "exit_zero", "ejercita": "codigo", "porque": "Verifica deltas de carpetas calientes, /proc/<pid>/io neto, rotación JSONL y que bb-disco no bloquee alertas."}
---

Extiende `bb-disco` (`rust/disco/`) para registrar en JSONL rotado qué carpeta caliente creció y qué proceso escribió en disco entre corridas, sin SQLite ni demonios extra:

1. **Deltas de carpetas calientes (`max_depth=3`, umbral ≥ 50 MiB):** recorre `~/projects`, `~/scratch`, `~/data` y `/tmp` sin cruzar puntos de montaje (`st_dev`) ni seguir symlinks, con presupuesto de tiempo acotado (`10 s`).
2. **Atribución por proceso (`/proc/<pid>/io`, umbral ≥ 100 MiB):** mide `write_bytes - cancelled_write_bytes` por `(pid, starttime)` para capturar quién escribió aunque la ráfaga no siga activa al abrir la terminal.
3. **JSONL rotado y acotado:** escribe en `$BLACKBOX_DATA/disco/crecimiento_disco.jsonl` **sólo** cuando algún delta supera su umbral y rota a `.jsonl.1` al llegar a 2 MiB (máximo ~4 MiB en disco). Ante cualquier error de lectura/escritura hace fail-open hacia `stderr` sin bloquear ni retrasar alertas de capacidad.
4. **En vivo bajo demanda:** para inspección instantánea en kernel ya está instalado `/usr/sbin/filetop-bpfcc` (`sudo filetop-bpfcc -C 5 12`).

## Evidencia de cierre (2026-12-30)

- Integrado en `master` (`0529b8e9`) y validado con `CARGO_BUILD_JOBS=4 cargo test --locked --test disco_vigilante` (`21 passed; 0 failed` in `0.62s`).
- En vivo generando deltas en `$BLACKBOX_DATA/disco/crecimiento_disco.jsonl`.
