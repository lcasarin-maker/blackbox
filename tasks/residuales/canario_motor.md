# Residuales del canario del motor

Los tres comportamientos también ocurren en `origin/master` `bf5ad6f47cc0d07fcf847533cda9c9af7f2831fc`.

- `tools/canario_motor.py:42`: un sobre HTTP con dos claves `content` usa el último valor y puede dar `OK`; corregir al exigir unicidad de claves en el transporte.
- `tools/canario_motor.py:45`: un cuerpo HTTP `[]` se descarta como `None` y resulta `NOT_COLLECTED`, según el docstring de `consulta`; corregir cuando el contrato distinga respuesta no objeto de falta de respuesta.
- `tools/canario_motor.py:109`: el argumento JSON `2.0000000000000001` se lee como `2.0` y la llamada recibe `OK`; corregir cuando se exija comparación decimal exacta.
