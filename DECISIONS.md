# DECISIONS

Durable decisions only — not a log. One entry per decision, with the reason it was
taken and what it rules out.

Lo que NO va aquí: una decisión sobre una ficha concreta, que vive en esa ficha.
Meter cada voto aquí lo convierte en el log que la línea de arriba prohíbe.

---

## 2026-11-26 · Ciclo de vida de fichas (`tasks/archive/`) y umbrales del vigilante de disco (votos de Luis)

- **Ciclo de fichas (`tasks/archive/`):** las fichas cerradas en `tasks/done/` cuyo código y pruebas ya están integrados pasan físicamente a `tasks/archive/` (`tasks/done/.gitkeep` se conserva para mantener la estructura canónica). `skills/debt/scan.py` exige `close_check` al cerrar (`backlog` → `done`), exime de comando ejecutable a los descartes (`void_wontfix`, `duplicate`, `discarded`) y trata `tasks/archive/` como histórico estático sin re-ejecutar sus `close_check`; toda protección continua vive en `tests/` y `temis.json`. **Motivo medido:** en `scan.py --paralelo 8`, `105` de `291` fichas de `tasks/done/` fallaban (`95` por envejecimiento de descartes o rutas retiradas como `.simplecode` y `python3 -m ruff`, `2` por timeout bajo carga y `10` sobre comandos vivos que se auditaron una a una: `9` ya cubiertas en `tests/`/`backlog/` y `1` regresión real abierta en `DEBT-RUST-USABLE-PARIDAD-MAPA-MEMORIA-01`). **Descartado:** mantener 291 `close_check` históricos ejecutándose en cada `/debt` o apagar `tasks/done/` sin movimiento físico ni auditoría de las 10 fichas vivas.
- **Umbrales del vigilante de disco (`FEATURE-ESPACIO-LIBRE-DE-DISCO-ATOM-Y-DELL-01`):** `85 %` aviso, `92 %` urgente, `96 %` crítico y `< 7 días` restantes (con disciplina de ráfaga única). **Motivo medido:** la raíz está en `82.8 %` (`python3 -m tools.espacio_libre --json`) y varía varios puntos en pocos días. **Descartado:** elevar a `90/94/97/3d` (deja < 350 GB libres antes de alertar) o modo sólo lectura sin aviso al teléfono.

---

## 2026-10-13 · `apt-mark hold` sobre `dgx-spark-ota-update-meta`

Aplicado por Luis con sudo. Medido despues: `apt-mark showhold` lista el paquete y `dpkg` lo marca `hi` en la version 26.09.2. Razon: NVIDIA aviso en el hilo 383185 que no se actualice al kernel 7.0.0-1019-nvidia; GRUB ya fija el kernel 6.17.0-1032, y el hold evita que una OTA lo cambie sin revision. Descartado: dejarlo sin retener (una OTA automatica podia traer el kernel 7.0). Costo: no llegan OTA de NVIDIA por esa via hasta `sudo apt-mark unhold dgx-spark-ota-update-meta`; antes de quitarlo, correr `sudo nvidia-spark-ota-check summary` y leer el foro.

---

## 2026-10-13 · `docker.slice` sube de 14 a 16 GiB

Voto de Luis. Medido el 2026-10-13: el slice usa 12,06 GiB de 14 (86 %, 1,94 GiB libres) con el pico de vLLM en 12,5 GiB y topes propios de 2 GiB en cada contenedor pequeño.
Cada GiB del techo del slice es un GiB menos de presupuesto de GPU, así que el umbral de la alarma del abanico pasa de 53,1 a 51,1 GiB; sigue por encima del p90 de 50,1 de la serie de 18 944 muestras.
Descartado: 18 GiB (umbral 49,1, por debajo del p90: dispara más del 10 % del tiempo y la alarma deja de discriminar) y dejarlo en 14 (1,94 GiB libres, un pico lo lleva al tope).
`adopted/` describe lo DESPLEGADO (`bb drift` exige que el repo describa la máquina), así que sigue en 14G; el drop-in de 16G espera en `adopted/pendiente-de-despliegue/`. Para desplegarlo: `sudo cp adopted/pendiente-de-despliegue/etc_systemd_system_docker.slice.d_99-blackbox.conf /etc/systemd/system/docker.slice.d/99-blackbox.conf`, mover ese archivo a `adopted/system-config/` (`git mv`, mismo nombre) y, cuando te venga bien, `sudo systemctl daemon-reload && sudo systemctl restart docker` (reinicia los contenedores, incluido vLLM). Ficha: `DEBT-DOCKER-SLICE-TOPE-VS-TOPES-DE-CONTENEDORES-01`.

---

## 2026-09-25 · Un `xfail` usado como señal de aterrizaje asierta el VEREDICTO del gate, nunca un interno

**La decisión.** Cuando un test existe para avisar de que un arreglo aguas arriba
aterrizó — `xfail(strict=True)` que debe pasar a `XPASS` y poner la suite roja —
tiene que asertar sobre lo que el gate **decide**, no sobre una pieza interna a la
que el gate llegue de paso.

**Por qué, medido.** `tests/test_pii_scan_systemd.py` prometía en su docstring:
«el día que el kit se sincronice arreglado, los tres casos pasan a XPASS y la
suite se pone ROJA, que es la señal». El arreglo aterrizó en el kit 8.6.3 y la
suite dio `3 passed, 3 xfailed`. Verde, en silencio, el mismo día en que el
bloqueador dejó de existir.

La causa: asertaba `CORREO.search(unit)`, el patrón. El patrón no cambió — en
8.6.3 es byte a byte el de 8.5.1 y sigue cazando las tres cadenas. Lo que cambió
fue el veredicto, vía una función nueva, `es_unidad_systemd`. Un interno puede
quedarse quieto mientras el comportamiento cambia entero.

**Qué descarta.** Descarta dar por buena una señal de aterrizaje sin un control de
que suena. Un `xfail` estricto sobre el sujeto equivocado es peor que no tener
señal: promete un aviso que no llega, y quien lo escribió deja de mirar. Desde
ahora un test de esta clase lleva su propio control — se simula la regresión y se
comprueba que el test se pone rojo.

---

## 2026-09-25 · Un criterio que no puede salir positivo sin matar al sujeto no es un criterio

**La decisión.** La regla de la casa dice que una verificación que no puede salir
negativa no verifica. Su gemela vale igual: una que no puede salir **positiva**
tampoco. Un `close_check` así se reescribe, y el hecho que lo hacía imposible se
separa en lo que es.

**Por qué, medido.** El `close_check` de `DEBT-TECHOS-SIN-CALIBRAR` exigía que los
techos compusieran restando una reserva de GPU de 86 GiB. Sobre 121.1 GiB de
máquina eso deja 35.1 para todos los cgroups, y `app.slice` **sola** picó 39.8
(`memory.peak` = 42731823104). No había reparto que lo satisfaciera sin poner el
techo del escritorio por debajo de lo que el escritorio ya usó.

Y los 86 GiB eran un transitorio de **cuatro minutos** — ocho workers de
`pytest-xdist` — presentado como si fuera un compromiso permanente.

**Qué descarta.** Descarta sumar en la misma cuenta un compromiso que el kernel
aplica y una observación que no aplica nadie. Se separan: la aritmética compone
contra el suelo comprometido (derivado, el p95 de la serie), y la excursión — que
ningún cgroup acota — se **firma** con dueño y caducidad o el gate queda rojo.
Descarta también aflojar un criterio para que pase: partirlo no lo puso en verde,
y ese es el control de que no fue una amnistía.

---

## 2026-09-25 · Un techo de cgroup sale de una serie, y el instrumento se niega si no la hay

**La decisión.** Ningún techo de memoria se elige a ojo. Lo propone
`tools/calibra_techo_slice.py` desde la serie que `bb sample` guarda, o no se
pone. El módulo se niega mientras la serie no lo sostenga, y dice qué le falta.

**Por qué, medido.** Cuando quedó un solo eslabón para cerrar
`DEBT-TECHOS-SIN-CALIBRAR` — `system.slice` sin techo, 5.3 GiB de holgura para
ponérselo — lo único disponible para elegir el número era su `memory.peak` de UN
arranque: 2.8 GiB en 8 h 19 min. El techo de `docker.slice` salió de 18 944
muestras, y ese es el listón. Lo único que impedía elegir 4G porque parece
razonable era la buena voluntad de quien lo hiciera.

**Qué descarta.** Descarta el número plausible. Y descarta también que «hay
muchas muestras» baste: el freno que de verdad protege es que el **máximo haya
dejado de crecer**, porque una serie que aún sube no ha visto el peor caso y un
techo puesto ahí se queda corto por construcción. Ese freno puede decir «todavía
no» con 100 000 muestras.

---

## 2026-09-26 · Una declaración que el sujeto refuta se borra; no se renueva con mejor redacción

**La decisión.** Cuando la telemetría del propio repo contradice una declaración
de inaplicabilidad, la declaración se borra. Si además resulta que lo que se
quería declarar era otra cosa, se escribe lo que sí es cierto — y si el
instrumento tampoco admite eso, se abre ficha en vez de insistir con la redacción.

**Por qué, medido.** `telemetry_prune` estaba declarado inaplicable con el motivo
«no está cableado como compuerta con nombre aquí». `gate_effectiveness` lo refutó:
`declared inapplicable, but this repo's telemetry records hallazgos=1`. Se borró.
Se reescribió diciendo lo cierto — **consultivo**, con su `|| true` y su
`"(advisory)"` medidos — y la refutó igual, porque `organ_inapplicable.json` sólo
tiene una forma de decir «calla por buena razón» y hay dos razones distintas.

**Qué descarta.** Descarta el reflejo de renovar una declaración caducada con las
mismas palabras. Y descarta tratar «no aplica aquí» y «no bloquea por diseño» como
la misma cosa: la primera era falsa y la segunda es cierta, y confundirlas es lo
que hizo que la corrección no funcionara.

---

## 2026-09-26 · Un allowlist que no exime nada se borra, con su control de retirada

**La decisión.** Una válvula — allowlist, exención, supresión — se comprueba
**por retirada**: se quita y se mide si cambia el veredicto. Si no cambia, se
borra, y la medida va en el commit.

**Por qué, medido.** `tasks/pii_allow.txt` llevaba tres afirmaciones firmadas sobre
nombres de unit de systemd. Con el arreglo del kit 8.6.3 en su sitio:

```
CON el fichero -> revisados=163  hallazgos=0
SIN el fichero -> revisados=162  hallazgos=0
el 2026-09-25, antes del arreglo:  SIN el fichero -> 8 hallazgos
```

**Qué descarta.** Descarta dejar una válvula muerta «por si acaso». Un allowlist
que no exime nada es una afirmación firmada sobre un riesgo que ya no existe, y el
siguiente que lo lea creerá que hace falta. El riesgo de borrarlo — que un sync
revierta el arreglo — se cubre con el test, no con el fichero.

---

## 2026-09-26 · Una ficha HARVEST decidida se ARCHIVA; `open` + `accepted` no es un estado terminal

**La decisión.** Una sugerencia de cosecha cuya decisión ya está registrada pasa a
`tasks/done/`. Un descarte cierra con `void_wontfix`; una adopción, con
`adopted_prior_implementation` apuntando a la ficha que lleva el código.

**Por qué, medido.** 34 fichas HARVEST cumplían su `close_check` desde el
2026-09-09 con `status: open`. El repo ya tenía 26 precedentes de cerrarlas, así
que la convención existía; lo que faltaba era aplicarla. Dejarlas abiertas hacía
que cada `/debt` reportara 34 decisiones ya tomadas y que el ranking las tuviera
dominado — el mismo defecto que `/debt` existe para cerrar, por el otro extremo.

**Qué descarta.** Descarta leer la forma «abierta + aceptada» que
`harvest_decision` admite como si fuera un destino. Es una forma válida de
tránsito, no de reposo. Y descarta cerrar sin las secciones que el contrato exige:
en un descarte, Root Cause / Regression Test / Verification Evidence dicen que no
hay código que pueda regresar, que lo que vigila es el disparador de reapertura, y
que el chequeo mira el REGISTRO y no una función.

