"""bb-apt-guardia: la lista, el hook, el script sellado que lo instala y la evidencia que lee el verificador.

El script root se ejecuta sobre tmp_path: rutas de /etc/apt/apt.conf.d, /usr/local/sbin y /run reescritas, dueno
root sustituido por el uid del test, y la "configuracion real" de APT apuntada (por APT_CONFIG en un envoltorio de
apt-get/apt-config) al directorio falso donde el script instala. APT es el de verdad, sobre la copia de
/var/lib/dpkg/status que el script hace en su caja; dpkg es el stub del script. Lo que no se prueba aqui: que
root, el /etc/apt real y el sudo instalado se comporten igual; eso lo mide
`tasks/evidence/FEATURE-APT-CRITICAL-METAPACKAGE-GUARD/collect_guard.py --instalado`.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
from pathlib import Path
from typing import Any

import pytest

from tools import bb_root_run as rr
from tools import verify_apt_critical_removals as ag  # lista, rutas y constantes de la guardia; el verificador

ROOT = Path(__file__).resolve().parents[1]
UID = os.getuid()
SCRIPT = ag.SCRIPT
HOOK = ag.HOOK_REPO
CONF = ag.CONF_REPO
COLECTOR = ROOT / "tasks" / "evidence" / "FEATURE-APT-CRITICAL-METAPACKAGE-GUARD" / "collect_guard.py"


def _heredoc(texto: str, delim: str) -> str:
    return texto.split(f"<<'{delim}'\n", 1)[1].split(f"\n{delim}\n", 1)[0] + "\n"


def _instalado(paquete: str) -> bool:
    if shutil.which("dpkg-query") is None:
        return False
    r = subprocess.run(["dpkg-query", "-W", "--showformat=${Status}", paquete], capture_output=True, text=True)
    return r.stdout.endswith("ok installed")


APT_REAL = pytest.mark.skipif(
    shutil.which("apt-get") is None or not (_instalado(ag.CRITICO) and _instalado(ag.INOCUO)),
    reason="sin apt-get, o sin nvidia-system-station/tree instalados: la validacion no puede discriminar")


# --- la lista y su sitio ------------------------------------------------------------------

def test_la_lista_es_unica_sin_vacios_y_la_usa_el_verificador():
    nombres = ag.criticos()
    assert len(nombres) == len(set(nombres)) >= 20
    assert all(re.fullmatch(r"[a-z0-9][a-z0-9.+-]+", n) for n in nombres)
    assert ag.CRITICAL_PACKAGES == nombres
    assert ag.CRITICO in nombres and ag.INOCUO not in nombres


def test_el_kernel_fijado_en_grub_esta_en_la_lista():
    grub = (ROOT / "adopted" / "system-config" / "etc_default_grub").read_text(encoding="utf-8")
    m = re.search(r'^GRUB_DEFAULT=".*with Linux (\S+)"$', grub, re.M)
    nombres = set(ag.criticos())
    if m:
        k = m.group(1)
        assert {f"linux-image-{k}", f"linux-modules-{k}", f"linux-modules-nvidia-580-open-{k}"} <= nombres
    else:
        assert re.search(r'^GRUB_DEFAULT=0$', grub, re.M), "GRUB_DEFAULT inesperado: revisar la lista"
        assert {"nvidia-system-station", "nvidia-driver-580-open", "dgx-spark-ota-update-meta"} <= nombres
    # Control negativo: otro kernel no esta (el test no es una tautologia sobre cualquier cadena).
    assert "linux-image-6.17.0-1031-nvidia" not in nombres


def test_el_hook_lleva_la_lista_del_repo_byte_a_byte():
    assert _heredoc(HOOK.read_text(encoding="utf-8"), "LISTA") == ag.LISTA.read_text(encoding="utf-8")


def test_el_script_sellado_embebe_hook_conf_y_stub_con_sus_sha256():
    texto = SCRIPT.read_text(encoding="utf-8")
    assert _heredoc(texto, "HOOK") == HOOK.read_text(encoding="utf-8")
    assert _heredoc(texto, "CONF") == CONF.read_text(encoding="utf-8")
    assert f'STUB_DPKG = """{_heredoc(texto, "STUB")}"""' in COLECTOR.read_text(encoding="utf-8")
    assert ag.hashes_esperados() == {"conf": hashlib.sha256(CONF.read_bytes()).hexdigest(),
                                     "hook": hashlib.sha256(HOOK.read_bytes()).hexdigest()}
    assert f"critico={ag.CRITICO}\n" in texto and f"inocuo={ag.INOCUO}\n" in texto


def test_el_conf_registra_el_hook_con_protocolo_3():
    conf = CONF.read_text(encoding="utf-8")
    assert f'DPkg::Pre-Install-Pkgs {{ "{ag.HOOK_INSTALADO}"; }};' in conf
    assert f'DPkg::Tools::Options::{ag.HOOK_INSTALADO}::Version "3";' in conf


@pytest.mark.skipif(shutil.which("apt-config") is None, reason="sin apt-config")
def test_apt_lee_el_conf_y_registra_el_hook(tmp_path: Path):
    (tmp_path / "parts").mkdir()
    shutil.copy(CONF, tmp_path / "parts" / "00-bb-apt-guardia")
    (tmp_path / "apt.conf").write_text(f'Dir::Etc::parts "{tmp_path}/parts";\n', encoding="utf-8")
    r = subprocess.run(["apt-config", "dump", "DPkg"], capture_output=True, text=True,
                       env={"PATH": rr.PATH_FIJO, "APT_CONFIG": str(tmp_path / "apt.conf")})
    assert r.returncode == 0 and r.stderr == ""
    assert ag.LINEA_HOOK in r.stdout.splitlines()
    assert f'DPkg::Tools::Options::{ag.HOOK_INSTALADO}::Version "3";' in r.stdout.splitlines()


# --- el hook, alimentado con el protocolo version 3 ------------------------------------------

CABECERA = "VERSION 3\nAPT::Architecture=arm64\nDPkg::Pre-Install-Pkgs::=x\n"


def _rm(nombre: str) -> str:
    return f"{nombre} 1.0 arm64 same > - - none **REMOVE**\n"


def _hook(entrada: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(["/bin/bash", str(HOOK)], input=entrada, capture_output=True, text=True,
                          env={"PATH": rr.PATH_FIJO}, timeout=10)


@pytest.mark.parametrize("entrada,rc,en_stderr", [
    (CABECERA + "\n" + _rm("nvidia-system-station"), 1, "nvidia-system-station"),
    (CABECERA + "\n" + _rm("tree") + _rm("gdm3") + _rm("jq"), 1, "criticos de la plataforma: gdm3\n"),
    (CABECERA + "\n" + _rm("tree"), 0, ""),
    (CABECERA + "\n" + _rm("nvidia-system-station-games") + _rm("gdm3x") + _rm("xgdm3"), 0, ""),
    (CABECERA + "\nnvidia-system-station 1 all none < 2 all none /var/cache/apt/archives/x.deb\n", 0, ""),
    (CABECERA + "\nnvidia-system-station 1 all none = 1 all none **CONFIGURE**\n", 0, ""),
    (CABECERA + "BB::Apt-Guardia::Permitir=1\n\n" + _rm("gdm3"), 0, "permitida por"),
    (CABECERA + "BB::Apt-Guardia::Permitir=0\n\n" + _rm("gdm3"), 1, "no se aplica nada"),
    (CABECERA + "\nBB::Apt-Guardia::Permitir=1\n" + _rm("gdm3"), 1, "gdm3"),
    ("VERSION 2\n\ngdm3 1.0 > - **REMOVE**\n", 1, "VERSION 3"),
    ("", 1, "VERSION 3"),
    (CABECERA + "\n", 0, ""),
])
def test_hook_bloquea_solo_remociones_de_la_lista(entrada: str, rc: int, en_stderr: str):
    r = _hook(entrada)
    assert r.returncode == rc, r.stderr
    assert (en_stderr in r.stderr) if en_stderr else r.stderr == ""
    assert r.stdout == ""


def test_hook_protege_kernel_en_uso_y_saved_entry_dinamicamente(tmp_path: Path):
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "uname").write_text("#!/bin/sh\necho 7.0.0-1025-nvidia\n", encoding="utf-8")
    (bin_dir / "uname").chmod(0o755)
    (bin_dir / "grub-editenv").write_text(
        "#!/bin/sh\n"
        "echo 'saved_entry=gnulinux-advanced-1111>gnulinux-7.0.0-1028-nvidia-advanced-1111'\n",
        encoding="utf-8",
    )
    (bin_dir / "grub-editenv").chmod(0o755)
    env = {"PATH": f"{bin_dir}:{rr.PATH_FIJO}"}

    def correr(pkg: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["/bin/bash", str(HOOK)],
            input=CABECERA + "\n" + _rm(pkg),
            capture_output=True,
            text=True,
            env=env,
            timeout=10,
        )

    # Control positivo: protege imagen, modulos y modulo NVIDIA tanto del kernel en uso como de saved_entry.
    for k in ("7.0.0-1025-nvidia", "7.0.0-1028-nvidia"):
        for pkg in (f"linux-image-{k}", f"linux-modules-{k}", f"linux-modules-nvidia-580-open-{k}"):
            r = correr(pkg)
            assert r.returncode == 1, f"{pkg}: {r.stderr}"
            assert pkg in r.stderr

    # Control negativo: un kernel no relacionado y un paquete inocuo pasan sin bloqueo.
    for pkg in ("linux-modules-nvidia-580-open-6.17.0-1031-nvidia", "linux-image-6.17.0-1031-nvidia", "tree"):
        r = correr(pkg)
        assert r.returncode == 0 and r.stderr == "", f"{pkg}: {r.stderr}"

    # Formato alternativo de saved_entry ('with Linux <k>') leido directo de BB_APT_GUARDIA_GRUBENV.
    grubenv = tmp_path / "grubenv"
    grubenv.write_text('saved_entry=Advanced options>DGX OS GNU/Linux, with Linux 7.0.0-1029-nvidia\n',
                       encoding="utf-8")
    (bin_dir / "grub-editenv").write_text("#!/bin/sh\nexit 1\n", encoding="utf-8")
    r_alt = subprocess.run(
        ["/bin/bash", str(HOOK)],
        input=CABECERA + "\n" + _rm("linux-modules-nvidia-580-open-7.0.0-1029-nvidia"),
        capture_output=True,
        text=True,
        env={**env, "BB_APT_GUARDIA_GRUBENV": str(grubenv)},
        timeout=10,
    )
    assert r_alt.returncode == 1 and "linux-modules-nvidia-580-open-7.0.0-1029-nvidia" in r_alt.stderr


@APT_REAL
def test_transaccion_apt_simulada_aborta_remocion_nvidia_kernel_en_uso_y_permite_no_relacionado(tmp_path: Path):
    k = subprocess.run(["uname", "-r"], capture_output=True, text=True, check=True).stdout.strip()
    mod_nvidia = f"linux-modules-nvidia-580-open-{k}"
    if not _instalado(mod_nvidia):
        pytest.skip(f"{mod_nvidia} no esta instalado en el host")

    d = _guardia(tmp_path)
    assert _correr(d).returncode == 0

    caja = tmp_path / "caja-kernel"
    for sub in ("parts", "state", "cache/archives/partial", "log"):
        (caja / sub).mkdir(parents=True)
    shutil.copy("/var/lib/dpkg/status", caja / "status")
    shutil.copy(d["conf"], caja / "parts" / "00-bb-apt-guardia")
    dpkg_stub = caja / "dpkg"
    dpkg_log = caja / "dpkg.log"
    dpkg_stub.write_text(
        "#!/bin/sh\n"
        "for a in \"$@\"; do\n"
        "  case \"$a\" in --print-foreign-architectures|--print-architecture) exec /usr/bin/dpkg \"$a\";; esac\n"
        "done\n"
        f"echo \"$*\" >> {dpkg_log}\n"
        "exit 0\n",
        encoding="utf-8",
    )
    dpkg_stub.chmod(0o755)
    apt_conf = caja / "apt.conf"
    apt_conf.write_text(f'Dir::Etc::main "/dev/null";\nDir::Etc::parts "{caja}/parts";\n', encoding="utf-8")
    opts = [
        "-o", "Debug::NoLocking=1",
        "-o", f"Dir::State={caja}/state",
        "-o", "Dir::State::lists=/var/lib/apt/lists",
        "-o", f"Dir::State::status={caja}/status",
        "-o", f"Dir::Cache={caja}/cache",
        "-o", f"Dir::Log={caja}/log",
        "-o", f"Dir::Bin::dpkg={dpkg_stub}",
    ]
    env = {"PATH": rr.PATH_FIJO, "LC_ALL": "C", "APT_CONFIG": str(apt_conf)}

    # Control positivo: la transaccion APT que quita el modulo NVIDIA del kernel en uso aborta antes de dpkg.
    r_pos = subprocess.run(
        ["apt-get", *opts, "-y", "--allow-change-held-packages", "remove", mod_nvidia],
        env=env, capture_output=True, text=True, timeout=60,
    )
    assert r_pos.returncode != 0, r_pos.stdout + r_pos.stderr
    assert "criticos de la plataforma:" in r_pos.stderr and mod_nvidia in r_pos.stderr
    assert not dpkg_log.exists() or "--remove" not in dpkg_log.read_text(encoding="utf-8")

    # Control negativo: la transaccion APT que quita un paquete no relacionado llega a dpkg.
    r_neg = subprocess.run(
        ["apt-get", *opts, "-y", "remove", ag.INOCUO],
        env=env, capture_output=True, text=True, timeout=60,
    )
    assert r_neg.returncode == 0, r_neg.stdout + r_neg.stderr
    assert f"--remove {ag.INOCUO}" in dpkg_log.read_text(encoding="utf-8")


# --- el script sellado, ejecutado sobre tmp_path ---------------------------------------------

def _bloque(texto: str, delim: str, cuerpo: str) -> str:
    viejo = _heredoc(texto, delim)
    assert texto.count(f"<<'{delim}'\n{viejo}{delim}\n") == 1
    return texto.replace(f"<<'{delim}'\n{viejo}{delim}\n", f"<<'{delim}'\n{cuerpo}{delim}\n")


def _guardia(tmp_path: Path, *, hook: str | None = None, inocuo: str | None = None,
             rompe_aislamiento: bool = False) -> dict[str, Path]:
    d = {k: tmp_path / k for k in ("etc", "sbin", "run", "stub", "vacio")}
    for p in d.values():
        p.mkdir()
        p.chmod(0o755)
    texto = SCRIPT.read_text(encoding="utf-8")
    for viejo, nuevo in (("/etc/apt/apt.conf.d", str(d["etc"])), ("/usr/local/sbin", str(d["sbin"])),
                         ("/var/lib/bb-apt-guardia.", f"{d['run']}/bb-apt-guardia."), ('!= "0" ]]', f'!= "{UID}" ]]'),
                         ('== "0 755"', f'== "{UID} 755"'), ("chown root:root", f"chown {UID}:{os.getgid()}")):
        assert viejo in texto, f"la sustitucion {viejo!r} no casa: prueba vacia"
        texto = texto.replace(viejo, nuevo)
    if hook is not None:
        texto = _bloque(texto, "HOOK", hook)
    if inocuo is not None:
        texto = texto.replace(f"\ninocuo={ag.INOCUO}\n", f"\ninocuo={inocuo}\n")
    for k, delim in (("conf", "CONF"), ("hook", "HOOK")):
        nuevo = hashlib.sha256(_heredoc(texto, delim).encode()).hexdigest()
        texto, n = re.subn(rf"^sha_{k}=[0-9a-f]{{64}}$", f"sha_{k}={nuevo}", texto, flags=re.M)
        assert n == 1
    s = tmp_path / "apt-guardia-instalar.sh"
    s.write_text(texto, encoding="utf-8")
    sistema = tmp_path / "sistema.conf"
    sistema.write_text(f'Dir::Etc::main "/dev/null";\nDir::Etc::parts "{d["etc"]}";\n', encoding="utf-8")
    for nombre in ("apt-get", "apt-config"):
        romper = 'case "$*" in *"shell P"*) unset APT_CONFIG; exec /usr/bin/apt-config "$@";; esac\n' if (
            rompe_aislamiento and nombre == "apt-config") else ""
        (d["stub"] / nombre).write_text(
            f'#!/bin/sh\n{romper}if [ -z "${{APT_CONFIG:-}}" ]; then APT_CONFIG={sistema}; export APT_CONFIG; fi\n'
            f'exec /usr/bin/{nombre} "$@"\n', encoding="utf-8")
        (d["stub"] / nombre).chmod(0o755)
    d["script"], d["sistema"] = s, sistema
    d["conf"], d["hook"] = d["etc"] / "00-bb-apt-guardia", d["sbin"] / "bb-apt-guardia"
    return d


def _correr(d: dict[str, Path]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(["/bin/bash", str(d["script"])], env={"PATH": f"{d['stub']}:{rr.PATH_FIJO}", "LC_ALL": "C"},
                          capture_output=True, text=True, timeout=300)


def _restos(d: dict[str, Path]) -> list[Path]:
    return sorted([*d["etc"].glob(".bb-apt-guardia.*"), *d["sbin"].glob(".bb-apt-guardia.*"), *d["run"].iterdir()])


def _nada_creado(d: dict[str, Path]) -> bool:
    return not d["conf"].exists() and not d["hook"].exists() and _restos(d) == []


@APT_REAL
def test_instala_valida_con_apt_real_y_es_idempotente(tmp_path: Path):
    d = _guardia(tmp_path)
    r = _correr(d)
    assert r.returncode == 0, r.stdout + r.stderr
    assert stat.S_IMODE(d["conf"].stat().st_mode) == 0o644 and stat.S_IMODE(d["hook"].stat().st_mode) == 0o755
    texto = d["script"].read_text(encoding="utf-8")
    assert d["conf"].read_text(encoding="utf-8") == _heredoc(texto, "CONF")
    assert d["hook"].read_text(encoding="utf-8") == _heredoc(texto, "HOOK")
    assert f"remove {ag.CRITICO}, rc 100" in r.stdout and f"remove {ag.INOCUO}, rc 0" in r.stdout
    assert f"--remove {ag.INOCUO}:" in r.stdout, "el stub de dpkg no recibio la remocion inocua"
    assert "guardia activa y validada" in r.stdout and _restos(d) == []
    antes = {p: p.stat().st_mtime_ns for p in (d["conf"], d["hook"])}
    r2 = _correr(d)
    assert r2.returncode == 0 and "estado:" in r2.stdout and "nuevo" in r2.stdout, r2.stdout + r2.stderr
    assert "creado" not in r2.stdout and {p: p.stat().st_mtime_ns for p in antes} == antes and _restos(d) == []


@APT_REAL
@pytest.mark.parametrize("hook,motivo", [
    ("#!/bin/bash\ncat > /dev/null\nexit 0\n", "no fue abortada"),
    ("#!/bin/bash\ncat > /dev/null\necho 'bb-apt-guardia: esta transaccion quita todo' >&2\nexit 1\n", "remocion inocua"),
])
def test_control_negativo_un_hook_que_no_discrimina_se_desinstala(tmp_path: Path, hook: str, motivo: str):
    d = _guardia(tmp_path, hook=hook)
    r = _correr(d)
    assert r.returncode == 5 and "VALIDACION FALLIDA" in r.stderr and motivo in r.stderr, r.stdout + r.stderr
    assert "borrado" in r.stderr and _nada_creado(d)


@APT_REAL
def test_control_negativo_una_caja_que_no_aisla_no_transacciona_y_desinstala(tmp_path: Path):
    d = _guardia(tmp_path, rompe_aislamiento=True)
    r = _correr(d)
    assert r.returncode == 5 and "no aisla" in r.stderr, r.stdout + r.stderr
    assert "caja: remove" not in r.stdout and _nada_creado(d)


@APT_REAL
def test_control_negativo_ya_instalada_y_validacion_fallida_no_borra_lo_previo(tmp_path: Path):
    d = _guardia(tmp_path)
    assert _correr(d).returncode == 0
    d["sistema"].write_text(f'Dir::Etc::main "/dev/null";\nDir::Etc::parts "{tmp_path / "vacio"}";\n',
                            encoding="utf-8")
    r = _correr(d)
    assert r.returncode == 5 and "no registra el hook" in r.stderr, r.stdout + r.stderr
    assert "borrado" not in r.stderr and d["conf"].exists() and d["hook"].exists()


@pytest.mark.parametrize("caso", ["conf_ajeno", "hook_ajeno", "hook_modo", "suspendida", "conf_symlink",
                                  "conf_symlink_al_contenido_nuevo", "hook_symlink_al_contenido_nuevo", "dir_escribible"])
def test_control_negativo_estado_desconocido_no_escribe_nada(tmp_path: Path, caso: str):
    d = _guardia(tmp_path)
    blanco = tmp_path / "blanco"
    blanco.write_text("intacto\n", encoding="utf-8")
    if caso == "conf_ajeno":
        d["conf"].write_text("// otro\n", encoding="utf-8")
    elif caso == "hook_ajeno":
        d["hook"].write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        d["hook"].chmod(0o755)
    elif caso == "hook_modo":
        d["hook"].write_text(_heredoc(d["script"].read_text(encoding="utf-8"), "HOOK"), encoding="utf-8")
        d["hook"].chmod(0o775)
    elif caso == "suspendida":
        (d["etc"] / "00-bb-apt-guardia.disabled").write_text("x\n", encoding="utf-8")
    elif caso == "conf_symlink":
        d["conf"].symlink_to(blanco)
    elif caso.endswith("_symlink_al_contenido_nuevo"):
        # El symlink apunta a un fichero con el contenido correcto: solo la guarda de symlink lo rechaza.
        k = caso.split("_", 1)[0]
        blanco.write_text(_heredoc(d["script"].read_text(encoding="utf-8"), k.upper()), encoding="utf-8")
        blanco.chmod(0o755)
        d[k].symlink_to(blanco)
    else:
        d["etc"].chmod(0o775)
    previos = {p: p.read_bytes() for p in (*d["etc"].iterdir(), *d["sbin"].iterdir()) if not p.is_symlink()}
    blanco_antes = blanco.read_bytes()
    r = _correr(d)
    assert r.returncode == 3, r.stdout + r.stderr
    assert {p: p.read_bytes() for p in (*d["etc"].iterdir(), *d["sbin"].iterdir()) if not p.is_symlink()} == previos
    assert blanco.read_bytes() == blanco_antes and _restos(d) == []
    assert caso != "hook_ajeno" or not d["conf"].exists()
    assert caso != "conf_ajeno" or not d["hook"].exists()


@pytest.mark.skipif(shutil.which("apt-get") is None, reason="sin apt-get")
def test_control_negativo_sin_paquete_inocuo_instalado_no_escribe_nada(tmp_path: Path):
    d = _guardia(tmp_path, inocuo="bb-paquete-que-no-existe")
    r = _correr(d)
    assert r.returncode == 4 and "no esta instalado" in r.stderr, r.stdout + r.stderr
    assert _nada_creado(d)


# --- la evidencia y el verificador -----------------------------------------------------------

def _captura_instalada() -> dict[str, Any]:
    """Una captura con la forma de `--instalado` cuyos resultados son los que la guardia debe producir."""
    esperado = ag.hashes_esperados()

    def fila(nombre: str, rc: int, stdout: str = "", stderr: str = "", **extra: Any) -> dict[str, Any]:
        return {"nombre": nombre, "argv": extra.pop("argv", ["x"]), "exit_code": rc, "stdout": stdout,
                "stderr": stderr} | ({"dpkg_log": extra["log"]} if "log" in extra else {})
    return {"instalado": True, "conf": ag.CONF_INSTALADO, "hook": ag.HOOK_INSTALADO, "critico": ag.CRITICO,
            "inocuo": ag.INOCUO, "conf_sha256": esperado["conf"], "hook_sha256": esperado["hook"], "commands": [
                fila("config", 0, ag.LINEA_HOOK + "\n"), fila("autoremove_simulado", 0),
                fila("remove_critico", 100, stderr=ag.MENSAJE_BLOQUEO + " ...\n", log="",
                     argv=["apt-get", "<caja>", "-y", "remove", ag.CRITICO]),
                fila("remove_inocuo", 0, log=f"--status-fd 72 --remove {ag.INOCUO}:arm64\n",
                     argv=["apt-get", "<caja>", "-y", "remove", ag.INOCUO])]}


def _evidencia(tmp_path: Path, captura: dict[str, Any] | None) -> Path:
    ev = tmp_path / "ev"
    shutil.copytree(ROOT / "tasks" / "evidence" / "FEATURE-APT-CRITICAL-METAPACKAGE-GUARD", ev)
    (ev / ag.CAPTURA).unlink()
    if captura is not None:
        raw = json.dumps(captura).encode()
        (ev / ag.CAPTURA).write_bytes(raw)
        (ev / "apt-guard-captures.sha256").write_text(hashlib.sha256(raw).hexdigest(), encoding="ascii")
    return ev


def test_verificador_guardia_instalada_quita_su_bloqueo_y_deja_el_de_oem(tmp_path: Path):
    r = ag.verify(_evidencia(tmp_path, _captura_instalada()))
    assert r["status"] == "pass" and r["checks"]["installed_guard"] == "verified", r
    assert r["open_blockers"] == [ag.OEM_BLOCKER] and r["closure"] == "open"
    assert ag.main(["--evidence", str(tmp_path / "ev"), "--cierre"]) == 2


def _mutar(campo: str, valor: Any, fila: str | None = None):
    def f(c: dict[str, Any]) -> None:
        destino = next(x for x in c["commands"] if x["nombre"] == fila) if fila else c
        destino[campo] = valor
    return f


@pytest.mark.parametrize("mutacion,motivo", [
    (_mutar("instalado", False), "pre-deployment"),
    (_mutar("conf", str(ag.CONF_REPO)), "installed paths"),
    (_mutar("hook_sha256", "0" * 64), "sha256"),
    (_mutar("stdout", "", "config"), "does not register"),
    (_mutar("exit_code", 100, "autoremove_simulado"), "autoremove fails"),
    (_mutar("exit_code", 0, "remove_critico"), "not aborted"),
    (_mutar("dpkg_log", f"--remove {ag.CRITICO}:all\n", "remove_critico"), "not aborted"),
    (_mutar("stderr", "E: otra cosa\n", "remove_critico"), "not aborted"),
    (_mutar("critico", ag.INOCUO), "does not remove a listed critical"),
    (_mutar("inocuo", "gdm3"), "names a critical"),
    (_mutar("dpkg_log", "", "remove_inocuo"), "did not reach dpkg"),
    (_mutar("exit_code", 100, "remove_inocuo"), "did not reach dpkg"),
])
def test_control_negativo_verificador_cada_prueba_faltante_mantiene_el_bloqueo(tmp_path: Path, mutacion, motivo: str):
    captura = _captura_instalada()
    mutacion(captura)
    r = ag.verify(_evidencia(tmp_path, captura))
    assert r["status"] == "pass" and r["checks"]["installed_guard"] in ("rejected", "pre_deployment"), r
    assert len(r["open_blockers"]) == 2 and motivo in r["open_blockers"][1], r["open_blockers"]


@pytest.mark.parametrize("dano", ["hash", "sin_fila", "fila_doble", "exit_texto", "sin_dpkg_log", "json"])
def test_control_negativo_evidencia_de_guardia_ilegible_es_could_not_run(tmp_path: Path, dano: str):
    captura = _captura_instalada()
    if dano == "sin_fila":
        captura["commands"].pop()
    elif dano == "fila_doble":
        captura["commands"].append(captura["commands"][0])
    elif dano == "exit_texto":
        captura["commands"][0]["exit_code"] = "0"
    elif dano == "sin_dpkg_log":
        del captura["commands"][2]["dpkg_log"]
    ev = _evidencia(tmp_path, captura)
    if dano == "hash":
        (ev / "apt-guard-captures.sha256").write_text("0" * 64, encoding="ascii")
    elif dano == "json":
        (ev / ag.CAPTURA).write_bytes(b"{")
        (ev / "apt-guard-captures.sha256").write_text(hashlib.sha256(b"{").hexdigest(), encoding="ascii")
    r = ag.verify(ev)
    assert r["status"] == "unknown" and r["could_not_run"] == 1, r


def test_sin_captura_de_guardia_el_bloqueo_dice_que_correr(tmp_path: Path):
    r = ag.verify(_evidencia(tmp_path, None))
    assert r["checks"]["installed_guard"] == "absent" and "--instalado" in r["open_blockers"][1]


def test_la_evidencia_commiteada_incluye_la_guardia_instalada_y_discrimina():
    ev = ROOT / "tasks" / "evidence" / "FEATURE-APT-CRITICAL-METAPACKAGE-GUARD"
    r = ag.verify(ev)
    # Mientras no se reinstale con sudo tras DEBT-APT-GUARDIA-KERNEL-EN-USO-01, la captura previa queda "rejected" por sha_hook.
    assert r["status"] == "pass" and r["checks"]["installed_guard"] in ("verified", "rejected"), r
    cap = json.loads((ev / ag.CAPTURA).read_text(encoding="utf-8"))
    filas = {x["nombre"]: x for x in cap["commands"]}
    # Lo que SI prueba la captura previa: APT real con el hook del repo aborta la critica y deja pasar la inocua.
    assert filas["remove_critico"]["exit_code"] != 0 and ag.MENSAJE_BLOQUEO in filas["remove_critico"]["stderr"]
    assert "--remove" not in filas["remove_critico"]["dpkg_log"]
    assert filas["remove_inocuo"]["exit_code"] == 0 and f"--remove {ag.INOCUO}" in filas["remove_inocuo"]["dpkg_log"]


# --- el verificador sobre evidencia de simulaciones: cada rama de _load/_classify/verify/main ----------

COMMITEADA = ROOT / "tasks" / "evidence" / "FEATURE-APT-CRITICAL-METAPACKAGE-GUARD"


def _evidencia_apt(tmp_path: Path, mutar=None, *, raw: bytes | None = None, sha: str | None = None) -> Path:
    """apt-captures.json (+ .sha256) en un directorio nuevo, partiendo de las simulaciones reales commiteadas."""
    captura = json.loads((COMMITEADA / "apt-captures.json").read_text(encoding="utf-8"))
    if mutar:
        mutar(captura)
    ev = tmp_path / "apt-ev"
    ev.mkdir(parents=True)
    raw = json.dumps(captura).encode() if raw is None else raw
    (ev / "apt-captures.json").write_bytes(raw)
    (ev / "apt-captures.sha256").write_text(sha or hashlib.sha256(raw).hexdigest(), encoding="ascii")
    return ev


def _invertir(c: dict[str, Any]) -> None:
    c["commands"][0]["stdout"], c["commands"][1]["stdout"] = c["commands"][1]["stdout"], c["commands"][0]["stdout"]


def test_control_positivo_las_simulaciones_commiteadas_pasan_sin_mutar(tmp_path: Path):
    r = ag.verify(_evidencia_apt(tmp_path))
    assert r["status"] == "pass" and r["checks"] == {
        "captured_upgrade": "pass", "captured_critical_removal": "block", "installed_guard": "absent"}, r


def test_evidencia_apt_ausente_es_could_not_run(tmp_path: Path):
    vacio = tmp_path / "vacio"
    vacio.mkdir()
    r = ag.verify(vacio)
    assert r["status"] == "unknown" and r["could_not_run"] == 1 and "evidence unreadable" in r["findings"][0], r


@pytest.mark.parametrize("raw,sha,texto", [
    (b"{", None, "evidence unreadable"),                          # JSON roto con hash coherente
    (None, "0" * 64, "hash mismatch"),                            # contenido distinto del sellado
    (b"[]", None, "missing or malformed"),                        # no es un objeto
    (b'{"commands": "x"}', None, "missing or malformed"),         # commands no es lista
])
def test_evidencia_apt_danada_es_could_not_run(tmp_path: Path, raw, sha, texto: str):
    r = ag.verify(_evidencia_apt(tmp_path, raw=raw, sha=sha))
    assert r["status"] == "unknown" and r["could_not_run"] == 1 and texto in r["findings"][0], r


@pytest.mark.parametrize("fila,campo,valor,texto", [
    ("upgrade", "exit_code", "0", "exit/output malformed"),        # exit como texto
    ("remove", "stdout", None, "exit/output malformed"),           # stdout no texto
    ("upgrade", "stderr", 3, "exit/output malformed"),             # stderr no texto
    ("remove", "exit_code", 100, "remove simulation exit=100"),
    ("upgrade", "stderr", "E: algo\n", "upgrade simulation wrote to stderr"),
    ("remove", "stdout", "basura sin resumen\n", "incomplete or unrecognized"),
])
def test_control_negativo_captura_apt_inservible_es_could_not_run_no_pass(tmp_path: Path, fila, campo, valor, texto):
    def mutar(c: dict[str, Any]) -> None:
        next(x for x in c["commands"] if x["name"] == fila)[campo] = valor
    r = ag.verify(_evidencia_apt(tmp_path, mutar))
    assert r["status"] == "unknown" and r["could_not_run"] == 1 and texto in r["findings"][0], r


def test_captura_apt_con_numero_de_filas_o_argv_equivocado_es_could_not_run(tmp_path: Path):
    uno = ag.verify(_evidencia_apt(tmp_path / "a", lambda c: c["commands"].pop()))
    assert uno["status"] == "unknown" and "exactly two" in uno["findings"][0], uno
    no_dict = ag.verify(_evidencia_apt(tmp_path / "b", lambda c: c["commands"].__setitem__(1, "x")))
    assert no_dict["status"] == "unknown" and "exactly two" in no_dict["findings"][0], no_dict

    def argv_otro(c: dict[str, Any]) -> None:
        c["commands"][1]["argv"] = ["apt-get", "-s", "remove", "tree"]
    r = ag.verify(_evidencia_apt(tmp_path / "c", argv_otro))
    assert r["status"] == "unknown" and "exactly one raw" in r["findings"][0], r

    def argv_ausente(c: dict[str, Any]) -> None:
        del c["commands"][1]["argv"]
    assert "exactly one raw" in ag.verify(_evidencia_apt(tmp_path / "d", argv_ausente))["findings"][0]

    def duplicada(c: dict[str, Any]) -> None:
        c["commands"][1] = dict(c["commands"][0])
    assert "exactly one raw" in ag.verify(_evidencia_apt(tmp_path / "e", duplicada))["findings"][0]


def test_instrumento_que_clasifica_al_reves_es_fail(tmp_path: Path):
    """Control negativo del verdicto: el upgrade que quita un critico y el remove que no quita nada dan `fail`."""
    r = ag.verify(_evidencia_apt(tmp_path, _invertir))
    assert r["status"] == "fail" and r["fail"] == 1 and "upgrade=block, remove=pass" in r["findings"][0], r


def test_guardia_con_filas_que_no_son_objetos_es_could_not_run(tmp_path: Path):
    ev = _evidencia(tmp_path / "x", _captura_instalada())
    cap = json.loads((ev / ag.CAPTURA).read_text(encoding="utf-8"))
    cap["commands"][0] = "no soy un objeto"
    raw = json.dumps(cap).encode()
    (ev / ag.CAPTURA).write_bytes(raw)
    (ev / "apt-guard-captures.sha256").write_text(hashlib.sha256(raw).hexdigest(), encoding="ascii")
    r = ag.verify(ev)
    assert r["status"] == "unknown" and "missing or malformed" in r["findings"][0], r
    # control positivo: la misma evidencia sin tocar es verified
    assert ag.verify(_evidencia(tmp_path / "ok", _captura_instalada()))["checks"]["installed_guard"] == "verified"


def test_main_codigos_de_salida_pass_fail_unknown(tmp_path: Path, capsys: pytest.CaptureFixture[str]):
    assert ag.main(["--evidence", str(_evidencia_apt(tmp_path / "p"))]) == 0
    assert ag.main(["--evidence", str(_evidencia_apt(tmp_path / "f", _invertir))]) == 1
    assert ag.main(["--evidence", str(tmp_path / "no-existe")]) == 2
    estados = [json.loads(linea)["status"] for linea in capsys.readouterr().out.splitlines()]
    assert estados == ["pass", "fail", "unknown"]


def test_ejecutado_como_script_sale_con_el_codigo_del_main(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    import runpy
    import sys
    monkeypatch.setattr(sys, "argv", ["verify", "--evidence", str(tmp_path / "no-existe")])
    monkeypatch.delitem(sys.modules, "tools.verify_apt_critical_removals")
    with pytest.raises(SystemExit) as salida:
        runpy.run_module("tools.verify_apt_critical_removals", run_name="__main__")
    assert salida.value.code == 2
