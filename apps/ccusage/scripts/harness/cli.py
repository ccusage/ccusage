"""Shared command-line parsing for the CI benchmark tools."""

import argparse
from dataclasses import dataclass, field


class HarnessError(Exception):
    pass


@dataclass(slots=True)
class Options:
    tool: str
    values: dict[str, str] = field(default_factory=dict)
    refs: list[str] = field(default_factory=list)
    runs: int = 11
    warmup: int = 2
    threshold: float = 0.1
    wall_threshold: float = 0.08

    def get(self, name: str, default: str = "") -> str:
        return self.values.get(name, default)

    def has(self, name: str) -> bool:
        return name in self.values


PERF = {
    "base-bin": ("FILE", "Base ccusage binary"),
    "head-bin": ("FILE", "PR ccusage binary"),
    "base-sha": ("SHA", "Base commit"),
    "head-sha": ("SHA", "PR commit for the comment marker"),
    "fixture-dir": ("DIR", "Claude fixture"),
    "codex-fixture-dir": ("DIR", "Codex fixture"),
    "grok-fixture-dir": ("DIR", "Optional Grok fixture"),
    "many-files-fixture-dir": ("DIR", "Many small Claude files"),
    "proxy-fixture-dir": ("DIR", "Claude gateway logs without request IDs"),
    "small-fixture-dir": ("DIR", "Small Claude fixture"),
    "opencode-fixture-dir": ("DIR", "Large OpenCode database"),
    "opencode-forks-fixture-dir": ("DIR", "OpenCode fork variants"),
    "output": ("FILE", "Write Markdown to this file"),
    "runs": ("N", "Interleaved measured rounds; at least 3"),
    "warmup": ("N", "Interleaved warmup rounds"),
    "threshold": ("RATIO", "CPU-time and RSS regression threshold"),
    "wall-threshold": ("RATIO", "Wall-time regression threshold"),
}
HISTORY = {
    "cache-dir": ("DIR", "Built binaries, shared cargo target, and generated fixtures"),
    "fixture-dir": ("DIR", "Claude fixture; pass with --codex-fixture-dir"),
    "codex-fixture-dir": ("DIR", "Codex fixture; pass with --fixture-dir"),
    "grok-fixture-dir": ("DIR", "Optional Grok fixture"),
    "size-mib": ("N", "Size of each generated fixture"),
    "real": ("", "Also measure local logs"),
    "commands": ("LIST", "Comma-separated report commands"),
    "runs": ("N", "Interleaved measured rounds"),
    "warmup": ("N", "Warmup rounds"),
    "threshold": ("RATIO", "CPU and RSS regression threshold"),
    "wall-threshold": ("RATIO", "Wall-time regression threshold"),
    "output": ("FILE", "Write Markdown to this file"),
}
DIFF = {
    "cache-dir": ("DIR", "Built binaries and shared cargo target"),
    "real": ("", "Read local agent logs instead of a hermetic environment"),
    "fixture": ("DIR", "Reuse a golden fixture or export one into an empty directory"),
    "allow-stderr-diff": ("", "Compare stdout and exit code only"),
    "since": ("YYYYMMDD", "Start of the date-window variant"),
    "until": ("YYYYMMDD", "End of the date-window variant"),
    "jobs": ("N", "Commands compared concurrently"),
    "output-dir": ("DIR", "Where differing command outputs are kept"),
}


def parse(tool: str, args: list[str]) -> Options:
    specs = {
        "compare-pr-performance": PERF,
        "bench-history": HISTORY,
        "diff-refs": DIFF,
    }
    if tool not in specs:
        raise HarnessError(f"Unknown command: {tool}")
    parser = argparse.ArgumentParser(
        prog=tool, allow_abbrev=False, argument_default=argparse.SUPPRESS
    )
    history = tool == "bench-history"
    for name, (kind, description) in specs[tool].items():
        if kind:
            parser.add_argument("--" + name, dest=name, help=description, metavar=kind)
        else:
            parser.add_argument(
                "--" + name,
                dest=name,
                help=description,
                action="store_const",
                const="true",
            )
    if tool != "compare-pr-performance":
        parser.add_argument("refs", nargs="+", metavar="REF")
    values = vars(parser.parse_intermixed_args(args))
    result = Options(
        tool, values, values.pop("refs", []), 5 if history else 11, 1 if history else 2
    )
    if tool == "diff-refs":
        if len(result.refs) != 2:
            raise HarnessError("Pass exactly two git refs or ccusage binary paths")
        if result.has("real") and result.has("fixture"):
            raise HarnessError("--real and --fixture are mutually exclusive")
        if int(result.get("jobs", "1")) < 1:
            raise HarnessError("--jobs must be at least 1")
        return result
    if history:
        if len(set(result.refs)) != len(result.refs):
            raise HarnessError("Each ref or binary may appear once")
        if result.has("fixture-dir") != result.has("codex-fixture-dir"):
            raise HarnessError("Pass --fixture-dir and --codex-fixture-dir together")
        if result.has("grok-fixture-dir") and not result.has("fixture-dir"):
            raise HarnessError(
                "Pass --grok-fixture-dir with --fixture-dir and --codex-fixture-dir"
            )
        if int(result.get("size-mib", "1")) < 1:
            raise HarnessError("--size-mib must be positive")
    else:
        for key in ("base-bin", "head-bin", "fixture-dir", "codex-fixture-dir"):
            if not result.get(key):
                raise HarnessError(f"--{key} is required")
    result.runs = int(values.get("runs", result.runs))
    result.warmup = int(values.get("warmup", result.warmup))
    if result.runs < 3 or result.warmup < 0:
        raise HarnessError(
            "--runs must be at least 3 and --warmup must be non-negative"
        )
    result.threshold = float(values.get("threshold", result.threshold))
    result.wall_threshold = float(values.get("wall-threshold", result.wall_threshold))
    if not (0 < result.threshold < 1 and 0 < result.wall_threshold < 1):
        raise HarnessError("Thresholds must be between 0 and 1")
    return result