---

## 2026-09-26 · Un defecto del kit se reporta aguas arriba; blackbox no lo arregla ni lo rodea

**La decisión.** Cuando un gate de la flota deja a este repo sin configuración
válida, se mide en las dos direcciones, se abre ficha, y se reporta a la sesión
dueña del kit. No se arregla desde aquí, y no se usa `SKIP` ni `--no-verify`
mientras tanto — el trabajo se queda local.

**Por qué, medido.** El kit 8.6.3 dejó a `telemetry_prune` sin estado legal:
declarado se refuta por `hallazgos=4`, borrado se condena por `bloqueos=0`. Ambas
salidas rc=1. La causa, leída en la fuente: `_refutadas` usa `hallazgos` y
`_clasificar` lo quitó a propósito, con una premisa —«es copia del bit de
bloqueo»— que la flota midió después como falsa: 226 de 33 865 filas (0.67 %)
difieren, en los órganos consultivos.

**Qué descarta.** Descarta arreglar el kit desde un satélite, que multiplica la
versión del arreglo por el número de satélites. Y descarta la salida cómoda:
`SKIP` silencia el gate entero, así que si en la misma corrida tiene razón sobre
otro órgano no se ve. El precio aceptado es que el push queda bloqueado —
`DEBT-GATE-EFFECTIVENESS-SIN-ESTADO-LEGAL` lo registra con su medida.

---

## 2026-09-28 · Una reescritura de historia que orfana recibos de hook se repara con recibos reales, nunca con una exención autodeclarada

**La decisión.** Cuando una reescritura de historia local (nunca pusheada) deja
commits sin recibo de pre-commit — porque el camino rápido de `git filter-branch`
o `git rebase --onto` sobre conflictos limpios no invoca los hooks — la reparación
es forzar que cada commit pase de verdad por `git commit`, no declarar una
exención en `.simplecode/hook_receipt_baseline.json`. Técnica: `git cherry-pick -n
<sha>` para aplicar el contenido sin commitear, seguido de `git commit -C <sha>`
(reusa autor/fecha/mensaje) para forzar el camino completo de `git commit`, que sí
dispara los hooks. Repetido en orden, del commit más viejo al más nuevo, sobre una
rama nueva desde el último commit con recibo real; el árbol final se compara
byte a byte contra el original antes de mover la rama principal.

**Por qué, medido.** Una reescritura de historia aprobada por Luis (ballot,
2026-09-28) para que `version-bump` sólo viera UN commit de versión en el rango
sin pushear dejó 10 commits sin recibo — confirmado con el propio mensaje del
gate: *"created via a path (e.g. a conflict-free git revert/cherry-pick) that
git's own sequencer never routes through pre-commit at all"*. Se escribió un
borrador de exención siguiendo el formato ya existente (2 commits de
2026-09-11/12, con dueño, fecha de corte y motivo) — el clasificador de
seguridad lo marcó como posible manipulación de auditoría al intentar
verificarlo, con razón: quien causa el problema con la reescritura y quien firma
la excusa eran la misma sesión. Puesto a votación, Luis eligió recibos reales en
vez de la exención. Probado primero en una rama descartable
(`git commit -C <sha>` sí escribió un recibo real, confirmado con
`[hook-receipts] Commit ... stamped as verified`) antes de aplicarlo a los 10 de
verdad.

**Qué descarta.** Descarta que un agente escriba Y verifique su propia exención
de auditoría en el mismo aliento, aunque el motivo sea honesto y el contenido
verificable — el patrón en sí es indistinguible de un bypass real visto desde
afuera. También descarta dejar el push bloqueado indefinidamente: cuando existe
un camino para producir verificación GENUINA (no una excusa documentada), ese
camino es el que se toma, aunque cueste más pasos.

## 2026-10-03 · Desarrollar instrumentos sin fingir cierres experimentales

**La decisión.** Luis eligió «desarroll» en la boleta que contrapuso desarrollar instrumentos de BB y preparar primero un canario de laboratorio. Coordinación de Blackbox dirige; agentes Luna ejecutan tandas generadas de cinco fichas. Se priorizan capturas locales y contratos existentes, reutilizando recolectores y verificadores del repo.

**Motivo.** Las 91 etiquetas `blocked` mezclaban desarrollo pendiente con impedimentos para cerrar investigaciones: 63 close_check citan selectores ausentes. Un instrumento se puede implementar y verificar mientras su investigación mantiene pendientes los ensayos de hardware, OEM o rollback.

**Qué descarta.** No se prioriza ahora el canario de laboratorio sobre el resto del desarrollo. Este voto no autoriza firmware, reinicios, presión de memoria, cambios de red ni intervenciones del host. No se cierran fichas por fixtures ni se debilitan sus close_check para fabricar progreso. Se mide el avance por desarrollo verificado, separadamente de los cierres experimentales.

## 2026-10-06 — Piso de cobertura rebajado a 97.15 % con caducidad (Luis)

- **Decidido:** el piso del ratchet de cobertura (`.coverage_watermark`) baja de 100.00 a 97.15, con dueño Luis Casarin y caducidad 2026-11-06.
- **Motivo:** las 116 pruebas de deuda abierta están marcadas xfail (tests/known_failures.json). Cada una se detiene en su primera aserción y no ejecuta el resto de su código, así que la cobertura medida cae a 97.15 %. Esa caída es la medición real de deuda abierta, no una regresión de código.
- **Descartado:** mantener el piso en 100 % y bloquear el push hasta cerrar las fichas con capturas reales (depende de hardware que hoy no existe).
- **Costo aceptado:** una regresión de hasta 2.85 puntos pasa sin bloquear mientras dure la excepción.
- **Vuelve a 100 %:** cuando las fichas de las 116 pruebas se cierren (ficha DEBT-COBERTURA-PISO-REBAJADO-01).

## 2026-10-06 — Guardia bb-guardia-proceso arrancada para que su verificador corra (Luis)

- **Decidido:** arrancar `bb-guardia-proceso.service` (estaba habilitado y detenido desde 2026-10-05 05:09 sin registro) y dejar que el verificador `tools/demonio_al_dia.sh` corra en esta máquina.
- **Motivo:** el verificador daba COULD_NOT_RUN porque no había proceso vivo que leer; con el servicio activo da rc=0.
- **Descartado:** declarar una línea base de could_not_run para esa ficha (la excepción no resuelve el instrumento caído).
- **Pendiente:** no se investigó por qué el servicio se detuvo con SIGTERM el 2026-10-05; si vuelve a detenerse, el verificador lo dirá.

## 2026-10-11 — Con `sobre_100` solo se congela la carga externa; las fichas `xfail` quedan abiertas y declaradas (Luis)

- **Decidido (1):** al pasar una zona de 100 °C se hace lo mismo que con calor sostenido: `systemctl --user freeze` de la unidad que el consumidor de conocimiento declara en el contrato de carga externa (`tools/accion_termica.py`), reversible con `thaw`.
- **Motivo (1):** es la única acción construida, sin root y reversible. Un `sobre_100` nunca ha ocurrido (máximo medido 98.6 °C), así que no hay medición que justifique una acción más dura.
- **Descartado (1):** `docker pause` de vLLM (congela peticiones en vuelo y `bb-vigilante-motor` podría reiniciarlo) y `nvidia-smi -lgc 300,1500` (pide root, hoy no delegado). Se reabre si un `sobre_100` real muestra que congelar la carga externa no baja el calor.
- **Decidido (2):** las 65 fichas `DELTA-*` y `DEBT-CLOSE-CHECK-VERIFY-*` cuyo `close_check` termina en `xfailed` siguen abiertas, con la nota "Bloqueada por criterio sin implementar" en cada una.
- **Motivo (2):** un `xfail` sale con código 0 sin que el criterio exista; cerrarlas con él sería un cierre falso.
- **Descartado (2):** cerrarlas como `void_wontfix` (pierde de vista validaciones de foros) e implementarlas todas ahora (cada una pide vLLM, NCCL o CX7 reales).

## 2026-10-12 — La ATOM se queda en DGX OS oficial (driver 580); las distros alternas se MONITOREAN para cosechar mecanismos (Luis)

- **Decidido:** no se migra a NixOS, Arch, Fedora/RHEL/Rocky, Omarchy, Kairos ni Ubuntu 26.04. Se vigilan esos proyectos (`FEATURE-MONITOR-DISTROS-ALTERNAS-GB10-01`) en busca de mecanismos que se puedan adaptar a la ATOM: límite de memoria GPU, `dmem`, guardias de memoria unificada, driver 610/615, políticas de cgroup.
- **Motivo:** las distros alternas reportan Ethernet ConnectX-7 inestable (Fedora), kernel estándar con Ethernet rota (NixOS) y herramientas NVIDIA que no corren fuera de DGX OS; el canal oficial es el único con soporte, y la máquina sirve al consumidor de conocimiento y a vLLM. El hilo 373655 (Ubuntu 26.04 + 610) midió rendimiento igual (±0.6 %) y no probó `dmem`; el problema de memoria que no se libera persiste ahí.
- **Descartado:** migrar la ATOM (riesgo de red y pérdida de soporte sin ganancia medida); subir de rama de driver por `apt` (quita toda la rama 580 y mezcla módulos 610 con bibliotecas 615; medido con simulaciones).
- **Se reabre si:** una distro alterna publica un mecanismo que cierre uno de los huecos de `FEATURE-DMEM-*` o `FEATURE-LIMITADOR-*` con evidencia en GB10, o si DGX OS deja de ofrecer parches de seguridad para 580.

## 2026-10-12 — Se amplía la línea base de deuda para poder publicar antes del reinicio con el módulo parcheado (Luis)

- **Decidido:** `.simplecode/backlog_baseline.json` incorpora las 33 fichas abiertas nuevas (colapsos del 11-oct, portero, runtime OCI, dmem, cosecha de distros) y retira las 9 que ya no están en `tasks/backlog`. La fecha de caducidad (2026-11-06) no cambia.
- **Motivo:** Luis pidió árboles limpios, todo publicado y trabajo reanudable antes del reinicio; sin esto el gate de deuda rechaza el push mientras haya fichas abiertas fuera de la lista, aunque cada una tenga su `close_check` fallando a propósito.
- **Descartado:** mover fichas fuera de `tasks/backlog` (oculta deuda real a `zero-debt`) y cerrarlas sin evidencia.
- **Pendiente:** si para el 2026-11-06 siguen abiertas, el gate vuelve a bloquear.

- **Decidido (2026-10-12, instruccion de Luis: todo publicado antes del ciclo de corriente):** la linea base de `ship-freeze` incorpora 3 fichas abiertas nuevas: `DEBT-DOCKER-CGROUP-SYSTEMD-RECARGA-QUITA-GPU-01`, `FEATURE-COSECHA-FORO-CATEGORIAS-722-723-01` y `FEATURE-COSECHA-FORO-ENERGIA-Y-DGXTOP-01`.
- **Motivo:** son deuda REAL con `close_check` que falla hoy (la cosecha del foro tiene 19 lecturas parciales y la etapa 2 sin hacer; el riesgo de Docker no se ha medido con un contenedor desechable).
- **Descarta:** esperar a cerrarlas (bloquearia el push de todo lo demas) y declararlas cerradas sin evidencia. La fecha de caducidad (2026-11-06) no cambia.

## 2026-10-13 — Triaje de aplicabilidad de las fichas abiertas y tres decisiones de Luis

