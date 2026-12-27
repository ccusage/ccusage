"""Check how ccusage bills completed responses and replays.

Use Python 3.11 or later. Pass a trusted path to the fixed ccusage executable.
The two test histories live in separate temporary directories.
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


def check(binary, directory, stride):
    root = Path(directory)
    write_history(root, stride)
    requests = SESSIONS * REQUESTS
    expected_in = requests * 100
    expected_out = requests + len(range(0, requests, stride)) * 40
    expected_cost = (expected_in * 3 + expected_out * 15) / 1_000_000
    env = {
        "HOME": directory, "CLAUDE_CONFIG_DIR": directory, "TMPDIR": directory,
        "CCUSAGE_TELEMETRY_DISABLED": "1", "DO_NOT_TRACK": "1",
        "NO_COLOR": "1", "TZ": "UTC", "PATH": os.defpath, "LANG": "C", "LOG_LEVEL": "0",
    }
    for report in REPORTS:
        for flags in ([], ["--single-thread"]):
            args = [binary, "claude", report, "--offline", "--mode", "calculate", "--json", *flags]
            data = json.loads(subprocess.check_output(args, cwd=root, env=env))
            if report == "blocks":
                block, = data["blocks"]
                if block["entries"] != requests:
                    raise ValueError(f"Unexpected entry count for {args}")
                counts, cost = block["tokenCounts"], block["costUSD"]
            else:
                counts = data["totals"]
                cost = counts["totalCost"]
            tokens = counts["inputTokens"], counts["outputTokens"]
            if tokens != (expected_in, expected_out) or not math.isclose(
                cost, expected_cost, abs_tol=1e-6, rel_tol=0
            ):
                raise ValueError(f"Unexpected totals for {args}: {tokens}, {cost}")
    print(f"1 in {stride} completed: {expected_in} input, {expected_out} output, ${expected_cost:.6f}")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python3 check-completions.py PATH_TO_CCUSAGE")
    executable = Path(sys.argv[1]).resolve(strict=True)
    for stride in (16, 1):
        with tempfile.TemporaryDirectory() as directory:
            check(executable, directory, stride)
