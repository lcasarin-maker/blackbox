from tools import atom_gpu_telemetry as telemetry


def test_load_state_hysteresis():
    state = {}
    def read(temp):
        return telemetry._estado_termico(state, [{'zona': 'thermal_zone0', 'temp_c': temp}])['estado']
    assert read(88) == 'normal'
    assert read(90) == 'sostenida'
    assert read(80) == 'sostenida'
    assert read(79.9) == 'normal'