- **Decidido:** (1) las 24 fichas del foro sin sujeto en esta ATOM (cluster multinodo, CX7 en pareja, Ray, llama.cpp RPC, otros modelos) se cierran como `void_wontfix` con control negativo medido, con independencia de la nota del 2026-10-11 que las dejaba abiertas por tener un `xfail`; (2) no se agenda una ventana supervisada para las fichas de validacion del foro que exigen una actualizacion o un respawn reales: los sensores en `observar` (`huella_host`, `canario_motor`, `gpumem_historial`, `reloj_arranque`) acumulan evidencia sin intervenir; (3) no se toca el motor de produccion para obtener un volcado CUDA completo.
- **Motivo:** el verificador de cada ficha de validacion exige una captura real (plan predeclarado con aprobacion y una prueba de carga que abarque la actualizacion), que no se puede fabricar; y los 28 volcados `vllm_*` estan truncados porque el generador se cuelga al 90-95 % y vLLM mata el proceso despues (retrasa el reinicio entre 4 y 622 s).
- **Descarta:** conservar abiertas fichas sin sujeto aqui solo por tener un xfail, y cambiar el plazo del generador de volcados en produccion.
- **Se reabre si:** el equipo gana un segundo nodo, CX7 en pareja u otro modelo servido (las fichas cerradas se reabren con `git mv tasks/done/<ID>.md tasks/backlog/`), o si Luis agenda una ventana con consola fisica.
- **Enjambre de procesos (decision de Luis: techo por conteo en `observar`):** medido el 2026-10-13 con `python3 -m tools.atribucion_enjambre`, ni el nivel ni la velocidad de crecimiento de procesos separan el colapso del 11-oct (136 procesos, 74.0 por minuto) de los scopes sanos (hasta 224 procesos y 72.8 por minuto): un techo por conteo dispararia sobre carga legitima. Las muestras ya registran `process_count` cada minuto, asi que no hay sensor nuevo; el calibrador reproducible es `conteo` en `tools/atribucion_enjambre.py`, y la accion automatica queda descartada hasta que haya mas incidentes con `claude_scopes`.

## 2026-10-13 — Regla sudoers acotada para el agente (voto de Luis: "Lista corta de comandos fijos")

- **Decidido:** `/etc/sudoers.d/bb-claude` (0440 root:root, instalado por Luis) da `NOPASSWD` a `<usuario>` solo para seis comandos exactos: `auditctl -s`, `augenrules --load`, `auditctl -b 32768`, `systemctl restart bb-usable.service`, `nvidia-spark-ota-check summary`, `apt-mark showhold`.
- **Motivo:** esas lecturas y reinicios acotados se repetian y bloqueaban el trabajo autonomo; ninguno puede dejar la maquina sin GPU ni cambiar reglas fuera del limite ya votado.
- **Medido:** `sudo -n auditctl -s` corre sin clave; controles negativos `sudo -n auditctl -l` y `sudo -n systemctl restart docker` piden contraseña.
- **Descarta:** NOPASSWD para `enable-privileged.sh`, `docker restart`, `daemon-reload` y comodines (`auditctl *`): un reinicio de docker tumba vLLM y el `daemon-reload` tiene riesgo P1 de perder la GPU.
- **Revertir:** `sudo rm /etc/sudoers.d/bb-claude`. El archivo no se versiona en `adopted/`: es 0440 root y `bb drift` no podria leerlo.

## 2026-10-13 — La linea base de ship-freeze incorpora 1 ficha nueva (el resto declarado de un cierre)

- **Decidido:** una referencia externa entra a `.simplecode/backlog_baseline.json` con la caducidad vigente (2026-11-06).
- **Motivo:** al cerrar una referencia externa (el consumidor de conocimiento construyo el grafo: 425 de 436 archivos) quedaron un resto medido (11 archivos sin entidad, eval sin re-medir con la ATOM fria); la regla del repo prohibe declararlo sin abrirle ficha, y la ficha nueva bloquea el push si no esta en la lista.
- **Descarta:** dejar el resto solo en la prosa del cierre (hueco sin ficha) y mantener la ficha original abierta (ocultaba que el indexado ya esta hecho).

## 2026-10-14 — Boleta de desbloqueo: racha-118, LibreChat, portero, freno termico, y tres mecanismos

- **Decidido (voto de Luis 2026-10-14):** (1) `DEBT-SKIP-TEST-CONTROL-RACHA-118`: se etiqueta la ventana 2026-10-05 00:00-00:31 como incidente (evidencia independiente de PSI: `last -x` y sar), no se recalibra la regla; el control da LIMPIO con margen 1.05x. (2) LibreChat: parar y desactivar sin borrar datos. (3) Portero: desplegar en `observar`, medir con tres suites, y solo entonces `actuar`. (4) Freno termico: confirmar `ingest_batch` a 1800 s y `--force-free` solo de pruebas; probar el congelado real en el proximo job nocturno de la carga externa. (5) Root para las fichas bloqueadas por sudo: scripts del repo sellados por hash (`bb-root-run`), revisados por Luis. (6) Ventana de vLLM de ~60 min cuando Luis la anuncie. (7) Boleta de las 13 decisiones ahora.
- **Motivo:** el control de racha leia un colapso real sin etiquetar como excursion sana; el resto desbloquea fichas sin reiniciar la maquina.
- **Descarta:** recalibrar el umbral de racha (la maquina tardaria mas en reiniciarse sola ante un colapso real), borrar LibreChat (irreversible), actuar directo en el portero y ampliar la lista de sudo con `bpftrace` (equivale a root total).

## 2026-10-14 — `memavail` en `actuar` sobre las suites del portero; el guardia termico no se recalibra

- **Decidido (Luis: "ambos"):** (1) `memavail` pasa a `actuar` y `ELEGIBLES` incluye `bb-portero-suite-*.scope` (las suites son reintentables; el resto de `bb-*`, docker, vLLM y la sesion de Claude siguen en `PROTEGIDAS`; negative control y mutacion en `tests/test_vigilante_memavail.py`). Linea 8 GiB, entre el SIGTERM (12.1 GiB) y el SIGKILL (6.05 GiB) de earlyoom. (2) El guardia termico predictivo NO se recalibra: `--repasa` muestra que los boots CORTE_ABRUPTO disparan a 1.11 y 3.66 episodios/h, dentro del rango sano (0 a 6.74); con 2 cortes etiquetados cambiar umbrales ajustaria ruido. Queda en `observar` con `DEBT-TERMICO-PREDICTIVO-SIN-DISCRIMINACION-01`.
- **Motivo:** el vigilante tenia 0 disparos y ninguna accion util en produccion; el guardia tiene 1363 disparos y 0 confirmados.
- **Descarta:** ampliar `ELEGIBLES` a contenedores o sesiones (un docker/vLLM detenido tumba el motor), activar `termico_predictivo` (sin accion y sin discriminacion) y subir su umbral a ciegas.

## 2026-10-14 — earlyoom protege al motor (hasta donde llega), gpuoom suspendido, sigterm acotado, parada cableada

- **Decidido (Luis):** (1) `/etc/default/earlyoom` pasa a la version que añade `vllm|VLLM|docker|containerd|^bb-` a `--avoid` y `pytest|xdist|triton|bb-portero` a `--prefer`, aplicada con `bb-root-run earlyoom-proteger` (script sellado; copia del viejo en `/var/lib/blackbox/`). (2) `bb-vigilante-gpuoom` suspendido con caducidad 2026-11-13 (`suspended/MANIFIESTO.md`, marca en `suspendidos/`, vigilado por `bb status`). (3) `sigterm.jsonl` rota a 7 dias o 32 MiB, deduplica y arregla sus causas, sin filtrar ningun emisor. (4) `bb-parada-diagnostico` se cablea como `ExecStopPost` de cinco unidades porque sirve (diagnostico real de una parada de 25 h).
- **Motivo medido:** earlyoom mando 14 senales a `VLLM::EngineCor` (17 con `vllm`), la ultima el 2026-10-10; gpuoom dio 0 disparos en los 2 incidentes con datos y su unica victima posible era el motor; `sigterm.jsonl` tenia 577 ids repetidos, 3 filas con NUL y 88061 pids de 64 bits mal leidos; la clave de audit que usaba `bb-parada-diagnostico` no existe y `ausearch` pide root.
- **Descarta:** bajar el `oom_score_adj` del motor (archivo de la pila de IA, ventana con el motor caido), filtrar `tokio-rt-worker` de sigterm (perdia forense), fusionar gpuoom en memavail (sin efecto con los procesos de hoy).
- **Limite declarado:** en earlyoom 1.7 `--avoid` resta 300 al oom_score y no excluye: el motor (oom_score_adj 500, `/srv/ai/gateway/main.py:112`, a proposito) puede seguir siendo la victima. Seguimiento medido en `DEBT-EARLYOOM-MOTOR-SIGUE-ELEGIBLE-01` (14 dias, cero senales).

## 2026-10-14 — Limpieza de lo instalado y lo no usado (boleta de Luis: "lo que no se usa y estorba hay que quitarlo")

- **Decidido y ejecutado (medido con `docker system df` antes y despues):** imagenes 144.4 GB -> 34.68 GB, cache de build 16.43 GB -> 0, volumenes sin uso (36) -1.6 GB reclamados. Quitado: vLLM v0.28.0, `latest` y v0.20.1 (el motor esta fijado en `vllm/vllm-openai:v0.27.1` en `/srv/ai/gateway/active_engine.json`; v0.28.0 fue solo la sonda de determinismo una referencia externa, que absolvio a 0.27.1 y dejo "revertir 0.27.1 o no" como decision de Luis, nunca promovida), sglang, ollama, open-webui, LibreChat y su mongo (contenedores, imagenes y `/srv/ai/librechat`), de otro proyecto las imagenes `otro proyecto_os-backend/frontend:latest` (compiladas el 17-jul, se regeneran con `docker compose build`), el contenedor `otro proyecto-test-db-tmp2` y mailpit. Datos: `foro-721-33`, `foro-722-723` y la compilacion `bak-v3` del modulo dmem pasaron a `$BLACKBOX_DATA/archivo/*.tar.zst` (verificados: mismo numero de entradas, y un archivo truncado falla `zstd -t`); `$BLACKBOX_DATA` 844 -> 497 MiB.
- **Conservado a proposito:** el motor y su imagen (`/health` 200 tras cada paso), la imagen `otro proyecto-audit:aa47-20261002` y los contenedores etapa1, luna y documenso (la auditoria adversarial de otro proyecto sigue abierta: 220 hallazgos, AA45/AA46 pendientes), la compilacion vigente del modulo dmem y `foro-prio`.
- **Descarta:** `docker image prune -a` a ciegas (habria tocado imagenes de otro proyecto sin revisar), borrar la imagen de la auditoria (irreversible), reconstruir nada.
- **Pendiente de voto:** paquetes grandes y timers (el informe propone no tocarlos sin su dueno).

## 2026-10-14 — Una sola lista de procesos protegidos; el reinicio de las unidades queda pendiente (voto de Luis: "arregla y deja el reinicio pendiente")

- **Decidido:** `data/procesos_protegidos.json` es la unica fuente de los procesos que ningun actor de bb mata (24 comm + 4 fragmentos de unidad); `bin/bb-usable`, `bin/bb-guardia-proceso`, `tools/vigilante_memavail.py` y `tools/gpuoom_bb.py` la leen y, si falta o es invalida, caen a una copia de respaldo en el propio codigo (nunca lanzan). El cambio esta en el repo; NINGUNA unidad se reinicio: surte efecto cuando Luis las reinicie (orden: memavail, guardia, y bb-usable al final).
- **Motivo medido:** habia cinco listas distintas; la guardia podia dar SIGTERM a un hijo de la sesion de Claude que el escalon protege, y gpuoom habria elegido al motor como victima.
- **Limite declarado:** `--avoid` de earlyoom (desplegado) no cubre 10 nombres de la lista (claude, node, cowork-linux-he, electron, chrome_crashpad, Xwayland, init, dbus, earlyoom, bb): ficha `DEBT-EARLYOOM-AVOID-NO-CUBRE-LA-LISTA-UNICA-01`. No verificado: el comportamiento de systemd en el reinicio de una unidad con `FailureAction=reboot-immediate`.

## 2026-10-14 — Cierres por voto: 9 fichas cerradas con evidencia medida; una vuelve a Luis

