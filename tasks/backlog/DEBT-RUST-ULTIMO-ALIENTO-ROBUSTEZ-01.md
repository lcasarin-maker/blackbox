---
id: DEBT-RUST-ULTIMO-ALIENTO-ROBUSTEZ-01
kind: debt
domain: OPS
title: "Endurecer la captura de último aliento en Rust ante fallos y regresiones"
status: open
severity: P2
origin: review
created: 2027-01-01
efecto: codigo
tipo_tarea: desarrollo
madurez: lista
depende_de: ["FEATURE-RUST-ULTIMO-ALIENTO-01"]
owns: ["rust/captura/**", "tests/captura_observacion.rs", "systemd/bb-ultimo-aliento.service", "tasks/backlog/DEBT-RUST-ULTIMO-ALIENTO-ROBUSTEZ-01.md"]
close_check: {"cmd": "cargo test --locked --bin captura-observacion --test captura_observacion", "expect": "exit_zero", "porque": "La suite debe discriminar los fallos y cubrir los cinco mutantes de la revisión."}
consulta_mapa: "endurece el capturador y la unidad existentes"
---

Fuente: revisión B, ronda 2b, de `FEATURE-RUST-ULTIMO-ALIENTO-01`; el código corresponde al candidato `227e1579`, pendiente de integración.

- `eprintln!` puede terminar el demonio con rc 101 si falla stderr. En `rust/captura/daemon.rs:95` además se escribe con el mutex tomado; soltarlo antes de informar y manejar el fallo de salida sin detener la captura.
- Un error al leer la cabecera en `rust/captura/main.rs:321,405` impide arrancar. Conservar el anillo en `.previo` y seguir con uno nuevo, sin perder el archivo original ni el bloqueo de concurrencia; si no se puede preservar, fallar cerrado.
- La unidad `systemd/bb-ultimo-aliento.service` carece de `StartLimitIntervalSec=0`; con fallos inmediatos repetidos puede quedar en `failed`, como la unidad anterior. Corregir y comprobar la configuración sin activar el servicio.
- Añadir pruebas discriminantes para los cinco mutantes supervivientes: edad de sensores contada desde el fin de la lectura, falta de sincronización del directorio, falta de comprobación del inodo tras el bloqueo, falta de comprobación del tamaño de ranura en la cabecera y socket UDP bloqueante. La revisión declara correcto el código actual en esos puntos; los mutantes exponen huecos de prueba.

Usar fuentes, stderr, anillos y servicio simulados; no ejecutar GPU, red ni servicios vivos.
