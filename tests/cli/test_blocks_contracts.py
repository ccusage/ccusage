"""Black-box Claude blocks contracts for rolling windows, gaps, projections, limits, compact output and filters."""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

try:
    BINARY = Path(os.environ["CCUSAGE_BIN"]).resolve(strict=True)
except (KeyError, FileNotFoundError) as exc:
    raise RuntimeError("CCUSAGE_BIN must point at a ccusage binary") from exc

HERMETIC_DIRS = ("cwd", "home", "xdg-config", "xdg-data", "xdg-cache", "tmp", "claude")
TEST_NOW = "2026-01-02T12:00:00Z"
BLOCKS = ["claude", "blocks", "--offline", "--timezone", "UTC"]
COST_KEYS = {"cost", "totalCost", "costUSD", "storedCost"}
MODEL = "claude-sonnet-4-20250514"

GAP_TABLE_WIDE = "\n".join([
    "┌──────────────────────────────────────────────────────┬─────────────────┬───────────────┬───────────┬───────────┬───────────┐",
    "│ Block Start                                          │ Duration/Status │ Models        │    Tokens │         % │      Cost │",
    "├──────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 1/2/2026, 8:00:00 AM (30m)                           │                 │ - sonnet-4    │     2,000 │    100.0% │     $1.00 │",
    "├──────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 1/2/2026, 1:30:00 PM - 1/2/2026, 3:00:00 PM (1h gap) │ (inactive)      │ -             │         - │         - │         - │",
    "├──────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 1/2/2026, 3:00:00 PM (20m)                           │                 │ - sonnet-4    │     2,000 │    100.0% │     $1.30 │",
    "└──────────────────────────────────────────────────────┴─────────────────┴───────────────┴───────────┴───────────┴───────────┘",
]) + "\n"

GAP_TABLE_COMPACT = "\n".join([
    "┌──────────────────────────┬─────────────────┬───────────────┬───────────┬───────────┬───────────┐",
    "│ Block Start              │ Duration/Status │ Models        │    Tokens │         % │      Cost │",
    "├──────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 01/02, 08:00 AM          │                 │ - sonnet-4    │     2,000 │    100.0% │     $1.00 │",
    "│ (30m)                    │                 │               │           │           │           │",
    "├──────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 01/02, 01:30 PM-03:00 PM │ (inactive)      │ -             │         - │         - │         - │",
    "│ (1h gap)                 │                 │               │           │           │           │",
    "├──────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 01/02, 03:00 PM          │                 │ - sonnet-4    │     2,000 │    100.0% │     $1.30 │",
    "│ (20m)                    │                 │               │           │           │           │",
    "└──────────────────────────┴─────────────────┴───────────────┴───────────┴───────────┴───────────┘",
]) + "\n"

GAP_TABLE_NO_COST = "\n".join([
    "┌──────────────────────────────────────────────────────┬─────────────────┬───────────────┬───────────┬───────────┐",
    "│ Block Start                                          │ Duration/Status │ Models        │    Tokens │         % │",
    "├──────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ 1/2/2026, 8:00:00 AM (30m)                           │                 │ - sonnet-4    │     2,000 │    100.0% │",
    "├──────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ 1/2/2026, 1:30:00 PM - 1/2/2026, 3:00:00 PM (1h gap) │ (inactive)      │ -             │         - │         - │",
    "├──────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ 1/2/2026, 3:00:00 PM (20m)                           │                 │ - sonnet-4    │     2,000 │    100.0% │",
    "└──────────────────────────────────────────────────────┴─────────────────┴───────────────┴───────────┴───────────┘",
]) + "\n"

ACTIVE_TABLE_DEFAULT = "\n".join([
    "┌───────────────────────────────────────────────────────┬─────────────────┬───────────────┬───────────┬───────────┬───────────┐",
    "│ Block Start                                           │ Duration/Status │ Models        │    Tokens │         % │      Cost │",
    "├───────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 1/1/2026, 8:00:00 AM (30m)                            │                 │ - sonnet-4    │     3,000 │    100.0% │     $2.00 │",
    "├───────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 1/1/2026, 1:30:00 PM - 1/2/2026, 8:00:00 AM (18h gap) │ (inactive)      │ -             │         - │         - │         - │",
    "├───────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 1/2/2026, 8:00:00 AM (4h 0m elapsed, 1h 0m remaining) │ ACTIVE          │ - sonnet-4    │     1,300 │     43.3% │     $1.00 │",
    "├───────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│                          (assuming 3,000 token limit) │ REMAINING       │               │     1,700 │     56.7% │           │",
    "├───────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│                          (assuming current burn rate) │ PROJECTED       │               │     3,900 │    130.0% │     $3.00 │",
    "└───────────────────────────────────────────────────────┴─────────────────┴───────────────┴───────────┴───────────┴───────────┘",
]) + "\n"

ACTIVE_TABLE_COMPACT = "\n".join([
    "┌──────────────────────────────┬─────────────────┬───────────────┬───────────┬───────────┬───────────┐",
    "│ Block Start                  │ Duration/Status │ Models        │    Tokens │         % │      Cost │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 01/01, 08:00 AM              │                 │ - sonnet-4    │     3,000 │    100.0% │     $2.00 │",
    "│ (30m)                        │                 │               │           │           │           │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 01/01, 01:30 PM-08:00 AM     │ (inactive)      │ -             │         - │         - │         - │",
    "│ (18h gap)                    │                 │               │           │           │           │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 01/02, 08:00 AM              │ ACTIVE          │ - sonnet-4    │     1,300 │     43.3% │     $1.00 │",
    "│ (4h0m/1h0m)                  │                 │               │           │           │           │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ (assuming 3,000 token limit) │ REMAINING       │               │     1,700 │     56.7% │           │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ (assuming current burn rate) │ PROJECTED       │               │     3,900 │    130.0% │     $3.00 │",
    "└──────────────────────────────┴─────────────────┴───────────────┴───────────┴───────────┴───────────┘",
]) + "\n"

ACTIVE_TABLE_COMPACT_NO_COST = "\n".join([
    "┌──────────────────────────────┬─────────────────┬───────────────┬───────────┬───────────┐",
    "│ Block Start                  │ Duration/Status │ Models        │    Tokens │         % │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ 01/01, 08:00 AM              │                 │ - sonnet-4    │     3,000 │    100.0% │",
    "│ (30m)                        │                 │               │           │           │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ 01/01, 01:30 PM-08:00 AM     │ (inactive)      │ -             │         - │         - │",
    "│ (18h gap)                    │                 │               │           │           │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ 01/02, 08:00 AM              │ ACTIVE          │ - sonnet-4    │     1,300 │     43.3% │",
    "│ (4h0m/1h0m)                  │                 │               │           │           │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ (assuming 3,000 token limit) │ REMAINING       │               │     1,700 │     56.7% │",
    "├──────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ (assuming current burn rate) │ PROJECTED       │               │     3,900 │    130.0% │",
    "└──────────────────────────────┴─────────────────┴───────────────┴───────────┴───────────┘",
]) + "\n"

