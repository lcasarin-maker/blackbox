# Escritura de muestras: candidato local

Base: `d28d7874aba4b7d5593ed2dd54d6933ea7826d11`. La ficha permanece abierta y el candidato requiere revisión independiente.

En la versión inicial, la selección conjunta de dos pruebas de escritura y dos de continuidad del guardia produjo `4 passed in 0.37s` (`rc=0`). El candidato actual ejecutó el close_check literal: `7 passed, 142 deselected in 0.76s` (`rc=0`). El control que cambia la posición del guardia al final falla con `observed == []` (`1 failed`, `rc=1`).

La suite `tests/test_bb_guardia_proceso.py`, ejecutada en bwrap con `/proc` sintético, red aislada, sin servicios y con directorio temporal propio, produjo `22 passed in 0.20s` (`rc=0`).

Para la vía `bb sample`, el arnés aislado ejecutó el comando real con límite sintético de 1024 bytes por archivo y una muestra anterior de 511 bytes. El proceso terminó con `rc=1` por el límite; el archivo anterior conservó exactamente 511 bytes. El control con escritura directa también terminó `rc=1`, pero dejó 1024 bytes y una línea sin terminar. Los arneses, archivos y salidas literales de la repetición están en scratch privado `2026-12-11-sample-atomic/sample-failure*.log`.

El candidato conserva el modo del destino previo y aplica el umask al crear un archivo. La selección focal comprueba ambos casos. `cp --reflink=always` sobre archivos sintéticos del sistema de archivos del ensayo devolvió `Operation not supported` (`rc=1`): allí `--reflink=auto` recurre a copiar el archivo completo. El guardia también compara el prefijo leído.

Medición local sintética, mediana de tres repeticiones por tamaño, con `python3 -B` y el arnés `2026-12-11-sample-atomic/benchmark.py`; el control comparativo es la escritura directa anterior:

```text
size_bytes atomic_ms direct_ms guard_ms repetitions
131072 42.817 1.713 0.084 3
1048576 36.219 1.641 0.183 3
4194304 45.139 1.719 0.556 3
```

La medición no establece un máximo bajo presión, un tamaño representativo del corpus ni el costo en el sistema de archivos operativo. No acredita margen frente al plazo de 45 segundos de la unidad.

Interrupción sintética inicial: el arnés `2026-12-11-sample-atomic/interruption.py` detuvo con SIGKILL únicamente al grupo del escritor, después de completar el temporal y antes de ejecutar el reemplazo. Resultado: `kill_rc=-9 previous_preserved=True pending_files=1 retry_rc=0 retry_ok=True`. El siguiente intento publicó, pero quedó un temporal huérfano.

El candidato posterior usa un solo temporal fijo y registra su dispositivo e inodo bajo candado. La prueba interrumpe antes de publicar y confirma que el siguiente intento recupera ese temporal; también comprueba que un archivo desconocido, un enlace simbólico o un archivo con otro enlace duro no se borra. Mutar la comprobación de identidad hace fallar la prueba (`1 failed`, `rc=1`). Si el proceso muere después de crear el temporal y antes de registrar su identidad, el siguiente intento rechaza el archivo y preserva el JSONL: necesita intervención para retirar el temporal no identificado. La prueba específica cubre ese límite. Ninguno de los ensayos simula pérdida de energía ni demuestra durabilidad.

El candidato anterior rechazaba una FIFO preexistente, pero una sustitución sintética entre comprobación y apertura producía timeout. La versión actual abre sin bloqueo y sin seguir enlaces, comprueba tipo e identidad del descriptor y opera sobre ese mismo descriptor. Las pruebas sustituyen la ruta antes y después de abrir: ambas rechazan sin esperar. Sin la comprobación de identidad, el segundo control falla (`1 failed, 1 passed`, `rc=1`); sin comprobar el tipo, el control de FIFO falla por diagnóstico incorrecto (`1 failed`, `rc=1`). La sustitución de la ruta después de la última comprobación no está descartada y requiere revisión. Un primer intento de esta corrección produjo error de sintaxis (`4 failed, 1 passed`, `rc=1`); se corrigió antes de los resultados actuales.

No se comprobó la suite completa de `tests/test_bb_bash.py`, ni la operación real, ni la interrupción de máquina o pérdida de energía. Falta revisión independiente y validación de coste antes de integración; no se realizó despliegue.
