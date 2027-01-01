---
id: FEATURE-VENTANA-GPU-MEDICION-01
kind: task
domain: GPU
title: "Rediseñar cómo la ventana de medición de la GPU para y arranca el motor"
status: open
severity: P2
origin: decision
created: 2027-01-01
efecto: codigo
tipo_tarea: delicado
madurez: lista
depende_de: []
owns: ["SPEC.md", "Cargo.toml", "Cargo.lock", "rust/gpu_window/**", "docs/VENTANA-GPU.md", "tests/gpu_window_systemd_test.sh", "tasks/backlog/FEATURE-VENTANA-GPU-MEDICION-01.md", "tasks/backlog/GB10-MPS-ORDER9-01.md", "tasks/backlog/FEATURE-RELOJ-PRUEBA-CALENTAMIENTO-ANTES-DE-MEDIR-01.md", "tasks/evidence/FEATURE-VENTANA-GPU-MEDICION-01/**"]
close_check: {"cmd": "cargo test --locked --bin bb-gpu-window", "expect": "exit_zero", "porque": "Exige el binario y sus pruebas; la medición real se acredita aparte, en la ventana autorizada."}
---

Luis decidió el 2027-01-01 separar esta pieza de la migración a Rust: el candidato `ec5f5d7c` (sin integrar, conservado
en una rama local) se rechazó en cuatro rondas, casi siempre por la parada y el arranque del motor.

## Qué hay que rediseñar

Un único registro durable de propiedad de la parada, escrito antes de pedirla y válido tras SIGKILL, gobierna la
restauración inmediata y la compensación posterior.

- Un aborto anterior a ese registro no arranca el motor: puede estar parado por otro mantenimiento.
- La compensación conserva un intento recuperable hasta comprobar que el motor arrancó; hoy se consume aunque falle.
- Antes de parar se suspende la admisión de peticiones y se espera a que terminen las que están en curso, incluida la
  sonda del vigilante del motor.

## Otros defectos del candidato

- Diario: el cursor se comprueba en una lectura y las firmas se cuentan en otra; una rotación entre ambas oculta firmas.
- A/B del reloj: recalcular resumen y veredicto con la regla del productor, sin aceptar la diferencia declarada.
- A/B del reloj: desactivar la captura forense, que escribe fuera de la corrida y puede usar `sudo`.
- Salida de un subproceso con el conducto aún abierto: no darla por completa.

La medición con GPU, MPS y parada real del motor sigue sin probarse y exige autorización aparte.
