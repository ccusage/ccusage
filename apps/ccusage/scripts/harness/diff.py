"""Compare report output byte for byte, checking reproducibility before reporting a change."""

import json
import os
import re
import shlex
import subprocess
import tempfile
from collections import Counter
from collections.abc import Iterator
from concurrent.futures import ThreadPoolExecutor
from contextlib import nullcontext
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from pathlib import Path

from .cli import HarnessError, Options
from .common import absolute, checked, progress
from .history import resolve_variants
from .models import Variant

REPORTS = {"daily", "weekly", "monthly", "session", "blocks"}
FORMATS = {
    "json": ["--json"],
    "table": [],
    "json-breakdown": ["--json", "--breakdown"],
    "json-window": ["--json"],
    "json-mode-calculate": ["--json", "--mode", "calculate"],
    "json-mode-display": ["--json", "--mode", "display"],
    "json-tz-tokyo": ["--json"],
}


type Case = tuple[str, list[str]]


def commands(binary: str) -> Iterator[list[str]]:
    def menu(*args: str) -> list[str]:
        text = checked([binary, *args, "--help"]).decode()
        section = text.partition("COMMANDS:")[2].strip().split("\n\n")[0]
        return [line.split()[0] for line in section.splitlines() if line.strip()]

    for name in menu():
        children = menu(name)
        if not children and name in REPORTS:
            yield [name]
        for report in children:
            if report in REPORTS:
                yield [name, report]


def plan(binary: str, since: str, until: str, real: bool) -> Iterator[Case]:
    for command in commands(binary):
        for name, flags in FORMATS.items():
            zone = "Asia/Tokyo" if name == "json-tz-tokyo" else "UTC"
            args = [*command, "--offline", "--timezone", zone, *flags]
            if name == "json-window":
                args += ["--since", since, "--until", until]
            elif real:
                args += ["--until", until]
            yield "-".join(command) + "--" + name, args


def golden(root: Path):
    root.mkdir(parents=True, exist_ok=True)
    if not any(root.iterdir()):
        repo = checked(["git", "rev-parse", "--show-toplevel"]).decode().strip()
        checked(
            [
                "cargo",
                "test",
                "--manifest-path",
                "rust/Cargo.toml",
                "-p",
                "ccusage",
                "--test",
                "golden_matrix",
                "--",
                "--ignored",
                "--exact",
                "export_golden_fixture",
            ],
            cwd=repo,
            env={**os.environ, "CCUSAGE_GOLDEN_FIXTURE_DIR": str(root)},
        )
    try:
        data = json.loads((root / "golden-env.json").read_bytes())
        env, stores = data["env"], data["seeded"]
        if (
            not data["cwd"]
            or not Path(data["cwd"]).is_dir()
            or not isinstance(env, dict)
            or not all(isinstance(x, str) for x in env.values())
            or not isinstance(stores, list)
            or not stores
            or not all(
                re.fullmatch(r"[0-9]{8}", data["window"][k]) for k in ("since", "until")
            )
        ):
            raise ValueError("invalid cwd, environment, stores or window")
        for key in stores:
            if not any(
                s.strip() and Path(s.strip()).exists() for s in env[key].split(",")
            ):
                raise ValueError(f"missing store for {key}")
    except (OSError, KeyError, TypeError, ValueError) as exc:
        raise HarnessError(f"Unusable golden fixture at {root}: {exc}") from exc
    return data


@dataclass(frozen=True, slots=True)
class Run:
    name: str
    exit: int
    stdout: bytes
    stderr: bytes


def classify(
    base: list[Run], head: list[Run], ignore_errors: bool
) -> tuple[str, Run | None, list[str]]:
    ref = base[0]
    fields = ("exit", "stdout") if ignore_errors else ("exit", "stdout", "stderr")
    for status, runs in [("UNSTABLE", base[1:]), ("FAIL", head)]:
        for other in runs:
            changed = [k for k in fields if getattr(ref, k) != getattr(other, k)]
            if changed:
                return status, other, changed
    return ("ERROR", head[0], ["exit"]) if ref.exit else ("PASS", None, [])


def unified(left: Path, right: Path, is_json: bool) -> list[str]:
    paths = [left, right]
    if is_json:
        sorted_docs = [
            subprocess.run(["jq", "-S", ".", path], capture_output=True, check=False)
            for path in paths
        ]
        if (
            all(p.returncode == 0 for p in sorted_docs)
            and sorted_docs[0].stdout != sorted_docs[1].stdout
        ):
            paths = [Path(str(p) + ".sorted.json") for p in paths]
            for path, doc in zip(paths, sorted_docs):
                path.write_bytes(doc.stdout)
    result = subprocess.run(["diff", "-u", *paths], capture_output=True, check=False)
    if result.returncode > 1:
        raise HarnessError(result.stderr.decode(errors="replace"))
    lines = result.stdout.decode(errors="replace").splitlines()
    return lines[:40] + (
        [f"... ({len(lines) - 40} more lines)"] if len(lines) > 40 else []
    )