PROJECTION_TABLE = "\n".join([
    "┌─────────────────────────────────────────────────────────┬─────────────────┬───────────────┬───────────┬───────────┐",
    "│ Block Start                                             │ Duration/Status │ Models        │    Tokens │      Cost │",
    "├─────────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ 1/2/2026, 8:00:00 AM (1h 23m elapsed, 3h 37m remaining) │ ACTIVE          │ - sonnet-4    │     1,300 │     $0.75 │",
    "├─────────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│                            (assuming current burn rate) │ PROJECTED       │               │     8,353 │     $4.82 │",
    "└─────────────────────────────────────────────────────────┴─────────────────┴───────────────┴───────────┴───────────┘",
]) + "\n"

SINGLE_ENTRY_TABLE = "\n".join([
    "┌───────────────────────────────────────────────────────┬─────────────────┬───────────────┬───────────┬───────────┐",
    "│ Block Start                                           │ Duration/Status │ Models        │    Tokens │      Cost │",
    "├───────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┤",
    "│ 1/2/2026, 8:00:00 AM (4h 0m elapsed, 1h 0m remaining) │ ACTIVE          │ - sonnet-4    │     1,200 │     $0.50 │",
    "└───────────────────────────────────────────────────────┴─────────────────┴───────────────┴───────────┴───────────┘",
]) + "\n"

SINGLE_ENTRY_ACTIVE_DETAIL = "\n".join([
    "Block Started:   2026-01-02 08:00:00",
    "Time Elapsed:    4h 0m",
    "Time Remaining:  1h 0m",
    "",
    "Current Usage:",
    "  Input Tokens:     1,000",
    "  Output Tokens:    200",
    "  Total Cost:       $0.50",
]) + "\n"

ACTIVE_DETAIL_NO_COST_LIMIT = "\n".join([
    "Block Started:   2026-01-02 08:00:00",
    "Time Elapsed:    4h 0m",
    "Time Remaining:  1h 0m",
    "",
    "Current Usage:",
    "  Input Tokens:     800",
    "  Output Tokens:    100",
    "",
    "Burn Rate:",
    "  Tokens/minute:    43",
    "",
    "Projected Usage (if current rate continues):",
    "  Total Tokens:     3,900",
    "",
    "Token Limit Status:",
    "  Limit:            4,500 tokens",
    "  Current Usage:    1,300 (28.9%)",
    "  Remaining:        3,200 tokens",
    "  Projected Usage:  86.7% WARNING",
]) + "\n"


def claude_record(
    timestamp,
    *,
    session="session-a",
    message=None,
    model=MODEL,
    input_tokens=100,
    output_tokens=0,
    cache_creation=0,
    cache_read=0,
    cost=0.1,
):
    if message is None:
        message = f"message-{timestamp}-{input_tokens}-{output_tokens}-{cost}"
    return json.dumps(
        {
            "type": "assistant",
            "timestamp": timestamp,
            "sessionId": session,
            "requestId": f"request-{message}",
            "version": "2.0.14",
            "message": {
                "role": "assistant",
                "id": message,
                "model": model,
                "usage": {
                    "input_tokens": input_tokens,
                    "output_tokens": output_tokens,
                    "cache_creation_input_tokens": cache_creation,
                    "cache_read_input_tokens": cache_read,
                },
            },
            "costUSD": cost,
        },
        separators=(",", ":"),
    )


class BlocksFixture:
    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(prefix="ccusage-blocks-")
        self.root = Path(self._directory.name).resolve()
        for relative in HERMETIC_DIRS:
            (self.root / relative).mkdir(parents=True, exist_ok=True)

    def cleanup(self):
        self._directory.cleanup()

    def path(self, relative):
        path = self.root / relative
        if not path.resolve().is_relative_to(self.root):
            raise ValueError(f"invalid fixture path {relative}")
        return path

    def directory(self, relative):
        path = self.path(relative)
        path.mkdir(parents=True, exist_ok=True)
        return path.resolve()

    def write_records(self, relative, lines):
        path = self.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("\n".join(lines), encoding="utf-8")
        return path.resolve()


def run_command(fixture, args, *, env=None):
    root = fixture.root
    environment = {
        "HOME": str(root / "home"),
        "USERPROFILE": str(root / "home"),
        "XDG_CONFIG_HOME": str(root / "xdg-config"),
        "XDG_DATA_HOME": str(root / "xdg-data"),
        "XDG_CACHE_HOME": str(root / "xdg-cache"),
        "TMPDIR": str(root / "tmp"),
        "CLAUDE_CONFIG_DIR": str(root / "claude"),
        "TZ": "UTC",
        "NO_COLOR": "1",
        "DO_NOT_TRACK": "1",
        "CCUSAGE_TELEMETRY_DISABLED": "1",
        "CCUSAGE_TEST_NOW": TEST_NOW,
        "LOG_LEVEL": "0",
        "COLUMNS": "200",
    }
    if "TZDIR" in os.environ:
        environment["TZDIR"] = os.environ["TZDIR"]
    if env:
        for key, value in env.items():
            if value is None:
                environment.pop(key, None)
            else:
                environment[key] = str(value)
    return subprocess.run(
        [str(BINARY), *[str(arg) for arg in args]],
        cwd=root / "cwd",
        env=environment,
        input=b"",
        capture_output=True,
        timeout=60,
    )


def stdout_text(result):
    return result.stdout.decode("utf-8")


def stderr_text(result):
    return result.stderr.decode("utf-8", errors="replace")


def collect_keys(value):
    keys = set()
    if isinstance(value, dict):
        for key, child in value.items():
            keys.add(key)
            keys.update(collect_keys(child))
    elif isinstance(value, list):
        for child in value:
            keys.update(collect_keys(child))
    return keys


def parsed_blocks(test, result):
    test.assertEqual(result.returncode, 0, stderr_text(result))
    test.assertEqual(stderr_text(result), "")
    return json.loads(stdout_text(result))["blocks"]


def block_labels(blocks):
    return [(block["id"], block["isGap"]) for block in blocks]


def seed_gaps(fixture):
    fixture.write_records(
        "claude/projects/project-a/session-a.jsonl",
        [
            claude_record(
                "2026-01-02T08:00:00.000Z",
                message="gap-0800",
                input_tokens=1000,
                cost=0.5,
            ),
            claude_record(
                "2026-01-02T08:30:00.000Z",
                message="gap-0830",
                input_tokens=500,
                output_tokens=500,
                cost=0.5,
            ),
            claude_record(
                "2026-01-02T15:00:00.000Z",
                message="gap-1500",
                input_tokens=1000,
                cost=0.6,
            ),
            claude_record(
                "2026-01-02T15:20:00.000Z",
                message="gap-1520",
                input_tokens=400,
                output_tokens=600,
                cost=0.7,
            ),
        ],
    )


