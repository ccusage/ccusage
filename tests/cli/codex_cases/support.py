"""Shared helpers for the Codex CLI and statusline MCP tests."""

import difflib
import json
import math
import os
import re
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIXTURES = HERE / "fixtures"
SNAPSHOTS = HERE / "snapshots"
DEFAULT_TEST_NOW = "2026-11-19T18:00:00Z"
HERMETIC_DIRS = ("cwd", "home", "xdg-config", "xdg-data", "xdg-cache", "tmp")


def binary():
    return Path(os.environ["CCUSAGE_BIN"]).resolve()


def compact_json(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True)


def snapshot(name):
    path = SNAPSHOTS / f"codex_cli__{name}.snap"
    body = path.read_text(encoding="utf-8").split("\n---\n", 1)[1]
    return body[:-1] if body.endswith("\n") else body


def assert_snapshot_equal(testcase, name, value):
    expected = snapshot(name)
    if value.rstrip() == expected.rstrip():
        return
    diff = "\n".join(
        difflib.unified_diff(
            expected.rstrip().splitlines(),
            value.rstrip().splitlines(),
            "expected",
            "actual",
            lineterm="",
        )
    )
    testcase.fail(f"Snapshot {name} does not match:\n{diff}")


def _json_number(value):
    return type(value) in (int, float)


def _json_diff(expected, actual, path=""):
    if _json_number(expected) and _json_number(actual):
        if expected == actual:
            return None
        leaf = path.rsplit(".", 1)[-1]
        if re.search("(?i)cost|usd", leaf) and math.isclose(
            expected, actual, rel_tol=1e-12, abs_tol=1e-10
        ):
            return None
        return f"{path} {expected!r} != {actual!r}"
    if isinstance(expected, dict) and isinstance(actual, dict):
        if set(expected) != set(actual):
            return (
                f"{path} missing={sorted(set(expected) - set(actual))} "
                f"extra={sorted(set(actual) - set(expected))}"
            )
        for key in expected:
            error = _json_diff(expected[key], actual[key], f"{path}.{key}")
            if error:
                return error
        return None
    if isinstance(expected, list) and isinstance(actual, list):
        if len(expected) != len(actual):
            return f"{path} length {len(expected)} != {len(actual)}"
        for index, (left, right) in enumerate(zip(expected, actual)):
            error = _json_diff(left, right, f"{path}[{index}]")
            if error:
                return error
        return None
    if type(expected) is not type(actual) or expected != actual:
        return f"{path} {expected!r} != {actual!r}"
    return None


def assert_json_snapshot(testcase, name, actual_text):
    expected_text = snapshot(name)
    if actual_text.rstrip() == expected_text.rstrip():
        return
    try:
        expected = json.loads(expected_text)
        actual = json.loads(actual_text)
    except ValueError:
        assert_snapshot_equal(testcase, name, actual_text)
        return
    error = _json_diff(expected, actual)
    if error is None:
        return
    diff = "\n".join(
        difflib.unified_diff(
            expected_text.rstrip().splitlines(),
            actual_text.rstrip().splitlines(),
            "expected",
            "actual",
            lineterm="",
        )
    )
    testcase.fail(f"Snapshot {name} does not match ({error}):\n{diff}")


def assert_cost_close(testcase, actual, expected, message=None):
    if _json_number(actual) and math.isclose(
        actual, expected, rel_tol=1e-12, abs_tol=1e-10
    ):
        return
    detail = f"expected {expected!r}, got {actual!r}"
    testcase.fail(f"{message}: {detail}" if message else detail)


def fixture_text(name):
    return (FIXTURES / name).read_text(encoding="utf-8")


def fixture_bytes(name):
    return (FIXTURES / name).read_bytes()


class Fixture:
    def __init__(self):
        self._temp = tempfile.TemporaryDirectory(prefix="ccusage-codex-")
        self.root = Path(self._temp.name).resolve()
        for name in HERMETIC_DIRS:
            self.create_dir_all(name)

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.cleanup()

    def cleanup(self):
        self._temp.cleanup()

    def path(self, relative):
        return self.root / relative

    def create_dir_all(self, relative):
        path = self.root / relative
        path.mkdir(parents=True, exist_ok=True)
        return path

    def write_file(self, relative, contents):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(contents, bytes):
            path.write_bytes(contents)
        else:
            path.write_text(contents, encoding="utf-8")
        return path


def tool_directories(tools):
    suffix = ".exe" if os.name == "nt" else ""
    search_path = os.environ.get("PATH", "")
    directories = []
    for tool in tools:
        executable = f"{tool}{suffix}"
        found = None
        for entry in search_path.split(os.pathsep):
            if not entry:
                continue
            directory = Path(entry)
            if directory.is_absolute() and (directory / executable).is_file():
                found = str(directory)
                break
        if found is None:
            raise AssertionError(f"required external test tool {tool} is missing from PATH")
        directories.append(found)
    return directories


def hermetic_env(fixture, extra=None, tools=()):
    env = {
        "HOME": str(fixture.path("home")),
        "USERPROFILE": str(fixture.path("home")),
        "XDG_CONFIG_HOME": str(fixture.path("xdg-config")),
        "XDG_DATA_HOME": str(fixture.path("xdg-data")),
        "XDG_CACHE_HOME": str(fixture.path("xdg-cache")),
        "TMPDIR": str(fixture.path("tmp")),
        "TZ": "UTC",
        "NO_COLOR": "1",
        "CCUSAGE_TELEMETRY_DISABLED": "1",
        "DO_NOT_TRACK": "1",
        "CCUSAGE_TEST_NOW": DEFAULT_TEST_NOW,
    }
    if "TZDIR" in os.environ:
        env["TZDIR"] = os.environ["TZDIR"]
    if tools:
        env["PATH"] = os.pathsep.join(tool_directories(tools))
    if extra:
        env.update({key: str(value) for key, value in extra.items()})
    return env


def _run(fixture, argv, env, input_bytes=None, timeout=30):
    options = {
        "cwd": str(fixture.path("cwd")),
        "env": env,
        "capture_output": True,
        "timeout": timeout,
    }
    if input_bytes is None:
        options["stdin"] = subprocess.DEVNULL
    else:
        options["input"] = input_bytes
    return subprocess.run([str(binary()), *argv], **options)


def codex_command(fixture, args, env_extra=None, tools=()):
    extra = {
        "CODEX_HOME": str(fixture.path("codex")),
        "LOG_LEVEL": "0",
        "COLUMNS": "240",
    }
    if env_extra:
        extra.update(env_extra)
    env = hermetic_env(fixture, extra, tools=tools)
    return ["--offline", "--no-color", "--timezone", "UTC", *args], env


def run_cli_output(fixture, args, env_extra=None, tools=()):
    argv, env = codex_command(fixture, args, env_extra=env_extra, tools=tools)
    return _run(fixture, argv, env)


def run_cli(fixture, args, env_extra=None, tools=()):
    output = run_cli_output(fixture, args, env_extra=env_extra, tools=tools)
    stderr = output.stderr.decode("utf-8", errors="replace")
    if output.returncode != 0:
        raise AssertionError(f"ccusage CLI failed: {stderr}")
    return output.stdout.decode("utf-8")


def run_hermetic(fixture, args, env_extra=None, tools=(), input_bytes=None):
    """Run a bare hermetic command, adding --offline when the caller omits it."""
    if "--offline" not in args:
        args = ["--offline", *args]
    return _run(
        fixture,
        list(args),
        hermetic_env(fixture, env_extra, tools=tools),
        input_bytes=input_bytes,
    )
