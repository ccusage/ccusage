"""Pull request performance comparison and Markdown report."""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import time
from dataclasses import dataclass, replace

from .cli import HarnessError, Options
from .common import (
    absolute,
    binary_size,
    data_size,
    fixture_env,
    inventory,
    report_table,
    report_warning,
    sha,
    table,
)
from .measure import run_measurement
from .models import Measurement, Variant

DEFAULT_COMMANDS = ["claude daily", "claude session", "codex daily", "daily"]


def format_size(size: int | None) -> str:
    return "-" if size is None else f"{size / 1024:.2f} KiB"


@dataclass(frozen=True, slots=True)
class Fixture:
    key: str
    option: str
    label: str
    description: str = ""
    forks: int | None = None


@dataclass(frozen=True, slots=True)
class Shape:
    label: str
    env: dict[str, str]
    stats: tuple[int, int] = (0, 0)
    description: str = ""
    forks: int | None = None


def fixtures() -> list[Fixture]:
    rows = [
        Fixture(
            key="many-files",
            option="many-files-fixture-dir",
            label="many small files",
            description="Claude logs spread as many small files over many project directories, so discovery dominates",
        ),
        Fixture(
            key="proxy",
            option="proxy-fixture-dir",
            label="requestless proxy",
            description="Claude logs written through a gateway that drops requestId, so responses are deduplicated along uuid/parentUuid chains",
        ),
        Fixture(
            key="small",
            option="small-fixture-dir",
            label="tiny",
            description="a few MiB of Claude logs, so fixed startup cost such as building the pricing map dominates",
        ),
        Fixture(
            key="opencode",
            option="opencode-fixture-dir",
            label="large OpenCode database",
            description="a WAL-mode opencode.db whose session_message payloads, up to 48 KiB, hold long content before their token counts, so reading payloads dominates",
        ),
    ]
    for count in (0, 10, 50, 100, 200):
        for mode in ("before", "indexed", "through"):
            if count or mode != "through":
                rows.append(
                    Fixture(
                        key=f"{mode}-{count}",
                        option="opencode-forks-fixture-dir",
                        label=f"{count} forks, {mode}",
                        forks=count,
                        description="",
                    )
                )
    return rows


def shape_commands() -> list[tuple[str, str]]:
    rows = [
        ("large", "median"),
        ("large", "recent"),
        ("large", "codex session"),
        ("many-files", "claude daily"),
        ("proxy", "claude daily"),
        ("small", "daily"),
        ("opencode", "opencode daily"),
        ("opencode", "opencode daily --single-thread"),
    ]
    rows += [(row.key, "opencode daily") for row in fixtures() if row.forks is not None]
    return rows


def fork_validation(
    variants: list[Variant], shapes: dict[str, Shape], home: str
) -> None:
    by_forks: dict[int, list[Shape]] = {}
    for shape in shapes.values():
        if shape.forks is not None:
            by_forks.setdefault(shape.forks, []).append(shape)
    for count, group in by_forks.items():
        expected = 16 * (60000 - count)
        for variant in variants:
            reference = None
            for shape in group:
                result = subprocess.run(
                    [variant.binary, "opencode", "daily", "--offline", "--json"],
                    env={**shape.env, "HOME": home},
                    capture_output=True,
                    check=False,
                )
                if result.returncode:
                    raise HarnessError(
                        f"{variant.label} / {shape.label} failed during fork validation"
                    )
                try:
                    document = json.loads(result.stdout)
                    if document["totals"]["totalTokens"] != expected:
                        raise ValueError("invalid token total")
                except (ValueError, KeyError, TypeError) as error:
                    raise HarnessError(
                        f"{variant.label} / {shape.label} returned an invalid report"
                    ) from error
                if reference is None:
                    reference = document
                elif document != reference:
                    raise HarnessError(
                        f"{variant.label} produced different OpenCode reports for {group[0].label} and {shape.label}"
                    )


def _date_for_mtime(mtimes: list[int], index: int) -> str:
    if not mtimes:
        raise HarnessError("No Claude transcripts in the fixture")
    return time.strftime("%Y%m%d", time.gmtime(mtimes[index] / 1e9))


