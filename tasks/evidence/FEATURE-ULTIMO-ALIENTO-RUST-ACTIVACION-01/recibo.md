# FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01 · recibo

Base `227e1579`, bash 5.2.21, aarch64. Nada se ejecutó con `sudo`, `systemctl` ni `install` reales.

## Ensayo (`close_check`)

`bash tasks/evidence/FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01/rehearsal.sh` · rc 0

```text
ok reference-relief: rc=0 unit=new binary=new writer=new
ok reference-rollback: rc=1 unit=old binary=old writer=prev
ok fault-relief-1-install: rc=1 unit=old binary=old writer=prev
ok fault-relief-2-cmp: rc=1 unit=old binary=old writer=prev
ok fault-relief-3-mv: rc=1 unit=old binary=old writer=prev
ok fault-relief-4-install: rc=1 unit=old binary=old writer=prev
ok fault-relief-5-cmp: rc=1 unit=old binary=old writer=prev
ok fault-relief-6-mv: rc=1 unit=old binary=old writer=prev
ok fault-relief-7-systemctl: rc=1 unit=old binary=old writer=prev
ok fault-relief-8-systemctl: rc=1 unit=old binary=old writer=prev
ok fault-relief-9-systemctl: rc=0 unit=new binary=new writer=new
ok fault-relief-10-readlink: rc=0 unit=new binary=new writer=new
ok fault-relief-11-python3: rc=0 unit=new binary=new writer=new
ok fault-relief-12-sleep: rc=0 unit=new binary=new writer=new
ok fault-relief-13-systemctl: rc=0 unit=new binary=new writer=new
ok fault-relief-14-readlink: rc=0 unit=new binary=new writer=new
ok fault-relief-15-python3: rc=0 unit=new binary=new writer=new
ok fault-relief-16-systemctl: rc=0 unit=new binary=new writer=new
ok fault-relief-17-systemctl: rc=0 unit=new binary=new writer=new
ok fault-relief-18-readlink: rc=0 unit=new binary=new writer=new
ok fault-relief-19-python3: rc=0 unit=new binary=new writer=new
ok fault-rollback-1-sha256sum: rc=2 unit=new binary=old writer=none
ok fault-rollback-2-install: rc=2 unit=new binary=old writer=none
ok fault-rollback-3-cmp: rc=2 unit=new binary=old writer=none
ok fault-rollback-4-mv: rc=2 unit=new binary=old writer=none
ok fault-rollback-5-sha256sum: rc=2 unit=old binary=new writer=prev
ok fault-rollback-6-install: rc=2 unit=old binary=new writer=prev
ok fault-rollback-7-cmp: rc=2 unit=old binary=new writer=prev
ok fault-rollback-8-mv: rc=2 unit=old binary=new writer=prev
ok fault-rollback-9-systemctl: rc=2 unit=old binary=old writer=none
ok fault-rollback-10-systemctl: rc=1 unit=old binary=old writer=prev
ok fault-rollback-11-systemctl: rc=2 unit=old binary=old writer=none
ok fault-rollback-12-sha256sum: rc=2 unit=old binary=old writer=prev
ok fault-rollback-13-cmp: rc=2 unit=old binary=old writer=prev
ok fault-rollback-14-sha256sum: rc=2 unit=old binary=old writer=prev
ok fault-rollback-15-cmp: rc=2 unit=old binary=old writer=prev
ok fault-rollback-16-systemctl: rc=1 unit=old binary=old writer=prev
ok fault-rollback-17-readlink: rc=1 unit=old binary=old writer=prev
ok fault-rollback-18-python3: rc=1 unit=old binary=old writer=prev
ok fault-rollback-19-sleep: rc=1 unit=old binary=old writer=prev
ok fault-rollback-20-systemctl: rc=1 unit=old binary=old writer=prev
ok fault-rollback-21-readlink: rc=1 unit=old binary=old writer=prev
ok fault-rollback-22-python3: rc=1 unit=old binary=old writer=prev
ok fault-rollback-23-systemctl: rc=1 unit=old binary=old writer=prev
ok fault-rollback-24-systemctl: rc=1 unit=old binary=old writer=prev
ok fault-rollback-25-readlink: rc=1 unit=old binary=old writer=prev
ok success-no-binary: rc=0 unit=new binary=new writer=new
ok success-old-deleted: rc=0 unit=new binary=new writer=new
ok rollback-no-binary: rc=1 unit=old binary=absent writer=prev
ok rollback-old-deleted: rc=1 unit=old binary=old writer=prev
ok success-rust-replaced: rc=0 unit=new binary=new writer=new
ok rollback-rust-replaced: rc=1 unit=old binary=old writer=prev
ok rollback-rust-path-removed: rc=1 unit=old binary=old writer=prev
ok stamp-absent: rc=1 unit=old binary=old writer=prev
ok stamp-stale: rc=1 unit=old binary=old writer=prev
ok stamp-foreign: rc=1 unit=old binary=old writer=prev
ok stamp-stalled: rc=1 unit=old binary=old writer=prev
ok stamp-rc: rc=1 unit=old binary=old writer=prev
ok exe-rc: rc=1 unit=old binary=old writer=prev
ok pid-rc-relief: rc=1 unit=old binary=old writer=prev
ok pid-rc-late: rc=1 unit=old binary=old writer=prev
ok stamp-late: rc=1 unit=old binary=old writer=prev
ok pid-rc-everywhere: rc=2 unit=old binary=old writer=prev
ok restart-hangs: rc=1 unit=old binary=old writer=prev
ok restart-hangs-twice: rc=2 unit=old binary=old writer=none
ok late-acceptance: rc=1 unit=old binary=old writer=prev
ok late-verification: rc=1 unit=old binary=old writer=prev
ok exit-after-stamp: rc=1 unit=old binary=old writer=prev
ok respawn-after-stamp: rc=1 unit=old binary=old writer=prev
ok stopping-after-stamp: rc=1 unit=old binary=old writer=prev
ok reloading-after-stamp: rc=1 unit=old binary=old writer=prev
ok exec-after-stamp: rc=1 unit=old binary=old writer=prev
ok rollback-exit-after-stamp: rc=2 unit=old binary=old writer=none
ok rollback-respawn-after-stamp: rc=2 unit=old binary=old writer=none
ok rollback-stopping-after-stamp: rc=2 unit=old binary=old writer=prev
ok clock-goes-back: rc=0 unit=new binary=new writer=new
ok ring-unreadable: rc=0 unit=new binary=new writer=new
ok copy-unit-fails: rc=3 unit=old binary=old writer=prev
ok copy-unit-absent: rc=3 unit=old binary=old writer=prev
ok copy-unit-empty: rc=3 unit=old binary=old writer=prev
ok copy-unit-unreadable: rc=3 unit=old binary=old writer=prev
ok copy-bin-fails: rc=3 unit=old binary=old writer=prev
ok copy-bin-absent: rc=3 unit=old binary=old writer=prev
ok copy-bin-empty: rc=3 unit=old binary=old writer=prev
ok copy-bin-unreadable: rc=3 unit=old binary=old writer=prev
ok rollback-corrupt-copy: rc=2 unit=new binary=old writer=none
ok rollback-lose-unit: rc=2 unit=new binary=old writer=none
ok rollback-empty-unit: rc=2 unit=new binary=old writer=none
ok rollback-unreadable-unit: rc=2 unit=new binary=old writer=none
ok rollback-lose-bin: rc=2 unit=old binary=new writer=prev
ok rollback-empty-bin: rc=2 unit=old binary=new writer=prev
ok rollback-unreadable-bin: rc=2 unit=old binary=new writer=prev
ok rollback-rm-fails: rc=2 unit=old binary=new writer=prev
ok before-build-fails: rc=3 unit=old binary=old writer=prev
ok before-no-daemon: rc=3 unit=old binary=old writer=prev
ok before-unit-invalid: rc=3 unit=old binary=old writer=prev
ok before-inactive: rc=3 unit=old binary=old writer=prev
ok before-pid-rc-pre: rc=3 unit=old binary=old writer=prev
ok before-old-stale: rc=3 unit=old binary=old writer=prev
ok before-old-absent: rc=3 unit=old binary=old writer=prev
ok before-old-foreign: rc=3 unit=old binary=old writer=prev
ok no-marker: rc=3 unit=old binary=old writer=prev
ok signal-INT: rc=1 unit=old binary=old writer=prev
ok signal-TERM: rc=1 unit=old binary=old writer=prev
ok signal-HUP: rc=1 unit=old binary=old writer=prev
ok signal-INT-while-polling: rc=1 unit=old binary=old writer=prev
ok signal-INT-during-failing-restart: rc=1 unit=old binary=old writer=prev
ok signal-INT-before-relief: rc=3 unit=old binary=old writer=prev
ok signal-INT-twice: rc=1 unit=old binary=old writer=prev
ok signal-TERM-twice: rc=1 unit=old binary=old writer=prev
ok signal-HUP-then-HUP: rc=1 unit=old binary=old writer=prev
ok killed-rollback: rc=1 unit=old binary=old writer=prev
ok killed-damaged: rc=2 unit=new binary=old writer=none
ok killed-no-record: rc=3 unit=new binary=new writer=none
ok lock-held: rc=3 unit=old binary=old writer=prev
ok second-during-relief: rc=0 unit=new binary=new writer=new
ok second-during-rollback: rc=1 unit=old binary=old writer=prev
ok rollback-during-relief: rc=0 unit=new binary=new writer=new
ok held-mkdir: rc=3 unit=old binary=absent writer=prev
ok held-mktemp: rc=3 unit=old binary=absent writer=prev
ok held-chmod: rc=3 unit=old binary=absent writer=prev
ok held-cp: rc=3 unit=old binary=absent writer=prev
ok held-install: rc=1 unit=old binary=absent writer=prev
ok held-mv: rc=1 unit=old binary=absent writer=prev
ok held-rm: rc=1 unit=old binary=absent writer=prev
ok help: rc=0, no command run
ok unknown-argument: rc=64, no command run
ok extra-argument: rc=64, no command run
ok empty-argument: rc=64, no command run
ok rollback-without-directory: rc=64, no command run
ok control-stamp-absent: previous block exits 1 and leaves the candidate unit installed (fails)
ok control-late: previous block accepts after 14 s (fails)
cases: 130 passed, 0 failed, plus 2 reference runs; 34 s
activation rehearsal passed
```