def compare(
    case: Case,
    variants: list[Variant],
    env: dict[str, str],
    cwd: str | None,
    output: Path,
    ignore_errors: bool,
) -> tuple[str, str]:
    name, args = case
    directory = output / name
    base, head = [], []

    def capture(index: int, number: int) -> Run:
        p = subprocess.run(
            [variants[index].binary, *args],
            cwd=cwd,
            env=env,
            input=b"",
            capture_output=True,
            check=False,
        )
        return Run(
            f"{'head' if index else 'base'}-{number}", p.returncode, p.stdout, p.stderr
        )

    try:
        if directory.exists() or directory.is_symlink():
            raise FileExistsError(directory)
        for number in range(1, 6):
            base.append(capture(0, number))
            head.append(capture(1, number))
            if number == 2 and classify(base, head, ignore_errors)[0] in (
                "PASS",
                "ERROR",
            ):
                break
        status, other, fields = classify(base, head, ignore_errors)
        lines = [f"{status:<8} {shlex.join(args)}"]
        if other is not None:
            directory.mkdir(mode=0o700)
            for run in base + head:
                for key in ("stdout", "stderr"):
                    (directory / f"{run.name}.{key}").write_bytes(getattr(run, key))
            for key in fields:
                if key == "exit":
                    lines.append(
                        f"  exit code: {base[0].name}={base[0].exit}, {other.name}={other.exit}"
                    )
                else:
                    left, right = (
                        directory / f"{r.name}.{key}" for r in (base[0], other)
                    )
                    lines += [f"  {key} differs:", f"    {left}", f"    {right}"]
                    lines += unified(left, right, key == "stdout" and "--json" in args)
        return status, "\n".join(lines)
    except (OSError, HarnessError) as exc:
        return (
            "ERROR",
            f"ERROR    {shlex.join(args)}\n  comparison could not run ({exc})",
        )


def diff(options: Options) -> int:
    variants = resolve_variants(options, True)
    real = options.has("real")
    if real:
        context = nullcontext(None)
    elif options.has("fixture"):
        context = nullcontext(absolute(options.get("fixture")))
    else:
        context = tempfile.TemporaryDirectory(prefix="ccusage-golden.")
    with context as fixture:
        if fixture is None:
            today = datetime.now(UTC).date()
            since, until = (
                (today - timedelta(days=n)).strftime("%Y%m%d") for n in (30, 1)
            )
            cwd, env = None, os.environ.copy()
        else:
            data = golden(Path(fixture))
            cwd, env = data["cwd"], data["env"]
            since, until = (
                options.get(k, data["window"][k]) for k in ("since", "until")
            )
        if (
            (real or not all(v.feature for v in variants))
            and env.pop("CCUSAGE_TEST_NOW", None)
            and not real
        ):
            progress(
                "Both binaries run under the wall clock because a test clock is unavailable."
            )
        env.pop("LOG_LEVEL", None)
        env.update(TZ="UTC", COLUMNS="200", NO_COLOR="1")
        cases = list(plan(variants[1].binary, since, until, real))
        if not cases:
            raise HarnessError("No report commands found")
        output = (
            absolute(options.get("output-dir"))
            if options.has("output-dir")
            else Path(tempfile.mkdtemp(prefix="ccusage-diff-refs."))
        )
        output.mkdir(parents=True, exist_ok=True)
        progress(f"Comparing {len(cases)} commands")
        counts = Counter()
        with ThreadPoolExecutor(max_workers=int(options.get("jobs", "1"))) as pool:

            def check(case: Case) -> tuple[str, str]:
                return compare(
                    case, variants, env, cwd, output, options.has("allow-stderr-diff")
                )

            for status, message in pool.map(check, cases):
                print(message)
                counts[status] += 1
        print("\n| Commands run | Identical | Different | Unstable | Failed |")
        print("| --- | --- | --- | --- | --- |")
        print(
            f"| {len(cases)} | {counts['PASS']} | {counts['FAIL']} | {counts['UNSTABLE']} | {counts['ERROR']} |"
        )
        if counts["PASS"] != len(cases):
            print(f"\nSaved outputs: {output}")
        elif not options.has("output-dir"):
            output.rmdir()
        return 2 if counts["ERROR"] or counts["UNSTABLE"] else int(bool(counts["FAIL"]))