def seed_active(fixture):
    fixture.write_records(
        "claude/projects/project-a/session-a.jsonl",
        [
            claude_record(
                "2026-01-01T08:00:00.000Z",
                message="active-old-0800",
                input_tokens=2000,
                cost=1.0,
            ),
            claude_record(
                "2026-01-01T08:30:00.000Z",
                message="active-old-0830",
                input_tokens=1000,
                cost=1.0,
            ),
            claude_record(
                "2026-01-02T08:00:00.000Z",
                message="active-0800",
                input_tokens=600,
                cache_read=200,
                cost=0.5,
            ),
            claude_record(
                "2026-01-02T08:30:00.000Z",
                message="active-0830",
                input_tokens=200,
                output_tokens=100,
                cache_read=200,
                cost=0.5,
            ),
        ],
    )


def seed_recent(fixture):
    fixture.write_records(
        "claude/projects/project-a/session-a.jsonl",
        [
            claude_record("2026-01-05T08:00:00.000Z", input_tokens=500, cost=0.1),
            claude_record("2026-01-05T08:30:00.000Z", input_tokens=500, cost=0.1),
            claude_record("2026-01-07T06:00:00.000Z", input_tokens=500, cost=0.2),
            claude_record("2026-01-07T06:10:00.000Z", input_tokens=500, cost=0.2),
            claude_record("2026-01-07T12:00:00.000Z", input_tokens=500, cost=0.3),
            claude_record("2026-01-07T12:10:00.000Z", input_tokens=500, cost=0.3),
            claude_record("2026-01-09T10:00:00.000Z", input_tokens=500, cost=0.4),
            claude_record("2026-01-09T10:30:00.000Z", input_tokens=500, cost=0.4),
        ],
    )


def seed_filters(fixture):
    fixture.write_records(
        "claude/projects/project-a/session-a.jsonl",
        [
            claude_record("2026-01-01T23:10:00.000Z", input_tokens=100, cost=0.1),
            claude_record("2026-01-02T05:00:00.000Z", input_tokens=200, cost=0.2),
            claude_record("2026-01-02T23:30:00.000Z", input_tokens=300, cost=0.3),
            claude_record("2026-01-03T00:20:00.000Z", input_tokens=400, cost=0.4),
            claude_record("2026-01-03T10:00:00.000Z", input_tokens=500, cost=0.5),
        ],
    )


def seed_single_active_block(fixture):
    fixture.write_records(
        "claude/projects/project-a/session-a.jsonl",
        [
            claude_record(
                "2026-01-02T08:00:00.000Z",
                message="single-0800",
                input_tokens=600,
                cache_read=200,
                cost=0.5,
            ),
            claude_record(
                "2026-01-02T08:30:00.000Z",
                message="single-0830",
                input_tokens=200,
                output_tokens=100,
                cache_read=200,
                cost=0.5,
            ),
        ],
    )


class BlocksTestCase(unittest.TestCase):
    def fixture(self):
        fixture = BlocksFixture()
        self.addCleanup(fixture.cleanup)
        return fixture


