from tools import atom_gpu_telemetry as telemetry


def stat(pid, comm, ticks, start, rss):
    fields = ['S'] + ['0'] * 21
    fields[11] = str(ticks)
    fields[12] = '0'
    fields[19] = str(start)
    fields[21] = str(rss)
    return f'{pid} ({comm}) ' + ' '.join(fields)


def test_cpu_interval_and_pid_reuse(tmp_path):
    p = tmp_path / '42'
    p.mkdir()
    (p / 'stat').write_text(stat(42, 'worker name', 100, 50, 4))
    (p / 'cgroup').write_text('0::/user.slice\n')
    first = telemetry.read_process_cpu(tmp_path)
    (p / 'stat').write_text(stat(42, 'worker name', 300, 50, 4))
    second = telemetry.read_process_cpu(tmp_path)
    top = telemetry.top_process_cpu(first, second, 2.0, 100, 4096)
    assert top == [{'pid': 42, 'comm': 'worker name', 'cpu_pct': 100.0, 'rss_bytes': 16384, 'cgroup': '/user.slice'}]
    (p / 'stat').write_text(stat(42, 'new', 500, 51, 4))
    assert telemetry.top_process_cpu(second, telemetry.read_process_cpu(tmp_path), 2.0, 100, 4096) == []


def test_top_ten_is_bounded_and_sorted():
    before = {pid: (1, 0, 'worker', 1, '/') for pid in range(12)}
    after = {pid: (1, pid * 100, 'worker', 1, '/') for pid in range(12)}
    result = telemetry.top_process_cpu(before, after, 1, 100, 4096)
    assert [entry['pid'] for entry in result] == list(range(11, 1, -1))
