"""Hermetic subprocess and snapshot support for the Claude CLI fixtures."""

import difflib
import json
import os
import subprocess
import tempfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
SNAPSHOT_DIR = HERE / "snapshots"
USE_FIXTURE_ROOT = object()

try:
    BINARY = Path(os.environ["CCUSAGE_BIN"]).resolve()
except KeyError as exc:
    raise RuntimeError("CCUSAGE_BIN must point at the ccusage binary") from exc
if not BINARY.is_file():
    raise RuntimeError(f"CCUSAGE_BIN is not a file: {BINARY}")


class Fixture:
    """A temporary synthetic Claude config root detached from host state."""

    def __init__(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="ccusage-claude-")
        self.root = Path(self._tmp.name).resolve()

    def close(self):
        self._tmp.cleanup()

    def path(self, relative):
        return self.root / relative

    def write_file(self, relative, contents):
        target = self.path(relative)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(contents, encoding="utf-8")
        return target

    def create_dir_all(self, relative):
        target = self.path(relative)
        target.mkdir(parents=True, exist_ok=True)
        return target


class Instant:
    """A millisecond-precision UTC instant used by fixture timestamps."""

    def __init__(self, millis):
        self._millis = int(millis)

    @classmethod
    def parse(cls, timestamp):
        parsed = datetime.fromisoformat(timestamp.replace("Z", "+00:00"))
        parsed = parsed.astimezone(timezone.utc)
        epoch = datetime(1970, 1, 1, tzinfo=timezone.utc)
        delta = parsed - epoch
        millis = delta.days * 86_400_000 + delta.seconds * 1000 + delta.microseconds // 1000
        return cls(millis)

    def millis(self):
        return self._millis

    def plus(self, seconds):
        return Instant(self._millis + int(seconds) * 1000)

    def minus(self, seconds):
        return Instant(self._millis - int(seconds) * 1000)

    def rfc3339_millis(self):
        epoch = datetime(1970, 1, 1, tzinfo=timezone.utc)
        moment = epoch + timedelta(milliseconds=self._millis)
        return f"{moment.strftime('%Y-%m-%dT%H:%M:%S')}.{self._millis % 1000:03d}Z"


def instant(timestamp):
    return Instant.parse(timestamp)


def set_modified(path, modified):
    nanoseconds = modified.millis() * 1_000_000
    os.utime(path, ns=(nanoseconds, nanoseconds))


def _base_environment(fixture, claude_config_dir, overrides, remove_env):
    root = fixture.root
    for directory in ("home", "xdg-config", "xdg-data", "xdg-cache", "tmp", "cwd"):
        (root / directory).mkdir(parents=True, exist_ok=True)
    env = {
        "HOME": str(root / "home"),
        "USERPROFILE": str(root / "home"),
        "XDG_CONFIG_HOME": str(root / "xdg-config"),
        "XDG_DATA_HOME": str(root / "xdg-data"),
        "XDG_CACHE_HOME": str(root / "xdg-cache"),
        "TMPDIR": str(root / "tmp"),
        "TZ": "UTC",
        "NO_COLOR": "1",
        "CCUSAGE_TELEMETRY_DISABLED": "1",
        "DO_NOT_TRACK": "1",
    }
    if "TZDIR" in os.environ:
        env["TZDIR"] = os.environ["TZDIR"]
    if claude_config_dir is USE_FIXTURE_ROOT:
        env["CLAUDE_CONFIG_DIR"] = str(root)
    elif claude_config_dir is not None:
        env["CLAUDE_CONFIG_DIR"] = str(claude_config_dir)
    if overrides:
        for key, value in overrides.items():
            env[key] = str(value)
    for key in remove_env:
        env.pop(key, None)
    return env


def run_command(
    fixture,
    args,
    stdin=None,
    env=None,
    remove_env=(),
    claude_config_dir=USE_FIXTURE_ROOT,
    check=True,
):
    child_env = _base_environment(fixture, claude_config_dir, env, remove_env)
    data = b"" if stdin is None else stdin.encode("utf-8")
    completed = subprocess.run(
        [str(BINARY), *args],
        cwd=str(fixture.root / "cwd"),
        env=child_env,
        input=data,
        capture_output=True,
        timeout=30,
    )
    if check and completed.returncode != 0:
        stderr = completed.stderr.decode("utf-8", errors="replace")
        raise AssertionError(
            f"ccusage {args!r} failed with {completed.returncode}: {stderr}"
        )
    return completed


def run_output(fixture, args, stdin=None, env=None, remove_env=(), claude_config_dir=USE_FIXTURE_ROOT):
    return run_command(
        fixture,
        args,
        stdin=stdin,
        env=env,
        remove_env=remove_env,
        claude_config_dir=claude_config_dir,
    )


def run_stdout(fixture, args, stdin=None, env=None, remove_env=(), claude_config_dir=USE_FIXTURE_ROOT):
    output = run_output(
        fixture,
        args,
        stdin=stdin,
        env=env,
        remove_env=remove_env,
        claude_config_dir=claude_config_dir,
    )
    return output.stdout.decode("utf-8")


def load_snapshot(name):
    path = SNAPSHOT_DIR / f"claude_cli__{name}.snap"
    raw = path.read_text(encoding="utf-8")
    parts = raw.split("---\n", 2)
    if len(parts) != 3 or parts[0] != "":
        raise AssertionError(f"Malformed snapshot file {path}")
    return parts[2]


def assert_snapshot(testcase, name, actual):
    expected = load_snapshot(name).rstrip().replace("\r\n", "\n")
    observed = actual.rstrip().replace("\r\n", "\n")
    if expected == observed:
        return
    delta = "\n".join(
        difflib.unified_diff(
            expected.splitlines(),
            observed.splitlines(),
            f"expected {name}",
            "actual",
            lineterm="",
        )
    )
    testcase.fail(f"snapshot {name} differs:\n{delta}")


def json_pointer(value, pointer):
    for token in pointer.lstrip("/").split("/"):
        token = token.replace("~1", "/").replace("~0", "~")
        if isinstance(value, list):
            value = value[int(token)]
        else:
            value = value[token]
    return value


def json_dumps(value):
    return json.dumps(value, separators=(",", ":"))
