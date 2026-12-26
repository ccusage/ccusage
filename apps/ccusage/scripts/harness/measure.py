"""Matched benchmark rounds and GNU/hyperfine measurements."""

from __future__ import annotations

import json
import shlex
import subprocess
import tempfile
from dataclasses import replace
from pathlib import Path

from .cli import HarnessError, Options
from .common import progress
from .models import Measurement, Sample, Variant


def measured_argv(binary: str, command: str) -> list[str]:
    return [binary, *command.split(), "--offline", "--json"]


def env_argv(environment: dict[str, str], clean: bool, argv: list[str]) -> list[str]:
    return [
        "env",
        *(["-i"] if clean else []),
        *(f"{key}={value}" for key, value in environment.items()),
        *argv,
    ]


def timed(argv: list[str], label: str) -> Sample:
    with tempfile.TemporaryDirectory(prefix="ccusage-timed.") as directory:
        root = Path(directory)
        timing, errors, rss = (root / name for name in ("time", "stderr", "rss"))
        # NOTE(2026-11-21, #2449): Bash 5.3 rounds 0.9998 seconds to 0.:00 at three digits. Keep all six digits.
        script = 'TIMEFORMAT="%6R %6U %6S"; times=$1; errors=$2; shift 2; { time "$@" >/dev/null 2>"$errors"; } 2>"$times"'
        command = [
            "env",
            "LC_ALL=C",
            "bash",
            "-c",
            script,
            "ccusage-timed",
            str(timing),
            str(errors),
            "time",
            "-f",
            "%M",
            "-o",
            str(rss),
            *argv,
        ]
        result = subprocess.run(command, capture_output=True, check=False)
        if result.returncode:
            detail = (
                errors.read_text(errors="replace").strip()
                if errors.exists()
                else result.stderr.decode(errors="replace").strip()
            )
            raise HarnessError(f"{label} failed: exit {result.returncode}\n{detail}")
        values, memory = timing.read_text().split(), rss.read_text().split()
        if len(values) != 3 or not memory:
            raise HarnessError(f"{label} returned incomplete timing data")
        wall, user, system = map(float, values)
        return Sample(wall * 1000, (user + system) * 1000, int(memory[-1]) * 1024)


def instructions(
    variants: list[Variant],
    command: str,
    environment: dict[str, str],
    clean: bool,
    label: str,
) -> list[float | None]:
    with tempfile.TemporaryDirectory(prefix="ccusage-hyperfine.") as directory:
        output = Path(directory, "hyperfine.json")
        argv = [
            "hyperfine",
            "--shell",
            "none",
            "--runs",
            "1",
            "--metrics",
            "all",
            "--export-json",
            str(output),
            "--style",
            "none",
            "--output",
            "pipe",
        ]
        for variant in variants:
            argv += ["--command-name", variant.label]
        for variant in variants:
            argv.append(
                shlex.join(
                    env_argv(environment, clean, measured_argv(variant.binary, command))
                )
            )
        result = subprocess.run(argv, capture_output=True, check=False)
        if result.returncode:
            raise HarnessError(
                f"hyperfine failed for {label}: {result.stderr.decode(errors='replace').strip()}"
            )
        try:
            data = json.loads(output.read_text())
            if data.get("schema_version") != 2:
                raise ValueError("unsupported schema")
            result_rows = data["results"]
        except (OSError, ValueError, KeyError, json.JSONDecodeError) as error:
            raise HarnessError("Malformed hyperfine output") from error
        counts = []
        for variant in variants:
            matches = [
                entry for entry in result_rows if entry.get("name") == variant.label
            ]
            if len(matches) != 1:
                raise HarnessError(
                    f"hyperfine reported {len(matches)} results named {variant.label}, expected 1"
                )
            measurements = matches[0].get("measurements") or []
            value = measurements[0].get("instructions") if measurements else None
            if isinstance(value, dict):
                value = value.get("value")
            counts.append(value if isinstance(value, (int, float)) else None)
        return counts


def run_measurement(
    variants: list[Variant],
    command: str,
    environment: dict[str, str],
    clean: bool,
    options: Options,
    title: str,
) -> Measurement:
    label = f"{title} / {command}"
    progress(f"{label} started")
    commands = [
        env_argv(environment, clean, measured_argv(v.binary, command)) for v in variants
    ]
    samples: list[list[Sample]] = [[] for _ in variants]
    for rounds, measured in ((options.warmup, False), (options.runs, True)):
        for round_number in range(rounds):
            for position in range(len(variants)):
                index = (position + round_number) % len(variants)
                sample = timed(commands[index], label)
                if measured:
                    samples[index].append(sample)
    counts = instructions(variants, command, environment, clean, label)
    progress(f"{label} done")
    return Measurement(
        command,
        [
            [replace(sample, instructions=count) for sample in group]
            for group, count in zip(samples, counts, strict=True)
        ],
    )
