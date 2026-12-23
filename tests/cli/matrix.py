"""Run the published CLI contract with an isolated synthetic history per case."""

import argparse
import base64
import contextlib
import difflib
import functools
import json
import os
import sqlite3
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
AGENTS = (
    "claude", "codex", "opencode", "amp", "droid", "codebuff", "hermes", "pi",
    "goose", "openclaw", "kilo", "copilot", "gemini", "antigravity", "kimi",
    "qwen", "grok", "zcode", "cline", "dsh",
)
SHARED = {
    "json": ["--json"],
    "table": [],
    "table_breakdown": ["--breakdown"],
    "json_window": ["--json", "--since", "20251231", "--until", "20260101"],
    "json_mode_calculate": ["--json", "--mode", "calculate"],
    "json_mode_display": ["--json", "--mode", "display"],
    "json_tz_tokyo": ["--json", "--timezone", "Asia/Tokyo"],
    "unsupported": ["--json"],
}
HOMES = {
    "HOME": "home", "USERPROFILE": "home", "XDG_CONFIG_HOME": "xdg-config",
    "XDG_DATA_HOME": "xdg-data", "XDG_CACHE_HOME": "xdg-cache", "TMPDIR": "tmp",
}


@functools.lru_cache(maxsize=None)
def fixture(name):
    return json.loads((HERE / "fixtures" / f"{name}.json").read_text(encoding="utf-8"))


def inside(root, relative):
    path = root / relative
    if not path.resolve().is_relative_to(root):
        raise ValueError(f"Invalid fixture path {relative}")
    return path


def seed(name, root, env, lifetime, unified):
    spec = fixture(name)
    for key, value in spec["env"].items():
        env[key] = ",".join(filter(None, [env.get(key), value.replace("[ROOT]", str(root))]))
    for directory in spec["dirs"]:
        inside(root, directory).mkdir(parents=True, exist_ok=True)
    for relative, record in spec["files"].items():
        if unified and relative.startswith("cwd/"):
            continue
        path = inside(root, relative)
        path.parent.mkdir(exist_ok=True, parents=True)
        if "sql" in record:
            db = sqlite3.connect(path)
            if record.get("wal"):
                lifetime.callback(db.close)
                db.execute("PRAGMA journal_mode = WAL")
                db.execute("PRAGMA wal_autocheckpoint = 0")
            with db:
                for statement in record["sql"]:
                    db.execute(statement.replace("[ROOT]", str(root)))
            if not record.get("wal"):
                db.close()
        elif "base64" in record:
            path.write_bytes(base64.b64decode(record["base64"], validate=True))
        else:
            content = record["text"] if "text" in record else "\n".join(record["lines"])
            path.write_bytes(content.replace("[ROOT]", str(root)).encode())
        if "mtime" in record:
            os.utime(path, (record["mtime"], record["mtime"]))


def invocation(name, root, lifetime):
    agent, report, variant = name.split("__")
    extra = VARIANTS.get(name, {})
    env = {k: str(root / v) for k, v in HOMES.items()}
    for directory in {*HOMES.values(), "cwd"}:
        (root / directory).mkdir()
    width = 120 if variant == "table_breakdown" else 200
    env.update(
        CCUSAGE_TEST_NOW="2026-01-02T12:00:00Z", COLUMNS=str(extra.get("columns", width)),
        TZ="UTC", NO_COLOR="1", LOG_LEVEL=str(extra.get("log_level", 0)),
        DO_NOT_TRACK="1", CCUSAGE_TELEMETRY_DISABLED="1",
    )
    if "TZDIR" in os.environ:
        env["TZDIR"] = os.environ["TZDIR"]
    sources = AGENTS if agent == "all" else [extra.get("fixture", agent)]
    for source in sources:
        seed(source, root, env, lifetime, agent == "all")
    for key, value in extra.get("env", {}).items():
        env[key] = value.replace("[ROOT]", str(root))
    args = extra.get("args")
    if args is None:
        prefix = [] if agent == "all" else [agent]
        args = [*prefix, report, "--offline", *SHARED[variant]]
    args = [arg.replace("[ROOT]", str(root)) for arg in args]
    stdin = extra.get("stdin", "").replace("[ROOT]", str(root))
    return args, dict(cwd=root / "cwd", env=env, input=stdin.encode())


VARIANTS = json.loads((HERE / "variants.json").read_text(encoding="utf-8"))


def run(binary, snapshot, out):
    name = snapshot.stem.removeprefix("golden__")
    expected = snapshot.read_text(encoding="utf-8").split("\n---\n", 1)[1].rstrip()
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as lifetime:
        root = Path(tmp).resolve()
        args, options = invocation(name, root, lifetime)
        actual = subprocess.run([binary, *args], **options, capture_output=True, timeout=30)
        stdout, stderr = (s.decode(errors="replace").replace(str(root), "[ROOT]") for s in (actual.stdout, actual.stderr))
        got = f"exit: {actual.returncode}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}".rstrip()
    if got == expected:
        return None
    if out:
        (out / (name + ".out")).write_text(got + "\n", encoding="utf-8")
    diff = difflib.unified_diff(expected.splitlines(), got.splitlines(), "expected", name, n=2, lineterm="")
    return "\n".join(diff)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--case", default="")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
    paths = sorted((HERE / "snapshots").glob("golden__*.snap"))
    if len(paths) < 736:
        raise ValueError("Missing golden snapshots")
    paths = [s for s in paths if args.case in s.stem]
    if not paths:
        parser.error("No matching test cases")
    failures = 0
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for delta in pool.map(lambda s: run(binary, s, args.out), paths):
            if delta:
                failures += 1
                print(delta)
    print(f"{len(paths) - failures}/{len(paths)} CLI snapshots match")
    return int(failures > 0)


if __name__ == "__main__":
    raise SystemExit(main())
