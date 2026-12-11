# Reparación del corpus de racha

Base d3e55002. El respaldo privado está en `~/archive/blackbox-samples/2026-12-10.jsonl.orig`. El diff de la línea se describe mediante longitudes y hashes en `repair.txt`: se eliminó el prefijo truncado de la línea 90 y se conservó el registro completo concatenado. Se comprobó igualdad del resto de bytes. El hash posterior corresponde al instante de reparación; el archivo continúa recibiendo muestras.

El timer se detuvo y reanudó a las 22:38:40 -0600; el siguiente disparo era 22:39:00, según `timer.txt`. Una muestra perdida durante la pausa era aceptable; no se acreditó pérdida.

El close_check de la ficha dio antes rc=2: `COULD_NOT_RUN: corpus real ausente o inválido en el aislamiento de racha`, `no tests ran in 1.57s`. El lector directo señaló JSON inválido en la línea 90. Después el mismo close_check dio rc=0: `3 passed in 4.68s`.

Con directorio vacío, el primer test del close_check dio rc=2: `COULD_NOT_RUN: corpus real ausente o inválido en el aislamiento de racha`, `no tests ran in 0.20s`. `python3 -m tools.control_racha --muestras "$HOME/.local/share/blackbox/samples" --corte 100` dio rc=1: `VEREDICTO: FALSO POSITIVO`. La lectura con `strict_json_loads` de cada línea de todos los JSONL presentes dio `files 16 lines 24904 invalid 0`; la premisa de 17 archivos no se observó.

`git push --dry-run origin master` dio rc=0: pre-push `racha-corpus-local` state `pass`, exit_code 0, `5 passed in 8.64s`; cinco guardas seleccionadas pasaron. No se publicó.

Residual: `bin/bb` anexa con `printf` directamente al JSONL sin asegurar registro completo. El journal de `blackbox-sample.service` registra a las 01:07:01 `línea 950: printf: error de escritura: No queda espacio en el dispositivo`; el servicio figura Finished a las 01:07:04. Esto explica la escritura parcial, aunque no acredita todas las circunstancias; reparar el escritor queda fuera de esta ficha. El journal registra además un arranque distinto a las 01:47 y una muestra posterior a las 01:48.

Continuidad: `continuidad.guardar` rechazó la evidencia por referencia de archivo no encontrada; el coordinador comunicó además error de referencia anterior incompatible. Conciliar el recibo queda pendiente.
