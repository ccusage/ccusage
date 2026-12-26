"""Subprocess, file and statistics helpers shared by the harness commands."""

from __future__ import annotations

import statistics
import subprocess
import sys
from collections.abc import Iterable
from pathlib import Path

from .cli import HarnessError, Options


def progress(message: str) -> None:
    print(f"[ccusage-perf] {message}", file=sys.stderr)


def absolute(value: str | Path) -> Path:
    return Path(value).expanduser().resolve()


def checked(
    argv: list[str], *, cwd: str | Path | None = None, env: dict[str, str] | None = None
) -> bytes:
    result = subprocess.run(argv, cwd=cwd, env=env, capture_output=True, check=False)
    if result.returncode:
        detail = (result.stderr or result.stdout).decode(errors="replace").strip()
        raise HarnessError(f"{argv[0]} failed (exit {result.returncode})\n{detail}")
    return result.stdout


def inventory(path: str | Path, timestamps: bool = False) -> tuple[int, int, list[int]]:
    total = count = 0
    mtimes = []
    if not Path(path).is_dir():
        raise HarnessError(f"Missing fixture directory: {path}")
    for item in Path(path).rglob("*"):
        try:
            if item.is_file():
                metadata = item.stat()
                total += metadata.st_size
                count += 1
                if timestamps and item.name.endswith(".jsonl"):
                    mtimes.append(metadata.st_mtime_ns)
        except FileNotFoundError:
            pass
    return total, count, mtimes


def fixture_env(
    claude: str | Path, codex: str | Path, grok: str | Path, home: str | Path
) -> dict[str, str]:
    result = {
        "HOME": str(home),
        "COLUMNS": "200",
        "LOG_LEVEL": "0",
        "NO_COLOR": "1",
        "TZ": "UTC",
    }
    if claude:
        result["CLAUDE_CONFIG_DIR"] = str(claude)
    if codex:
        result["CODEX_HOME"] = str(codex)
    if grok:
        result["GROK_HOME"] = str(grok)
    return result


def data_size(size: int) -> str:
    return (
        f"{size / (1024**3):.2f} GiB"
        if size >= 1024**3
        else f"{size / (1024**2):.2f} MiB"
    )


def memory_size(size: int) -> str:
    if size >= 1024**3:
        return f"{size / (1024**3):.2f} GiB"
    if size >= 1024**2:
        return f"{size / (1024**2):.0f} MiB"
    return f"{size / 1024:.0f} KiB"


def binary_size(path: str | Path | None) -> int | None:
    try:
        return Path(path).stat().st_size if path else None
    except OSError:
        return None


def sha(value: str) -> str:
    return value[:12]


def summarize(values: list[float]) -> dict[str, float | int]:
    if not values:
        raise HarnessError("Cannot summarize zero measurements")
    return {
        "median": statistics.median(values),
        "min": min(values),
        "max": max(values),
        "samples": len(values),
    }


def classify(ratios: list[float], threshold: float) -> str:
    if not ratios:
        return "unchanged"
    median = statistics.median(ratios)
    required = len(ratios) - len(ratios) // 5
    if median > 1 + threshold and sum(value > 1 for value in ratios) >= required:
        return "regression"
    if median < 1 - threshold and sum(value < 1 for value in ratios) >= required:
        return "improvement"
    return "unchanged"


def compare(samples: list[list[dict]], left: int, right: int, options: Options) -> dict:
    if (
        left >= len(samples)
        or right >= len(samples)
        or not samples[left]
        or len(samples[left]) != len(samples[right])
    ):
        raise HarnessError("Comparison requires matching, non-empty sample rounds")
    result = {}
    if any(row[k] <= 0 for row in samples[left] for k in ("wall", "cpu", "rss")):
        raise HarnessError("Comparison baseline measurements must be positive")
    for key, threshold in (
        ("wall", options.wall_threshold),
        ("cpu", options.threshold),
        ("rss", options.threshold),
    ):
        ratios = [b[key] / a[key] for a, b in zip(samples[left], samples[right])]
        result[key] = {
            "summary": summarize(ratios),
            "verdict": classify(ratios, threshold),
        }
    counters = [
        b["instructions"] / a["instructions"]
        for a, b in zip(samples[left], samples[right])
        if a.get("instructions") and b.get("instructions")
    ]
    result["instructions"] = (
        summarize(counters) if len(counters) == len(samples[left]) else None
    )
    return result


