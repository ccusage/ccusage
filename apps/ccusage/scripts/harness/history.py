"""Release-ref build cache, fixture generation and history reports."""

from __future__ import annotations

import fcntl
import hashlib
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

from .cli import HarnessError, Options
from .common import (
    absolute,
    checked,
    compare,
    data_size,
    fixture_env,
    inventory,
    memory_size,
    progress,
    spread,
    table,
    variant_summary,
    verdict_labels,
)
from .measure import run_measurement


def repository_root() -> Path:
    return Path(checked(["git", "rev-parse", "--show-toplevel"]).decode().strip())


def resolve_commit(repo: Path, ref: str) -> str:
    try:
        return (
            checked(
                [
                    "git",
                    "-C",
                    str(repo),
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    f"{ref}^{{commit}}",
                ]
            )
            .decode()
            .strip()
        )
    except HarnessError as error:
        raise HarnessError(f"Unknown git ref {ref}") from error


def build_key(commit: str, features: list[str]) -> str:
    return "+".join([commit, *(feature.replace("/", "-") for feature in features)])


def file_lock(path: Path):
    path.parent.mkdir(parents=True, exist_ok=True)
    descriptor = path.open("a")
    fcntl.flock(descriptor, fcntl.LOCK_EX)
    return descriptor


def git_file(repo: Path, commit: str, name: str) -> str | None:
    result = subprocess.run(
        ["git", "-C", str(repo), "show", f"{commit}:{name}"],
        capture_output=True,
        check=False,
    )
    return result.stdout.decode(errors="replace") if result.returncode == 0 else None


def clock_feature(repo: Path, commit: str) -> list[str]:
    manifests = [
        git_file(repo, commit, "rust/crates/ccusage/Cargo.toml"),
        git_file(repo, commit, "rust/crates/ccusage-core/Cargo.toml"),
    ]

    def has_feature(text):
        return bool(
            text
            and any(re.match(r"^\s*test-clock\s*=", line) for line in text.splitlines())
        )

    if has_feature(manifests[0]):
        return ["test-clock"]
    if has_feature(manifests[1]):
        return ["ccusage-core/test-clock"]
    return []


def build_variant(
    repo: Path, cache: Path, commit: str, features: list[str], worktree: Path
) -> Path:
    key = build_key(commit, features)
    binary = cache / "bin" / key / "ccusage"
    if binary.is_file():
        return binary
    if not worktree.exists():
        checked(
            [
                "git",
                "-C",
                str(repo),
                "worktree",
                "add",
                "--detach",
                "--quiet",
                str(worktree),
                commit,
            ]
        )
    checked(["git", "-C", str(worktree), "checkout", "--detach", "--quiet", commit])
    progress(
        f"building {key[:12]}" + (f" with {', '.join(features)}" if features else "")
    )
    command = [
        "cargo",
        "build",
        "--manifest-path",
        str(worktree / "rust/Cargo.toml"),
        "--release",
        "-p",
        "ccusage",
        "--bin",
        "ccusage",
    ]
    if features:
        command += ["--features", ",".join(features)]
    checked(command, env={**os.environ, "CARGO_TARGET_DIR": str(cache / "target")})
    binary.parent.mkdir(parents=True, exist_ok=True)
    partial = binary.with_suffix(".partial")
    shutil.copy2(cache / "target/release/ccusage", partial)
    partial.replace(binary)
    return binary


def resolve_variants(options: Options, pin_clock: bool = False) -> list[dict]:
    repo = repository_root()
    cache = absolute(
        options.get("cache-dir") or str(repo / "rust/target/bench-history")
    )
    cache.mkdir(parents=True, exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix="ccusage-bench-src."))
    worktree = scratch / "src"
    lock = file_lock(cache / "build.lock")
    variants = []
    try:
        for ref in options.refs:
            if Path(ref).is_file():
                variants.append(
                    {
                        "label": ref,
                        "bin": str(absolute(ref)),
                        "commit": "",
                        "feature": "",
                    }
                )
                continue
            commit = resolve_commit(repo, ref)
            features = clock_feature(repo, commit) if pin_clock else []
            binary = build_variant(repo, cache, commit, features, worktree)
            variants.append(
                {
                    "label": ref,
                    "bin": str(binary),
                    "commit": commit,
                    "feature": features[0] if features else "",
                }
            )
    finally:
        lock.close()
        if worktree.exists():
            subprocess.run(
                [
                    "git",
                    "-C",
                    str(repo),
                    "worktree",
                    "remove",
                    "--force",
                    str(worktree),
                ],
                capture_output=True,
                check=False,
            )
        shutil.rmtree(scratch, ignore_errors=True)
    return variants


