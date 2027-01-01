# Ronda 3: regresiones y validación

Base de las regresiones: `3fb0615a`; se conservaron las pruebas nuevas y se restituyeron temporalmente los fragmentos originales para los controles de huella. La prueba de vuelta atrás ejercitó el orden anterior con sustitutos.

| Comprobación en la base | Resultado observado |
| --- | --- |
| `cargo test --locked --bin bb-ops producer_scalars_and_remote_freshness_contract` | `FAILED`: el documento válido con lecturas nulas se rechazó. |
| `cargo test --locked --bin bb-ops ready_to_reboot_blocks_on_initrd_modules_dpkg_and_follows_grub` | `FAILED`: sin imagen de arranque el resultado fue `true`, esperado `false`. |
| `cargo test --locked --bin bb-ops missing_leaf_is_remembered_and_apt_enumeration_errors_are_unread` | `FAILED`: el valor anterior de la hoja ausente se perdió. |
| `cargo test --locked --bin bb-ops apt_enumeration_failure_is_not_collected` | `FAILED`: una enumeración fallida no quedó marcada como no recogida. |
| Vuelta atrás con el orden anterior, `test_activation.py` | `FAILED`: la recarga observó el binario anterior. |
| `cargo test --locked --bin bb-ops inherited_lock_is_retried_after_a_short_fork` | `FAILED`: el descriptor heredado impidió adquirir el candado inmediatamente después de soltarlo. |

El hijo que conserva el descriptor reproduce el mecanismo de contención; la prueba de exclusión mutua permanece en la suite. La espera acotada conserva el rechazo cuando otra pasada sostiene el candado.

`test_activation.py`, con HOME y datos desechables y sustitutos: `activate: success and 20 injected failures passed`; `rollback: success and 11 injected failures passed`. La recarga simulada comprueba que las cuatro unidades anteriores están instaladas mientras permanece el binario nuevo.

`/usr/bin/python3 -m pytest -q -p no:cacheprovider tests/test_sin_datos_privados.py`: `6 passed in 3.14s`.

No se ejercitaron servicios reales, GPU, red ni activación; el delegado Python puede escribir episodios por su cuenta.

Treinta ejecuciones completas consecutivas con HOME y datos desechables, paralelismo predeterminado y compilación bajo `heavy_job.py`: `PASS: 30 consecutive complete runs`.