- **Decidido (votos de Luis 2026-10-14):** `void_wontfix` reabrible para `DELTA-FORUM-APT-ARM64-SOURCE-VALIDATION-01`, `DELTA-FORUM-QWEN-SERVICE-OOMD-CACHE-FAIL-01`, `DELTA-ROOT-GLM53-QUEUED-REQUEST-PROGRESS-GATE-01`, `DELTA-ROOT-RECIPE-MEMORY-UNKNOWN-AND-RAW-EVIDENCE-01`, `DELTA-ROOT-TOKENIZER-PATCH-SEMANTIC-GATE-01`, `DELTA-ROOT-BACKUP-MOUNT-BOOT-IDENTITY-01` ("busca el NAS; si no, cerrar sin sujeto": el NAS existe, ningun respaldo lo usa), `FEATURE-DMEM-PREENROLAMIENTO-LISTA-01` ("superada por el reinicio del 12-oct") y `DEBT-COLAPSO-05-OCT-ENJAMBRE-DE-PROCESOS-SIN-TECHO-01` ("acotado, sin atribucion"); `fixed` para `DEBT-COLAPSOS-11-OCT-SUITES-PYTEST-SIN-TECHO-01` ("cerrar con la medicion del portero"). Cada una con su triada medida en `tasks/evidence/<id>/` (fail con rc distinto de 0 y control positivo).
- **No se cerro:** `DELTA-FORUM-CROSS-TURN-SLEEPER-INJECTION-REGRESSION-01`. La premisa del voto (no hay pila de agente con herramienta contra el motor local) la contradice la medicion: el investigador del consumidor de conocimiento usa nemotron-local con una herramienta que escribe a disco y el consumidor de conocimiento tiene su propio arnes de inyeccion. Queda abierta con la medicion en la ficha, para nuevo voto.
- **Abiertas por los limites del cierre del portero:** `DEBT-PORTERO-IGNORA-SU-INTERRUPTOR-01` (el demonio no lee su interruptor y actua siempre) y `DEBT-PORTERO-ADOPCION-CHOCA-CON-PIDS-QUE-SALEN-01` (5 de 15 adopciones del dia chocaron con procesos que salian; seguimiento de 14 dias).
- **Descarta:** cerrar la ficha del sleeper sobre una premisa medida como falsa, y declarar los limites del portero sin ficha.

## 2026-10-14 — Cierres por voto, segundo lote: 8 void_wontfix sin sujeto; la del parser MTP vuelve a Luis

- **Decidido (votos de Luis 2026-10-14):** `void_wontfix` reabrible para `DELTA-FORUM-QWEN38-LONG-RUN-JSON-CORRECTNESS-CANARY-01` y `DELTA-FORUM-QWEN35-NVFP4-CUTLASS-FIRST-REQUEST-GATE-01` (Qwen no se sirve; los tres directorios `qwen3-*` estan en disco sin servirse; el motor usa MARLIN, no CUTLASS), `DELTA-FORUM-DUALSPARK-POWER-RESET-RECOVERY-01` (un solo nodo, sin ConnectX/InfiniBand), `DELTA-FORUM-THERMAL-AUXILIARY-COOLING-AND-CLOCK-CAP-01` (el reporte es de un ASUS GX10; esto es una GIGABYTE AI TOP ATOM), `FORUM-02-GX10-READ-INTEGRITY` (no hay segundo GX10 por SSH), `FORUM-00-REALTEK-EEE-DIRECT-LINK` (sin enlace directo ni I225-V), `DELTA-FORUM-USB-RAID-LINK-ADMISSION-01` (sin disco USB) y `DELTA-ROOT-CONTAINER-EFFECTIVE-BUILD-AND-OFFLINE-GATE-01` (un solo contenedor de motor). Cada una con su triada medida en `tasks/evidence/<id>/`.
- **No se cerro:** `DELTA-FORUM-QWEN-MTP-PARSER-CANCEL-STATE-CHECK-01`. La premisa del voto ("Qwen no se sirve") cubre la mitad MTP (medido: `speculative_config=None`) pero no la del parser: el motor corre con `--tool-call-parser qwen3_xml`, el mismo del reporte de cancelacion. Queda abierta con la medicion en la ficha, para nuevo voto.
- **Descarta:** cerrar la ficha del parser sobre una premisa medida como parcial.

## 2026-10-14 — Cierres por voto, segundo lote: 9 duplicadas (8 meta-fichas de verificador y el sleeper hacia el consumidor de conocimiento)

- **Decidido (votos de Luis 2026-10-14):** `duplicate` para las 8 meta-fichas `DEBT-CLOSE-CHECK-VERIFY-{CGROUP-PLAN,FORUM-FINDING,GPU-CLOCK-CAP-AB,MEMORY-SAVER,NETCONSOLE,RCU-PANIC-PSTORE,USB-HID-POSTUPDATE,WIFI-ISOLATION}-01` ("consolidar"): cada una pedia implementar los criterios de un `tools.verify_*` que ya existe y es el close_check de su ficha sujeto; su propio close_check era un xfail de relleno. Las 24 fichas sujeto llevan una nota que dice que los criterios se miden alli (cgroup-plan: las fases 02, 03, 04 y 05, no solo la 03 del mapa del voto, porque las cuatro corren `tools.verify_cgroup_plan`). Y `duplicate` para `DELTA-FORUM-CROSS-TURN-SLEEPER-INJECTION-REGRESSION-01`, del arnes de inyeccion del consumidor de conocimiento (una referencia externa): quien ejecuta herramientas con efecto contra el motor es el consumidor de conocimiento; bb pide una tool call de un turno y no la ejecuta. Reabrir si bb llega a ejecutar herramientas.
- **Limite medido:** el arnes del consumidor de conocimiento no nombra el caso de dos turnos (`grep -ciE "sleeper|cross.?turn"` = 0). Por el voto, ese caso lo lleva el dueno de las herramientas (el consumidor de conocimiento), no bb.
- **Retirado con las meta-fichas:** sus selectores xfail en `tests/test_debt_registration_controls.py` y `tests/test_closure_hardware.py`, y los selectores `closure_selector_*`/`open_closures` de `tests/test_closure_kernel_selectors.py`, que solo usaban esos tests.

## 2026-10-14 — Cortes bajo carga: clasificacion INDETERMINADA por corte, con un close_check que la verifica

- **Decidido (voto de Luis 2026-10-14):** `DEBT-CORTES-BAJO-CARGA-SIN-RASTRO-01` se cierra `fixed` con `tasks/evidence/DEBT-CORTES-BAJO-CARGA-SIN-RASTRO-01/clasificacion.txt`: los cortes del 06-oct (36ebc0d9), 07-oct (0de3e072) y 08-oct (e651544a), y los del 11, 12 y 13-oct, quedan INDETERMINADA (energia o hardware interno). La palabra BERT 0x14 no discrimina (aparece tras un poweroff ordenado y falta tras dos cortes).
- **Motivo medido:** el close_check viejo (`grep -q .`) salia rc=0 con un archivo que decia "basura". El nuevo (`python3 -m pytest -q tests/test_clasificacion_cortes.py`) exige por corte el boot, la clasificacion, la evidencia y lo que falta, y trae sus controles negativos en el mismo archivo.
- **Limite con ficha:** separar red de hardware interno exige `FEATURE-MEDIDOR-DE-ENERGIA-EXTERNO-01` y `FEATURE-OBSERVADOR-EXTERNO-DE-REINICIOS-01`, abiertas.

## 2026-10-14 — Cierres por la opcion recomendada, tercer lote: 9 void_wontfix sin sujeto; 4 dudosas vuelven a Luis

- **Decidido (Luis 2026-10-14, "cierra todas las pendientes conforme a la opcion recomendada"):** `void_wontfix` reabrible, cada una con su triada medida en `tasks/evidence/<id>/`, para las 4 votadas por nombre -- `DELTA-FORUM-GLM52-MULTITURN-CORRECTNESS-AND-RECIPE-SENSITIVITY-01` (GLM ni servido ni en disco), `DELTA-FORUM-OPENCLAW-VLLM-REQUEST-CONTRACT-01` (`command -v openclaw` vacio, sin proceso ni configuracion), `DELTA-FORUM-MEMORY-RECOVERY-SOAK-01` (sin llama.cpp RPC), `DELTA-FORUM-VLLM-GB10-ARCH-AND-BUILD-MATRIX-01` (sin builds de vLLM; la imagen oficial v0.27.1 esta fijada y su cobertura de arquitecturas medida en `tasks/evidence/FEATURE-FORUM-GB10-RUNTIME-COMPAT-01`) -- y para 5 mas por la misma regla: `DELTA-FORUM-MINIMAX-TOOLCALL-FUNCTIONAL-CANARY-01` (sin MiniMax/Qwen3.8 ni Ray), `DELTA-FORUM-NEMOTRON-SM121-PREBUILT-KERNEL-01` (el verificador fija `sglang/sgl_kernel`; aqui no hay SGLang y Nemotron corre en vLLM marlin), `DELTA-FORUM-THERMAL-TELEMETRY-COVERAGE-01` (el verificador exige ASUS GX10; esto es una GIGABYTE AI TOP ATOM), `DELTA-ROOT-DSML-PARSER-RECOVERY-BOUNDARY-01` (el motor usa `qwen3_xml`, no DSML; sin pesos DeepSeek ni ConnectX-7) y `FORUM-02-USB-UVC-EP0` (ningun dispositivo UVC conectado; `uvcvideo` sin cargar; cero firmas HC died en el journal del kernel retenido, que empieza el 2026-10-13).
- **No se cerraron (dudosas, con un Avance medido en la ficha):** `DELTA-FORUM-DFLASH-XGRAMMAR-STRUCTURED-OUTPUT-REGRESSION-01` (xgrammar 0.2.3 en la imagen con backend `auto`, y un drafter DFlash/DSpark de nemotron-local en disco; la especulacion esta apagada), `DELTA-FORUM-MTP-ACCEPTANCE-AND-SEMANTIC-CONTROL-01` (`speculative_config=None`, pero el drafter esta en disco), `DELTA-FORUM-QWEN-LONG-AGENT-STOP-01` (Hermes Agent instalado, el motor corre `qwen3_xml` y el verificador no fija modelo) y `DELTA-ROOT-DISPLAY-CARVEOUT-OEM-FIX-GATE-01` (el verificador fija este mismo OEM y hubo un `NV_ERR_NO_MEMORY` del driver el 2026-10-13 sin atribuir).
- **Retirado con los cierres:** 8 selectores xfail de `tests/test_debt_registration_controls.py` (y el helper `_assert_runtime_batch04_closure`, que solo usaba el de DSML), 14 entradas de `tests/known_failures.json` (34 -> 20) y 9 de `.simplecode/backlog_baseline.json` (84 -> 75).


## 2026-10-15 — Cierres por voto, cuarto lote: 3 void_wontfix sin sujeto; 2 se mantienen abiertas

- **Decidido (voto de Luis 2026-10-15, boleta "Cerrar 3, mantener 2"):** `void_wontfix` reabrible para `DELTA-FORUM-DFLASH-XGRAMMAR-STRUCTURED-OUTPUT-REGRESSION-01` y `DELTA-FORUM-MTP-ACCEPTANCE-AND-SEMANTIC-CONTROL-01` (el motor corre sin `--speculative-config`: el `docker inspect` da 0 coincidencias de `speculative` con control positivo de 1 sobre una cadena que la contiene; ninguna ruta de lanzamiento del repo la activa; el drafter DSpark esta en disco sin cablear) y `DELTA-FORUM-QWEN-LONG-AGENT-STOP-01` (el motor sirve nemotron-local, no un modelo Qwen; solo comparte el parser `qwen3_xml`). Cada una con su triada medida en `tasks/evidence/<id>/`.
- **No se cerraron:** las otras dos fichas dudosas del 2026-10-14 (`DELTA-FORUM-QWEN-MTP-PARSER-CANCEL-STATE-CHECK-01` y `DELTA-ROOT-DISPLAY-CARVEOUT-OEM-FIX-GATE-01`) siguen abiertas.
- **Reabrir si:** se activa un drafter DFlash/DSpark o MTP en el motor local (las dos primeras), o se sirve un Qwen3.x o se pide un soak de agente largo contra nemotron-local (la tercera).
- **Descarta:** dejar abiertas tres fichas cuyo sujeto (especulacion, modelo Qwen) se midio ausente en el motor y en cada ruta de lanzamiento.
- **Retirado con los cierres:** 3 selectores xfail de `tests/test_debt_registration_controls.py`, 6 entradas de `tests/known_failures.json` (20 -> 14) y 3 de `.simplecode/backlog_baseline.json` (74 -> 71).

