"""Compare ccusage binaries against the project's generated fixtures.

Requires Linux or macOS and Python 3.11 or later.
The six-source run on Linux also needs GNU time on PATH.
Run as python3 compare-reports.py [--six-sources] [--cpus N] FIXTURES RELEASE CURRENT > report-runs.csv
Use --six-sources for the 20.1.6 comparison with Antigravity and dsh.
Both binary paths should be absolute. Only use generated, disposable fixtures.
"""
import argparse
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


def cpu_masks(counts):
    if not sys.platform.startswith("linux"):
        raise SystemExit("--cpus requires Linux")
    allowed = sorted(os.sched_getaffinity(0))
    if len(set(counts)) != len(counts) or any(n < 1 or n > len(allowed) for n in counts):
        raise SystemExit(f"Choose distinct CPU counts between 1 and {len(allowed)}")
    return [set(allowed[:n]) for n in counts]


def pin_cpus(mask):
    os.sched_setaffinity(0, mask)
    if os.sched_getaffinity(0) != mask:
        raise SystemExit(f"Could not select the requested {len(mask)} CPUs")


# NOTE(2026-12-28): A small Linux report can inherit Python's peak RSS. GNU time starts the command from a much smaller process.
def run(argv, env, actions, timer, work):
    peak = work / "peak"
    if timer:
        peak.unlink(missing_ok=True)
        argv = [timer, "-f", "%M", "-o", str(peak), "--", *argv]
    start = time.monotonic_ns()
    pid = os.posix_spawn(argv[0], argv, env, file_actions=actions)
    _, status, usage = os.wait4(pid, 0)
    elapsed = time.monotonic_ns() - start
    if status:
        raise RuntimeError(f"{argv} exited with wait status {status}")
    rss = int(peak.read_text()) if timer else usage.ru_maxrss
    if sys.platform == "darwin":
        rss //= 1024
    return elapsed, usage, rss


def measure(binary, command, env, work, control_path, timer):
    # NOTE(2026-12-27): Decoding a large report here inflated the next child's peak RSS on Linux. Parse in a separate process.
    with tempfile.TemporaryFile(dir=work) as output:
        actions = [(os.POSIX_SPAWN_DUP2, output.fileno(), 1)]
        argv = [str(binary), *command.split(), "--offline", "--json"]
        _, _, floor = run([control_path], env, [], timer, work)
        elapsed, usage, rss = run(argv, env, actions, timer, work)
        if rss <= floor:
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
        "rssKiB": rss,
        "tokens": count,
        "outputSha256": digest,
    }


def count_tokens():
    doc = json.load(sys.stdin.buffer)
    if "blocks" in doc:
        return sum(row["totalTokens"] for row in doc["blocks"])
    return doc["totals"]["totalTokens"]


def compare(fixtures, release, current, work, six_sources=False):
    roots = {"CLAUDE_CONFIG_DIR": "large", "CODEX_HOME": "large-codex",
             "GROK_HOME": "large-grok", "OPENCODE_DATA_DIR": "opencode"}
    commands = ["claude daily", "claude weekly", "claude monthly", "claude session",
                "claude blocks", "codex daily", "codex session", "daily",
                "opencode daily", "opencode session"]
    if six_sources:
        roots.update(ANTIGRAVITY_DATA_DIR="antigravity", DSH_HOME="dsh")
        commands.extend(["antigravity daily", "dsh daily", "grok daily", "weekly",
                         "monthly", "session", "blocks", "codex daily --since 20260928",
                         "daily --since 20260928"])
    inputs = {k: str((fixtures / sub).resolve(strict=True)) for k, sub in roots.items()}
    return run_reports(inputs, commands, release, current, work, use_timer=six_sources)


def run_reports(inputs, commands, release, current, work, *, use_timer, verify=False):
    control_path = shutil.which("true")
    if not control_path:
        raise SystemExit("The RSS control needs the true executable on PATH")
    timer = None
    if use_timer and sys.platform.startswith("linux"):
        timer = shutil.which("time")
        if not timer:
            raise SystemExit("This comparison on Linux needs GNU time on PATH")
    copy = work / "control"
    shutil.copy2(current, copy)
    binaries = {"release": release, "current": current, "copy": copy}
    hashes = {}
    for name, path in binaries.items():
        with path.open("rb") as handle:
            hashes[name] = hashlib.file_digest(handle, "sha256").hexdigest()
    if hashes["current"] != hashes["copy"]:
        raise ValueError("Control does not match the current build")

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
        for i in range(1) if verify else range(-2, 12):
            for variant in order[i % len(order)]:
                row = measure(binaries[variant], command, envs[variant], work, control_path, timer)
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
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--six-sources", action="store_true")
    parser.add_argument("--cpus", type=int, help="Use the first N allowed CPUs on Linux")
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("release", type=Path)
    parser.add_argument("current", type=Path)
    args = parser.parse_args()
    if args.cpus is not None:
        pin_cpus(cpu_masks([args.cpus])[0])
    if not sys.platform.startswith("linux") and sys.platform != "darwin":
        raise SystemExit("This script needs Linux or macOS for wait4 peak RSS")
    fixtures = args.fixtures.resolve(strict=True)
    release = args.release.resolve(strict=True)
    current = args.current.resolve(strict=True)
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        os.chdir(work)
        result = compare(fixtures, release, current, work, args.six_sources)
        write_results(result)
