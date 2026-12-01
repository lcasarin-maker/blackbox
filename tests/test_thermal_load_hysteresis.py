from tools import atom_gpu_telemetry as telemetry


def test_load_state_hysteresis():
    state = {}
    def read(temp):
        return telemetry._estado_termico(state, [{'zona': 'thermal_zone0', 'temp_c': temp}])['estado']
    assert read(88) == 'normal'
    assert read(90) == 'sostenida'
    assert read(80) == 'sostenida'
    assert read(79.9) == 'normal'


def test_current_hot_zones_and_hysteresis_are_distinct():
    state = {}
    hot = telemetry._estado_termico(state, [
        {"zona": "thermal_zone1", "temp_c": 90},
        {"zona": "thermal_zone0", "temp_c": 89},
        {"zona": "thermal_zone2", "temp_c": 88},
    ])
    assert hot["estado"] == "sostenida"
    assert hot["zonas_en_sostenida"] == ["thermal_zone0", "thermal_zone1"]
    cooling = telemetry._estado_termico(state, [{"zona": "thermal_zone0", "temp_c": 80}])
    assert cooling["estado"] == "sostenida"
    assert cooling["zonas_en_sostenida"] == []
