"""Keep the model outside the shared Docker slice without removing its own cap."""

import importlib.util
from pathlib import Path


def test_vllm_uses_dedicated_cgroup_and_memory_limit():
    launcher = Path(__file__).resolve().parents[1] / "adopted/gateway/main.py"
    spec = importlib.util.spec_from_file_location("llmlocal_gateway", launcher)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    config = {
        "image": "example.invalid/engine:fixed",
        "model_path": "/models/example",
        "served_model_name": "llmlocal",
        "host": "localhost",
        "port": 8000,
        "gpu_memory_utilization": 0.5,
        "max_model_len": 2048,
        "container_memory_gb": 32,
        "container_memory_swap_gb": 36,
    }

    args = module.build_vllm_args(config)

    assert args[args.index("--cgroup-parent") + 1] == "bbllmlocal.slice"
    assert args[args.index("--memory") + 1] == "32g"
    assert args[args.index("--memory-swap") + 1] == "36g"