def _render_report(
    options: Options,
    shapes: dict[str, Shape],
    results: list[Measurement],
    targeted: list[Measurement],
    variants: list[Variant],
    verdict: str,
) -> str:
    base_size, head_size = (binary_size(item.binary) for item in variants)
    claude_bytes, claude_files = shapes["large"].stats
    codex_bytes, codex_files, _ = inventory(options.get("codex-fixture-dir"))
    grok = (
        inventory(options.get("grok-fixture-dir"))
        if options.has("grok-fixture-dir")
        else None
    )
    lines = []
    if options.get("head-sha"):
        lines.append(f"<!-- ccusage-perf-comment:{options.get('head-sha')} -->")
    lines += ["## ccusage performance comparison", ""]
    if options.get("head-sha"):
        base = (
            f" merged onto Base: `{sha(options.get('base-sha'))}`"
            if options.get("base-sha")
            else ""
        )
        lines += [f"PR: `{sha(options.get('head-sha'))}`{base}", ""]
    lines += [verdict, ""]
    fixture = (
        f"Fixture: generated Claude logs ({data_size(claude_bytes)} on disk, {claude_files} files) and "
        f"Codex logs ({data_size(codex_bytes)} on disk, {codex_files} files, mostly zstd-compressed)"
    )
    if grok:
        fixture += f", and Grok logs ({data_size(grok[0])} on disk, {grok[1]} files)"
    lines += [
        fixture + " shaped like current real logs; every value is synthetic.",
        "",
        f"Base and PR are built from source the same way on this runner and run `--offline --json` in {options.runs} interleaved rounds after {options.warmup} warmup rounds; each round runs both binaries once in alternating order. Wall time, CPU time, and peak RSS come from the shell's `time` and GNU `time` around each run; instruction counts come from one extra hyperfine pass. Cells show median (min–max). Ratios are PR/base per round, so below 1.00 is better. A command is flagged when the median CPU-time or peak-RSS ratio moves past {options.threshold:.0%} and at least four in five rounds agree; the same holds when the median wall-time ratio moves past {options.wall_threshold:.0%}.",
        "",
        report_table(results, options, False),
        "",
    ]
    shape_results = [row for row in targeted if not row.fork]
    fork_results = [row for row in targeted if row.fork]
    if shape_results:
        lines += [
            "### Targeted shapes",
            "",
            "Commands and fixtures that reach code paths the table above does not:",
            "",
        ]
        for shape in shapes.values():
            if shape.label == "main":
                lines.append(
                    "- **main**: Claude transcript cutoffs use the median and 95th-percentile modification dates in UTC."
                )
            elif shape.forks is None:
                size, count = shape.stats
                lines.append(
                    f"- **{shape.label}** ({data_size(size)} on disk, {count} files): {shape.description}."
                )
        lines += ["", report_table(shape_results, options, True), ""]
    if fork_results:
        lines += [
            "<details>",
            "<summary>OpenCode fork lookups on 60,000 messages</summary>",
            "",
            "Each fork copies one message. before finds the preceding parent message without a sequence index. indexed adds an index on (session_id, seq). through names the last copy directly without that index.",
            "Before timing, each build must count 16 tokens per unique message and return the same report for all variants at a given fork count.",
            "",
            report_table(fork_results, options, True),
            "",
            "</details>",
            "",
        ]
    delta = (
        "-"
        if base_size is None or head_size is None
        else f"{'+' if head_size >= base_size else '-'}{format_size(abs(head_size - base_size))}"
    )
    lines += [
        "### Binary size",
        "",
        table(
            ["Artifact", "Base", "PR", "Delta"],
            [["release binary", format_size(base_size), format_size(head_size), delta]],
        ),
        "",
    ]
    return "\n".join(lines)


def run(options: Options) -> str:
    with tempfile.TemporaryDirectory(prefix="ccusage-perf-home.") as home:
        claude = absolute(options.get("fixture-dir"))
        codex = absolute(options.get("codex-fixture-dir"))
        grok = (
            absolute(options.get("grok-fixture-dir"))
            if options.has("grok-fixture-dir")
            else None
        )
        variants = [
            Variant("base", str(absolute(options.get("base-bin")))),
            Variant("PR", str(absolute(options.get("head-bin")))),
        ]
        environment = fixture_env(claude, codex, grok or "", home)
        size, count, mtimes = inventory(claude, True)
        mtimes.sort()
        shapes = {"large": Shape("main", environment, (size, count))}
        for spec in fixtures():
            if not options.has(spec.option):
                continue
            root = absolute(options.get(spec.option))
            directory = root / spec.key if spec.forks is not None else root
            child_env = fixture_env("", "", "", home)
            variable = (
                "OPENCODE_DATA_DIR"
                if spec.key == "opencode" or spec.forks is not None
                else "CLAUDE_CONFIG_DIR"
            )
            child_env[variable] = str(directory)
            shapes[spec.key] = Shape(
                spec.label,
                child_env,
                inventory(directory)[:2] if spec.forks is None else (0, 0),
                spec.description,
                spec.forks,
            )
        fork_validation(variants, shapes, home)
        results = [
            run_measurement(variants, command, environment, True, options, "PR vs base")
            for command in DEFAULT_COMMANDS
        ]
        targeted = []
        for key, command in shape_commands():
            shape = shapes.get(key)
            if not shape:
                continue
            if key == "large" and command in ("median", "recent"):
                index = (
                    len(mtimes) // 2
                    if command == "median"
                    else 19 * (len(mtimes) - 1) // 20
                )
                command = f"claude daily --since {_date_for_mtime(mtimes, index)}"
            result = run_measurement(
                variants,
                command,
                shape.env,
                True,
                options,
                f"PR vs base / {shape.label}",
            )
            targeted.append(
                replace(result, label=shape.label, fork=shape.forks is not None)
            )
        regressed, verdict = report_warning(options, results + targeted)
        report = _render_report(options, shapes, results, targeted, variants, verdict)
        if options.has("output"):
            absolute(options.get("output")).write_text(report)
        else:
            print(report, end="")
        if regressed and "GITHUB_ACTIONS" in os.environ:
            print("::warning title=ccusage performance::" + verdict.replace("**", ""))
        return report
