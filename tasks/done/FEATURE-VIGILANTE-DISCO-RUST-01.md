---
id: FEATURE-VIGILANTE-DISCO-RUST-01
kind: feature
domain: DISCO
title: "Vigilante de disco en Rust con revisión de limpieza de sólo lectura (lista para activar)"
status: done
closed_at: 2026-12-25
created: 2026-12-25
efecto: codigo
activacion: FEATURE-VIGILANTE-DISCO-RUST-01-ACTIVAR-01
owns: ["rust/disco/**", "Cargo.toml", "Cargo.lock", "tests/disco_vigilante.rs", "systemd/bb-disco.service", "systemd/bb-disco.timer", "tools/espacio_libre.py", "tools/correlacion_consumo_carga.py", "tools/estado_enlaces.py", "tests/test_espacio_libre.py", "tests/test_correlacion_consumo_carga.py", "tests/test_estado_enlaces.py", "tests/test_estado_externo.py", "SPEC.md", "tasks/backlog/DEBT-DISCO-RUTA-DE-ESTADO-PARA-DELFOS-01.md"]
close_check: {"cmd": "cargo test --locked --test disco_vigilante && ! test -e tools/espacio_libre.py && ! test -e tools/correlacion_consumo_carga.py && ! test -e tools/estado_enlaces.py", "expect": "exit_zero", "porque": "Ejercita histéresis, medición imposible y revisión sin escrituras, y exige el retiro de los tres módulos. No ejercita el temporizador ni el aviso real: eso es la ficha de activación."}
---

Voto de Luis 2026-12-25 (Continuidad `8c91e1163059fda9a2591242`): rehacer en Rust el vigilante de disco, automatizado y con revisión de limpieza, y retirar los tres módulos Python. Ningún temporizador ejecutaba el vigilante Python.

## Intenciones que se trasladan

- Medir `/` y avisar en 85 / 92 / 96 % y con menos de 7 días restantes (`DECISIONS.md`, 2026-11-26), por el canal ntfy de los otros avisos.
- Histéresis (2 puntos; 1 día) y un aviso por cambio de nivel, también al bajar.
- Medición imposible: error y salida 2.
- Tamaños por bloques, sin seguir enlaces ni cruzar dispositivo, enlaces duros una vez.

## Intenciones que se descartan

- Disco del equipo testigo: el encargo mide `/`, y el testigo publica `disco.ok=false` fijo (`tasks/evidence/DEBT-ESTADO-EXTERNO-RUN-DIR-01/`).
- Inodos, diskstats, `io.stat`, temperaturas NVMe y descriptores borrados retenidos: ningún umbral votado los usa.
- Serie JSONL y regresión lineal: bastan las muestras de 24 h en el estado; con menos de 6 h no se estima.
- `notify-send`: el canal de avisos es ntfy.
- `correlacion_consumo_carga.py` y `estado_enlaces.py`: se retiran sin sustituto por el voto.

## Cambios de comportamiento

- El porcentaje es el de `df` (`usado / (usado + disponible)`). El Python usaba `usado / total`, que hoy da unos 5 puntos menos porque cuenta como libres los bloques reservados a root. Los avisos se adelantan unos 5 puntos respecto al cálculo con que se votaron los umbrales (aceptado por el director el 2026-12-25).
- El aviso sale antes de la revisión, con la ruta donde quedará el informe; una revisión fallida o interrumpida se reintenta en la siguiente corrida sin repetir el aviso.
- El informe dice cuántos bytes recorrió frente a los usados del disco.
- El estado conserva la ruta `disco/estado_disco.json`, con esquema `bb-estado-disco/2`.
- La revisión lista directorios hasta 2 niveles bajo cada raíz de recorrido (HOME, `/srv`, `/var`, `/`) y las cachés completas aparte; lo más profundo suma a su antecesor.

## Límites

- La revisión sigue parcial: en la corrida real del 2026-12-25 agotó los 30 min tras recorrer el 34.5 % de los bytes usados (18 rutas sin permiso), así que no garantiza incluir lo más grande. La corrida anterior, de 10 min, también salió parcial (`tasks/evidence/FEATURE-VIGILANTE-DISCO-RUST-01/real-run.txt`).
- `huggingface` queda como «requiere decisión».
- Lo que el usuario no puede leer queda fuera del informe, que se declara parcial.
- Si el disco está tan lleno que no se puede guardar el estado, el aviso puede repetirse cada 15 min.
- Mientras dura una revisión (hasta 30 min) el temporizador no vuelve a medir: una subida de nivel en ese lapso se avisa al terminar.
- Una medición imposible queda en el journal y en la unidad fallida; no envía aviso.

## Rechazo de revisión y corrección

- El estado ilegible, corrupto o de otro esquema se declara como error; se mide y avisa desde cero y se intenta guardar el nuevo estado.
- Las muestras futuras descartadas se cuentan en stderr; un reloj anterior a 1970 detiene la ejecución antes de tocar el estado.
- La entrada en alarma por días genera un aviso aunque el nivel no cambie, se reintenta si falla y se combina con cambios de nivel.
- Las raíces que son archivos o enlaces declaran revisión parcial; el fallo de escritura retira su temporal propio; las rutas de informe externas se ignoran y ntfy sólo acepta respuestas 2xx.
- La evidencia de los rojos y el verde final está en `tasks/evidence/FEATURE-VIGILANTE-DISCO-RUST-01/`.