class RollingWindowContractTests(BlocksTestCase):
    def test_long_pauses_create_gap_blocks_between_completed_windows(self):
        fixture = self.fixture()
        seed_gaps(fixture)
        now = "2026-01-02T23:00:00Z"
        blocks = parsed_blocks(
            self,
            run_command(fixture, BLOCKS + ["--json"], env={"CCUSAGE_TEST_NOW": now}),
        )
        self.assertEqual(
            [block["id"] for block in blocks],
            [
                "2026-01-02T08:00:00.000Z",
                "gap-2026-01-02T13:30:00.000Z",
                "2026-01-02T15:00:00.000Z",
            ],
        )
        self.assertEqual([block["isGap"] for block in blocks], [False, True, False])
        first, gap, second = blocks
        self.assertEqual(
            {key: first[key] for key in [
                "startTime",
                "endTime",
                "actualEndTime",
                "isActive",
                "isGap",
                "entries",
                "totalTokens",
                "tokenCounts",
                "models",
                "burnRate",
                "projection",
            ]},
            {
                "startTime": "2026-01-02T08:00:00.000Z",
                "endTime": "2026-01-02T13:00:00.000Z",
                "actualEndTime": "2026-01-02T08:30:00.000Z",
                "isActive": False,
                "isGap": False,
                "entries": 2,
                "totalTokens": 2000,
                "tokenCounts": {
                    "inputTokens": 1500,
                    "outputTokens": 500,
                    "cacheCreationInputTokens": 0,
                    "cacheReadInputTokens": 0,
                },
                "models": [MODEL],
                "burnRate": None,
                "projection": None,
            },
        )
        self.assertAlmostEqual(first["costUSD"], 1.0)
        self.assertEqual(
            gap,
            {
                "id": "gap-2026-01-02T13:30:00.000Z",
                "startTime": "2026-01-02T13:30:00.000Z",
                "endTime": "2026-01-02T15:00:00.000Z",
                "actualEndTime": None,
                "isActive": False,
                "isGap": True,
                "entries": 0,
                "tokenCounts": {
                    "inputTokens": 0,
                    "outputTokens": 0,
                    "cacheCreationInputTokens": 0,
                    "cacheReadInputTokens": 0,
                },
                "totalTokens": 0,
                "costUSD": 0,
                "models": [],
                "burnRate": None,
                "projection": None,
            },
        )
        self.assertEqual(second["startTime"], "2026-01-02T15:00:00.000Z")
        self.assertEqual(second["endTime"], "2026-01-02T20:00:00.000Z")
        self.assertEqual(second["actualEndTime"], "2026-01-02T15:20:00.000Z")
        self.assertFalse(second["isActive"])
        self.assertEqual(second["entries"], 2)
        self.assertEqual(second["totalTokens"], 2000)
        self.assertEqual(
            second["tokenCounts"],
            {
                "inputTokens": 1400,
                "outputTokens": 600,
                "cacheCreationInputTokens": 0,
                "cacheReadInputTokens": 0,
            },
        )
        self.assertAlmostEqual(second["costUSD"], 1.3)
        self.assertNotIn("tokenLimitStatus", first)
        self.assertNotIn("tokenLimitStatus", gap)
        self.assertNotIn("tokenLimitStatus", second)

        descending = parsed_blocks(
            self,
            run_command(
                fixture,
                BLOCKS + ["--json", "--order", "desc"],
                env={"CCUSAGE_TEST_NOW": now},
            ),
        )
        self.assertEqual(
            block_labels(descending),
            list(reversed(block_labels(blocks))),
        )

    def test_pause_boundaries_and_fractional_session_lengths(self):
        cases = [
            (
                "exact default five-hour pause",
                ["2026-01-02T10:00:00.000Z", "2026-01-02T15:00:00.000Z"],
                ["--session-length", "5"],
                [("2026-01-02T10:00:00.000Z", "2026-01-02T10:00:00.000Z", "2026-01-02T15:00:00.000Z", "2026-01-02T15:00:00.000Z", 2, False)],
            ),
            (
                "one millisecond longer than session",
                ["2026-01-02T10:00:00.000Z", "2026-01-02T15:00:00.001Z"],
                ["--session-length", "5"],
                [
                    ("2026-01-02T10:00:00.000Z", "2026-01-02T10:00:00.000Z", "2026-01-02T15:00:00.000Z", "2026-01-02T10:00:00.000Z", 1, False),
                    ("gap-2026-01-02T15:00:00.000Z", "2026-01-02T15:00:00.000Z", "2026-01-02T15:00:00.001Z", None, 0, True),
                    ("2026-01-02T15:00:00.000Z", "2026-01-02T15:00:00.000Z", "2026-01-02T20:00:00.000Z", "2026-01-02T15:00:00.001Z", 1, False),
                ],
            ),
            (
                "fractional session length",
                ["2026-01-02T10:00:00.000Z", "2026-01-02T12:00:00.000Z"],
                ["--session-length", "1.5"],
                [
                    ("2026-01-02T10:00:00.000Z", "2026-01-02T10:00:00.000Z", "2026-01-02T11:30:00.000Z", "2026-01-02T10:00:00.000Z", 1, False),
                    ("gap-2026-01-02T11:30:00.000Z", "2026-01-02T11:30:00.000Z", "2026-01-02T12:00:00.000Z", None, 0, True),
                    ("2026-01-02T12:00:00.000Z", "2026-01-02T12:00:00.000Z", "2026-01-02T13:30:00.000Z", "2026-01-02T12:00:00.000Z", 1, False),
                ],
            ),
            (
                "exact two-hour short option",
                ["2026-01-02T10:00:00.000Z", "2026-01-02T12:00:00.000Z"],
                ["-n", "2"],
                [("2026-01-02T10:00:00.000Z", "2026-01-02T10:00:00.000Z", "2026-01-02T12:00:00.000Z", "2026-01-02T12:00:00.000Z", 2, False)],
            ),
        ]
        for label, timestamps, extra, expected in cases:
            with self.subTest(case=label):
                fixture = self.fixture()
                fixture.write_records(
                    "claude/projects/project-a/session-a.jsonl",
                    [
                        claude_record(timestamps[0], message="first", input_tokens=10, cost=0.1),
                        claude_record(timestamps[1], message="second", input_tokens=20, cost=0.2),
                    ],
                )
                blocks = parsed_blocks(
                    self,
                    run_command(
                        fixture,
                        BLOCKS + ["--json", *extra],
                        env={"CCUSAGE_TEST_NOW": "2026-01-02T21:00:00Z"},
                    ),
                )
                observed = [
                    (
                        block["id"],
                        block["startTime"],
                        block["endTime"],
                        block["actualEndTime"],
                        block["entries"],
                        block["isGap"],
                    )
                    for block in blocks
                ]
                self.assertEqual(observed, expected)
                self.assertEqual(
                    sum(block["totalTokens"] for block in blocks if not block["isGap"]),
                    30,
                )
                for block in blocks:
                    if block["isGap"]:
                        self.assertEqual(block["totalTokens"], 0)
                        self.assertFalse(block["isActive"])
                        self.assertIsNone(block["projection"])


