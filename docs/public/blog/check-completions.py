"""Check how ccusage bills completed responses and replays.

Use Python 3.11 or later. Pass a trusted path to the fixed ccusage executable.
Each generated history lives in its own temporary directory.
"""
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile

SESSIONS = 128
REQUESTS = 512
REPORTS = ("daily", "weekly", "monthly", "session", "blocks")


def write_history(root, stride):
    projects = root / "projects" / "project-a"
    for i in range(SESSIONS):
        session = f"session-{i:03}"
        children = projects / session / "subagents"
        children.mkdir(parents=True)
        with (
            (projects / f"{session}.jsonl").open("x") as parent,
            (children / f"agent-{i}.jsonl").open("x") as child,
        ):
            for j in range(REQUESTS):
                index = i * REQUESTS + j
                request = f"req-{index}"
                partial = {
                    "id": f"msg-{index}",
                    "model": "claude-sonnet-4-20250514",
                    "stop_reason": None,
                    "usage": {"input_tokens": 100, "output_tokens": 1},
                }
                progress = {
                    "type": "progress",
                    "sessionId": session,
                    "data": {
                        "type": "agent_progress",
                        "message": {
                            "timestamp": "2026-09-15T12:00:00Z",
                            "requestId": request,
                            "message": partial,
                        },
                    },
                }
                finished = {
                    "timestamp": "2026-09-15T12:00:02Z",
                    "sessionId": session,
                    "isSidechain": True,
                    "requestId": request if index % stride == 0 else f"copy-{index}",
                    "message": {
                        **partial,
                        "stop_reason": "end_turn",
                        "usage": {"input_tokens": 100, "output_tokens": 41},
                    },
                }
                for file, row in ((parent, progress), (child, finished)):
                    print(json.dumps(row, separators=(",", ":")), file=file)


def check_history(binary, directory, stride):
    write_history(Path(directory), stride)
    requests = SESSIONS * REQUESTS
    expected_in = requests * 100
    expected_out = requests + len(range(0, requests, stride)) * 40
    expected_cost = (expected_in * 3 + expected_out * 15) / 1_000_000
    check(binary, directory, requests, expected_in, {expected_out: expected_cost})
    print(f"1 in {stride} completed: {expected_in} input, {expected_out} output, ${expected_cost:.6f}")


def check(binary, directory, requests, expected_in, cost_by_output, mode="calculate"):
    env = {
        "HOME": directory, "CLAUDE_CONFIG_DIR": directory, "TMPDIR": directory,
        "CCUSAGE_TELEMETRY_DISABLED": "1", "DO_NOT_TRACK": "1",
        "NO_COLOR": "1", "TZ": "UTC", "PATH": os.defpath, "LANG": "C", "LOG_LEVEL": "0",
    }
    for report in REPORTS:
        for flags in ([], ["--single-thread"]):
            args = [binary, "claude", report, "--offline", "--mode", mode, "--json", *flags]
            data = json.loads(subprocess.check_output(args, cwd=directory, env=env))
            if report == "blocks":
                block, = data["blocks"]
                if block["entries"] != requests:
                    raise ValueError(f"Unexpected entry count for {args}")
                counts, cost = block["tokenCounts"], block["costUSD"]
            else:
                counts = data["totals"]
                cost = counts["totalCost"]
            tokens = counts["inputTokens"], counts["outputTokens"]
            expected_cost = cost_by_output.get(tokens[1], math.nan)
            if tokens[0] != expected_in or not math.isclose(
                cost, expected_cost, abs_tol=1e-6, rel_tol=0
            ):
                raise ValueError(f"Unexpected totals for {args}: {tokens}, {cost}")


def copy(request, output=1, second=0, *, side=False, price=None, inputs=100):
    row = {
        "timestamp": f"2026-09-15T12:00:{second:02}Z",
        "sessionId": "a",
        "isSidechain": side,
        "message": {
            "id": "m1",
            "model": "claude-sonnet-4-20250514",
            "usage": {"input_tokens": inputs, "output_tokens": output},
        },
    }
    if request is not None:
        row["requestId"] = request
    if price is not None:
        row["costUSD"] = price
    return row


def check_rewrites(binary):
    parent = copy("r1")
    finished = copy("r1", 41, side=True)
    priced = copy(None, price=2)
    # NOTE(2026-12-28, #2972): Two answers are right for "two requests". The two-token copy has no request ID, so it can belong to either request.
    cases = [
        ("two requests", [copy("r2"), copy(None, side=True), copy(None, 2), parent, finished],
         (2, 200, {42: 0.00123, 43: 0.001245})),
        ("later completion", [parent, copy(None), copy("r1", 41, 5, side=True)],
         (1, 100, {41: 0.000915})),
        ("recorded price", [copy("r1", 2), priced, finished], (1, 100, {1: 2}, "display")),
        ("two parent times", [copy("r1", 2), copy("r1", 2, 1), priced, copy(None, 3, 1),
                              copy("r1", 41, 2, side=True)], (1, 100, {1: 2}, "display")),
        ("unrelated prompt", [copy(None, price=2, inputs=117), copy(None, 5, inputs=117),
                              parent, finished], (2, 217, {46: 0.001341})),
    ]
    for name, rows, expected in cases:
        with tempfile.TemporaryDirectory() as directory:
            project = Path(directory) / "projects" / "project-a"
            project.mkdir(parents=True)
            with (project / "a.jsonl").open("x") as output:
                for row in rows:
                    print(json.dumps(row, separators=(",", ":")), file=output)
            check(binary, directory, *expected)
            print(f"{name} passed")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python3 check-completions.py PATH_TO_CCUSAGE")
    executable = Path(sys.argv[1]).resolve(strict=True)
    for stride in (16, 1):
        with tempfile.TemporaryDirectory() as directory:
            check_history(executable, directory, stride)
    check_rewrites(executable)
