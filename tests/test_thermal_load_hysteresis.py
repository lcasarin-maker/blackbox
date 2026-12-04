from tools import atom_gpu_telemetry as telemetry


ZONE = "thermal_zone0"
ZONES = {ZONE: {"umbral_c": 94.8, "trip_c": 104.8}}


def _read(state, temp):
    zones = [{"zona": ZONE, "type": "acpitz", "temp_c": temp}]
    telemetry._alarmas_sostenidas(zones, ZONES, state)
    return telemetry._estado_termico(state, zones)


def test_single_hot_read_does_not_enter_sustained_state():
    result = _read({}, 90)
    assert result["estado"] == "normal"


def test_load_state_hysteresis():
    state = {}
    assert _read(state, 88)["estado"] == "normal"
    assert state["load_hot"] is False
    first_hot = _read(state, 90)
    assert first_hot["estado"] == "normal"
    assert first_hot["admite_carga"] is True
    assert first_hot["zonas_en_sostenida"] == [ZONE]

    for _ in range(telemetry.SOSTENIDA_MUESTRAS - 1):
        sustained = _read(state, 90)
    assert sustained["estado"] == "sostenida"
    assert sustained["admite_carga"] is False

    _read(state, 80)
    assert state["load_hot"] is True

    cooling = _read(state, 85)
    assert cooling["estado"] == "sostenida"
    assert cooling["zonas_en_sostenida"] == []
    assert state["load_hot"] is True

    _read(state, 79.9)
    assert state["load_hot"] is False


def test_current_hot_zones_and_hysteresis_are_distinct():
    state = {}
    zones = [
        {"zona": "thermal_zone1", "type": "acpitz", "temp_c": 90},
        {"zona": "thermal_zone0", "type": "acpitz", "temp_c": 89},
        {"zona": "thermal_zone2", "type": "acpitz", "temp_c": 88},
    ]
    thresholds = {z["zona"]: {"umbral_c": 94.8, "trip_c": 104.8} for z in zones}
    for _ in range(telemetry.SOSTENIDA_MUESTRAS):
        telemetry._alarmas_sostenidas(zones, thresholds, state)
    hot = telemetry._estado_termico(state, zones)
    assert hot["estado"] == "sostenida"
    assert hot["zonas_en_sostenida"] == ["thermal_zone0", "thermal_zone1"]
    cooling_zones = [{"zona": "thermal_zone0", "type": "acpitz", "temp_c": 85}]
    telemetry._alarmas_sostenidas(cooling_zones, thresholds, state)
    cooling = telemetry._estado_termico(state, cooling_zones)
    assert cooling["estado"] == "sostenida"
    assert cooling["zonas_en_sostenida"] == []