class ActiveAndRecentContractTests(BlocksTestCase):
    def test_active_filter_and_empty_states(self):
        fixture = self.fixture()
        seed_active(fixture)
        active = parsed_blocks(
            self,
            run_command(fixture, BLOCKS + ["--json", "--active"]),
        )
        self.assertEqual(len(active), 1)
        self.assertEqual(active[0]["id"], "2026-01-02T08:00:00.000Z")
        self.assertTrue(active[0]["isActive"])
        self.assertNotIn("tokenLimitStatus", active[0])

        active_max = parsed_blocks(
            self,
            run_command(
                fixture,
                BLOCKS + ["--json", "--active", "--token-limit", "max"],
            ),
        )
        self.assertEqual(len(active_max), 1)
        self.assertNotIn("tokenLimitStatus", active_max[0])

        active_limited = parsed_blocks(
            self,
            run_command(
                fixture,
                BLOCKS + ["--json", "--active", "--token-limit", "4500"],
            ),
        )
        self.assertEqual(
            active_limited[0]["tokenLimitStatus"],
            {
                "limit": 4500,
                "projectedUsage": 3900,
                "percentUsed": 86.66666666666667,
                "status": "warning",
            },
        )
        unmarked = parsed_blocks(
            self,
            run_command(fixture, BLOCKS + ["--json"]),
        )
        for block in unmarked:
            self.assertNotIn("tokenLimitStatus", block)

        filtered_out = run_command(
            fixture,
            BLOCKS + ["--active", "--since", "20260103"],
        )
        self.assertEqual(filtered_out.returncode, 0, stderr_text(filtered_out))
        self.assertEqual(stdout_text(filtered_out), "No active session block found.\n")
        self.assertEqual(stderr_text(filtered_out), "")
        filtered_json = parsed_blocks(
            self,
            run_command(
                fixture,
                BLOCKS + ["--active", "--since", "20260103", "--json"],
            ),
        )
        self.assertEqual(filtered_json, [])

        empty = self.fixture()
        empty.directory("claude/projects")
        empty_table = run_command(empty, BLOCKS)
        self.assertEqual(empty_table.returncode, 0, stderr_text(empty_table))
        self.assertEqual(empty_table.stdout, b"")
        self.assertEqual(stderr_text(empty_table), "No Claude usage data found.\n")
        empty_json = run_command(empty, BLOCKS + ["--json"])
        self.assertEqual(empty_json.returncode, 0, stderr_text(empty_json))
        self.assertEqual(stderr_text(empty_json), "")
        self.assertEqual(json.loads(stdout_text(empty_json)), {"blocks": []})
        empty_active = run_command(empty, BLOCKS + ["--active"])
        self.assertEqual(empty_active.returncode, 0, stderr_text(empty_active))
        self.assertEqual(stdout_text(empty_active), "No active session block found.\n")
        self.assertEqual(stderr_text(empty_active), "")
        empty_active_json = run_command(empty, BLOCKS + ["--active", "--json"])
        self.assertEqual(empty_active_json.returncode, 0, stderr_text(empty_active_json))
        self.assertEqual(stderr_text(empty_active_json), "")
        self.assertEqual(json.loads(stdout_text(empty_active_json)), {"blocks": []})

    def test_active_boundaries_and_projection_requires_distinct_timestamps(self):
        fixture = self.fixture()
        fixture.write_records(
            "claude/projects/project-a/session-a.jsonl",
            [
                claude_record("2026-01-02T08:00:00.000Z", message="m0800", cost=0.5),
                claude_record("2026-01-02T09:00:00.000Z", message="m0900", cost=0.5),
            ],
        )
        for now, expected_active in [
            ("2026-01-02T12:59:59Z", True),
            ("2026-01-02T13:00:00Z", False),
            ("2026-01-02T13:59:59Z", False),
        ]:
            with self.subTest(now=now):
                block = parsed_blocks(
                    self,
                    run_command(
                        fixture,
                        BLOCKS + ["--json"],
                        env={"CCUSAGE_TEST_NOW": now},
                    ),
                )[0]
                self.assertEqual(block["isActive"], expected_active)
                if not expected_active:
                    self.assertIsNone(block["burnRate"])
                    self.assertIsNone(block["projection"])

        single = self.fixture()
        single.write_records(
            "claude/projects/project-a/session-a.jsonl",
            [
                claude_record(
                    "2026-01-02T08:00:00.000Z",
                    message="single",
                    input_tokens=1000,
                    output_tokens=200,
                    cost=0.5,
                )
            ],
        )
        single_block = parsed_blocks(
            self,
            run_command(
                single,
                BLOCKS + ["--json", "--token-limit", "5000"],
            ),
        )[0]
        self.assertTrue(single_block["isActive"])
        self.assertIsNone(single_block["burnRate"])
        self.assertIsNone(single_block["projection"])
        self.assertNotIn("tokenLimitStatus", single_block)
        table = run_command(single, BLOCKS)
        self.assertEqual(table.returncode, 0, stderr_text(table))
        self.assertEqual(stderr_text(table), "")
        self.assertEqual(stdout_text(table), SINGLE_ENTRY_TABLE)
        detail = run_command(
            single,
            BLOCKS + ["--active", "--token-limit", "5000"],
        )
        self.assertEqual(detail.returncode, 0, stderr_text(detail))
        self.assertEqual(stderr_text(detail), "")
        self.assertEqual(stdout_text(detail), SINGLE_ENTRY_ACTIVE_DETAIL)

        same_time = self.fixture()
        same_time.write_records(
            "claude/projects/project-a/session-a.jsonl",
            [
                claude_record(
                    "2026-01-02T08:00:00.000Z",
                    message="same-m1",
                    input_tokens=500,
                    cost=0.5,
                ),
                claude_record(
                    "2026-01-02T08:00:00.000Z",
                    message="same-m2",
                    input_tokens=500,
                    cost=0.5,
                ),
            ],
        )
        same_block = parsed_blocks(
            self,
            run_command(same_time, BLOCKS + ["--json"]),
        )[0]
        self.assertTrue(same_block["isActive"])
        self.assertEqual(same_block["entries"], 2)
        self.assertEqual(same_block["totalTokens"], 1000)
        self.assertIsNone(same_block["burnRate"])
        self.assertIsNone(same_block["projection"])

    def test_recent_keeps_cutoff_boundary_and_active_blocks(self):
        fixture = self.fixture()
        seed_recent(fixture)
        now = "2026-01-10T12:00:00Z"
        all_blocks = parsed_blocks(
            self,
            run_command(fixture, BLOCKS + ["--json"], env={"CCUSAGE_TEST_NOW": now}),
        )
        self.assertEqual(
            block_labels(all_blocks),
            [
                ("2026-01-05T08:00:00.000Z", False),
                ("gap-2026-01-05T13:30:00.000Z", True),
                ("2026-01-07T06:00:00.000Z", False),
                ("gap-2026-01-07T11:10:00.000Z", True),
                ("2026-01-07T12:00:00.000Z", False),
                ("gap-2026-01-07T17:10:00.000Z", True),
                ("2026-01-09T10:00:00.000Z", False),
            ],
        )
        recent = run_command(
            fixture,
            BLOCKS + ["--json", "--recent"],
            env={"CCUSAGE_TEST_NOW": now},
        )
        recent_blocks = parsed_blocks(self, recent)
        self.assertEqual(
            block_labels(recent_blocks),
            [
                ("2026-01-07T12:00:00.000Z", False),
                ("gap-2026-01-07T17:10:00.000Z", True),
                ("2026-01-09T10:00:00.000Z", False),
            ],
        )
        alias = run_command(
            fixture,
            ["blocks", "--offline", "--timezone", "UTC", "--json", "-r"],
            env={"CCUSAGE_TEST_NOW": now},
        )
        self.assertEqual(alias.returncode, 0, stderr_text(alias))
        self.assertEqual(alias.stderr, recent.stderr)
        self.assertEqual(alias.stdout, recent.stdout)

        old_active = self.fixture()
        old_active.write_records(
            "claude/projects/project-a/session-a.jsonl",
            [
                claude_record("2026-01-05T08:00:00.000Z", input_tokens=500, cost=0.1),
                claude_record("2026-01-05T08:30:00.000Z", input_tokens=500, cost=0.1),
            ],
        )
        retained = parsed_blocks(
            self,
            run_command(
                old_active,
                BLOCKS + ["--json", "--recent", "--session-length", "200"],
                env={"CCUSAGE_TEST_NOW": now},
            ),
        )
        self.assertEqual(len(retained), 1)
        self.assertEqual(retained[0]["id"], "2026-01-05T08:00:00.000Z")
        self.assertTrue(retained[0]["isActive"])
        self.assertEqual(retained[0]["endTime"], "2026-01-13T16:00:00.000Z")
        self.assertIsNotNone(retained[0]["projection"])


