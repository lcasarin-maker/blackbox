---
id: FEATURE-VIGILANTE-DISCO-RUST-01-ACTIVAR-01
kind: feature
domain: DISCO
title: "Instalar y activar el temporizador bb-disco"
status: closed
created: 2026-12-25
efecto: real
dueno: "integrador de blackbox, con permiso de Luis"
depende_de: ["FEATURE-VIGILANTE-DISCO-RUST-01"]
close_check: {"cmd": "systemctl --user is-enabled --quiet bb-disco.timer && systemctl --user is-active --quiet bb-disco.timer && test \"$(systemctl --user show -P Result bb-disco.service)\" = success && python3 -c 'import json,pathlib,time; s=json.loads((pathlib.Path.home()/\".local/share/blackbox/disco/estado_disco.json\").read_text()); assert s[\"esquema\"]==\"bb-estado-disco/2\" and time.time()-s[\"ts\"]<1200; assert s[\"pct_usado\"]<85 or (s[\"level\"]>0 and s[\"last_notice_ts\"] and pathlib.Path(s[\"report\"]).is_file())'", "expect": "exit_zero", "ejercita": "real", "porque": "Exige temporizador activo, última corrida correcta, estado de menos de 20 min y, si el disco pasa de 85 %, aviso entregado (el nivel sólo avanza cuando ntfy acepta) con su informe en disco."}
---

Dueño: el integrador de blackbox, desde `~/projects/blackbox` con la ficha de origen ya integrada en `master`. La primera corrida envía un aviso real y recorre el disco hasta 30 min.

## Instalación

```sh
cd ~/projects/blackbox
python3 ~/projects/delfos/tools/heavy_job.py cargo build --release --locked --bin bb-disco
install -Dm755 target/release/bb-disco ~/.local/bin/bb-disco
install -m644 systemd/bb-disco.service systemd/bb-disco.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now bb-disco.timer
```

Salida esperada: a los 2 min el teléfono recibe «ATOM disco …» con la ruta donde quedará el informe; cuando la revisión termina (hasta 30 min después), `systemctl --user show -P Result bb-disco.service` imprime `success` y el informe existe. El `close_check` se corre después.

Requiere `~/.config/blackbox/ntfy_url` (el mismo de los demás avisos) y `curl`.

## Reversión

```sh
systemctl --user disable --now bb-disco.timer
rm ~/.config/systemd/user/bb-disco.service ~/.config/systemd/user/bb-disco.timer ~/.local/bin/bb-disco
systemctl --user daemon-reload
```

El estado y los informes quedan en `~/.local/share/blackbox/disco/`.

## Evidencia de cierre (2026-12-30)

- Binario compilado e instalado en `~/.local/bin/bb-disco`; `bb-disco.timer` `enabled` y `active`, `Result=success`.
- `estado_disco.json` en esquema `bb-estado-disco/2` con informe real `revision-1798651055.txt` generado y `close_check` aprobado (`CLOSE_CHECK_ACTIVAR_OK`).
