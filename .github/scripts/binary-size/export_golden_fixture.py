import contextlib
import importlib.util
import json
import os
import pathlib
import sys


def main():
    matrix_path = pathlib.Path(sys.argv[1]).resolve()
    out = pathlib.Path(sys.argv[2]).resolve()
    spec = importlib.util.spec_from_file_location("ccusage_matrix", matrix_path)
    matrix = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(matrix)
    out.mkdir(parents=True, exist_ok=True)
    env = {key: str(out / relative) for key, relative in matrix.HOMES.items()}
    for relative in {*matrix.HOMES.values(), "cwd"}:
        (out / relative).mkdir(parents=True, exist_ok=True)
    seeded = set()
    with contextlib.ExitStack() as lifetime:
        for agent in matrix.AGENTS:
            source = matrix.fixture(agent)
            seeded.update(source.get("env", {}))
            matrix.seed(agent, out, env, lifetime, False)
    env.update(
        {
            "TZ": "UTC",
            "NO_COLOR": "1",
            "CCUSAGE_TEST_NOW": "2026-01-02T12:00:00Z",
            "COLUMNS": "200",
            "LOG_LEVEL": "0",
        }
    )
    if os.environ.get("TZDIR"):
        env["TZDIR"] = os.environ["TZDIR"]
    manifest = {
        "cwd": str(out / "cwd"),
        "env": dict(sorted(env.items())),
        "seeded": sorted(seeded),
        "window": {"since": "20251231", "until": "20260101"},
    }
    (out / "golden-env.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )


if __name__ == "__main__":
    main()