INPUT_CLASSES = [
    {
        "name": "archived sessions under archived_sessions/",
        "pr": "#1230",
        "commit": "a9b12c43ac608d308bb4a2c5f5673dc6b9e530c1",
        "pattern": re.compile(r"archived_sessions/.+\.jsonl(?:\.zst)?$"),
    },
    {
        "name": "zstd-compressed rollouts",
        "pr": "#1890",
        "commit": "44a3aa84e84cbc1afa40dab3f2849e03e9a9b054",
        "pattern": re.compile(r"(?:archived_sessions|sessions)/.+\.jsonl\.zst$"),
    },
]


def compatibility(
    repo: Path, variants: list[dict], fixture_codex: Path | None
) -> tuple[str, str, str, str]:
    skipped = []
    for input_class in INPUT_CLASSES:
        refs = []
        for variant in variants:
            if (
                not variant["commit"]
                or subprocess.run(
                    [
                        "git",
                        "-C",
                        str(repo),
                        "merge-base",
                        "--is-ancestor",
                        input_class["commit"],
                        variant["commit"],
                    ],
                    capture_output=True,
                    check=False,
                ).returncode
            ):
                refs.append(variant["label"])
        if refs:
            skipped.append(input_class | {"refs": refs})

    def describe(items):
        return "; ".join(
            f"{', '.join(item['refs'])} cannot read {item['name']} (added in {item['pr']})"
            for item in items
        )

    if not skipped:
        return "current", "", "", ""
    details = describe(skipped)
    real_warning = f"⚠️ **Warning:** in local logs, {details}, so Codex and unified rows across those changes compare different input.\n\n"
    if fixture_codex is None:
        return (
            "legacy",
            f"Note: {details}. The Codex fixture therefore uses the legacy layout, with every rollout uncompressed under sessions/, which every ref reads in full.",
            "",
            real_warning,
        )
    paths = [
        str(path.relative_to(fixture_codex))
        for path in fixture_codex.rglob("*")
        if path.is_file()
    ]
    present = [
        item
        for item in skipped
        if any(item["pattern"].fullmatch(path) for path in paths)
    ]
    warning = ""
    if present:
        warning = (
            "⚠️ **Warning:** the custom Codex fixture contains input some refs skip: "
            + describe(present)
            + ". Those refs read less input, so their Codex and unified rows are not comparable. Omit both fixture options to get a fixture every ref reads."
        )
    return "custom", "", warning, real_warning


def ensure_fixture(
    repo: Path, cache: Path, size: str, layout: str
) -> tuple[Path, Path, Path]:
    generator = repo / "apps/ccusage/scripts/generate-large-fixture.ts"
    identity = hashlib.sha256(generator.read_bytes()).hexdigest()[:12]
    root = cache / "fixture" / f"{size or 'profiled'}-{layout}-{identity}"
    done = root / ".complete"
    lock = file_lock(Path(f"{root}.lock"))
    try:
        if not done.exists():
            shutil.rmtree(root, ignore_errors=True)
            claude, codex, grok = root / "claude", root / "codex", root / "grok"
            progress(
                f"generating {size + ' MiB' if size else 'real-sized'} fixtures in {root}"
            )
            command = [
                str(generator),
                "--output-dir",
                str(claude),
                "--codex-output-dir",
                str(codex),
                "--grok-output-dir",
                str(grok),
                "--codex-layout",
                layout,
            ]
            if size:
                command += [
                    "--size-mib",
                    size,
                    "--codex-size-mib",
                    size,
                    "--grok-size-mib",
                    size,
                ]
            checked(command, cwd=repo)
            done.write_text("")
    finally:
        lock.close()
    return root / "claude", root / "codex", root / "grok"