class ProjectedBurnContractTests(BlocksTestCase):
    def test_projection_uses_full_token_burn_and_rounds_half_away_from_zero(self):
        fixture = self.fixture()
        fixture.write_records(
            "claude/projects/project-a/session-a.jsonl",
            [
                claude_record(
                    "2026-01-02T08:00:00.000Z",
                    message="burn-0800",
                    input_tokens=300,
                    output_tokens=100,
                    cache_creation=200,
                    cache_read=400,
                    cost=0.5,
                ),
                claude_record(
                    "2026-01-02T08:40:00.000Z",
                    message="burn-0840",
                    input_tokens=100,
                    output_tokens=50,
                    cache_creation=0,
                    cache_read=150,
                    cost=0.25,
                ),
            ],
        )
        now = "2026-01-02T09:23:00Z"
        blocks = parsed_blocks(
            self,
            run_command(fixture, BLOCKS + ["--json"], env={"CCUSAGE_TEST_NOW": now}),
        )
        self.assertEqual(len(blocks), 1)
        block = blocks[0]
        self.assertTrue(block["isActive"])
        self.assertEqual(block["entries"], 2)
        self.assertEqual(block["totalTokens"], 1300)
        self.assertEqual(
            block["tokenCounts"],
            {
                "inputTokens": 400,
                "outputTokens": 150,
                "cacheCreationInputTokens": 200,
                "cacheReadInputTokens": 550,
            },
        )
        self.assertAlmostEqual(block["burnRate"]["tokensPerMinute"], 32.5)
        self.assertAlmostEqual(block["burnRate"]["tokensPerMinuteForIndicator"], 13.75)
        self.assertAlmostEqual(block["burnRate"]["costPerHour"], 1.125)
        self.assertEqual(block["projection"]["remainingMinutes"], 217)
        self.assertEqual(block["projection"]["totalTokens"], 8353)
        self.assertAlmostEqual(block["projection"]["totalCost"], 4.82)
        self.assertNotIn("tokenLimitStatus", block)

        detail = run_command(
            fixture,
            BLOCKS + ["--active"],
            env={"CCUSAGE_TEST_NOW": now},
        )
        self.assertEqual(detail.returncode, 0, stderr_text(detail))
        self.assertEqual(stderr_text(detail), "")
        output = stdout_text(detail)
        for line in [
            "Block Started:   2026-01-02 08:00:00",
            "Time Elapsed:    1h 23m",
            "Time Remaining:  3h 37m",
            "  Input Tokens:     400",
            "  Output Tokens:    150",
            "  Total Cost:       $0.75",
            "Burn Rate:",
            "  Tokens/minute:    33",
            "  Cost/hour:        $1.12",
            "Projected Usage (if current rate continues):",
            "  Total Tokens:     8,353",
            "  Total Cost:       $4.82",
        ]:
            self.assertIn(line + "\n", output)
        self.assertNotIn("Token Limit Status", output)

        table = run_command(
            fixture,
            BLOCKS,
            env={"CCUSAGE_TEST_NOW": now},
        )
        self.assertEqual(table.returncode, 0, stderr_text(table))
        self.assertEqual(stderr_text(table), "")
        self.assertEqual(stdout_text(table), PROJECTION_TABLE)


class TokenLimitContractTests(BlocksTestCase):
    def test_default_max_limit_and_explicit_max_marking(self):
        fixture = self.fixture()
        seed_active(fixture)
        table = run_command(fixture, BLOCKS)
        self.assertEqual(table.returncode, 0, stderr_text(table))
        self.assertEqual(stderr_text(table), "")
        self.assertEqual(stdout_text(table), ACTIVE_TABLE_DEFAULT)

        unmarked = parsed_blocks(
            self,
            run_command(fixture, BLOCKS + ["--json"]),
        )
        for block in unmarked:
            self.assertNotIn("tokenLimitStatus", block)

        explicit_max = parsed_blocks(
            self,
            run_command(
                fixture,
                BLOCKS + ["--json", "--token-limit", "max"],
            ),
        )
        self.assertEqual(len(explicit_max), 3)
        self.assertNotIn("tokenLimitStatus", explicit_max[0])
        self.assertNotIn("tokenLimitStatus", explicit_max[1])
        self.assertEqual(
            explicit_max[2]["tokenLimitStatus"],
            {
                "limit": 3000,
                "projectedUsage": 3900,
                "percentUsed": 130.0,
                "status": "exceeds",
            },
        )

        explicit_number = parsed_blocks(
            self,
            run_command(
                fixture,
                BLOCKS + ["--json", "--token-limit", "4500"],
            ),
        )
        self.assertEqual(
            explicit_number[2]["tokenLimitStatus"],
            {
                "limit": 4500,
                "projectedUsage": 3900,
                "percentUsed": 86.66666666666667,
                "status": "warning",
            },
        )

    def test_max_requires_completed_block_and_recalculates_after_filters(self):
        active_only = self.fixture()
        seed_single_active_block(active_only)
        max_only = parsed_blocks(
            self,
            run_command(
                active_only,
                BLOCKS + ["--json", "--token-limit", "max"],
            ),
        )
        self.assertNotIn("tokenLimitStatus", max_only[0])
        numeric = parsed_blocks(
            self,
            run_command(
                active_only,
                BLOCKS + ["--json", "--token-limit", "5000"],
            ),
        )
        self.assertEqual(
            numeric[0]["tokenLimitStatus"],
            {
                "limit": 5000,
                "projectedUsage": 3900,
                "percentUsed": 78.0,
                "status": "ok",
            },
        )
        table = run_command(active_only, BLOCKS)
        self.assertEqual(table.returncode, 0, stderr_text(table))
        self.assertEqual(stderr_text(table), "")
        output = stdout_text(table)
        self.assertNotIn("%", output)
        self.assertNotIn("REMAINING", output)
        self.assertIn("PROJECTED", output)
        self.assertIn("3,900", output)

        recomputed = self.fixture()
        recomputed.write_records(
            "claude/projects/project-a/session-a.jsonl",
            [
                claude_record("2026-01-01T08:00:00.000Z", input_tokens=2000, cost=1.0),
                claude_record("2026-01-01T08:30:00.000Z", input_tokens=1000, cost=1.0),
                claude_record("2026-01-02T10:00:00.000Z", input_tokens=1500, cost=1.0),
                claude_record("2026-01-02T10:30:00.000Z", input_tokens=1000, cost=1.0),
                claude_record(
                    "2026-01-03T08:00:00.000Z",
                    message="recalc-0800",
                    input_tokens=600,
                    cache_read=200,
                    cost=0.5,
                ),
                claude_record(
                    "2026-01-03T08:30:00.000Z",
                    message="recalc-0830",
                    input_tokens=200,
                    output_tokens=100,
                    cache_read=200,
                    cost=0.5,
                ),
            ],
        )
        now = "2026-01-03T12:00:00Z"
        for extra, expected_limit in [
            ([], 3000),
            (["--since", "20260102"], 2500),
            (["--since", "20260103"], None),
        ]:
            with self.subTest(filters=extra):
                blocks = parsed_blocks(
                    self,
                    run_command(
                        recomputed,
                        BLOCKS + ["--json", "--token-limit", "max", *extra],
                        env={"CCUSAGE_TEST_NOW": now},
                    ),
                )
                active = [block for block in blocks if block["isActive"]]
                self.assertEqual(len(active), 1)
                self.assertTrue(active[0]["id"].startswith("2026-01-03T08:00:00"))
                if expected_limit is None:
                    self.assertNotIn("tokenLimitStatus", active[0])
                else:
                    self.assertEqual(
                        active[0]["tokenLimitStatus"],
                        {
                            "limit": expected_limit,
                            "projectedUsage": 3900,
                            "percentUsed": 3900 / expected_limit * 100.0,
                            "status": "exceeds",
                        },
                    )
        filtered_table = run_command(
            recomputed,
            BLOCKS + ["--since", "20260102"],
            env={"CCUSAGE_TEST_NOW": now},
        )
        self.assertEqual(filtered_table.returncode, 0, stderr_text(filtered_table))
        self.assertEqual(stderr_text(filtered_table), "")
        self.assertIn("(assuming 2,500 token limit)", stdout_text(filtered_table))

    def test_token_limit_status_thresholds_and_display_rounding(self):
        fixture = self.fixture()
        seed_active(fixture)
        for limit, percent, status in [
            (5000, 78.0, "ok"),
            (4875, 80.0, "ok"),
            (4874, 3900 / 4874 * 100.0, "warning"),
            (3900, 100.0, "warning"),
            (3899, 3900 / 3899 * 100.0, "exceeds"),
        ]:
            with self.subTest(limit=limit):
                blocks = parsed_blocks(
                    self,
                    run_command(
                        fixture,
                        BLOCKS + ["--json", "--token-limit", str(limit)],
                    ),
                )
                active = blocks[2]
                self.assertEqual(
                    active["tokenLimitStatus"]["limit"],
                    limit,
                )
                self.assertEqual(active["tokenLimitStatus"]["projectedUsage"], 3900)
                self.assertEqual(active["tokenLimitStatus"]["status"], status)
                self.assertAlmostEqual(
                    active["tokenLimitStatus"]["percentUsed"],
                    percent,
                    places=10,
                )

        for limit, current_line, remaining_line, projected_line in [
            (4875, "  Current Usage:    1,300 (26.7%)", "  Remaining:        3,575 tokens", "  Projected Usage:  80.0% OK"),
            (4874, "  Current Usage:    1,300 (26.7%)", "  Remaining:        3,574 tokens", "  Projected Usage:  80.0% WARNING"),
            (3900, "  Current Usage:    1,300 (33.3%)", "  Remaining:        2,600 tokens", "  Projected Usage:  100.0% WARNING"),
        ]:
            with self.subTest(detail_limit=limit):
                result = run_command(
                    fixture,
                    BLOCKS + ["--active", "--token-limit", str(limit)],
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stderr_text(result), "")
                output = stdout_text(result)
                self.assertIn(current_line + "\n", output)
                self.assertIn(remaining_line + "\n", output)
                self.assertIn(projected_line + "\n", output)