## Rechazo de la revisión: casos nuevos en rojo con `6c72174f`

El ensayo de este commit contra el `activate.sh` de `6c72174f`, en una copia desechable, sale con rc 1. Además de las
líneas de abajo fallan otros 25 casos con salida 2 en la aserción de las órdenes manuales (`FAIL …: manual orders: …`).
`late-verification` cambió: ahora retrasa la comprobación posterior al segundo sello, que `6c72174f` no tiene.

```text
rc=1
FAIL late-verification: exit 0, expected 1
FAIL exit-after-stamp: exit 0, expected 1
FAIL respawn-after-stamp: exit 0, expected 1
FAIL stopping-after-stamp: exit 0, expected 1
FAIL reloading-after-stamp: exit 0, expected 1
FAIL exec-after-stamp: exit 0, expected 1
FAIL rollback-exit-after-stamp: exit 1, expected 2
FAIL rollback-respawn-after-stamp: exit 1, expected 2
FAIL rollback-stopping-after-stamp: exit 1, expected 2
FAIL held-mkdir: the pending mkdir did not hold the lock: rc=3
FAIL held-mktemp: the pending mktemp did not hold the lock: rc=3
FAIL held-chmod: the pending chmod did not hold the lock: rc=3
FAIL held-cp: the pending cp did not hold the lock: rc=3
FAIL held-install: the pending install did not hold the lock: rc=1
FAIL held-mv: the pending mv did not hold the lock: rc=1
FAIL held-rm: the pending rm did not hold the lock: rc=1
cases: 83 passed, 41 failed, plus 2 reference runs; 35 s
```