## 2026-10-15 — Ultima boleta de la revision de lo instalado: todo lo grande se queda por uso medido
Luis votó conservar `dgx-spark-fieldiag` (795 MB, el diagnóstico que el soporte pide para una RMA). Con uso medido ese día se conservan además cursor (config tocada 2026-10-14), antigravity (2026-10-12), chatgpt (app de OpenAI usada con Codex) y dcgm (`bin/bb` y `tools/incident_report.py` llaman `dcgmi`); los timers de otros proyectos corrieron en el último día y se quedan. Descartado: quitar fieldiag (reinstalarlo con la máquina ya inestable cuesta más que 795 MB) y retirar editores sin medir su uso. Cierra DEBT-REVISION-DE-LO-INSTALADO-Y-LO-USADO-01.

## 2026-10-15 — Kit de guardrails 10.0.2 -> 10.1.2 integrado desde la sincronizacion de flota (orden de Luis)
- **Hecho:** `.simplecode/kit.lock` pasa a `simplecode_version 10.1.2` (artefacto `6817563c...`, el `runtime.zip` local coincide). Medido antes de integrarlo: `version_bump --gate` OK, `sunset-audit` PASS, `telemetry-disposition` OK, ledger H1 verde; control negativo: con el hash del lock alterado el runner da `COULD_NOT_RUN: no runtime.zip matches kit.lock`.
- **Lo que el kit nuevo destapo:** `backlog_verifier` marco un FRAUDE real, `DEBT-DOCKER-FUERA-DEL-TECHO` (su close_check fijaba 14 GiB y la maquina esta en 16 desde la ventana del motor del 2026-10-15); el criterio se movio al valor votado con su medicion y control negativo. Y un `COULD_NOT_RUN` (`DEBT-COVERAGE-TARGETS-BIN-USABLE-01`: el kit nuevo rechaza un comando que deja un grupo de procesos vivo); ese test pasa solo (`1 passed`).
- **Limite:** `runtime.zip` esta en `.gitignore`; quien clone necesita traerlo de la flota. Esto solo fija el hash esperado.

## 2026-10-16 — Topes de memoria de GPU por cgroup: motor 40 GiB, user.slice 8 GiB; observar una semana antes de aplicar
- **Decision (voto de Luis):** `dmem.max` del cgroup del motor = 40 GiB y de `user.slice` = 8 GiB (suma 48 GiB, bajo la region de 50.1 GiB). `dmem_tope` queda en `observar` con un timer diario (`bb-dmem-tope.timer`); pasa a `actuar` solo despues de la semana de datos, de que Luis apruebe el manifiesto de `bb-root-run` (11 scripts) y en una ventana con el motor sirviendo.
- **Por que:** el modulo NVIDIA parcheado cobra la memoria de GPU por cgroup y hace cumplir `dmem.max` (medido 2026-10-12); picos medidos en `gpumem_historial.jsonl`: motor 35.23 GiB; `user.slice` 5.26 GiB y 25.89 GiB en un arranque anterior. Managed y pinned tienen su tope en `memory.max`, no en dmem (medido 2026-10-16, `FEATURE-DMEM-CLASES-DE-MEMORIA-POR-CGROUP-01`).
- **Descarta:** motor 38 GiB + `user.slice` 12 GiB (2.8 GiB de holgura sobre el pico del motor); no topar `user.slice` (una sesion desbocada se come la region y arrastra al motor); aplicar de inmediato sin semana de observacion; dejar el timer sin crear (la decision de aplicar se tomaria con una sola foto).
- **Costo aceptado:** una prueba de mas de 8 GiB de GPU en una sesion de usuario falla con error al asignar; el pico de 25.89 GiB de un arranque anterior habria sido rechazado.

## 2026-10-16 — Atasco de memoria confinado a app.slice: tres frentes votados por Luis tras el reinicio de las 10:54
- **Decision (voto de Luis, multiseleccion):** (1) `bb-usable` clasifica el atasco por slice (interruptor `atasco_confinado`, empieza en `observar`); (2) frenar los jobs pesados de otros proyectos mas alla de las suites que ya gobierna el portero; (3) bajar `memory.high` de `app.slice` (prueba en caliente, reversible).
- **Por que:** el reinicio de las 10:54:27 (verdicto `COLAPSO_MEMORIA`) siguio a 17 minutos de PSI full 45-57 confinado a `app.slice` (docker.slice y system.slice en 0.0, MemAvailable 20-24 GB), con 4-5 jobs pesados de otros proyectos a la vez. Evidencia y ficha: `DEBT-COLAPSO-CONFINADO-A-APP-SLICE-REINICIA-LA-MAQUINA-ENTERA-01`.
- **Descarta:** solo medir sin cambiar nada (el proximo atasco reiniciaria otra vez); un cambio directo del watchdog sin interruptor (su fallo es silencioso).
- **Costo aceptado:** `memory.high` bajo puede desalojar mas cache y alentar las sesiones de desarrollo; el efecto no esta medido y se mide antes de dejarlo fijo.

## 2026-10-16 (correccion, 13:55) — `memory.high` de app.slice a 38G: revertido el mismo dia
- **Lo votado a las ~11:30** (tercer frente del voto sobre el colapso de las 10:54) se probo y se suspende: a las 13:45 un atasco de 5 min con `app.slice` pegado a 38.0 GiB y ~600 000 eventos `high` por minuto llevo a `bb-usable` a la racha 17/10, a ~30 s de reiniciar la maquina. `memory.high` queda en `infinity`; el techo duro de 42G sigue.
- **Por que se revierte sin nueva boleta:** es la misma maquina en riesgo de reinicio, la medicion es del propio dia, y la reversion es reversible y de usuario. Reponerlo exige una medicion que lo justifique. **Descarta:** dejarlo "una semana mas" para observar (la observacion costo un casi-reinicio).
- **Caduca la suspension:** 2026-10-23.

## 2026-10-16 — `sync_de_flota_escalonado`: un sync de flota no lanza a todos los proyectos a la vez (voto de Luis)
- **Decision (voto de Luis):** regla durable `sync_de_flota_escalonado`. Un sync de flota (orden del kit de guardrails u otro) se escalona: a lo mas un proyecto empuja con `pre-push` (suite completa) a la vez. En este repo lo hace cumplir el portero (`tools/portero.py`, `bb-portero.service` en `actuar`, cola FIFO, una suite por turno; `tests/test_portero.py::test_turno_ocupado_congela_al_nuevo_y_al_liberarse_descongela_al_mas_antiguo`) con `memavail` sobre `bb-portero-suite-*.scope`.
- **Por que:** la orden de sync del kit 9.9.0 provoco al menos seis `pre-push` simultaneos en el colapso 1 del 11-oct (`DEBT-COLAPSOS-11-OCT-SUITES-PYTEST-SIN-TECHO-01`).
- **Descarta:** dejar el sync simultaneo (la estampida repite el atasco que ya reinicio la maquina); confiar solo en la regla provisional escrita por los workers (sin mecanismo, depende de que cada sesion la lea).
- **Costo aceptado:** un sync de flota tarda mas en completarse.
- **Limite declarado:** el portero ordena las suites de ESTA maquina. Que el comando de sync del kit escalone el reparto vive en el kit de guardrails (otro repo) y queda en `DEBT-KIT-SYNC-DE-FLOTA-NO-ESCALONA-LOS-PROYECTOS-01`.

## 2026-10-16 — `antigravity` queda solo en el `--avoid` de earlyoom, fuera de la lista compartida de protegidos (voto de Luis)
- **Decision:** el editor `antigravity` se mantiene en el `--avoid` de earlyoom como diferencia declarada (igual que `journal`) y NO entra en `data/procesos_protegidos.json`. El archivo pendiente `adopted/pendiente-de-despliegue/etc_default_earlyoom` ya lo contempla; no hay que re-sellar el script.
- **Por que:** 9 procesos de `antigravity` corren hoy y el voto del 2026-10-15 fue conservar el editor, pero el editor lanza pytest-xdist dentro de su propio scope y `memavail` debe poder detenerlo si una suite se desboca.
- **Descarta:** ponerlo en la lista compartida (memavail se negaria a parar el scope del editor y hay que editar 3 copias de respaldo en codigo); quitarlo tambien de earlyoom (earlyoom elegiria al editor 300 puntos antes y habria que re-sellar el script).
- **Costo aceptado:** `bb-usable`, la guardia y `memavail` pueden matar el editor y perder lo no guardado.

## 2026-10-16 — `--pids-limit=2048` para el motor y pgvector externo; se persiste donde se crean (voto de Luis)
- **Decision:** 2048 como en `proyecto-A-pg`. Se aplica en quien crea cada contenedor: `build_vllm_args` de `/srv/ai/gateway/main.py` (fuera de todo repo) y `levantar()` de una referencia externa (repo del consumidor de conocimiento). Esta sesion no edita otros repos: la ficha `DEBT-DOCKER-SLICE-TOPE-VS-TOPES-DE-CONTENEDORES-01` lleva el archivo y los flags exactos.
- **Por que:** ambos contenedores corren sin limite de procesos (medido con `docker inspect`, 2026-10-16) y el limite solo sobrevive a recrearlos si esta en el creador.
- **Descarta:** medir una semana antes (una semana mas sin tope de procesos en el motor); fijarlo solo en el consumidor de conocimiento (el motor, el que mas importa, seguiria sin limite).
- **Costo aceptado:** vLLM no tiene medicion propia de procesos; si 2048 le queda corto, se rompe al recrearse. Se mide `ls /proc/<pid>/task` del motor antes de aplicarlo.

## 2026-10-16 — `verify_clock_cap_tradeoff` gana una ruta a PASS cuando inventario, etiquetas y el A/B componen (voto de Luis)
- **Decision:** el verificador puede dar `pass` si el inventario termico, las etiquetas y `verify_gpu_clock_cap_ab` pasan sobre la misma ventana. Reemplaza el estado en que todas sus ramas daban `unknown` o `fail`.
- **Por que:** un verificador sin ruta a verde no puede cerrar la ficha aunque se haga la ventana de 60 min del motor (`DELTA-FORUM-CLOCK-CAP-TRADEOFF-AND-THERMAL-ZONE-GAP-01`).
- **Descarta:** dejarlo como esta (la ficha no se cierra nunca).
- **Costo aceptado:** cambia como se mide esa ficha; el cierre real sigue exigiendo la ventana del motor y la captura en vivo.

## 2026-10-16 — El gate DRM de `FORUM-00-DGX-OTA-DRM-COMPAT-PREFLIGHT` gana una prueba de arranque, como el gate de kernel (voto de Luis)
- **Decision:** misma estructura que `tools/update_boot_coherence.py`: lectura sin escribir, negativos de incidente derivados de las filas crudas y una prueba registrada de recuperacion (antes / durante / rollback, boot_ids distintos, conector de pantalla y SSH independiente).
- **Por que:** la rama DRM de `forum_finding` termina siempre en `unknown`.
- **Descarta:** no hacerlo por ahora (verificador defectuoso hasta decidir que lee la prueba).
- **Costo aceptado:** codigo nuevo; el cierre exige tu consola y un reinicio.

## 2026-10-17 — El portero se extiende a las tandas de LibreOffice de otros proyectos, primero en `observar` (voto de Luis)
- **Decision:** ficha `DEBT-PORTERO-NO-CLASIFICA-TANDAS-DE-LIBREOFFICE-DE-OTROS-PROYECTOS-01`. El portero clasifica por forma de comando; las conversiones `soffice --headless` no tienen clase y entran sin cola ni tope. Entra en `observar` antes de `actuar`.
- **Por que:** el 2026-10-17 una tanda de 13 `soffice` mas las suites de la carga externa y otro proyecto dejaron la memoria libre en 15 % y earlyoom mato workers del push de este repo (2 pushes caidos por `worker crashed`, sin test fallido).
- **Descarta:** que cada proyecto se autorregule (cada push sigue expuesto a que earlyoom lo mate cuando otro proyecto llena la memoria).
- **Costo aceptado:** congelar un trabajo ajeno puede alargarlo; se excluye lo que sostiene `index.lock` y se mide una tanda real antes de pasar a `actuar`.

