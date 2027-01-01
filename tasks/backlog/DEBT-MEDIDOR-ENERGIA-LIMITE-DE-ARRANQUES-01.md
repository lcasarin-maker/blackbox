---
id: DEBT-MEDIDOR-ENERGIA-LIMITE-DE-ARRANQUES-01
kind: debt
domain: OPS
title: "El medidor de energía pierde más de la mitad de sus lecturas por el límite de arranques de systemd"
status: open
severity: P2
origin: decision
created: 2027-01-01
efecto: codigo
tipo_tarea: mecanico
madurez: lista
depende_de: []
owns: ["systemd/bb-medidor-energia.service", "adopted/systemd-user/bb-medidor-energia.service", "tasks/backlog/DEBT-MEDIDOR-ENERGIA-LIMITE-DE-ARRANQUES-01.md"]
close_check: {"cmd": "for f in systemd adopted/systemd-user; do sed -n '/^\\[Unit\\]/,/^\\[Service\\]/p' $f/bb-medidor-energia.service | grep -qx 'StartLimitIntervalSec=0' || exit 1; done", "expect": "exit_zero", "porque": "Exige en las dos copias la directiva que quita el límite; la tasa de lecturas en vivo se acredita aparte, tras instalar."}
consulta_mapa: "no crea pieza nueva: corrige una unidad existente"
---

Luis avisó el 2027-01-01 de que `bb-medidor-energia.service` aparecía en `failed (start-limit-hit)`.

**Causa.** El timer arranca el servicio cada segundo y systemd admite por defecto 5 arranques en 10 s. Medido en el
journal de los 30 minutos previos a las 10:04:52: 831 lecturas terminadas, 830 rechazos por límite, 166 huecos de más
de 3 s y un hueco máximo de 6.5 s.

**Arreglo.** `StartLimitIntervalSec=0` en `[Unit]`, en las dos copias de la unidad.

**Pendiente de Luis.** Instalar la unidad corregida, y decidir en qué equipo mide: la descripción pide otro equipo,
porque un medidor en la ATOM deja de registrar cuando la ATOM se apaga.