def render_history(result: dict, variants: list[dict], options: Options) -> str:
    comparisons = [
        compare(result["samples"], index - 1, index, options)
        for index in range(1, len(variants))
    ]
    counters = any(item["instructions"] is not None for item in comparisons)
    headers = [
        "Ref",
        "Commit",
        "CPU",
        "Wall",
        "Peak RSS",
        "Wall vs prev",
        "CPU vs prev",
        "RSS vs prev",
    ]
    if counters:
        headers.append("Instructions vs prev")
    headers.append("Verdict")
    rows = []
    for index, variant in enumerate(variants):
        summary = variant_summary(result["samples"], index)
        row = [
            variant["label"],
            f"`{variant['commit'][:12]}`" if variant["commit"] else "-",
            spread(summary["cpu"], True),
            spread(summary["wall"], True),
            memory_size(round(summary["rss"]["median"])),
        ]
        if index == 0:
            row.extend(["-"] * (len(headers) - len(row)))
        else:
            pair = comparisons[index - 1]
            row.extend(
                spread(pair[key]["summary"], False) for key in ("wall", "cpu", "rss")
            )
            if counters:
                counts = pair["instructions"]
                row.append(f"{counts['median']:.2f}" if counts else "-")
            labels, regressed = verdict_labels(pair)
            row.append(
                ("⚠️ " if regressed else "✅ ") + ", ".join(labels) if labels else "-"
            )
        rows.append(row)
    return f"### `{result['command']} --offline --json`\n\n" + table(headers, rows)


def run(options: Options) -> str:
    repo = repository_root()
    cache = absolute(
        options.get("cache-dir") or str(repo / "rust/target/bench-history")
    )
    variants = resolve_variants(options)
    custom_codex = (
        absolute(options.get("codex-fixture-dir"))
        if options.has("codex-fixture-dir")
        else None
    )
    layout, note, warning, real_warning = compatibility(repo, variants, custom_codex)
    if custom_codex:
        fixture = (
            absolute(options.get("fixture-dir")),
            custom_codex,
            absolute(options.get("grok-fixture-dir"))
            if options.has("grok-fixture-dir")
            else None,
        )
    else:
        fixture = ensure_fixture(repo, cache, options.get("size-mib"), layout)
    with tempfile.TemporaryDirectory(prefix="ccusage-perf-home.") as home:
        commands = [
            item.strip()
            for item in options.get(
                "commands", "claude daily,claude session,codex daily,daily"
            ).split(",")
        ]
        environment = fixture_env(fixture[0], fixture[1], fixture[2] or "", home)
        claude_bytes, claude_count, _ = inventory(fixture[0])
        codex_bytes, codex_count, _ = inventory(fixture[1])
        label = f"Synthetic fixture (Claude {data_size(claude_bytes)}, {claude_count} files; Codex {data_size(codex_bytes)}, {codex_count} files"
        if fixture[2]:
            grok_bytes, grok_count, _ = inventory(fixture[2])
            label += f"; Grok {data_size(grok_bytes)}, {grok_count} files"
        label += ")"
        synthetic = [
            run_measurement(variants, command, environment, True, options, label)
            for command in commands
        ]
        report = "# ccusage performance history\n\n"
        if warning or note:
            report += (warning or note) + "\n\n"
        report += (
            f"{options.runs} interleaved rounds after {options.warmup} warmup rounds; cells show median (min–max); "
            "ratios are this ref / previous ref per round.\n\n"
        )
        report += (
            f"## {label}\n\n"
            + "\n\n".join(render_history(item, variants, options) for item in synthetic)
            + "\n"
        )
        if options.has("real"):
            local_env = {
                "LOG_LEVEL": "0",
                "COLUMNS": "200",
                "NO_COLOR": "1",
                "TZ": "UTC",
            }
            measured = [
                run_measurement(
                    variants, command, local_env, False, options, "Local logs"
                )
                for command in commands
            ]
            report += "\n" + real_warning + "## Local logs\n\n"
            report += (
                "\n\n".join(
                    render_history(item, variants, options) for item in measured
                )
                + "\n"
            )
        if options.has("output"):
            absolute(options.get("output")).write_text(report)
        else:
            print(report, end="")
        return report