def variant_summary(samples: list[list[dict]], index: int) -> dict:
    group = samples[index]
    return {
        key: summarize([row[key] for row in group]) for key in ("wall", "cpu", "rss")
    } | {
        "instructions": summarize([row["instructions"] for row in group])
        if group and all(row.get("instructions") is not None for row in group)
        else None
    }


def table(headers: Iterable[str], rows: Iterable[Iterable[str]]) -> str:
    def clean(value):
        return str(value).replace("|", "\\|").replace("\n", "<br>")

    headers = list(headers)
    return "\n".join(
        [
            "| " + " | ".join(map(clean, headers)) + " |",
            "| " + " | ".join("---" for _ in headers) + " |",
            *("| " + " | ".join(map(clean, row)) + " |" for row in rows),
        ]
    )


def duration(ms: float) -> str:
    return f"{ms / 1000:.2f}s" if ms >= 1000 else f"{ms:.0f}ms"


def spread(summary: dict, as_duration: bool) -> str:
    render = duration if as_duration else lambda value: f"{value:.2f}"
    return f"{render(summary['median'])} ({render(summary['min'])}–{render(summary['max'])})"


def verdict_labels(comparison):
    labels = []
    for metric, worse, better in (
        ("wall", "slower", "faster"),
        ("cpu", "more CPU", "less CPU"),
        ("rss", "more memory", "less memory"),
    ):
        verdict = comparison[metric]["verdict"]
        if verdict == "regression":
            labels.append(worse)
        elif verdict == "improvement":
            labels.append(better)
    return labels, any(
        comparison[k]["verdict"] == "regression" for k in ("wall", "cpu", "rss")
    )


def report_warning(options: Options, results: list[dict]) -> tuple[bool, str]:
    regressions = []
    improvements = []
    for result in results:
        comparison = compare(result["samples"], 0, 1, options)
        labels, regressed = verdict_labels(comparison)
        if labels:
            suffix = f" on {result['label']}" if result.get("label") else ""
            text = f"`{result['command']}`{suffix} ({', '.join(labels)})"
            (regressions if regressed else improvements).append(text)
    if regressions:
        return (
            True,
            f"**Verdict: ⚠️ possible regression** in {', '.join(regressions)}; wall time above +{options.wall_threshold:.0%} or CPU time or peak RSS above +{options.threshold:.0%}, consistent across rounds.",
        )
    if improvements:
        return (
            False,
            f"**Verdict: ✅ improved** in {', '.join(improvements)}; nothing regressed beyond the thresholds.",
        )
    return (
        False,
        f"**Verdict: no significant change** (no command moved consistently beyond ±{options.wall_threshold:.0%} wall time or ±{options.threshold:.0%} CPU time and peak RSS).",
    )


def report_table(results: list[dict], options: Options, fixture: bool) -> str:
    has_counters = bool(results) and all(
        compare(item["samples"], 0, 1, options)["instructions"] is not None
        for item in results
    )
    headers = (["Fixture"] if fixture else []) + [
        "Command",
        "CPU base",
        "CPU PR",
        "CPU ratio",
        "Wall base",
        "Wall PR",
        "Wall ratio",
        "RSS base",
        "RSS PR",
        "RSS ratio",
    ]
    if has_counters:
        headers.append("Instructions ratio")
    headers.append("Verdict")
    rows = []
    for item in results:
        base, head = (
            variant_summary(item["samples"], 0),
            variant_summary(item["samples"], 1),
        )
        comp = compare(item["samples"], 0, 1, options)
        row = ([item.get("label", "")] if fixture else []) + [
            f"`{item['command']}`",
            duration(base["cpu"]["median"]),
            duration(head["cpu"]["median"]),
            spread(comp["cpu"]["summary"], False),
            spread(base["wall"], True),
            spread(head["wall"], True),
            spread(comp["wall"]["summary"], False),
            memory_size(round(base["rss"]["median"])),
            memory_size(round(head["rss"]["median"])),
            spread(comp["rss"]["summary"], False),
        ]
        if has_counters:
            row.append(f"{comp['instructions']['median']:.2f}")
        labels, regressed = verdict_labels(comp)
        row.append(
            ("⚠️ " if regressed else "✅ ") + ", ".join(labels)
            if labels
            else "unchanged"
        )
        rows.append(row)
    return table(headers, rows)
