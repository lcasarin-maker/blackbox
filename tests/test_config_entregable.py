"""Suite de `tools/config_entregable.sh`.

El script sostiene el `close_check` de
DEBT-CONFIG-ADOPTADA-QUE-NINGUN-SCRIPT-INSTALA, y por eso tiene suite: un
criterio de cierre apoyado en un script sin probar es un eslabon que no avisa
cuando se rompe.

Lo que se mide sobre todo es que el veredicto pueda salir en las DOS
direcciones. Un comprobador que sumara ficheros sin poder llegar nunca a cero
seria un cero perpetuo disfrazado de vigilancia -- exactamente el defecto que
esta ficha describe en `bb drift`, que reporta divergencias sin remedio.
"""

from __future__ import annotations

import json
import re
import shlex
import shutil
import subprocess
from pathlib import Path

import pytest

RAIZ = Path(__file__).resolve().parent.parent
SCRIPT = RAIZ / "tools" / "config_entregable.sh"


def corre(raiz: Path) -> subprocess.CompletedProcess:
    return subprocess.run(["bash", str(raiz / "tools" / "config_entregable.sh")],
                          capture_output=True, text=True, timeout=60)


def _repo(tmp_path: Path, adoptados: dict[str, str], instalador: str,
          solo_registro: str | None = None) -> Path:
    (tmp_path / "tools").mkdir(parents=True, exist_ok=True)
    (tmp_path / "tools" / "config_entregable.sh").write_text(
        SCRIPT.read_text(encoding="utf-8"), encoding="utf-8")
    d = tmp_path / "adopted" / "system-config"
    d.mkdir(parents=True, exist_ok=True)
    for n, c in adoptados.items():
        (d / n).write_text(c, encoding="utf-8")
    (tmp_path / "enable-privileged.sh").write_text(instalador, encoding="utf-8")
    if solo_registro is not None:
        (tmp_path / "adopted" / "solo-registro.txt").write_text(
            solo_registro, encoding="utf-8")
    return tmp_path


def test_todos_instalados_sale_a_favor(tmp_path):
    r = corre(_repo(tmp_path, {"etc_uno.conf": "x", "etc_dos.conf": "y"},
                    "run cp adopted/system-config/etc_uno.conf /etc/uno\n"
                    "run cp adopted/system-config/etc_dos.conf /etc/dos\n"))
    assert r.returncode == 0, r.stdout + r.stderr
    assert "OK:" in r.stdout


def test_audit_finds_adopted_source_in_dedicated_gdm_installer(tmp_path):
    source = "etc_systemd_system_gdm.service.d_90-blackbox-nvidia-drm.conf"
    repo = _repo(tmp_path, {source: "[Service]\n"}, "")
    missing = corre(repo)
    assert missing.returncode == 1 and source in missing.stdout

    installer = repo / "tools/install-gdm-nvidia-drm.sh"
    installer.write_text(f"install -D -m 0644 adopted/system-config/{source} /etc/gdm.conf\n")
    result = corre(repo)
    assert result.returncode == 0, result.stdout + result.stderr


def test_audit_finds_adopted_source_in_dedicated_nm_installer(tmp_path):
    source = "etc_NetworkManager_conf.d_90-enP7s7-no-assume.conf"
    repo = _repo(tmp_path, {source: "[device]\n"}, "")
    missing = corre(repo)
    assert missing.returncode == 1 and f"SIN CAMINO  {source}" in missing.stdout
    installer = repo / "tools/install-nm-wired.sh"
    installer.write_text(f"install -D -m 0644 adopted/system-config/{source} /etc/nm.conf\n")
    result = corre(repo)
    assert result.returncode == 0, result.stdout + result.stderr


def test_uno_sin_camino_bloquea_y_lo_NOMBRA(tmp_path):
    """No basta con contar: un informe que dice '1 hueco' sin decir cual obliga
    a buscarlo a mano, que es lo que esta ficha existe para evitar."""
    r = corre(_repo(tmp_path, {"etc_uno.conf": "x", "etc_huerfano.conf": "y"},
                    "run cp adopted/system-config/etc_uno.conf /etc/uno\n"))
    assert r.returncode == 1
    assert "etc_huerfano.conf" in r.stdout
    assert "etc_uno.conf" not in r.stdout.split("adoptados:")[0], (
        "el que SI tiene instalador no se puede reportar como hueco")


