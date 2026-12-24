"""Compare fresh CLI processes against the Rust oracle on generated histories."""

import argparse
import hashlib
import itertools
import json
import math
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from all_agents import AGENTS, SOURCE_ENVIRONMENTS


def cases(data, suite):
    base = data / suite
    if suite == "all":
        sources = {agent: base / agent for agent in AGENTS}
        for agent in AGENTS:
            for report in ("daily", "session"):
                yield f"{agent}-{report}", f"{agent} {report}", {agent: sources[agent]}
        yield "all-daily", "daily", sources
        yield "all-by-agent", "daily --by-agent", sources
        yield "all-session", "session", sources
        return
    if suite == "forks":
        for boundary in ("before", "indexed", "through"):
            for count in (0, 10, 50, 100, 200):
                if count or boundary != "through":
                    name = f"{boundary}-{count}"
                    yield name, "opencode daily", {"opencode": base / name}
        return
    mixed = {}
    for agent in ("claude", "codex", "grok", "opencode"):
        folder = agent if agent == "opencode" else "large-" + agent
        source = {agent: base / folder}
        mixed.update(source)
        for report in ("daily", "session"):
            yield f"{agent}-{report}", f"{agent} {report}", source
        if agent == "claude":
            for date in ("20260726", "20260916"):
                yield f"since-{date}", f"claude daily --since {date}", source
    yield "combined", "daily", mixed
    for folder in ("many-files", "proxy", "small"):
        cmd = "daily" if folder == "small" else "claude daily"
        yield folder, cmd, {"claude": base / folder}
    if suite == "compact":
        for n in (2000, 10000, 20000):
            yield f"amp-{n}", "amp daily", {"amp": data / "extra" / f"{n}-amp"}
        for name in ("primary", "derived", "logs", "headers", "forks"):
            yield f"pi-{name}", "pi daily", {"pi": data / "extra" / f"{name}-pi"}


def environment(home, sources):
    env = dict(
        HOME=home, TMPDIR=home, PATH="/usr/bin:/bin", TZ="UTC", NO_COLOR="1",
        COLUMNS="200", LOG_LEVEL="0", DO_NOT_TRACK="1", CCUSAGE_TELEMETRY_DISABLED="1",
    )
    for agent, folder in sources.items():
        if not folder.is_dir() or not any(folder.iterdir()):
            raise ValueError(f"missing fixture {folder}")
        env[SOURCE_ENVIRONMENTS[agent]] = str(folder)
    return env


def compare(a, b, path):
    if isinstance(a, dict) and isinstance(b, dict) and a.keys() == b.keys():
        for key in a:
            compare(a[key], b[key], f"{path}.{key}")
    elif isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for i, (left, right) in enumerate(zip(a, b)):
            compare(left, right, f"{path}[{i}]")
    elif type(a) in (int, float) and type(b) in (int, float):
        key = path.rsplit(".", 1)[-1].lower()
        money = "cost" in key or "usd" in key
        if a == b or (money and math.isclose(a, b, rel_tol=1e-12, abs_tol=1e-10)):
            return
        raise ValueError(f"{path}: {a} != {b}")
    elif type(a) is not type(b) or a != b:
        raise ValueError(f"{path}: JSON structure or value differs")


def child_environment(env, name, blood_threads):
    if name != "rust" and blood_threads is not None:
        return {**env, "BLOOD_THREADS": str(blood_threads)}
    return env


def verify(commands, env, case, blood_threads=None):
    for name, argv in commands.items():
        child = child_environment(env, name, blood_threads)
        out = subprocess.check_output(argv, env=child, cwd=env["HOME"], stdin=subprocess.DEVNULL)
        report = json.loads(out)
        if name == "rust":
            expected = report
            if not expected["totals"]["totalTokens"]:
                raise ValueError(f"{case} has no usage")
        else:
            compare(expected, report, f"{case}.{name}")
    return expected["totals"]["totalTokens"]


def measure(argv, env):
    start = time.perf_counter_ns()
    process = subprocess.Popen(
        argv, env=env, cwd=env["HOME"], stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    _, status, usage = os.wait4(process.pid, 0)
    wall = time.perf_counter_ns() - start
    process.returncode = os.waitstatus_to_exitcode(status)
    if process.returncode:
        raise subprocess.CalledProcessError(process.returncode, argv)
    rss = usage.ru_maxrss / (2**20 if sys.platform == "darwin" else 1024)
    return [wall / 1e6, (usage.ru_utime + usage.ru_stime) * 1000, rss]


def benchmark(args, bins, home):
    prepared = []
    for case, cmd, sources in cases(args.data.resolve(), args.suite):
        if args.only and case not in args.only:
            continue
        env = environment(home, sources)
        commands = {k: [str(v), *cmd.split(), "--offline", "--json"] for k, v in bins.items()}
        tokens = verify(commands, env, case, args.blood_threads)
        prepared.append((case, commands, env, tokens))
    if not prepared or (args.only and set(args.only) != {c for c, *_ in prepared}):
        raise ValueError("unknown case")
    print(f"Verified {len(prepared)} reports", flush=True)
    if args.rounds == 0:
        return {}
    results = {}
    orders = list(itertools.permutations(bins))
    for case, commands, env, tokens in prepared:
        samples = {name: [] for name in bins}
        for i in range(-args.warmups, args.rounds):
            for name in orders[i % len(orders)]:
                sample = measure(commands[name], child_environment(env, name, args.blood_threads))
                if i >= 0:
                    samples[name].append(sample)
        medians = {k: list(map(statistics.median, zip(*rows))) for k, rows in samples.items()}
        results[case] = {"tokens": tokens, "medians": medians, "samples": samples}
        print(case, *(f"{k} {m[0]:.2f} ms" for k, m in medians.items()), flush=True)
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", required=True, type=Path)
    parser.add_argument("--suite", choices=("compact", "full", "forks", "all"), default="compact")
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--blood", type=Path, required=True)
    parser.add_argument("--standard", type=Path)
    parser.add_argument("--blood-threads", type=int, help="Set BLOOD_THREADS for both Blood builds")
    parser.add_argument("--only", action="append")
    parser.add_argument("--warmups", type=int, default=3)
    parser.add_argument("--rounds", type=int, default=18, help="0 verifies reports only")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if args.warmups < 0 or args.rounds < 0:
        parser.error("counts must be non-negative")
    if args.blood_threads is not None and args.blood_threads <= 0:
        parser.error("--blood-threads must be positive")
    bins = {"rust": args.rust.resolve(), "blood": args.blood.resolve()}
    if args.standard:
        bins["standard"] = args.standard.resolve()
    hashes = {k: hashlib.sha256(path.read_bytes()).hexdigest() for k, path in bins.items()}
    with tempfile.TemporaryDirectory(dir=args.data.resolve()) as home:
        results = benchmark(args, bins, home)
    if args.out:
        payload = dict(
            system=platform.system(), arch=platform.machine(), cores=os.cpu_count(),
            python=platform.python_version(), os_release=platform.release(),
            bytes={k: path.stat().st_size for k, path in bins.items()},
            sha256=hashes, warmups=args.warmups, rounds=args.rounds, suite=args.suite,
            blood_threads=args.blood_threads,
            units=["wall_ms", "cpu_ms", "peak_rss_mib"], results=results,
        )
        with args.out.open("x") as output:
            json.dump(payload, output)
            output.write("\n")


if __name__ == "__main__":
    main()
