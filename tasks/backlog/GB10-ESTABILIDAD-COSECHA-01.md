---
id: GB10-ESTABILIDAD-COSECHA-01
kind: task
title: "Diagnosticar y vigilar la estabilidad de GB10"
status: open
etapa: "4"
severity: P2
origin: decision
created: 2026-12-14
---

## Alcance ampliado (2026-12-14)

Fuente: `2026-12-14-modelo-janos-hefesto-y-cosecha-11-modulos`.

Cosechar de `@svendowideit/gb10-stability` el diagnóstico y firma de NVIDIA #1561 (order-9 block starvation, NV_ERR_NO_MEMORY), la comparación de arranques baseline/improved/regressed tras mitigaciones de reloj y PSI y vigilancia con borrador de reporte para NVIDIA #1358, #1561 y #1620. De `parallelArchitect/sparkview`, detectar reloj inferior a 1400 MHz por PROCHOT sólo bajo carga, excluir falsos positivos de IO PSI con vLLM inactivo y capturar EFI pstore y DOE mailbox.

## Criterio de cierre

Demostrar con registros identificados el diagnóstico, las tres clasificaciones comparativas, la vigilancia y el borrador sin publicar; ejercitar carga y reposo para detectar el estrangulamiento y excluir el falso positivo, y acreditar la captura forense o declarar su indisponibilidad. La publicación requiere autorización.