def test_declararlo_solo_registro_lo_exime(tmp_path):
    """La segunda salida del cierre: no instalarlo es legitimo si se escribe por que."""
    ad = {"etc_uno.conf": "x", "etc_ajeno.conf": "y"}
    inst = "run cp adopted/system-config/etc_uno.conf /etc/uno\n"
    assert corre(_repo(tmp_path, ad, inst)).returncode == 1
    r = corre(_repo(tmp_path, ad, inst,
                    "etc_ajeno.conf  lo instala el paquete del fabricante\n"))
    assert r.returncode == 0, r.stdout + r.stderr


@pytest.mark.parametrize("quita,porque", [
    ("adopted", "sin el directorio de adoptados no hay sujeto que auditar"),
    ("enable-privileged.sh", "sin instalador no se puede saber que instala"),
])
def test_falta_el_sujeto_es_COULD_NOT_RUN_y_no_un_veredicto(tmp_path, quita, porque):
    """La tercera salida. Un comprobador con dos salidas leeria 'falta el
    directorio' como 'todo cubierto' o como 'todo roto', y las dos mienten."""
    raiz = _repo(tmp_path, {"etc_uno.conf": "x"}, "run cp ...etc_uno.conf\n")
    p = raiz / quita
    if p.is_dir():
        import shutil
        shutil.rmtree(p)
    else:
        p.unlink()
    r = corre(raiz)
    assert r.returncode == 2, porque
    assert "COULD_NOT_RUN" in r.stdout


def test_un_directorio_dentro_de_adoptados_no_cuenta_como_fichero(tmp_path):
    raiz = _repo(tmp_path, {"etc_uno.conf": "x"},
                 "run cp adopted/system-config/etc_uno.conf /etc/uno\n")
    (raiz / "adopted" / "system-config" / "subdir").mkdir()
    r = corre(raiz)
    assert r.returncode == 0, r.stdout + r.stderr
    assert "adoptados: 1" in r.stdout


# --------------------------- que el instalador COPIE, no que solo lo mencione
#
# `config_entregable.sh` busca el NOMBRE del fichero dentro del instalador, y
# ese es su limite declarado: un comentario que lo nombre sin llegar a copiarlo
# pasaria igual. Con once ficheros anadidos al instalador el 2026-09-28 para
# cerrar la ficha, ese limite dejo de ser teorico -- si manana alguien borra un
# `cp` y deja el comentario, el comprobador seguiria diciendo OK.
#
# Estos dos tests lo cierran leyendo lo que el instalador DICE QUE HARIA en vez
# de lo que menciona: `--dry-run` no necesita root y tarda 0.03, 0.03 y 0.04 s
# en tres corridas medidas hoy.

SEGUNDOS_DRY_RUN = 0.04
TIMEOUT_DRY_S = int(SEGUNDOS_DRY_RUN * 100)

INSTALADOR = RAIZ / "enable-privileged.sh"
GDM_INSTALLER = RAIZ / "tools/install-gdm-nvidia-drm.sh"
NM_INSTALLER = RAIZ / "tools/install-nm-wired.sh"
ADOPTADOS = RAIZ / "adopted" / "system-config"
DECLARADOS = RAIZ / "adopted" / "solo-registro.txt"
INSTALL_SOURCE = re.compile(r"\[dry-run\] (?:cp|install -D -m [0-7]{4}) adopted/system-config/(\S+)")


def copiados(salida: str) -> set[str]:
    """Los ficheros que el dry-run dice que copiaria desde `adopted/`."""
    return set(INSTALL_SOURCE.findall(salida))


def sin_camino(salida: str) -> set[str]:
    """Adoptados que ni se copian ni estan declarados solo-registro.

    La pertenencia a la declaracion se mira por subcadena, igual que hace
    `grep -qF` en el comprobador: si los dos criterios divergieran, el gate y su
    test dirian cosas distintas sobre el mismo repo.
    """
    declarados = (DECLARADOS.read_text(encoding="utf-8")
                  if DECLARADOS.exists() else "")
    hechos = copiados(salida)
    return {f.name for f in ADOPTADOS.iterdir()
            if f.is_file() and f.name not in hechos and f.name not in declarados}


