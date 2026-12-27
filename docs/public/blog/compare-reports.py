"""Compare Linux ccusage binaries against the project's generated fixtures.

Requires Linux and Python 3.11 or later.
Run as python3 compare-reports.py FIXTURES RELEASE CURRENT > report-runs.csv
Both binary paths should be absolute. Only use generated, disposable fixtures.
"""
import csv
import hashlib
import itertools
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

SCRIPT = Path(__file__).resolve()


def measure(binary, command, env, work, control_path):
    # NOTE(2026-12-27): Decoding a large report here inflated the next child's peak RSS on Linux. Parse in a separate process.
    with tempfile.TemporaryFile(dir=work) as output:
        actions = [(os.POSIX_SPAWN_DUP2, output.fileno(), 1)]
        argv = [str(binary), *command.split(), "--offline", "--json"]
        control = os.posix_spawn(control_path, ["true"], env)
        _, status, floor = os.wait4(control, 0)
        if status:
            raise RuntimeError("RSS control failed")
        start = time.monotonic_ns()
        pid = os.posix_spawn(str(binary), argv, env, file_actions=actions)
        _, status, usage = os.wait4(pid, 0)
        elapsed = time.monotonic_ns() - start
        if status:
            raise RuntimeError(f"{command} exited with wait status {status}")
        if usage.ru_maxrss <= floor.ru_maxrss:
            raise ValueError(f"{command} peak RSS is below the measurement floor")
        output.seek(0)
        digest = hashlib.file_digest(output, "sha256").hexdigest()
        output.seek(0)
        count = int(subprocess.check_output(
            [sys.executable, "-I", str(SCRIPT), "--count"], stdin=output,
        ))
    if count <= 0:
        raise ValueError(f"{command} found no tokens")
    return {
        "wallMs": elapsed / 1e6,
        "cpuMs": (usage.ru_utime + usage.ru_stime) * 1000,
        "rssKiB": usage.ru_maxrss,
        "tokens": count,
        "outputSha256": digest,
    }


def count_tokens():
    doc = json.load(sys.stdin.buffer)
    if "blocks" in doc:
        return sum(row["totalTokens"] for row in doc["blocks"])
    return doc["totals"]["totalTokens"]


def compare(fixtures, release, current, work):
    control_path = shutil.which("true")
    if not control_path:
        raise SystemExit("The RSS control needs the true executable on PATH")
    copy = work / "control"
    shutil.copy2(current, copy)
    binaries = {"release": release, "current": current, "copy": copy}
    hashes = {}
    for name, path in binaries.items():
        with path.open("rb") as handle:
            hashes[name] = hashlib.file_digest(handle, "sha256").hexdigest()
    if hashes["current"] != hashes["copy"]:
        raise ValueError("Control does not match the current build")

    roots = {"CLAUDE_CONFIG_DIR": "large", "CODEX_HOME": "large-codex",
             "GROK_HOME": "large-grok", "OPENCODE_DATA_DIR": "opencode"}
    inputs = {k: str((fixtures / sub).resolve(strict=True)) for k, sub in roots.items()}
    commands = ["claude daily", "claude weekly", "claude monthly", "claude session",
                "claude blocks", "codex daily", "codex session", "daily",
                "opencode daily", "opencode session"]
    order = list(itertools.permutations(binaries))
    results = {}
    for command in commands:
        print(command, file=sys.stderr, flush=True)
        samples = []
        envs = {}
        for variant in binaries:
            home = Path(tempfile.mkdtemp(dir=work))
            envs[variant] = {
                **inputs, "HOME": str(home), "XDG_CACHE_HOME": str(home / "cache"),
                "XDG_CONFIG_HOME": str(home / "config"), "XDG_DATA_HOME": str(home / "data"),
                "TMPDIR": str(home), "PATH": "/usr/bin:/bin", "COLUMNS": "200",
                "LANG": "C.UTF-8", "TZ": "UTC", "NO_COLOR": "1", "LOG_LEVEL": "0",
                "CCUSAGE_TELEMETRY_DISABLED": "1", "DO_NOT_TRACK": "1",
            }
        for i in range(-2, 12):
            for variant in order[i % len(order)]:
                row = measure(binaries[variant], command, envs[variant], work, control_path)
                if i >= 0:
                    samples.append({"round": i, "build": variant, **row})
        results[command] = samples
    return {"binaries": hashes, "reports": results}


def write_results(result):
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(("command", "round", "build", "wallMs", "cpuMs", "rssKiB",
                     "tokens", "outputSha256"))
    for build, digest in result["binaries"].items():
        print(build, digest, file=sys.stderr)
    for command, samples in result["reports"].items():
        if len({row["outputSha256"] for row in samples}) != 1:
            raise ValueError(f"{command} returned different reports")
        for row in samples:
            writer.writerow((command, row["round"], row["build"],
                             f'{row["wallMs"]:.6f}', f'{row["cpuMs"]:.3f}',
                             row["rssKiB"], row["tokens"], row["outputSha256"]))


if __name__ == "__main__":
    if sys.argv[1:] == ["--count"]:
        print(count_tokens())
        sys.exit(0)
    if len(sys.argv) != 4:
        raise SystemExit("Usage: python3 compare-reports.py FIXTURES RELEASE CURRENT")
    if not sys.platform.startswith("linux"):
        raise SystemExit("This script records Linux wait4 peak RSS in KiB")
    fixtures, release, current = (Path(p).resolve(strict=True) for p in sys.argv[1:])
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        os.chdir(work)
        result = compare(fixtures, release, current, work)
        write_results(result)