Las sondas del revisor (`probes.sh`, sin cambios, con el ensayo de `6c72174f` y el `activate.sh` corregido) ya no
reproducen los dos P1:

```text
after SIGKILL: rollback rc=3 binary=absent writer=prev
writer gone before second stamp read returns: rc=1 writer=prev
```

## Mutantes: una guarda retirada por copia, cada una debe hacer fallar el ensayo

`python3 tasks/evidence/FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01/mutants.py.txt <raíz>` · rc 0 (`command-substitution` falla por la guarda estática, rc 2)

```text
lock-not-taken: rc=1 failing=11 ['lock-held', 'second-during-relief', 'second-during-rollback', 'rollback-during-relief']
lock-inherited: rc=1 failing=1 ['reference-relief']
no-check-after-verification: rc=1 failing=1 ['late-verification']
bare-return-in-trap: rc=1 failing=1 ['signal-INT-during-failing-restart']
readlink-status-ignored: rc=1 failing=4 ['fault-relief-10-readlink', 'fault-relief-14-readlink', 'fault-rollback-17-readlink', 'fault-rollback-21-readlink']
main-pid-status-ignored: rc=1 failing=1 ['pid-rc-late']
running-exe-not-saved: rc=1 failing=2 ['rollback-rust-replaced', 'rollback-rust-path-removed']
restore-copy-not-verified: rc=1 failing=1 ['rollback-corrupt-copy']
command-substitution: rc=2 failing=0 []
second-signal-not-ignored: rc=1 failing=2 ['signal-TERM-twice', 'signal-HUP-then-HUP']
backup-not-checked-before-restore: rc=1 failing=3 ['fault-rollback-11-sha256sum', 'rollback-empty-unit', 'killed-damaged']
unit-copy-not-verified: rc=1 failing=1 ['copy-unit-empty']
no-rollback-on-signal: rc=1 failing=8 ['signal-INT', 'signal-TERM', 'signal-HUP', 'signal-INT-while-polling']
no-recheck-after-stamp: rc=1 failing=9 ['late-verification', 'exit-after-stamp', 'respawn-after-stamp', 'stopping-after-stamp']
recheck-ignores-unit-state: rc=1 failing=1 ['reloading-after-stamp']
recheck-ignores-main-pid: rc=1 failing=2 ['respawn-after-stamp', 'rollback-respawn-after-stamp']
recheck-ignores-executable: rc=1 failing=1 ['exec-after-stamp']
writers-drop-lock: rc=1 failing=7 ['held-mkdir', 'held-mktemp', 'held-chmod', 'held-cp']
rename-drops-lock: rc=1 failing=1 ['held-mv']
manual-checks-removed: rc=1 failing=28 ['fault-rollback-1-sha256sum', 'fault-rollback-2-install', 'fault-rollback-3-cmp', 'fault-rollback-4-mv']
manual-binary-sha-removed: rc=1 failing=27 ['fault-rollback-1-sha256sum', 'fault-rollback-2-install', 'fault-rollback-3-cmp', 'fault-rollback-4-mv']
restart-unbounded: rc=1 failing=1 ['reference-relief']
mutants: 22, survivors: []
```

