---
id: DEBT-GPUOOM-RESPETAR-OOM-EXENTO-01
kind: debt
domain: OPS
title: "Respetar la exención oom_score_adj en bb-watch gpuoom"
status: open
severity: P1
origin: review
created: 2027-01-01
efecto: codigo
tipo_tarea: desarrollo
madurez: lista
depende_de: []
owns: ["rust/watch/**", "tasks/backlog/DEBT-GPUOOM-RESPETAR-OOM-EXENTO-01.md"]
close_check: {"cmd": "cargo test --locked --bin bb-watch", "expect": "exit_zero", "porque": "La suite debe probar selección y acción con procesos exentos, datos ilegibles y cambios de identidad."}
consulta_mapa: "corrige la selección y acción existentes de bb-watch gpuoom"
---

`rust/watch/gpuoom.rs` selecciona contenedores por etiqueta, memoria y reglas protegidas y ejecuta `docker stop`; no consulta `oom_score_adj`. Así puede detener un contenedor con un proceso exento (`-1000`). Resolver antes de poner `gpuoom` en `actuar`.

Definir y aplicar una protección conservadora para todos los procesos pertinentes del contenedor, también inmediatamente antes de la acción, ante datos ausentes o ilegibles y cambios de identidad. Probar candidatos mixtos, exentos, permisos insuficientes y carreras sin invocar Docker ni procesos reales; conservar las protecciones existentes.
