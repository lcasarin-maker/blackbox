# Triage of the other failing pre-push rows (probe 2026-12-01, no fixes applied)

Source: `temis --repo <clone> verify --hook pre-push --impact-base HEAD~1` on a clone of
`bb-gate-filas` (master = origin/master = 3a87378e). Counts probe1: 8 pass, 2 fail, 1 CNR.
The CNR is `racha-corpus-local` in a clone without `.git/temis.env` (probe artifact, passes with it).
Both failures below also fail when their argv is run directly on master in the checkout.

## 1. datos-privados-publicacion (no applies_to: runs on every push) — REAL DEFECT
Literal:
```
tests/test_sin_datos_privados.py:210: in test_el_repo_no_gana_datos_privados
E   AssertionError: assert ['tasks/archi...) privado(s)'] == []
E     Left contains one more item: 'tasks/archive/FEATURE-FORUM-NETCONSOLE-01.md: archivo nuevo con 1 dato(s) privado(s)'
1 failed, 5 passed
```
- Cause: line 80 of `tasks/archive/FEATURE-FORUM-NETCONSOLE-01.md` matches the private-data pattern and the file is
  not in `tests/fixtures/datos_privados_baseline.json` (baseline last changed 2026-11-26).
- Since: file added in db709642 (2026-11-26, "close 25 forum harvest cards"); the baseline was not updated
  and the row had no run on that commit's path to publication. Fails on master HEAD today.
- Fix options (not applied): redact line 80 (preferred; the pattern is a leak guard, so do not add it to the
  baseline) or, if Luis decides the datum is public, sign it in the baseline per the file's own rules.

## 2. watchdog-runtime-required — HOST STATE (environment), not a code defect
Applies when a push touches `tools/atom_gpu_telemetry.py`, `tools/host_diagnostics.py`, etc. (probe1 touched telemetry).
Literal:
```
tests/test_demonio_al_dia.py:117: COULD_NOT_RUN: bb-usable.service no esta accesible; owner=Blackbox; trigger=ejecutar con acceso al systemd del host
E   8 passed, 4 skipped in 0.13s
E   assert ' skipped' not in 'ss...ss.......d in 0.13s\n'
FAILED tests/test_debt_registration_controls.py::test_debt_skip_test_demonio_al_dia_52
```
- Cause: the row runs with `--runxfail` and fails on any skip. The 4 tests need `bb-usable.service` to have an
  `ExecMainStartTimestamp`; `systemctl show bb-usable.service` now gives `LoadState=loaded ActiveState=inactive
  UnitFileState=disabled`, so it never ran this boot. Reproduced directly in the checkout (outside the sandbox).
- Since: not dated from git (test unchanged since 2026-10-03); it starts failing whenever the unit is disabled
  and inactive. /etc/systemd/system/bb-usable.service is dated 2026-10-13. Not reproduced under a started unit.
- Decision needed from Luis: whether bb-usable is meant to be off (then the row needs a different guard or
  applies_to) or should be started (then it is a host defect). Not a loader/contract bug.