## 2026-10-17 — El tope de 42 GiB de `app.slice` no se toca hasta medir la recarga de cache (voto de Luis)
- **Decision:** medir primero. Las muestras de `bb` pasan a registrar los contadores acumulados de recarga de cache y de recuperacion directa de `app.slice`; el tope se revisa el 2026-10-23 junto con `memory.high`.
- **Por que:** medido en esta ATOM con 60 GiB libres en la maquina: `memory.max` 42 GiB, `memory.current` 38.7 GiB de los que 15.6 eran `inactive_file`; `memory.events max` 55 588 choques en 3 h; `pgscan_direct` 308 M contra `pgscan_kswapd` 2.9 M (99 % recuperacion directa); `workingset_refault_file` 47.8 M (unos 182 GB de cache releida). La presion de memoria de la slice se mantuvo en ~0, asi que el efecto visible es disco, no memoria.
- **Descarta:** subir `memory.max` a 56 GiB ya (el 2026-10-16 un cambio de topes sin medicion empeoro un atasco); quitar el tope duro (contradice el presupuesto de slices del 2026-09-27 y pierde el techo que contiene a las suites).
- **Costo aceptado:** unos dias mas con el tope actual y la posible lentitud asociada.
- **Hecho aparte, sin voto:** el portero medía la holgura sobre `memory.current` con la cache inactiva incluida (veia 3.3 GiB donde habia 19) y congelaba suites sin necesidad; ahora usa la memoria de trabajo.

## 2026-10-17 — El kit de guardrails anterior se retira entero; los controles son nativos y no conviven dos generaciones (instruccion de Luis)
- **Decision:** se eliminan `.simplecode/` (lanzador `run.py`, `runtime.zip`, `kit.lock`, ledger H1, baselines, hooks locales) y todas sus llamadas activas. Quedan Ruff, Pyright, Gitleaks (staged e historia), `pytest` del producto, `bash -n`, `bb-cobertura-piso`, `inventario-spec` y dos guardias nativas con pruebas negativas y legitimas: `tools/guardia_integridad.py` (NUL, BOM, CRLF, UTF-8 invalido, mojibake) y `tools/guardia_pii.py` (RFC, CURP, correos, telefonos; solo se exime lo que su forma prueba que no es de nadie).
- **Retirado por ser proceso y no producto:** version-bump, ledger-schema, gate-effectiveness, zero-debt, ship-freeze, telemetry-disposition y telemetry-bound, hook-receipts (y sus recibos), backlog-verifier, genuine-task-closure, close-check-discrimina, clean-worktree, spec-check, no-perder-lineas, staged-mode-guard, staged-parity, sunset-audit y sus etiquetas, angry-path, adversarial-judge, la atestacion de cobertura y de pyright por SHA, y la auditoria H1 con su ledger. Telemetria historica del 2026-09-08 al 2026-10-18 (20 126 filas): `coverage-100` y `pre-push` sumaron 2 894 min de los hooks y `bb-cobertura-piso` 518 min; los bloqueos de `version-bump` (105) eran bumps pendientes, no defectos del producto.
- **Descarta:** dejar las dos generaciones en paralelo (esconde huecos y mantiene viva la pila lenta); pinnear el kit de guardrails nuevo a un commit (el repo madre estaba en reestructuracion con 417 archivos sin commitear, sin un commit estable que fijar); conservar el proceso de fichas como compuerta (las fichas siguen como registro de trabajo, ya no las verifica un gate).
- **Costo aceptado:** un cierre de ficha ya no se re-comprueba solo; el limite del telefono de `guardia_pii` (solo con `-` o `.`, `+52` o parentesis); y la CI de GitHub no corre (error de facturacion de la cuenta), asi que su resultado es `COULD_NOT_RUN`.

## 2026-10-18 — El kit de guardrails 11.1.0 vuelve a ser el motor único de integridad y PII

La elección nativa del 2026-10-17 fue una transición, no un ideal permanente. Tras comparar
ambos detectores sobre el mismo árbol, el kit de guardrails incorporó el alcance completo de BB,
los dominios reservados y una regla contextual para teléfonos con espacios. Se retiraron
`tools/guardia_integridad.py`, `tools/guardia_pii.py` y sus tests locales; el paquete
fijado en `.pre-commit-config.yaml` ejecuta staged y árbol completo. Los cinco contactos
institucionales adicionales del fixture APT están en `tasks/pii_allow.txt`, como excepciones
exactas y versionadas. Se conserva el resto de controles nativos de producto.

## 2026-10-20 — La rama de Codex que enrolaba el kit de guardrails se archiva como etiqueta, no vive como rama (voto de Luis)

- **Decisión:** `codex/simplecode-local-a8853293` (2 commits del 2026-10-18: `dd80df30` y `b970e330`, que enrolan el kit como submódulo `.simplecode/kit` con un lanzador `.simplecode/simplecode`) se conserva como la etiqueta `archive/codex-simplecode-kit` en la misma punta, y la rama se borra de `origin`.
- **Por qué:** la decisión del 2026-10-17 retiró ese lanzador y la del 2026-10-18 dejó el motor fijado en `.pre-commit-config.yaml`; una rama viva con los 2 commits sin aterrizar hace que cada `/clean` la vuelva a encontrar como trabajo pendiente. La etiqueta conserva el historial sin ese ruido. Luis había restaurado la rama el mismo día; el motivo de conservarla no se declaró.
- **Descarta:** dejar la rama viva exceptuada de la poda (mantiene a la vista una segunda generación del kit); borrarla sin etiqueta (los 2 commits solo se recuperarían por SHA mientras GitHub los conserve).
- **Reabrir si:** se retoma el enrolamiento por submódulo; `git checkout archive/codex-simplecode-kit` trae los 2 commits.


## 2026-11-01 — Diez decisiones de Luis que tocan a bb: frontera por direccion del dato, un solo actor, mudanza, datos personales, captura externa, historial publico, residuos, testigo y enchufe (votos de Luis)

El repositorio es publico y debe quedar limpio de temas ajenos. Estas son las decisiones del dia que cambian lo que bb hace, escribe o conserva; el otro lado de cada una (lo que corresponde al consumidor de conocimiento) vive en el repositorio de ese consumidor y no se repite aqui.

