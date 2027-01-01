#!/usr/bin/python3
import os
from pathlib import Path
import subprocess
import tempfile

SCRIPT = Path(__file__).with_name('activation.sh').resolve()
UNITS = ('bb-huella', 'bb-reloj-arranque', 'bb-estado-externo', 'bb-monitor-distros')
WRAPPER = '''#!/usr/bin/python3
import os, pathlib, subprocess, sys
name = pathlib.Path(sys.argv[0]).name
counter = pathlib.Path(os.environ['COUNT_FILE'])
n = int(counter.read_text()) + 1 if counter.exists() else 1
counter.write_text(str(n))
if n == int(os.environ.get('FAIL_AT', '0')):
    sys.exit(9)
if name == 'systemctl':
    home = pathlib.Path(os.environ['HOME'])
    if os.environ['ACTION'] == 'rollback':
        assert (home / '.local/bin/bb-ops').read_text() == 'new binary'
        for unit in ('bb-huella', 'bb-reloj-arranque', 'bb-estado-externo', 'bb-monitor-distros'):
            assert (home / '.config/systemd/user' / (unit + '.service')).read_text() == 'old unit'
    sys.exit(0)
if name == 'python3':
    out = pathlib.Path('target/release/bb-ops')
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(pathlib.Path(__file__).read_text())
    out.chmod(0o755)
    sys.exit(0)
if name == 'bb-ops':
    sys.exit(0)
sys.exit(subprocess.call(['/usr/bin/' + name, *sys.argv[1:]]))
'''


def fixture(root):
    root.mkdir(parents=True)
    home = root / 'home'
    oldbin = home / '.local/bin/bb-ops'
    oldbin.parent.mkdir(parents=True)
    oldbin.write_text('old binary')
    unit_dir = home / '.config/systemd/user'
    unit_dir.mkdir(parents=True)
    share = home / '.local/share/blackbox'
    share.mkdir(parents=True)
    source = root / 'repo/systemd'
    source.mkdir(parents=True)
    for unit in UNITS:
        (unit_dir / (unit + '.service')).write_text('old unit')
        (source / (unit + '.service')).write_text('new unit')
    fake = root / 'fake'
    fake.mkdir()
    for cmd in ('cp', 'cmp', 'install', 'systemctl', 'python3', 'rm', 'mktemp'):
        p = fake / cmd
        p.write_text(WRAPPER)
        p.chmod(0o755)
    env = dict(os.environ, HOME=str(home), BLACKBOX_DATA=str(root / 'data'), PATH=f'{fake}:/usr/bin:/bin', COUNT_FILE=str(root / 'count'))
    return home, root / 'repo', env


def run(root, action, fail=0):
    home, repo, env = fixture(root)
    backup = root / 'backup'
    if action == 'rollback':
        backup.mkdir()
        (backup / 'bb-ops').write_text('old binary')
        (home / '.local/bin/bb-ops').write_text('new binary')
        for unit in UNITS:
            (backup / (unit + '.service')).write_text('old unit')
            (home / '.config/systemd/user' / (unit + '.service')).write_text('new unit')
    env['FAIL_AT'] = str(fail)
    env['ACTION'] = action
    result = subprocess.run([str(SCRIPT), action, *([str(backup)] if action == 'rollback' else [])], cwd=repo, env=env, capture_output=True, text=True)
    count = int((root / 'count').read_text())
    return home, result, count


with tempfile.TemporaryDirectory(prefix='activation-test-') as tmp:
    root = Path(tmp)
    for action in ('activate', 'rollback'):
        home, result, count = run(root / (action + '-ok'), action)
        assert result.returncode == 0, result.stderr
        assert ('activado' if action == 'activate' else 'restaurado') in result.stdout
        for fail in range(1, count + 1):
            home, result, reached = run(root / f'{action}-{fail}', action, fail)
            assert result.returncode != 0, (action, fail, reached)
            assert 'activado' not in result.stdout and 'restaurado' not in result.stdout
            if action == 'rollback' and fail <= 9:
                assert (home / '.local/bin/bb-ops').read_text() == 'new binary'
        print(f'{action}: success and {count} injected failures passed')
