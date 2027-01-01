# Dictamen de poda de Python (base `80c7c3fb`)

Nada se borró ni se editó fuera de la ficha y esta carpeta.

## Archivos y comandos

| Archivo | Contenido | Comando |
|---|---|---|
| `lista.txt` | 126 rutas del árbol de la base: Python fuera de `tests/` (por sufijo o shebang) y las tres unidades | `bash genera_lista.sh > lista.txt` |
| `veredictos.tsv` | ruta, veredicto, líneas, consumidores, reemplazo o pérdida, pruebas | curado a mano sobre las salidas de abajo |
| `comprueba_consumidores.py` | cada ABSORBER o CONSERVAR cita un archivo:línea de la base que lo nombra | `python3 comprueba_consumidores.py` |
| `consumidores.txt` | cruce textual por archivo sobre la base y las unidades del host; declara lo no comprobado; incluye ruido | `python3 consumidores.py > consumidores.txt`, luego `sed -i "s#$HOME#~#g; /^  hist: /d" consumidores.txt` |
| `salida-alcance.txt` | `tools/` sin punto de entrada de producción | `python3 alcance.py > salida-alcance.txt` |
| `unidades.txt` | unidades instaladas en el host (sólo lectura) | comandos dentro del archivo |
| `lotes/` | por lote, los borrados (`.rm`) y las ediciones que los acompañan (`.patch`) | `git apply --unidiff-zero` |
| `salida-simula_retiro.txt` | lotes como commits en un clon desechable, y su reversión | `PATH="/usr/bin:$PATH" bash simula_retiro.sh <scratch> \| sed "s#$HOME#~#g"` |
| `recibo.md` | comandos y salidas del cierre | — |

`ABSORBER`: la capacidad sigue viva o falta en Rust; se porta antes de retirar. `CONSERVAR`: queda en Python (manual,
registro de verificación o duda). `RETIRAR`: puede salir con las ediciones de su lote.

## Resultado

| Veredicto | Archivos | Líneas |
|---|---|---|
| RETIRAR | 10 | 975 |
| ABSORBER | 58 | 23804 |
| CONSERVAR | 58 | 14265 |

**Sin punto de entrada de producción en `tools/`:** 52 archivos, 14107 líneas. El inventario anterior contó 59 y 16614;
no tengo su método, así que no puedo explicar la diferencia. El mío no cuenta Python fuera de `tools/`, y no todos esos
52 se retiran: muchos son diagnósticos manuales o registros de verificación.

## Hallazgos que el encargo no pedía

1. **Hueco térmico:** `tools/accion_termica.py` (congelar la carga declarada ante calor) sólo lo llama
   `tools/aviso_termico.py`, que ninguna unidad corre. `bb-watch thermal` no lo hace.
2. **`bb-usable` del host sigue en Python** desde el checkout principal; el binario Rust está instalado sin usarse.
3. **`bb-watch gpuoom` no equivale a `gpuoom_bb.py`:** sólo detiene contenedores; no hay exención `oom_score_adj=-1000`.
4. **Nadie publica la ventana de GPU:** sólo `systemd/bb-daily.service` declara `ventana_gpu --publicar`, no está instalada
   y `~/.local/share/blackbox/ventana_gpu.json` no existe en este host. Delfos lee ese JSON (`tools/bb_consulta.py:749`) y
   sin él decide con memoria y temperatura (`ok_fallback`). Si el archivo existe con más de 30 s, niega la ventana: una
   corrida diaria de `bb-daily.service` la dejaría bloqueada casi todo el día. La unidad queda `CONSERVAR` sin
   instalarse; dónde publicarla de forma continua sigue por decidir.
5. **`docs/regulador-termico.md` está atrasado:** instala `bb-regulador-termico.service`, que no existe en `adopted/`.

## Puntos que la revisión dejó abiertos

- **`bb-daily`:** se conserva (hallazgo 4). El lote 3 cambia su `ExecStart` a `bb-ops dmem-monitor`.
- **`gpumem_historial` en `bin/bb:2862`:** es el nombre del interruptor y del `.jsonl` que escribe `bb-ops`
  (`bin/bb:3748`); no llama al Python. Sigue `RETIRAR`.
- **`regulador_termico` manual (`docs/regulador-termico.md:41`):** pasa a `ABSORBER`. `bb-watch thermal` ajusta la cuota y
  simula la recuperación, pero no muestra el escalón que aplicaría con sus candidatos.
- **Evidencia de `ABSORBER` y `CONSERVAR`:** `aviso_gpu_reset.py` pasa a `CONSERVAR` (sin consumidor Python fuera de una
  unidad muerta). Donde no hay consumidor de producción, la fila lo dice (`CONSERVAR por duda`).

## Lotes de retiro, en orden; un commit cada uno, revertible con `git revert`

El contenido exacto está en `lotes/`; `simula_retiro.sh` falla si los lotes no coinciden con las filas `RETIRAR`.

1. **Unidades muertas:** `bb-boot-audit.service` y `bb-vigilante-termico.service`, con `adopted/boton-rojo-keep.txt`, dos
   pruebas y `SPEC.md`.
2. **`gpumem_historial.py`:** su prueba y los casos de `tests/test_cobertura_g3_bordes.py`.
3. **`dmem_monitor.py`:** su prueba, los casos de `tests/test_cobertura_efectos_a.py`, el comentario de
   `tools/dmem_reconstruye.sh`, `bb-daily.service` y `SPEC.md`.
4. **Cosecha del foro:** los dos módulos, sus pruebas, un caso de `tests/test_cobertura_g3_bordes.py` y `SPEC.md`.
5. **`json_schema_subset.py`:** su prueba y `SPEC.md`.
6. **Aceptaciones rescatadas:** los tres `test_*.py` de `docs/evidence/RESCATE-SCRATCH-2026-11-16/`.

Los lotes 2 y 4 editan el mismo archivo de pruebas: revertir en orden inverso evita conflictos.

Los verificadores de foro marcados `CONSERVAR` por la decisión del 2026-11-01 sólo salen si Luis la cambia.

## No comprobado

- No corrí ninguna prueba ni compilé Rust; la simulación recoge pruebas y corre el inventario tras cada lote.
- La paridad Rust la leí en el código de `dmem` y del regulador térmico, y por búsquedas en el resto; no la ejecuté.
- No inspeccioné otros equipos (testigo, NAS). Del repositorio consumidor sólo busqué quién lee `ventana_gpu.json`.
- `bb-dmem-guardia.service` no se puede leer (sólo su `ExecStart`, por `systemctl show`); `apport.service` es un enlace roto.