- **Frontera por direccion del dato (boleta #18 A):** cada dato se declara por quien lo escribe y quien lo lee. bb escribe sus hechos en archivos con sello de frescura (el estado de la maquina, las filas por arranque) y el consumidor de conocimiento los lee; bb no corre codigo ajeno ni nombra el checkout del otro repositorio, y una evidencia que dependia de ejecutarlo se sustituye por una corrida en su repositorio cuya salida se guarda aqui.
- **bb es el unico actor del motor (#19 A):** las acciones sobre la maquina y sobre el motor de inferencia (limitar, congelar, detener) las ejecuta bb, con sus guardas, su interruptor `observar`/`actuar` y su registro. El consumidor de conocimiento observa y pide por los canales que bb expone; no actua sobre el motor.
- **Mudanza documental y de foros fuera de bb (#22 A):** el conocimiento (cosechas de foros, dictamenes, catalogos) vive en el consumidor; en `tasks/` solo se queda el trabajo de maquina de cada ficha. Los documentos que citan esa base la nombran como «una referencia externa», sin su ruta.
- **Datos personales fuera del repositorio (#23 A):** ningun dato de una persona (contactos, identificadores, rutas personales) se versiona; el escaner de datos personales sigue como compuerta y las excepciones exactas viven en `tasks/pii_allow.txt`.
- **Preventivos nuevos congelados; primero la captura externa (#24 A):** no se escriben guardias o preventivos nuevos para los cortes de la maquina hasta tener captura desde fuera de ella. Lo que se construye mientras tanto es lo que deja rastro que sobrevive a un corte duro (`tools/ultimo_aliento.py`, las marcas de etapa de arranque, las capas opt-in de `tools/opt_in_captura.sh`).
- **Reescribir el historial publico, con respaldo previo (#21 B y #25 A), todavia sin ejecutar:** la reescritura del historial para sacar lo ajeno y lo personal solo corre despues de un respaldo completo del repositorio; hasta entonces el historial no se toca y esta entrada no la da por hecha.
- **Re-sellado del parche (#26 A):** el parche derivado del productor se redacta y los archivos que citan su hash se re-sellan con el hash nuevo; el antes y el despues quedan en `tasks/evidence/REDACCION_2026-11-01.md`. Queda pendiente (#32) la decision sobre las menciones estructurales del propio parche.
- **Residuos (#27 A y #28 B):** los identificadores de tickets del consumidor, las rutas de su base de conocimiento, el alias de otro proyecto y las menciones del kit de guardrails retirado se neutralizan: en prosa por «una referencia externa», «un ticket del consumidor de conocimiento» o «el kit de guardrails»; en evidencia por el marcador `[externo]`. No se tocan los `close_check`, los nombres funcionales (modulos en comandos, rutas `.simplecode/`, salidas literales de herramientas) ni los archivos cuyo hash cita otro archivo. Dos fichas conservan en su identificador el numero de un ticket ajeno; renombrarlas es otra decision porque toca `bin/`, `tools/` y `tests/`.
- **Testigo en un equipo externo (#29 A):** el receptor de la telemetria de ultimo aliento (UDP, `BB_ULTIMO_ALIENTO_UDP`) vive en otro equipo y no en la maquina que se vigila: un corte duro se lleva el disco local, y solo lo que ya salio por la red sobrevive.
- **Enchufe con medidor (#30 A):** la maquina cuelga de un enchufe con medidor de energia que registra su consumo desde fuera; es la fuente independiente de cuando la maquina se apago y con que carga.
- **Menciones estructurales del parche del kit (#32 A):** las menciones que forman la estructura del parche derivado del productor (cabeceras `diff`, rutas, una importacion y una constante) se quedan como estan, igual que el resto de la carpeta de validacion del productor: neutralizarlas romperia la aplicabilidad del parche y la cadena de hashes que lo cita.
- **Reescritura y solicitud al soporte (#33 A):** el historial se reescribe y, como las referencias de los pull requests las guarda el servidor y no se reescriben con el resto, se pide al soporte de GitHub que las purgue.
- **Correo del autor (#34 A):** en la reescritura, el correo de autor y de quien confirma cada commit pasa a la direccion `noreply` de la cuenta publica.
- **Neutralizar el arbol antes de reescribir (#35 A):** todo dato personal que queda en el arbol se neutraliza primero con commits normales, para que la reescritura purgue tambien las versiones viejas: el usuario pasa a `<usuario>` (y su home a `/home/<usuario>/`), el hostname a `<host>` y la IP de la LAN a `<ip-lan>`; en un `close_check` o un comando ejecutable de una ficha la ruta pasa a `$HOME/` o a una forma equivalente que el shell ejecuta igual. Los archivos que citan el sha256 de un archivo editado se re-sellan en cadena y cada uno queda con su hash antes y despues en `tasks/evidence/REDACCION_2026-11-01.md`; los nombres ajenos de los comentarios adoptados y del codigo de la entrega se neutralizan, y los que la maquina usa hoy como nombre real se quedan por compatibilidad.
- **Reescribir ya, con la maquina apagada (#36 B):** la reescritura corre en cuanto el arbol este neutralizado (#35 A), sin esperar mas, y con la maquina apagada mientras dura.
- **Descarta:** guardar los datos ajenos «por historia» en un repositorio publico; que el consumidor actue sobre el motor; apilar guardias nuevas sin tener captura externa que las valide.
- **Reabrir si:** el respaldo previo falla o el historial ya reescrito rompe un hash citado.

## 2026-11-03 — El repo ya no depende del kit de guardrails; se borran su configuración y sus restos (voto de Luis, boleta «Cierre»)

- **Decisión:** se borran `.pre-commit-config.yaml` (14 entradas, 5 de ellas `python -m simplecode.*` con 4 pins `simplecode @ git+…@cf7e2ccd`), `.simplecode/simplecode.retired` (lanzador que hacía `exec python -m simplecode.fleet_runner`), `.simplecode/native-release.json` (pin del kit 12.1.1) y las 15 copias de `.simplecode/pin-backups/*/.pre-commit-config.yaml`. Los hooks los corre `simplecode` desde `simple.json`; el framework pre-commit ya estaba desplazado del clon y nada del repo (CI, Makefile, scripts, tests) leía esos archivos.
- **Por qué:** cuando se borre el paquete `simplecode` 12.1.1 del sistema, todo lo que lo importe falla; el pin apunta a la rama `kit`, que deja de existir. Las entradas que `simple.json` cubre: `ruff`, `gitleaks`, `pytest` (test_impact del kit → política `test-impact`), `bash-sintaxis`, `bb-cobertura-piso`, `inventario-spec`, `integridad-archivos`, `pii-staged`.
- **Lo que deja de existir sin sustituto (ya no corría: los hooks de simplecode desplazaron al framework):** `ruff-full` (ruff sobre todo el árbol en pre-push), `pyright`, `git-history-present`, `gitleaks-new-commits` (gitleaks del rango del push), `integridad-arbol` y `pii-arbol` (árbol completo en pre-push); y `pii-staged` del kit leía todo archivo cambiado, la política de simplecode sólo `tasks/` y `docs/`. Añadirlos a `simple.json` es otra decisión.
- **Descarta:** dejar el archivo con las entradas no cubiertas (ningún hook las lee; describiría controles que no corren); sustituirlas por filas nuevas sin voto.
- **Reabrir si:** se quiere de vuelta alguno de los controles de la lista anterior: va como fila de `simple.json`, no como entrada del framework.

## 2026-11-06 — bb manda y la Dell es su brazo; se levanta el congelamiento de preventivos porque ya hay captura externa (instrucción de Luis)

- **Decisión:** «bb es el único actor» (2026-11-01, #19 A) significa que bb decide y ordena; no impide que bb use otro equipo para ejecutar. La Dell (`DesktopAequitas`, la que se ve desde fuera de la ATOM) puede ejecutar, por orden de bb, acciones sobre la ATOM por el canal ya verificado (`ssh atom`, llave `nvsync.key`), siempre con las guardas de bb: un interruptor `off`/`observar`/`actuar`, un registro de cada acción y un tope de repeticiones. Lo que la Dell no hace es decidir por su cuenta qué se repara.
- **Por qué:** el 2026-11-05 `tailscaled` y `NetworkManager` murieron a las 19:59 y nadie lo supo en 17,6 h; lo que vigila desde dentro de la ATOM cae con ella. Desde el 2026-11-06 existe captura desde fuera: el testigo (`bb-testigo`), el receptor de netconsole y la alarma (`bb-alarma`) en la Dell, con aviso por ntfy confirmado en el teléfono de Luis. Con eso se cumple la condición de salida del congelamiento del 2026-11-01 (#24 A: «hasta tener captura desde fuera de ella»).
- **Efecto sobre #24 A:** se levanta, con una salvedad que se declara aquí: la captura externa está instalada y probada de punta a punta con una falla de prueba, pero ningún corte real la ha puesto a prueba. Los preventivos nuevos nacen en `observar` y pasan a `actuar` solo con el registro de una falla real que habrían atrapado.
- **Descarta:** que la Dell actúe sin orden de bb o sin interruptor; seguir congelando preventivos hasta el próximo corte (deja las dos fallas del 5 y 6 de nov sin barandal); dar a la ATOM acceso de escritura nuevo a la Dell más allá de `proyecto-local-ssh` de solo lectura por defecto.
- **Reabrir si:** una acción remota desde la Dell causa una caída o una pérdida de datos, o si la Dell deja de ser más estable que la ATOM (su alarma diaria deja de llegar).

## 2026-11-07 — Ventana nocturna fija para las pruebas de GPU; el medidor de energía queda pendiente de baja prioridad (votos de Luis)

- **Ventana de GPU (boleta «Ventana GPU», opción recomendada):** las pruebas que necesitan la GPU libre se hacen en una ventana fija de **02:00 a 05:00** (hora de la ATOM). En ella bb puede apagar `nemotron-server` (el motor de chat local), correr las pruebas con la guardia de GPU (`bb-guardia-gpu`) y la alarma de la Dell activas, y restaurar el chat al terminar. La admisión del lanzador de sisifo (`ROOT_ADMISSION_EXPIRY`) se fija al final de la ventana (05:00 de ese día), nunca más allá. La primera ventana se corre supervisada; solo cuando salga limpia se automatiza con un timer.
- **Por qué:** 24 fichas de GPU esperan una prueba en la GPU y las dos pruebas del 2026-11-06 dejaron el chat apagado sin aviso en horas de uso. **Descarta:** probar solo cuando Luis lo ordene (las fichas avanzan al ritmo de su atención) y no probar más en la ATOM (se pierde la única forma de medir el techo de GPU en el equipo que falla).
- **Medidor de energía (instrucción de Luis):** `FEATURE-MEDIDOR-DE-ENERGIA-EXTERNO-01` y lo que depende de él quedan pendientes y de baja prioridad. Motivo de Luis: la energía nunca ha sido la causa de los cortes; la causa fue el kernel actualizado y lo que no se vio. Esta entrada **no** cierra la ficha ni afirma esa causa como medida: la causa de los cortes de octubre sigue sin aislar (`DEBT-ATOM-CORTES-OCT-2026-CAUSA-NO-DETERMINADA-01`).
- **Reabrir si:** una ventana deja el chat caído al amanecer, o si un corte futuro no queda explicado por el kernel y el testigo muestra que la ATOM dejó de responder sin aviso previo del kernel.

## 2026-11-08 — Se restauran los tres archivos de pánico y watchdog que desaparecieron el 2026-11-02 (instrucción de Luis: preservar la viabilidad de la ATOM)

- **Decisión:** `/etc/sysctl.d/99-freeze-panic.conf`, `/etc/sysctl.d/99-blackbox-panic.conf` y `/etc/systemd/system.conf.d/99-blackbox-watchdog.conf` vuelven a la máquina, byte a byte iguales a `adopted/system-config/` (verificado con `cmp`; `bb drift`: 65 revisados, 0 divergentes, 0 ausentes). Efecto vivo: `kernel.hung_task_panic=1`, `kernel.softlockup_panic=1`, `kernel.panic=10`; `RuntimeWatchdogUSec=1min` sin cambio (la línea viva sigue en `/etc/systemd/system.conf:34`; el drop-in la protege de que un paquete systemd la reescriba).
- **Cuándo y quién los quitó:** entre el 2026-11-02 12:28 (última modificación de `/etc/systemd/system.conf.d`) y el 2026-11-03 00:00 (primer `AUSENTE` en el chequeo nocturno). No fue el `apt upgrade` del 2026-11-06 16:07, que ocurrió después. Quién lo hizo no consta en el registro de sudo, en el historial del shell ni en las sesiones de Claude y Codex revisadas; coincide con la recuperación manual del bucle de reinicios del kernel 7.0.
- **Por qué se restauran:** sin ellos un cuelgue deja la ATOM parada hasta una intervención física; con ellos entra en pánico, captura y se reinicia sola. Riesgo de falsos pánicos medido: en 5,5 días de 6.17 (arranques desde 2026-11-03 08:51 y 2026-11-06 13:37, con los dos colapsos de memoria y las pruebas de GPU), `journalctl -k` da 0 líneas de tarea bloqueada más de 120 s, 0 de bloqueo de CPU y 0 de atasco de RCU, con el detector activo (`hung_task_timeout_secs=120`, `kernel.watchdog=1`) y el mismo buscador encontrando 273 líneas de NVRM como control.
- **Descarta:** dejarlos ausentes (deja sin captura ni reinicio automático un cuelgue como el de la semana anterior) y restaurar solo `99-freeze-panic` (el `99-blackbox-panic` es el valor votado de reinicio tras pánico y el watchdog protege contra la reescritura de `system.conf`).
- **Límite:** `kernel.hardlockup_panic=1` no hace nada en esta máquina (no hay NMI; el kernel registra «Hard watchdog permanently disabled»).
- **Retroceso:** `sudo rm /etc/sysctl.d/99-freeze-panic.conf /etc/sysctl.d/99-blackbox-panic.conf && sudo sysctl kernel.hung_task_panic=0 kernel.softlockup_panic=0 kernel.panic=30`.
- **Reabrir si:** ocurre un pánico por `hung_task` o `softlockup` que no corresponda a un cuelgue real (un falso positivo durante una ventana de GPU, por ejemplo).

## 2026-11-09 — Plan escalonado hacia el kernel 7.0 con camino de regreso; ventana de GPU cancelada
- **Decidido (votos de Luis):** (1) la ventana nocturna de GPU se cancela: sisifo se retira (proyecto-local DECISIONS 2026-11-09, DGX-706) y su runtime gpt-oss era el unico objeto de la medicion; ficha cerrada `void_wontfix`. (2) Se prueba UNA vez el kernel 7.0.0-1025 (`grub-reboot`, vuelta automatica a 6.17.0-1032). (3) Se aprueba el plan por etapas de `tasks/backlog/FEATURE-PRUEBA-KERNEL-7-0-1025-UNA-VEZ-01.md`: observar el 1025 con carga, guardia de GPU por nombre protegido, captura de arranque y punto de restauracion fijo en 6.17, 1025 como defecto 24 h, 7 dias, parche memacct recompilado para el kernel que quede, firmware y Ubuntu 26.04 al final.
- **Por que:** medido el 2026-11-09: 1025 = 1024 + un arreglo de IPv4 (LP #2172774); mismo `srcversion` de `nvidia.ko` en 6.17-1032, 7.0-1024 y 7.0-1025; el 1025 aguanto 22 min con carga de GPU real y 0 firmas de falla. El 6.17 tampoco esta libre de cortes duros (7 desde el 6 de oct).
- **Descarta:** actualizar a Ubuntu 26.04 o todo lo actualizable junto con el kernel (mezcla causas); reinstalar el parche en 6.17 antes (se rehace para cada kernel).
- **Costo aceptado:** una semana mas sin tope de memoria de GPU por cgroup; el cuelgue sin reinicio automatico exige a Luis fisicamente.
- **Se reabre si:** el 1025 muestra `Xid 154`, `rpcRecvPoll` o un corte duro; entonces se vuelve al 6.17 y se pregunta a zneill.

## 2026-11-18 — Política de systemd-oomd: Orca con ManagedOOMPreference=avoid, ensayado antes de aplicarlo (voto de Luis)

- **Decidido:** systemd-oomd sigue activo (voto del 2026-10-12, que vivía solo en la ficha `DEBT-OOMD-PROBAR-Y-DIAGNOSTICAR-01`) y el scope de Orca se protege con `ManagedOOMPreference=avoid` en un drop-in `app-orca-.scope.d` de systemd de usuario, versionado en `adopted/system-config/`. Antes de desplegarlo se ensaya en las slices `bbtest-oomd*` (caducan 2026-12-18) y el ensayo deja `ensayo.txt` con la marca `ensayo_avoid_medido`. Ficha con el cierre verificable: `DEBT-OOMD-MATA-EL-SCOPE-DE-ORCA-CON-TODAS-LAS-SESIONES-01`.
- **Motivo medido:** el 2026-11-17 19:51:50 oomd mató `app-orca-1461376.scope` (70 procesos, 32.7G de pico) por presión de `user@1000.service` 55.26 % > 50 % durante más de 20 s; earlyoom (`-m 10`) no actuó con 20.56 % de memoria libre y `bb-usable` estaba inactivo (`tasks/evidence/DEBT-OOMD-PROBAR-Y-DIAGNOSTICAR-01/medicion.txt`).
- **Descarta:** desactivar oomd (revertiría el voto del 2026-10-12 y dejaría sin respuesta la presión sostenida con memoria libre) y no hacer nada (el mismo evento puede repetirse sobre todas las sesiones de Orca).
- **Costo aceptado:** `avoid` no es exención; oomd elegirá otra víctima entre los descendientes de `user@1000.service` (cuál, no está medido) y Orca sigue siendo candidato bajo presión sostenida. El drop-in va en `~/.config/systemd/user`, fuera del alcance de las sesiones de agente: lo aplica o aprueba Luis.
- **Se reabre si:** el ensayo muestra que `avoid` no cambia la víctima, o oomd vuelve a matar el scope de Orca con el drop-in desplegado.


## 2026-11-22 · Evidencia A/B requerida para cambios del control de reloj GPU

Voto de Luis. `clock-gpu-ab-required` ejecuta en `pre-push` `tools.verify_clock_cap_tradeoff.verify()`, la misma función cuyo resultado verifica el selector de cierre exacto `tests/test_debt_registration_controls.py::test_delta_forum_clock_cap_tradeoff_and_thermal_zone_gap_01`. La fila imprime el objeto JSON y solo mapea a 0 un `pass` con conteos enteros presentes `fail=0` y `could_not_run=0`; un `fail` con `fail>0` y `could_not_run=0` da 1; estados desconocidos, conteos ausentes o inconsistentes dan 2 (CNR). El módulo no ofrece una CLI fiel: `python3 -m tools.verify_clock_cap_tradeoff` terminó con rc 0 y stdout vacío; por eso la fila invoca la función estructurada. Verifica las capturas existentes; no ejecuta ni genera el ensayo físico A/B. La prueba A/B física continúa siendo requisito para cerrar ambas fichas, y sus `close_check` originales permanecen intactos.

Se descarta cargar pytest para esta fila: la colección podría saltarse el selector y contaminar la salida. La suite general conserva su alcance y excluye solo este caso; `applies_to` cubre los verificadores, productores y archivos de evidencia del camino directo. La adopción modifica `simple.json`, por lo que Simplecode fuerza la ejecución del contrato completo: `installed-bootstrap.json` registra 6 filas seleccionadas, 6 pendientes y `ready=false`. No hay excepción de bootstrap; el candidato queda aislado hasta que el gate normal termine.

## 2026-11-22 · Publicación de Blackbox sin reiniciar la ATOM

Voto de Luis. El watchdog, la pantalla 6K/4K, KV cuantizado, la tupla OTA,
la recuperación APT y la cancelación del parser tienen filas de pre-push
por impacto. Conservan sus selectores originales y bloquean cuando cambia
el sujeto, su verificador o su evidencia. Los cambios a dependencias
compartidas activan las filas que las usan. Las fichas físicas conservan
sus criterios de cierre.

Simplecode ejecuta todas las filas cuando cambia el contrato. Se autoriza
un único push del commit auditado si el pre-push oficial del rango exacto
confirma que pasan las demás filas y que cualquier bloqueo corresponde
únicamente a los seis casos preexistentes o a la captura pendiente del
reloj de la GPU. La autorización se consume al intentar ese push. Los
pushes posteriores siguen el gate normal. El ensayo A/B con restauración
sigue siendo obligatorio para cerrar la ficha del reloj. Se descartan el
reinicio de la ATOM, una exención permanente y cerrar fichas sin mediciones.

## 2026-12-01 · Dos filas de pre-push dejan de bloquear todo push

Voto de Luis. Se descartan correr ahora el experimento A/B del tope de reloj
de la GPU y dejar el cambio sin publicar.

- `racha-corpus-local`: el corpus ya llegaba al aislamiento (la fila declara
  `BLACKBOX_RACHA_SAMPLES` en `inherit_env` y `.git/temis.env` lo fija). La
  salida 2 venia de otra causa: `2026-11-28.jsonl:1422` tenia un registro
  cortado a media línea (el escritor murió) con el siguiente anexado sin
  salto, y el cargador (estricto, sin cambios) lo rechaza. Se descartó
  relajar el cargador (aceptaba cualquier prefijo y perdía datos en silencio).
  Se reparó el dato: respaldo con sha256 en `samples-backup/` fuera del repo,
  fragmento en `2026-11-28.jsonl.torn` junto al corpus, registro completo en
  su propia línea (detalle en `tasks/evidence/DEBT-GATE-FILAS-RACHA-Y-RELOJ-01/`).
  El control negativo usaba `--corte 180`, pero la excursión sana más larga
  del corpus retenido es de 113 s; ahora usa 100. La fila conserva su alcance
  (todo push).
- `clock-gpu-ab-required`: `applies_to` pasa de 19 rutas a las que cambian la
  política del tope de reloj (unidad `atom-clock-lock`, `enable-privileged.sh`,
  los dos verificadores, la evidencia del A/B y de la telemetría térmica, y las
  dos fichas). La telemetría observacional (`bin/bb`, `atom_gpu_telemetry.py`,
  `reloj_atascado.py`, etc.) ya no exige la evidencia. *Actualización 2026-12-30
  (`DEBT-FILA-RELOJ-ACOTADA-01`):* `enable-privileged.sh` sigue en `applies_to`,
  pero la fila inspecciona su diff contra `TEMIS_BASE` y sólo exige la
  evidencia A/B si toca `atom-clock-lock`, `-lgc` o la sección `4b`.

## 2026-12-01 · `bb-usable.service` queda deshabilitada; `watchdog-runtime-required` es consultiva

Decisión de Luis: `bb-usable.service` sigue deshabilitada. La fila
`watchdog-runtime-required` de `temis.json` conserva su comando original y
lleva `advisory: true` (Temis con `advisory`, Delfos PR #207, instalado el
2026-12-01): registra su estado real (hoy `fail`, porque las pruebas del
vigilante se omiten con la unidad apagada) sin cambiar el veredicto global,
así que no bloquea el push. Se descartan volver a habilitarla ahora y quitar
la fila. Riesgo aceptado: mientras esté deshabilitada no hay reinicio
automático ante un cuelgue.

**Al rehabilitar `bb-usable.service` hay que quitar `advisory` de la fila**:
si no, un vigilante roto dejaría de bloquear el push.
## 2026-12-01 · Atribución de CPU en picos térmicos

Luis decide registrar junto a cada muestra con alguna zona por encima de 85 °C los diez procesos con mayor CPU durante el intervalo, con PID, nombre, porcentaje, RSS y cgroup. Los contadores previos se conservan sólo en memoria y se descartan los PID que desaparecen; la primera muestra caliente declara ausencia de intervalo previo. Se descartan el registro continuo de procesos por crecimiento del log y omitir la atribución.

## 2026-12-01 · Histéresis del control de carga térmica

La regla para congelar la carga pausable quedó actualizada el 2026-12-03: congela con `sostenida` o `sobre_100` y libera con `normal` (`tools/accion_termica.py:20-23`). Los umbrales 88/80 °C describen sólo la histéresis inmediata de `load_hot`, no la regla de congelación (`tools/atom_gpu_telemetry.py:1468-1472`).

## 2026-12-03 · `bb-estado-termico/2` conserva la ventana para declarar calor sostenido

La clasificación `estado="sostenida"` vuelve a exigir una ventana llena de 60 muestras y una fracción caliente de al menos 80 %, compartiendo la activación por zona de `_alarmas_sostenidas`. `load_hot` y `zonas_en_sostenida` conservan su histéresis inmediata: entran sobre 88 °C y salen bajo 80 °C; durante la banda 80–88 °C la lista de zonas puede estar vacía. Por eso `aviso_termico.py`, `accion_termica.py` y el gate de carga que leen `estado` reaccionan después de que se llena la ventana, no ante el primer pico; la señal `load_hot` sigue describiendo el umbral inmediato.

El estado `sostenida` exige una ventana completa de 60 muestras y una fracción caliente de al menos 80 %. La ventana cuenta lecturas desde 5 °C por debajo del umbral (89.8 °C con el umbral de 94.8 °C): el calor entre 88 y 89.8 °C nunca produce `sostenida`; bastan 48 lecturas calientes de las 60 de la ventana (80 %) para activarla. Una ventana vacía tarda aproximadamente cinco minutos en llenarse. Durante ese tiempo, `_motivo_estado_termico` admite carga si el estado sigue normal; la vía de temperatura absoluta sigue aplicando. `presupuesto_termico` no bloquea por sí solo toda lectura de 94.8 °C o más: si `_corroboracion` devuelve `descarta`, devuelve vacío. Por eso, con una zona `acpitz` caliente cuando el historial clasifica al GPU como ocioso (`gpu_power_w` < 60 W; lectura de zonas y tipo `acpitz`: `tools/atom_gpu_telemetry.py:452-463`; umbral y clasificación de GPU ocioso: `tools/atom_gpu_telemetry.py:199, 1103, 1183-1185`), la admisión puede seguir abierta sobre 94.8 °C hasta que cambie el estado térmico.

## 2026-12-11 / 2026-12-30 · `clock-gpu-ab-required` sólo exige evidencia A/B cuando `enable-privileged.sh` toca el tope de reloj (`DEBT-FILA-RELOJ-ACOTADA-01`)

- **Decidido (Luis, 2026-12-11; implementado 2026-12-30):** la fila `clock-gpu-ab-required` de `temis.json` conserva `enable-privileged.sh` en `applies_to`, pero antes de invocar `tools.verify_clock_cap_tradeoff.verify()` inspecciona `git diff -U0 $TEMIS_BASE HEAD -- enable-privileged.sh` cuando `enable-privileged.sh` es el único archivo de la política modificado. Sólo exige la evidencia A/B si el diff toca `atom-clock-lock`, `-lgc` o la sección `4b` (`# --- 4b.` .. `# --- 5.`); los cambios fuera de esa sección salen `0` con `NOT_APPLICABLE`. Las demás rutas de `applies_to` siguen exigiendo la evidencia sin excepción.
- **Vía elegida frente a extraer script propio:** se eligió inspeccionar el diff en línea dentro de `temis.json` en lugar de mover la sección `4b` a un script separado, porque extraer el bloque tocaría `enable-privileged.sh` en este mismo cambio (disparando la propia compuerta A/B) y requeriría registrar un nuevo artefacto en inventario.
- **Descartado:** dejar los textos de ayuda de `enable-privileged.sh` con el nombre viejo (`docker inspect`), usar `git push --no-verify`, correr ahora la prueba física A/B (ocupa la GPU durante horas y choca con el ensayo del kernel 1027) y quitar `enable-privileged.sh` de `applies_to` (dejaría pasar cambios reales al tope de reloj sin evidencia).
- **Riesgo aceptado:** si un cambio futuro al tope de reloj dentro de `enable-privileged.sh` se escribiera fuera de la sección `4b` sin mencionar `atom-clock-lock`, `-lgc` ni `4b`, no dispararía la compuerta; la guarda de rango de sección más los tres marcadores cubre los puntos actuales de retiro e instalación.

## 2027-01-01 · Shim NVML de memoria unificada estrictamente opt-in (`nvml-unified-shim`, divergencia explícita de Luis)

- **Decidido (Luis, 2027-01-01):** adoptar un shim limpio (*clean-room*) de `nvmlDeviceGetMemoryInfo` / `nvmlDeviceGetMemoryInfo_v2` inspirado en `parallelArchitect/nvml-unified-shim` (licencia MIT), compilado localmente en `~/.local/lib/blackbox/libbb_nvml_shim.so` y activado **sólo bajo demanda** mediante `bb shim-nvml -- <cmd...>` (`bin/bb-shim-nvml` / `LD_PRELOAD` explícito), con soporte de `BB_NVML_SHIM_LIMIT_MIB` y fallo cerrado (`NVML_ERROR_INVALID_ARGUMENT`) ante límites inválidos.
- **Divergencia registrada:** era la recomendación: no integrarlo globalmente. Luis eligió disponer del shim opt-in bajo demanda para herramientas que consultan memoria NVML en la GB10, manteniendo intactos `/etc/ld.so.preload` y el `LD_PRELOAD` global del entorno.
- **Descartado:** escribir `/etc/ld.so.preload` o exportar `LD_PRELOAD` de forma global (afectaría procesos del sistema, `docker` y el motor vLLM sin necesidad), y copiar código fuente externo sin revisión.
- **Riesgo aceptado:** cualquier proceso lanzado vía `bb shim-nvml` ve `MemAvailable`/`MemTotal` (o el tope `BB_NVML_SHIM_LIMIT_MIB`) en lugar de `[N/A]`/`NOT_SUPPORTED`, lo cual no sustituye al cobro real por cgroup (`dmem.max` / `memory.max`).