class CompactAndNoCostContractTests(BlocksTestCase):
    def test_compact_layout_for_gaps_and_active_blocks(self):
        gaps = self.fixture()
        seed_gaps(gaps)
        now = "2026-01-02T23:00:00Z"
        wide = run_command(gaps, BLOCKS, env={"CCUSAGE_TEST_NOW": now})
        self.assertEqual(wide.returncode, 0, stderr_text(wide))
        self.assertEqual(stderr_text(wide), "")
        self.assertEqual(stdout_text(wide), GAP_TABLE_WIDE)
        compact = run_command(gaps, BLOCKS + ["--compact"], env={"CCUSAGE_TEST_NOW": now})
        self.assertEqual(compact.returncode, 0, stderr_text(compact))
        self.assertEqual(stderr_text(compact), "")
        self.assertEqual(stdout_text(compact), GAP_TABLE_COMPACT)

        active = self.fixture()
        seed_active(active)
        compact_active = run_command(active, BLOCKS + ["--compact"])
        self.assertEqual(compact_active.returncode, 0, stderr_text(compact_active))
        self.assertEqual(stderr_text(compact_active), "")
        self.assertEqual(stdout_text(compact_active), ACTIVE_TABLE_COMPACT)
        compact_no_cost = run_command(
            active,
            BLOCKS + ["--compact", "--no-cost"],
        )
        self.assertEqual(compact_no_cost.returncode, 0, stderr_text(compact_no_cost))
        self.assertEqual(stderr_text(compact_no_cost), "")
        self.assertEqual(stdout_text(compact_no_cost), ACTIVE_TABLE_COMPACT_NO_COST)

        narrow = run_command(active, BLOCKS, env={"COLUMNS": "80"})
        self.assertEqual(narrow.returncode, 0, stderr_text(narrow))
        self.assertEqual(stderr_text(narrow), "")
        narrow_output = stdout_text(narrow)
        self.assertNotIn("01/02, 08:00 AM", narrow_output)
        self.assertIn("8:00:00 AM", narrow_output)

    def test_no_cost_strips_tables_json_and_active_detail_costs(self):
        gaps = self.fixture()
        seed_gaps(gaps)
        gap_table = run_command(
            gaps,
            BLOCKS + ["--no-cost"],
            env={"CCUSAGE_TEST_NOW": "2026-01-02T23:00:00Z"},
        )
        self.assertEqual(gap_table.returncode, 0, stderr_text(gap_table))
        self.assertEqual(stderr_text(gap_table), "")
        self.assertEqual(stdout_text(gap_table), GAP_TABLE_NO_COST)

        fixture = self.fixture()
        seed_active(fixture)
        json_result = run_command(
            fixture,
            BLOCKS + ["--json", "--no-cost"],
        )
        self.assertEqual(json_result.returncode, 0, stderr_text(json_result))
        self.assertEqual(stderr_text(json_result), "")
        report = json.loads(stdout_text(json_result))
        self.assertEqual(collect_keys(report) & COST_KEYS, set())
        active = report["blocks"][2]
        self.assertEqual(
            active["projection"],
            {"remainingMinutes": 60, "totalTokens": 3900},
        )
        self.assertEqual(active["burnRate"]["costPerHour"], 2.0)
        self.assertNotIn("costUSD", report["blocks"][0])
        self.assertNotIn("tokenLimitStatus", active)

        table = run_command(fixture, BLOCKS + ["--no-cost"])
        self.assertEqual(table.returncode, 0, stderr_text(table))
        self.assertEqual(stderr_text(table), "")
        output = stdout_text(table)
        self.assertNotIn("Cost", output)
        self.assertNotIn("$", output)
        self.assertIn("(assuming 3,000 token limit)", output)
        self.assertIn("REMAINING", output)
        self.assertIn("PROJECTED", output)
        self.assertIn("3,900", output)
        self.assertIn("130.0%", output)

        detail = run_command(
            fixture,
            BLOCKS + ["--active", "--no-cost", "--token-limit", "4500"],
        )
        self.assertEqual(detail.returncode, 0, stderr_text(detail))
        self.assertEqual(stderr_text(detail), "")
        self.assertEqual(stdout_text(detail), ACTIVE_DETAIL_NO_COST_LIMIT)