## Cuelgue de bash con señal dentro de `$(...)`

`python3 tasks/evidence/FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01/bash-signal-hang.py.txt 3000`

```text
command substitution: 23 hangs in 3000 runs, 2977 exited through the trap
output through a file: 0 hangs in 3000 runs, 3000 exited through the trap
```

## Señales al azar sobre el guion

`bash tasks/evidence/FEATURE-ULTIMO-ALIENTO-RUST-ACTIVACION-01/signal-stress.sh.txt 1200` · rc 0

```text
    222 ok-relief
    817 ok-rollback
    161 ok-untouched
signal stress: 1200 runs, 107 s
```

El mismo estrés contra la versión anterior (`6c337efb`, con `$(...)`, medido antes de esta corrección) tampoco colgó en 1200 corridas (281 relevos, 772 vueltas atrás, 147 intactas): no discrimina ese defecto. Sí se observó una vez en una copia mutada de una versión intermedia, aún con `$(...)`: el proceso quedó girando al 100 % de CPU en el caso de Ctrl-C durante el sondeo.

## Comprobaciones sin privilegios contra el binario real

`cargo build --release --locked --target-dir target --bin captura-observacion` por `heavy_job.py`; la primera línea de `--help` contiene `--demonio`; `systemd-analyze verify` sobre la copia de la unidad que apunta al binario compilado: rc 0.
