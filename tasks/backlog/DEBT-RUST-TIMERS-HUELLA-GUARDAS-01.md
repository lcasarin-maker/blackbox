---
id: DEBT-RUST-TIMERS-HUELLA-GUARDAS-01
kind: debt
domain: OPS
title: "Corregir la continuidad de huella y fijar las guardas de los temporizadores Rust"
status: open
severity: P2
origin: review
created: 2027-01-01
efecto: codigo
tipo_tarea: desarrollo
madurez: lista
depende_de: []
owns: ["rust/ops/**", "tasks/backlog/DEBT-RUST-TIMERS-HUELLA-GUARDAS-01.md"]
close_check: {"cmd": "cargo test --locked --bin bb-ops", "expect": "exit_zero", "porque": "La suite debe incluir regresiones discriminantes para los cuatro problemas y las cuatro guardas indicadas."}
consulta_mapa: "corrige los temporizadores existentes"
---

La revisión de `FEATURE-RUST-TIMERS-LOTE-2-01`, candidato `ca4959d0`, encontró cuatro mejoras:

- `rust/ops/huella.rs` compara los valores completos; los motivos `NOT_COLLECTED` traducidos desde Python producen una fila falsa con `habria_actuado: true` al cambiar de implementación. Mantener continuidad para ambas direcciones sin ocultar cambios reales.
- `last_valid` clona el objeto anterior y conserva claves de dispositivos o kernels retirados aun cuando la lectura actual es completa. Retener únicamente hojas no recogidas y comprobar retirada y recuperación.
- Faltan pruebas que detecten la pérdida de `--` en `scp`, del límite del archivo descargado, del rechazo de enlaces en la descarga y de `--proto =https` en `curl`. Fijar cada guarda con un control discriminante.
- `run_huella_paso` no toma candado. Serializar pasadas concurrentes para impedir filas repetidas o que una muestra antigua sustituya a otra más nueva; comprobar concurrencia y fallo cerrado.

Fuentes: dictámenes independientes A y B, ronda 3, de `FEATURE-RUST-TIMERS-LOTE-2-01`. Validar sin GPU, red ni servicios reales.
