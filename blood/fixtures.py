"""Generate the benchmark inputs in a new directory on a local volume."""

import argparse
import json
import subprocess
from datetime import datetime, timedelta, timezone
from pathlib import Path

GENERATOR = Path(__file__).resolve().parents[1] / "apps/ccusage/scripts/generate-large-fixture.ts"
START = datetime(2026, 6, 12, 2, 3, 4, tzinfo=timezone.utc)
MODEL = "claude-sonnet-4-20250514"


def timestamp(seconds):
    date = START + timedelta(seconds=seconds)
    return date.isoformat(timespec="milliseconds").replace("+00:00", "Z")


def write(path, rows, ascii_only=False):
    path.parent.mkdir(exist_ok=True, parents=True)
    with path.open("x", encoding="utf-8") as out:
        out.write("\n".join(json.dumps(r, ensure_ascii=ascii_only, separators=(",", ":")) for r in rows))


def amp(root, count):
    events, messages = [], []
    for i in range(count):
        at = timestamp(i)
        tokens = {"input": 123 + i % 19, "output": 99 + i % 11}
        events.append(dict(timestamp=at, toMessageId=i, tokens=tokens, credits=0.5, model=MODEL))
        usage = dict(
            timestamp=at, model=MODEL, inputTokens=tokens["input"], outputTokens=tokens["output"],
            cacheCreationInputTokens=i % 3, cacheReadInputTokens=i % 11,
        )
        messages.append(dict(messageId=i, role="assistant", usage=usage))
    thread = dict(id="T-ccusage", usageLedger={"events": events}, messages=messages)
    write(root / f"{count}-amp/threads/T-ccusage.json", [thread])


def pi_row(session, i):
    usage = dict(input=43 + i, output=12, cacheRead=3, cacheWrite=8, cost={"total": 0.01})
    content = [{"type": "text", "text": "資料 " + "x" * 1024}]
    return dict(
        type="message", id=f"msg-{i}", timestamp=timestamp(180 * session + i),
        message=dict(role="assistant", model=MODEL, usage=usage, content=content),
    )


def pi(root):
    for i in range(64):
        rows = [pi_row(i, j) for j in range(100)]
        for kind in ("primary", "derived"):
            write(root / f"{kind}-pi/proj/2026-06-12_session{i}.jsonl", rows)
        for j in range(4):
            folder = root / f"derived-pi/proj/subagent-artifacts/folder{j}"
            write(folder / f"2026-06-12_debug{i}-{j}.jsonl", rows)
    for i in range(1024):
        rel = Path(f"proj{i % 32}/2026-06-12_session{i}.jsonl")
        rows = [pi_row(i, j) for j in range(96)]
        write(root / "logs-pi" / rel, rows)
        header = dict(type="session", id=f"session{i}", timestamp=timestamp(180 * i - 1))
        for j, row in enumerate(rows):
            row.update(id=f"m{i}-{j}", parentId=f"m{i}-{j - 1}" if j else None)
        write(root / "headers-pi" / rel, [header, *rows], ascii_only=True)
        if i < 128:
            parent = root / "forks-pi" / rel
            write(parent, [header, *rows], ascii_only=True)
            fork = dict(
                type="session", id=f"branch{i}", timestamp=timestamp(180 * i + 45),
                parentSession="./" + rel.name,
            )
            child = dict(rows[45], id="child-unique", timestamp=timestamp(180 * i + 47))
            write(parent.with_name(f"2026-06-13_branch{i}.jsonl"), [fork, *rows[:45], child], ascii_only=True)


def generate(data, suite):
    base = data / suite
    base.mkdir(parents=True)
    compact = suite == "compact"
    sizes = ["--size-mib", "512", "--codex-size-mib", "256", "--grok-size-mib", "16"] if compact else []

    def run(name, *flags):
        subprocess.run(["node", GENERATOR, "--output-dir", base / name, *flags], check=True)

    run(
        "large-claude", *sizes,
        "--codex-output-dir", base / "large-codex",
        "--grok-output-dir", base / "large-grok",
        "--opencode-output-dir", base / "opencode", "--opencode-size-mib", "128" if compact else "256",
    )
    small = ["--size-mib", "64"] if compact else []
    run("many-files", "--claude-shape", "many-small-files", *small)
    run("proxy", "--claude-shape", "requestless-proxy", "--size-mib", "128" if compact else "1024")
    forks = ["--opencode-forks-output-dir", data / "forks"] if compact else []
    run("small", "--size-mib", "4", *forks)
    if compact:
        extra = data / "extra"
        extra.mkdir()
        for count in (2000, 10000, 20000):
            amp(extra, count)
        pi(extra)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, required=True)
    parser.add_argument("--suite", choices=("compact", "full"), default="compact")
    options = parser.parse_args()
    generate(options.data.resolve(), options.suite)
