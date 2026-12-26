---
id: DEBT-NAS-MUDO-REINICIA-LA-MAQUINA-01
kind: debt
domain: KERNEL
title: "Si el NAS deja de responder durante una escritura, la máquina se reinicia sola"
status: done
closed_at: 2026-12-26
severity: P2
origin: measured
created: 2026-12-26
efecto: real
tipo_tarea: delicado
madurez: lista
depende_de: []
owns: ["adopted/system-config/etc_sysctl.d_99-freeze-panic.conf", "tasks/done/DEBT-NAS-MUDO-REINICIA-LA-MAQUINA-01.md", "tasks/evidence/DEBT-NAS-MUDO-REINICIA-LA-MAQUINA-01/**"]
close_check: {"cmd": "test \"$(cat /proc/sys/kernel/hung_task_timeout_secs)\" -ge 600 && cmp -s adopted/system-config/etc_sysctl.d_99-freeze-panic.conf /etc/sysctl.d/99-freeze-panic.conf", "expect": "exit_zero", "ejercita": "real", "porque": "Lee el plazo que el kernel aplica y exige que el archivo instalado sea el versionado. Antes del cambio el plazo era 120."}
---

El volcado del pánico del 2026-12-15 (kernel 7.0.0-1027) muestra un `rsync` escribiendo por NFS, detenido en `folio_wait_writeback` más de 122 s, tras repetidos «nfs: server not responding, still trying». `hung_task_panic=1` y `hung_task_timeout_secs=120` convirtieron esa espera en pánico. Extracto: `tasks/evidence/DEBT-NAS-MUDO-REINICIA-LA-MAQUINA-01/panic-2026-12-15.txt`.

En el tramo final no hay errores de GPU. El único aviso de memoria es el de un proceso confinado en su propio cgroup, unos 29 minutos antes. La causa de que el NAS dejara de responder no consta en el volcado.

`/etc/fstab` monta el NAS con `hard`: las escrituras esperan sin límite, que es lo correcto para no perder datos. Cambiarlo a `soft` puede devolver errores de escritura a medias.

## Decisión de Luis, 2026-12-26

Subir `hung_task_timeout_secs` de 120 a 600. Un NAS mudo menos de diez minutos deja de reiniciar la máquina; un cuelgue real de tareas tarda hasta diez minutos más en provocar el pánico. Los pánicos por bloqueo de CPU (`softlockup_panic`) siguen igual. Una caída del NAS más larga durante una escritura aún reiniciaría la máquina.

Luis instaló la copia versionada el 2026-12-26. El kernel aplica 600 y el archivo instalado es idéntico al versionado: `tasks/evidence/DEBT-NAS-MUDO-REINICIA-LA-MAQUINA-01/close-check.txt`. Queda comprobado el ajuste, no una caída real del NAS. Reversión: volver a 120 en el mismo archivo y recargar `sysctl`.