class FilterContractTests(BlocksTestCase):
    def test_date_window_filters_block_start_day_in_report_timezone(self):
        fixture = self.fixture()
        seed_filters(fixture)
        now = "2026-01-03T20:00:00Z"
        cases = [
            (
                "UTC since Jan 3",
                "UTC",
                "20260103",
                None,
                [
                    ("gap-2026-01-03T05:20:00.000Z", True),
                    ("2026-01-03T10:00:00.000Z", False),
                ],
            ),
            (
                "UTC single day Jan 3",
                "UTC",
                "20260103",
                "20260103",
                [
                    ("gap-2026-01-03T05:20:00.000Z", True),
                    ("2026-01-03T10:00:00.000Z", False),
                ],
            ),
            (
                "Tokyo since Jan 3",
                "Asia/Tokyo",
                "20260103",
                None,
                [
                    ("2026-01-02T23:00:00.000Z", False),
                    ("gap-2026-01-03T05:20:00.000Z", True),
                    ("2026-01-03T10:00:00.000Z", False),
                ],
            ),
            (
                "UTC Jan 2 only",
                "UTC",
                "20260102",
                "20260102",
                [
                    ("gap-2026-01-02T04:10:00.000Z", True),
                    ("2026-01-02T05:00:00.000Z", False),
                    ("gap-2026-01-02T10:00:00.000Z", True),
                    ("2026-01-02T23:00:00.000Z", False),
                ],
            ),
            (
                "Tokyo Jan 2 only",
                "Asia/Tokyo",
                "20260102",
                "20260102",
                [
                    ("2026-01-01T23:00:00.000Z", False),
                    ("gap-2026-01-02T04:10:00.000Z", True),
                    ("2026-01-02T05:00:00.000Z", False),
                    ("gap-2026-01-02T10:00:00.000Z", True),
                ],
            ),
        ]
        for label, timezone, since, until, expected in cases:
            with self.subTest(case=label):
                args = [
                    "claude",
                    "blocks",
                    "--offline",
                    "--timezone",
                    timezone,
                    "--json",
                    "--since",
                    since,
                ]
                if until is not None:
                    args += ["--until", until]
                blocks = parsed_blocks(
                    self,
                    run_command(
                        fixture,
                        args,
                        env={"CCUSAGE_TEST_NOW": now},
                    ),
                )
                self.assertEqual(block_labels(blocks), expected)

        spanning = parsed_blocks(
            self,
            run_command(
                fixture,
                BLOCKS + ["--json", "--since", "20260102", "--until", "20260102"],
                env={"CCUSAGE_TEST_NOW": now},
            ),
        )
        spanning_block = next(
            block for block in spanning
            if block["id"] == "2026-01-02T23:00:00.000Z"
        )
        self.assertEqual(spanning_block["entries"], 2)
        self.assertEqual(spanning_block["actualEndTime"], "2026-01-03T00:20:00.000Z")
        midnight = parsed_blocks(
            self,
            run_command(
                fixture,
                BLOCKS + ["--json", "--since", "20260103"],
                env={"CCUSAGE_TEST_NOW": now},
            ),
        )
        self.assertNotIn(
            "2026-01-02T23:00:00.000Z",
            [block["id"] for block in midnight],
        )
        tokyo_table = run_command(
            fixture,
            [
                "claude",
                "blocks",
                "--offline",
                "--timezone",
                "Asia/Tokyo",
                "--since",
                "20260103",
            ],
            env={"CCUSAGE_TEST_NOW": now},
        )
        self.assertEqual(tokyo_table.returncode, 0, stderr_text(tokyo_table))
        self.assertEqual(stderr_text(tokyo_table), "")
        table_output = stdout_text(tokyo_table)
        self.assertIn("1/3/2026, 8:00:00 AM", table_output)
        self.assertNotIn("1/2/2026, 11:00:00 PM", table_output)

    def test_order_desc_composes_with_date_filters(self):
        fixture = self.fixture()
        seed_filters(fixture)
        now = "2026-01-03T20:00:00Z"
        cases = [
            (
                ["--timezone", "Asia/Tokyo", "--since", "20260103"],
                [
                    ("2026-01-03T10:00:00.000Z", False),
                    ("gap-2026-01-03T05:20:00.000Z", True),
                    ("2026-01-02T23:00:00.000Z", False),
                ],
            ),
            (
                ["--timezone", "UTC", "--since", "20260102", "--until", "20260102"],
                [
                    ("2026-01-02T23:00:00.000Z", False),
                    ("gap-2026-01-02T10:00:00.000Z", True),
                    ("2026-01-02T05:00:00.000Z", False),
                    ("gap-2026-01-02T04:10:00.000Z", True),
                ],
            ),
        ]
        for extra, expected in cases:
            with self.subTest(filters=extra):
                blocks = parsed_blocks(
                    self,
                    run_command(
                        fixture,
                        ["claude", "blocks", "--offline", *extra, "--json", "--order", "desc"],
                        env={"CCUSAGE_TEST_NOW": now},
                    ),
                )
                self.assertEqual(block_labels(blocks), expected)

    def test_project_filter_applies_before_block_grouping(self):
        fixture = self.fixture()
        fixture.write_records(
            "claude/projects/project-a/session-a.jsonl",
            [
                claude_record(
                    "2026-01-02T08:00:00.000Z",
                    message="project-a-0800",
                    input_tokens=100,
                    cost=0.5,
                )
            ],
        )
        fixture.write_records(
            "claude/projects/project-b/session-b.jsonl",
            [
                claude_record(
                    "2026-01-02T10:00:00.000Z",
                    message="project-b-1000",
                    input_tokens=200,
                    cost=0.7,
                )
            ],
        )
        now = "2026-01-02T18:00:00Z"
        unfiltered = parsed_blocks(
            self,
            run_command(fixture, BLOCKS + ["--json"], env={"CCUSAGE_TEST_NOW": now}),
        )
        self.assertEqual(len(unfiltered), 1)
        self.assertEqual(unfiltered[0]["id"], "2026-01-02T08:00:00.000Z")
        self.assertEqual(unfiltered[0]["entries"], 2)
        self.assertEqual(unfiltered[0]["totalTokens"], 300)
        self.assertAlmostEqual(unfiltered[0]["costUSD"], 1.2)
        for project, start, tokens, cost in [
            ("project-a", "2026-01-02T08:00:00.000Z", 100, 0.5),
            ("project-b", "2026-01-02T10:00:00.000Z", 200, 0.7),
        ]:
            with self.subTest(project=project):
                filtered = parsed_blocks(
                    self,
                    run_command(
                        fixture,
                        BLOCKS + ["--json", "--project", project],
                        env={"CCUSAGE_TEST_NOW": now},
                    ),
                )
                self.assertEqual(len(filtered), 1)
                self.assertEqual(filtered[0]["id"], start)
                self.assertEqual(filtered[0]["entries"], 1)
                self.assertEqual(filtered[0]["totalTokens"], tokens)
                self.assertAlmostEqual(filtered[0]["costUSD"], cost)


if __name__ == "__main__":
    unittest.main()