@pytest.fixture(scope="module")
def dry_run() -> str:
    output = []
    for installer in (INSTALADOR, GDM_INSTALLER, NM_INSTALLER):
        result = subprocess.run([str(installer), "--dry-run"], capture_output=True,
                                text=True, cwd=RAIZ, timeout=TIMEOUT_DRY_S)
        assert result.returncode == 0, (
            f"COULD_NOT_RUN: installer dry run failed for {installer.name}.\n{result.stdout}{result.stderr}")
        output.append(result.stdout)
    return "\n".join(output)


def test_el_instalador_COPIA_cada_adoptado_no_solo_lo_nombra(dry_run):
    faltan = sin_camino(dry_run)
    assert not faltan, (
        "adoptados que el instalador NO copia y que tampoco estan declarados en "
        f"adopted/solo-registro.txt: {sorted(faltan)}")


@pytest.mark.parametrize("source", [
    "etc_sysctl.d_99-sysrq.conf",
    "etc_systemd_system_gdm.service.d_90-blackbox-nvidia-drm.conf",
    "usr_local_bin_bb-wait-nvidia-drm.sh",
])
def test_omitting_an_install_reports_the_missing_source(dry_run, source):
    assert source in copiados(dry_run)
    without_source = "\n".join(line for line in dry_run.splitlines()
                               if source not in INSTALL_SOURCE.findall(line))
    assert sin_camino(without_source) == {source}


@pytest.mark.skipif(not shutil.which("systemd-run") or not shutil.which("systemctl"),
                    reason="COULD_NOT_RUN: systemd tools unavailable")
def test_gdm_main_command_runs_when_drm_wait_script_is_missing(tmp_path):
    manager = subprocess.run(["systemctl", "--user", "show", "-p", "Version", "--value"],
                             capture_output=True, text=True, timeout=10)
    if manager.returncode != 0:
        pytest.skip("COULD_NOT_RUN: user systemd manager unavailable")

    drop_in = ADOPTADOS / "etc_systemd_system_gdm.service.d_90-blackbox-nvidia-drm.conf"
    prestart = next(line for line in drop_in.read_text().splitlines() if line.startswith("ExecStartPre="))
    with_missing_wait = prestart.replace("/usr/local/bin/bb-wait-nvidia-drm.sh", shlex.quote(str(tmp_path / "missing-wait")))
    assert with_missing_wait != prestart
    result = subprocess.run(
        ["systemd-run", "--user", "--wait", "--quiet", "--pipe", "--collect",
         "-p", with_missing_wait, "/bin/echo", "MAIN_RAN"],
        capture_output=True, text=True, timeout=10,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    assert result.stdout.strip() == "MAIN_RAN"


COMPLETE_BOOT = (
    "boot_id=test kernel=test monitor=apagado_al_encender simpledrm=si "
    "resultado=ESCRITORIO_OK espera=lista xorg=presente captura=test\n"
)


@pytest.mark.parametrize(("record_text", "expected"), [
    (COMPLETE_BOOT, 0),
    (COMPLETE_BOOT.replace("xorg=presente", "xorg=ausente"), 1),
    (COMPLETE_BOOT.replace("espera=lista", "espera=agotada"), 1),
    (COMPLETE_BOOT.replace("resultado=ESCRITORIO_OK", "resultado=PANTALLA_NEGRA")
     + COMPLETE_BOOT.replace("monitor=apagado_al_encender", "monitor=encendido_al_encender"), 1),
], ids=["complete", "without-xorg", "wait-timed-out", "separate-boots"])
def test_gdm_close_check_requires_one_complete_boot(tmp_path, record_text, expected):
    task = RAIZ / "tasks/backlog/DEBT-PANTALLA-NEGRA-ARRANQUE-01.md"
    check = next(line.removeprefix("close_check: ") for line in task.read_text().splitlines()
                 if line.startswith("close_check: "))
    command = json.loads(check)["cmd"]
    record = tmp_path / "arranques.txt"
    record.write_text(record_text)
    original_record = "~/data/blackbox/pantalla-negra/arranques.txt"
    assert original_record in command
    result = subprocess.run(
        ["bash", "-c", command.replace(original_record, shlex.quote(str(record)))],
        capture_output=True, text=True, timeout=10,
    )
    assert result.returncode == expected, result.stdout + result.stderr
