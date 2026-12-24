"""Black-box reporting contracts for jq, colour, width, sections, projections and debug stderr."""

import json
import os
import re
import shutil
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
HELP_HINT = "\nRun 'ccusage --help' for usage.\n"
COMPACT_NOTICE = "\nRunning in Compact Mode\nExpand terminal width to see cache metrics and total tokens\n"
ANSI_ESCAPE = re.compile(r"\x1b\[[0-9;]*m")
COST_KEYS = {"cost", "totalCost", "costUSD", "storedCost"}
JQ = shutil.which("jq")
JQ_PATH = str(Path(JQ).parent) if JQ else None

DAILY = ["claude", "daily", "--offline", "--since", "20260102", "--until", "20260102"]
SESSION = ["claude", "session", "--offline", "--since", "20260102", "--until", "20260102"]
UNIFIED = ["daily", "--offline", "--since", "20260102", "--until", "20260102"]
BLOCKS = ["claude", "blocks", "--offline"]

BASIC_PLAIN_DAILY_TABLE = "\n".join([
    "┌────────────┬───────────────┬───────────┬───────────┬───────────────┬─────────────┬───────────────┬─────────────┐",
    "│ Date       │ Models        │     Input │    Output │  Cache Create │  Cache Read │  Total Tokens │  Cost (USD) │",
    "├────────────┼───────────────┼───────────┼───────────┼───────────────┼─────────────┼───────────────┼─────────────┤",
    "│ 2026-01-02 │ - opus-4      │     1,500 │     1,000 │           900 │      13,000 │        16,400 │       $3.75 │",
    "│            │ - sonnet-4    │           │           │               │             │               │             │",
    "├────────────┼───────────────┼───────────┼───────────┼───────────────┼─────────────┼───────────────┼─────────────┤",
    "│ Total      │               │     1,500 │     1,000 │           900 │      13,000 │        16,400 │       $3.75 │",
    "└────────────┴───────────────┴───────────┴───────────┴───────────────┴─────────────┴───────────────┴─────────────┘",
]) + "\n"

BASIC_COMPACT_DAILY_TABLE = "\n".join([
    "┌────────────┬───────────────┬───────────┬───────────┬─────────────┐",
    "│ Date       │ Models        │     Input │    Output │  Cost (USD) │",
    "├────────────┼───────────────┼───────────┼───────────┼─────────────┤",
    "│ 2026-01-02 │ - opus-4      │     1,500 │     1,000 │       $3.75 │",
    "│            │ - sonnet-4    │           │           │             │",
    "├────────────┼───────────────┼───────────┼───────────┼─────────────┤",
    "│ Total      │               │     1,500 │     1,000 │       $3.75 │",
    "└────────────┴───────────────┴───────────┴───────────┴─────────────┘",
]) + "\n"

BASIC_NARROW_DAILY_TABLE = "\n".join([
    "┌────────┬─────────┬─────────┬─────────┬─────────┬─────────┬─────────┬─────────┐",
    "│ Date   │ Models  │   Input │  Output │   Cache │   Cache │   Total │    Cost │",
    "│        │         │         │         │  Create │    Read │  Tokens │   (USD) │",
    "├────────┼─────────┼─────────┼─────────┼─────────┼─────────┼─────────┼─────────┤",
    "│ 2026   │ - opus… │   1,500 │   1,000 │     900 │  13,000 │  16,400 │   $3.75 │",
    "│ 01-02  │ - sonn… │         │         │         │         │         │         │",
    "├────────┼─────────┼─────────┼─────────┼─────────┼─────────┼─────────┼─────────┤",
    "│ Total  │         │   1,500 │   1,000 │     900 │  13,000 │  16,400 │   $3.75 │",
    "└────────┴─────────┴─────────┴─────────┴─────────┴─────────┴─────────┴─────────┘",
]) + "\n"

LONG_PLAIN_DAILY_TABLE = "\n".join([
    "┌────────────┬───────────────────────────┬───────────┬───────────┬───────────────┬─────────────┬───────────────┬─────────────┐",
    "│ Date       │ Models                    │     Input │    Output │  Cache Create │  Cache Read │  Total Tokens │  Cost (USD) │",
    "├────────────┼───────────────────────────┼───────────┼───────────┼───────────────┼─────────────┼───────────────┼─────────────┤",
    "│ 2026-01-02 │ - opus-4                  │     2,200 │     1,300 │           950 │      14,200 │        18,650 │       $4.50 │",
    "│            │ - opus-5-extremely-long-… │           │           │               │             │               │             │",
    "│            │ - sonnet-4                │           │           │               │             │               │             │",
    "├────────────┼───────────────────────────┼───────────┼───────────┼───────────────┼─────────────┼───────────────┼─────────────┤",
    "│ Total      │                           │     2,200 │     1,300 │           950 │      14,200 │        18,650 │       $4.50 │",
    "└────────────┴───────────────────────────┴───────────┴───────────┴───────────────┴─────────────┴───────────────┴─────────────┘",
]) + "\n"

LONG_DAILY_TABLE_100 = "\n".join([
    "┌──────────┬──────────────┬───────────┬───────────┬────────────┬───────────┬───────────┬───────────┐",
    "│ Date     │ Models       │     Input │    Output │      Cache │     Cache │     Total │      Cost │",
    "│          │              │           │           │     Create │      Read │    Tokens │     (USD) │",
    "├──────────┼──────────────┼───────────┼───────────┼────────────┼───────────┼───────────┼───────────┤",
    "│ 2026     │ - opus-4     │     2,200 │     1,300 │        950 │    14,200 │    18,650 │     $4.50 │",
    "│ 01-02    │ - opus-5-ex… │           │           │            │           │           │           │",
    "│          │ - sonnet-4   │           │           │            │           │           │           │",
    "├──────────┼──────────────┼───────────┼───────────┼────────────┼───────────┼───────────┼───────────┤",
    "│ Total    │              │     2,200 │     1,300 │        950 │    14,200 │    18,650 │     $4.50 │",
    "└──────────┴──────────────┴───────────┴───────────┴────────────┴───────────┴───────────┴───────────┘",
]) + "\n"

LONG_DAILY_TABLE_80 = "\n".join([
    "┌────────┬─────────┬─────────┬─────────┬─────────┬─────────┬─────────┬─────────┐",
    "│ Date   │ Models  │   Input │  Output │   Cache │   Cache │   Total │    Cost │",
    "│        │         │         │         │  Create │    Read │  Tokens │   (USD) │",
    "├────────┼─────────┼─────────┼─────────┼─────────┼─────────┼─────────┼─────────┤",
    "│ 2026   │ - opus… │   2,200 │   1,300 │     950 │  14,200 │  18,650 │   $4.50 │",
    "│ 01-02  │ - opus… │         │         │         │         │         │         │",
    "│        │ - sonn… │         │         │         │         │         │         │",
    "├────────┼─────────┼─────────┼─────────┼─────────┼─────────┼─────────┼─────────┤",
    "│ Total  │         │   2,200 │   1,300 │     950 │  14,200 │  18,650 │   $4.50 │",
    "└────────┴─────────┴─────────┴─────────┴─────────┴─────────┴─────────┴─────────┘",
]) + "\n"

LONG_DAILY_TABLE_40 = "\n".join([
    "Date          2026-01-02",
    "Models        - opus-4",
    "              - opus-5-extremely-long-mo",
    "              del-name",
    "              - sonnet-4",
    "Input                              2,200",
    "Output                             1,300",
    "Cache Create                         950",
    "Cache Read                        14,200",
    "Total Tokens                      18,650",
    "Cost (USD)                         $4.50",
    "────────────────────────────────────────",
    "Total",
    "Input                              2,200",
    "Output                             1,300",
    "Cache Create                         950",
    "Cache Read                        14,200",
    "Total Tokens                      18,650",
    "Cost (USD)                         $4.50",
]) + "\n"

LONG_SESSION_TABLE_120 = "\n".join([
    "┌──────────┬───────────────┬───────────┬───────────┬─────────────┬────────────┬────────────┬────────────┬──────────────┐",
    "│ Session  │ Models        │     Input │    Output │       Cache │ Cache Read │      Total │ Cost (USD) │ Last         │",
    "│          │               │           │           │      Create │            │     Tokens │            │ Activity     │",
    "├──────────┼───────────────┼───────────┼───────────┼─────────────┼────────────┼────────────┼────────────┼──────────────┤",
    "│ session… │ - opus-4      │       500 │       800 │         600 │      9,000 │     10,900 │      $2.50 │ 2026-01-02   │",
    "├──────────┼───────────────┼───────────┼───────────┼─────────────┼────────────┼────────────┼────────────┼──────────────┤",
    "│ session… │ - sonnet-4    │     1,000 │       200 │         300 │      4,000 │      5,500 │      $1.25 │ 2026-01-02   │",
    "├──────────┼───────────────┼───────────┼───────────┼─────────────┼────────────┼────────────┼────────────┼──────────────┤",
    "│ session… │ - opus-5-ext… │       700 │       300 │          50 │      1,200 │      2,250 │      $0.75 │ 2026-01-02   │",
    "├──────────┼───────────────┼───────────┼───────────┼─────────────┼────────────┼────────────┼────────────┼──────────────┤",
    "│ Total    │               │     2,200 │     1,300 │         950 │     14,200 │     18,650 │      $4.50 │              │",
    "└──────────┴───────────────┴───────────┴───────────┴─────────────┴────────────┴────────────┴────────────┴──────────────┘",
]) + "\n"

BLOCKS_TABLE_EXCEEDS = "\n".join([
    "┌───────────────────────────────────────────────────────┬─────────────────┬───────────────┬───────────┬───────────┬───────────┐",
    "│ Block Start                                           │ Duration/Status │ Models        │    Tokens │         % │      Cost │",
    "├───────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│ 1/2/2026, 8:00:00 AM (4h 0m elapsed, 1h 0m remaining) │ ACTIVE          │ - sonnet-4    │     1,500 │     37.5% │     $1.00 │",
    "├───────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│                          (assuming 4,000 token limit) │ REMAINING       │               │     2,500 │     62.5% │           │",
    "├───────────────────────────────────────────────────────┼─────────────────┼───────────────┼───────────┼───────────┼───────────┤",
    "│                          (assuming current burn rate) │ PROJECTED       │               │     4,500 │    112.5% │     $3.00 │",
    "└───────────────────────────────────────────────────────┴─────────────────┴───────────────┴───────────┴───────────┴───────────┘",
]) + "\n"


def claude_record(
    timestamp,
    *,
    session="session-a",
    message="message-a",
    model="claude-sonnet-4-20250514",
    input_tokens=1000,
    output_tokens=200,
    cache_creation=300,
    cache_read=4000,
    cost=1.25,
):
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


class ReportingFixture:
    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(prefix="ccusage-reporting-")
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


def run_command(fixture, args, *, env=None, path=None):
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
    if path is not None:
        environment["PATH"] = path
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


def strip_ansi(value):
    return ANSI_ESCAPE.sub("", value)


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


def seed_basic(fixture):
    fixture.write_records(
        "claude/projects/project-a/session-a.jsonl",
        [claude_record("2026-01-02T10:00:00.000Z")],
    )
    fixture.write_records(
        "claude/projects/project-a/session-b.jsonl",
        [
            claude_record(
                "2026-01-02T11:00:00.000Z",
                session="session-b",
                message="message-b",
                model="claude-opus-4-20250514",
                input_tokens=500,
                output_tokens=800,
                cache_creation=600,
                cache_read=9000,
                cost=2.5,
            )
        ],
    )


def seed_long(fixture):
    seed_basic(fixture)
    fixture.write_records(
        "claude/projects/project-a/session-with-an-extremely-long-identifier-for-truncation.jsonl",
        [
            claude_record(
                "2026-01-02T10:30:00.000Z",
                session="session-with-an-extremely-long-identifier-for-truncation",
                message="message-long",
                model="claude-opus-5-extremely-long-model-name",
                input_tokens=700,
                output_tokens=300,
                cache_creation=50,
                cache_read=1200,
                cost=0.75,
            )
        ],
    )


def seed_blocks(fixture):
    fixture.write_records(
        "claude/projects/project-a/session-a.jsonl",
        [
            claude_record(
                "2026-01-02T08:00:00.000Z",
                message="message-08",
                input_tokens=600,
                cache_creation=0,
                cache_read=200,
                cost=0.5,
            ),
            claude_record(
                "2026-01-02T08:30:00.000Z",
                message="message-0830",
                input_tokens=200,
                output_tokens=100,
                cache_creation=0,
                cache_read=200,
                cost=0.5,
            ),
        ],
    )


def seed_debug(fixture):
    rejected = (
        '{"timestamp":"2026-01-02T10:30:00.000Z","sessionId":"session-rejected",'
        '"message":{"id":"message-rejected","model":"claude-sonnet-4-20250514",'
        '"usage":{"input_tokens":"bad","output_tokens":5}}}'
    )
    fixture.write_records(
        "claude/projects/project-a/session-a.jsonl",
        [
            claude_record("2026-01-02T10:00:00.000Z"),
            claude_record(
                "not-a-timestamp",
                session="session-bad-timestamp",
                message="message-bad-timestamp",
                input_tokens=10,
                output_tokens=5,
                cache_creation=0,
                cache_read=0,
                cost=0.01,
            ),
            rejected,
            '{"message":{"usage":{"input_tokens":10}}',
            '{"message":{"usage":{"input_tok',
        ],
    )


def debug_details(fixture):
    path = fixture.path("claude/projects/project-a/session-a.jsonl")
    return [
        f"claude: invalid timestamp: {path}:2: invalid usage timestamp",
        f"claude: invalid data: {path}:3: usage record was rejected",
        f"claude: invalid data: {path}:4: JSON EOF error at column 40",
        f"claude: invalid data: {path}:5: last line is truncated at column 31",
    ]


class ReportingTestCase(unittest.TestCase):
    def fixture(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        return fixture


class JqContractTests(ReportingTestCase):
    @unittest.skipUnless(JQ, "jq is required on PATH")
    def test_jq_success_and_implicit_json_output(self):
        fixture = self.fixture()
        seed_basic(fixture)
        cases = [
            (DAILY + ["--jq", ".totals.totalTokens"], "16400\n"),
            (DAILY + ["--json", "--jq", ".daily[0].date"], '"2026-01-02"\n'),
            (DAILY + ["--jq", ".missing"], "null\n"),
            (UNIFIED + ["--sections", "daily,monthly", "--jq", ".monthly[0].period"], '"2026-01"\n'),
        ]
        for args, expected in cases:
            with self.subTest(args=args):
                result = run_command(fixture, args, path=JQ_PATH)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stderr_text(result), "")
                self.assertEqual(stdout_text(result), expected)

    @unittest.skipUnless(JQ, "jq is required on PATH")
    def test_jq_strips_costs_before_filter_and_passes_through_sections(self):
        fixture = self.fixture()
        seed_basic(fixture)
        no_cost = run_command(
            fixture,
            DAILY + ["--jq", '.totals | has("totalCost")', "--no-cost"],
            path=JQ_PATH,
        )
        self.assertEqual(no_cost.returncode, 0, stderr_text(no_cost))
        self.assertEqual(stderr_text(no_cost), "")
        self.assertEqual(stdout_text(no_cost), "false\n")
        sections = run_command(
            fixture,
            UNIFIED + ["--sections", "daily,monthly", "--jq", "keys"],
            path=JQ_PATH,
        )
        self.assertEqual(sections.returncode, 0, stderr_text(sections))
        self.assertEqual(stderr_text(sections), "")
        self.assertEqual(stdout_text(sections), '[\n  "daily",\n  "monthly",\n  "totals"\n]\n')

    @unittest.skipUnless(JQ, "jq is required on PATH")
    def test_jq_failures_include_jq_and_cli_errors(self):
        fixture = self.fixture()
        seed_basic(fixture)
        for filter_value in ("bad(", ""):
            with self.subTest(filter=filter_value):
                result = run_command(fixture, DAILY + ["--jq", filter_value], path=JQ_PATH)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                stderr = stderr_text(result)
                self.assertTrue(stderr.startswith("jq:"), stderr)
                self.assertTrue(stderr.endswith('Error: CliError("jq failed")\n'), stderr)

    @unittest.skipUnless(JQ, "jq is required on PATH")
    def test_jq_missing_executable_reports_spawn_failure(self):
        fixture = self.fixture()
        seed_basic(fixture)
        empty_path = fixture.directory("empty-path")
        result = run_command(
            fixture,
            DAILY + ["--jq", ".totals.totalTokens"],
            path=str(empty_path),
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, b"")
        stderr = stderr_text(result)
        self.assertTrue(stderr.startswith('Error: CliError("failed to run jq: '), stderr)

    @unittest.skipUnless(JQ, "jq is required on PATH")
    def test_jq_colour_never_reaches_filtered_output(self):
        fixture = self.fixture()
        seed_basic(fixture)
        result = run_command(
            fixture,
            DAILY + ["--jq", ".daily[0].date", "--color"],
            env={"NO_COLOR": None},
            path=JQ_PATH,
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        self.assertEqual(stdout_text(result), '"2026-01-02"\n')
        self.assertNotIn("\x1b[", stdout_text(result))


class JqArgumentContractTests(ReportingTestCase):
    def test_jq_missing_filter_is_a_usage_error(self):
        fixture = self.fixture()
        seed_basic(fixture)
        result = run_command(fixture, DAILY + ["--jq"])
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(stderr_text(result), "Missing value for --jq" + HELP_HINT)

    def test_json_without_filter_is_pretty_printed(self):
        fixture = self.fixture()
        seed_basic(fixture)
        result = run_command(fixture, DAILY + ["--json"])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        output = stdout_text(result)
        self.assertTrue(output.startswith('{\n  "daily": [\n'), output)
        self.assertTrue(output.endswith("\n"), output)
        report = json.loads(output)
        self.assertEqual(report["daily"][0]["totalTokens"], 16400)
        self.assertEqual(report["totals"]["totalCost"], 3.75)


class ColourContractTests(ReportingTestCase):
    def test_auto_and_explicit_colour_precedence(self):
        fixture = self.fixture()
        seed_basic(fixture)
        cases = [
            ("auto default", {"NO_COLOR": None}, [], False),
            ("auto NO_COLOR empty", {"NO_COLOR": ""}, [], False),
            ("auto FORCE_COLOR=1", {"NO_COLOR": None, "FORCE_COLOR": "1"}, [], True),
            ("auto FORCE_COLOR=0", {"NO_COLOR": None, "FORCE_COLOR": "0"}, [], True),
            ("auto NO_COLOR wins", {"NO_COLOR": "1", "FORCE_COLOR": "1"}, [], False),
            ("explicit --color", {"NO_COLOR": None}, ["--color"], True),
            ("explicit --color with NO_COLOR", {"NO_COLOR": "1"}, ["--color"], False),
            ("explicit --no-color with FORCE_COLOR", {"NO_COLOR": None, "FORCE_COLOR": "1"}, ["--no-color"], False),
            ("flags --color --no-color", {"NO_COLOR": None}, ["--color", "--no-color"], False),
            ("flags --no-color --color", {"NO_COLOR": None}, ["--no-color", "--color"], True),
        ]
        for label, env, extra, coloured in cases:
            with self.subTest(case=label):
                result = run_command(fixture, DAILY + extra, env=env)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stderr_text(result), "")
                output = stdout_text(result)
                if coloured:
                    self.assertEqual(strip_ansi(output), BASIC_PLAIN_DAILY_TABLE)
                    self.assertIn("\x1b[34mDate\x1b[0m", output)
                    self.assertIn("\x1b[33mTotal\x1b[0m", output)
                    self.assertIn("\x1b[33m$3.75\x1b[0m", output)
                else:
                    self.assertEqual(output, BASIC_PLAIN_DAILY_TABLE)
                    self.assertNotIn("\x1b[", output)

    def test_colour_breakdown_no_cost_and_json_combinations(self):
        fixture = self.fixture()
        seed_basic(fixture)
        breakdown = run_command(
            fixture,
            DAILY + ["--breakdown", "--color"],
            env={"NO_COLOR": None},
        )
        self.assertEqual(breakdown.returncode, 0, stderr_text(breakdown))
        self.assertEqual(stderr_text(breakdown), "")
        output = stdout_text(breakdown)
        self.assertIn("\x1b[34mDate\x1b[0m", output)
        self.assertIn("\x1b[90m  └─ opus-4\x1b[0m", output)
        self.assertIn("\x1b[90m$2.50\x1b[0m", output)
        self.assertIn("\x1b[90m$1.25\x1b[0m", output)
        self.assertIn("\x1b[33m$3.75\x1b[0m", output)
        no_cost = run_command(
            fixture,
            DAILY + ["--no-cost", "--breakdown", "--color"],
            env={"NO_COLOR": None},
        )
        self.assertEqual(no_cost.returncode, 0, stderr_text(no_cost))
        self.assertEqual(stderr_text(no_cost), "")
        no_cost_output = stdout_text(no_cost)
        self.assertNotIn("Cost (USD)", no_cost_output)
        self.assertNotIn("$", no_cost_output)
        self.assertIn("\x1b[90m  └─ opus-4\x1b[0m", no_cost_output)
        self.assertIn("\x1b[33m16,400\x1b[0m", no_cost_output)
        for extra, env in [
            (["--json", "--color"], {"NO_COLOR": None}),
            (["--json"], {"NO_COLOR": None, "FORCE_COLOR": "1"}),
            (["--json", "--compact", "--color"], {"NO_COLOR": None}),
        ]:
            with self.subTest(args=extra):
                result = run_command(fixture, DAILY + extra, env=env)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stderr_text(result), "")
                self.assertNotIn("\x1b[", stdout_text(result))
                report = json.loads(stdout_text(result))
                self.assertEqual(report["daily"][0]["totalTokens"], 16400)


class WidthContractTests(ReportingTestCase):
    def test_default_and_invalid_columns_fall_back_to_120(self):
        fixture = self.fixture()
        seed_long(fixture)
        wide = run_command(fixture, SESSION, env={"COLUMNS": "200"})
        self.assertEqual(wide.returncode, 0, stderr_text(wide))
        self.assertEqual(stderr_text(wide), "")
        wide_output = stdout_text(wide)
        self.assertIn("session-with-an-extremely-long-identifier-for-truncation", wide_output)
        self.assertIn("- opus-5-extremely-long-…", wide_output)
        standard = run_command(fixture, SESSION, env={"COLUMNS": "120"})
        self.assertEqual(standard.returncode, 0, stderr_text(standard))
        self.assertEqual(stderr_text(standard), "")
        self.assertEqual(stdout_text(standard), LONG_SESSION_TABLE_120)
        self.assertNotEqual(wide_output, stdout_text(standard))
        for columns in ("wide", "0", "", None):
            with self.subTest(columns=columns):
                result = run_command(fixture, SESSION, env={"COLUMNS": columns})
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stderr_text(result), "")
                self.assertEqual(stdout_text(result), LONG_SESSION_TABLE_120)

    def test_narrow_columns_wrap_headers_split_dates_and_truncate_models(self):
        fixture = self.fixture()
        seed_long(fixture)
        wide = run_command(fixture, DAILY, env={"COLUMNS": "200"})
        self.assertEqual(wide.returncode, 0, stderr_text(wide))
        self.assertEqual(stderr_text(wide), "")
        self.assertEqual(stdout_text(wide), LONG_PLAIN_DAILY_TABLE)
        self.assertIn("- opus-5-extremely-long-…", stdout_text(wide))
        middle = run_command(fixture, DAILY, env={"COLUMNS": "100"})
        self.assertEqual(middle.returncode, 0, stderr_text(middle))
        self.assertEqual(stderr_text(middle), "")
        self.assertEqual(stdout_text(middle), LONG_DAILY_TABLE_100)
        narrow = run_command(fixture, DAILY, env={"COLUMNS": "80"})
        self.assertEqual(narrow.returncode, 0, stderr_text(narrow))
        self.assertEqual(stderr_text(narrow), "")
        self.assertEqual(stdout_text(narrow), LONG_DAILY_TABLE_80)
        self.assertTrue(all(len(line) <= 80 for line in stdout_text(narrow).splitlines()))
        stacked = run_command(fixture, DAILY, env={"COLUMNS": "40"})
        self.assertEqual(stacked.returncode, 0, stderr_text(stacked))
        self.assertEqual(stderr_text(stacked), "")
        self.assertEqual(stdout_text(stacked), LONG_DAILY_TABLE_40)
        self.assertTrue(all(len(line) <= 40 for line in stdout_text(stacked).splitlines()))


class TokenCountContractTests(ReportingTestCase):
    def test_aggregated_tokens_saturate_across_valid_sessions(self):
        fixture = self.fixture()
        for session in ("one", "two"):
            fixture.write_records(
                f"claude/projects/a/{session}.jsonl",
                [claude_record(
                    "2026-01-02T12:00:00.000Z", session=session,
                    message=session, input_tokens=1 << 63, output_tokens=5,
                    cache_creation=0, cache_read=0, cost=1.0,
                )],
            )
        for report in ("daily", "session"):
            with self.subTest(report=report):
                result = run_command(fixture, ["claude", report, "--offline", "--json"])
                self.assertEqual(result.returncode, 0, stderr_text(result))
                totals = json.loads(result.stdout)["totals"]
                self.assertEqual(totals["inputTokens"], (1 << 64) - 1)
                self.assertEqual(totals["outputTokens"], 10)
                self.assertEqual(totals["totalTokens"], (1 << 64) - 1)


class SectionsContractTests(ReportingTestCase):
    def test_sections_json_orders_canonical_deduplicated_sections_and_totals(self):
        fixture = self.fixture()
        seed_basic(fixture)
        result = run_command(
            fixture,
            UNIFIED
            + ["--sections", " session , , weekly , monthly , daily , session ", "--json"],
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(list(report), ["daily", "weekly", "monthly", "session", "totals"])
        self.assertEqual([row["period"] for row in report["daily"]], ["2026-01-02"])
        self.assertEqual([row["period"] for row in report["weekly"]], ["2025-12-29"])
        self.assertEqual([row["period"] for row in report["monthly"]], ["2026-01"])
        self.assertEqual([row["period"] for row in report["session"]], ["session-b", "session-a"])
        for section in ("daily", "weekly", "monthly"):
            row = report[section][0]
            self.assertEqual(row["agent"], "all")
            self.assertEqual(row["metadata"], {"agents": ["claude"]})
            self.assertEqual(row["totalTokens"], 16400)
            self.assertEqual(row["totalCost"], 3.75)
        session_rows = report["session"]
        self.assertEqual([(row["agent"], row["totalTokens"], row["totalCost"]) for row in session_rows], [
            ("claude", 10900, 2.5),
            ("claude", 5500, 1.25),
        ])
        self.assertEqual(
            report["totals"],
            {
                "cacheCreationTokens": 900,
                "cacheReadTokens": 13000,
                "inputTokens": 1500,
                "outputTokens": 1000,
                "totalCost": 3.75,
                "totalTokens": 16400,
            },
        )

    def test_sections_table_omits_titles_at_log_level_zero_and_shows_them_when_enabled(self):
        fixture = self.fixture()
        seed_basic(fixture)
        hidden = run_command(
            fixture,
            UNIFIED + ["--sections", "weekly,session"],
            env={"LOG_LEVEL": "0"},
        )
        self.assertEqual(hidden.returncode, 0, stderr_text(hidden))
        self.assertEqual(stderr_text(hidden), "")
        hidden_output = stdout_text(hidden)
        self.assertNotIn("Coding (Agent) CLI Usage Report", hidden_output)
        self.assertEqual(hidden_output.count("┌"), 3)
        self.assertLess(hidden_output.index("│ Date"), hidden_output.index("│ Week"))
        self.assertLess(hidden_output.index("│ Week"), hidden_output.index("│ Session"))
        self.assertLess(hidden_output.index("session-b"), hidden_output.index("session-a"))
        titled = run_command(
            fixture,
            UNIFIED + ["--sections", "weekly,session"],
            env={"LOG_LEVEL": "3"},
        )
        self.assertEqual(titled.returncode, 0, stderr_text(titled))
        self.assertEqual(stderr_text(titled), "")
        titled_output = stdout_text(titled)
        self.assertTrue(titled_output.startswith("\n╭"), repr(titled_output[:40]))
        titles = [
            "Coding (Agent) CLI Usage Report - Daily",
            "Coding (Agent) CLI Usage Report - Weekly",
            "Coding (Agent) CLI Usage Report - Session",
        ]
        positions = [titled_output.index(title) for title in titles]
        self.assertEqual(positions, sorted(positions))
        for title in titles:
            self.assertEqual(titled_output.count(title), 1)
        self.assertEqual(titled_output.count("Detected: Claude"), 3)
        self.assertNotIn("\x1b[", titled_output)

    def test_sections_no_cost_removes_cost_from_json_and_tables(self):
        fixture = self.fixture()
        seed_basic(fixture)
        json_result = run_command(
            fixture,
            UNIFIED + ["--sections", "daily,monthly", "--json", "--no-cost"],
        )
        self.assertEqual(json_result.returncode, 0, stderr_text(json_result))
        self.assertEqual(stderr_text(json_result), "")
        report = json.loads(stdout_text(json_result))
        self.assertEqual(list(report), ["daily", "monthly", "totals"])
        self.assertEqual(collect_keys(report) & COST_KEYS, set())
        self.assertEqual(report["totals"]["totalTokens"], 16400)
        table_result = run_command(
            fixture,
            UNIFIED + ["--sections", "daily,monthly", "--no-cost"],
        )
        self.assertEqual(table_result.returncode, 0, stderr_text(table_result))
        self.assertEqual(stderr_text(table_result), "")
        output = stdout_text(table_result)
        self.assertNotIn("Cost (USD)", output)
        self.assertNotIn("$", output)
        self.assertEqual(output.count("┌"), 2)
        self.assertIn("Total Tokens", output)
        self.assertIn("16,400", output)

    def test_sections_reject_last_and_session_id_conflicts(self):
        fixture = self.fixture()
        seed_basic(fixture)
        cases = [
            (
                ["daily", "--offline", "--sections", "monthly", "--last", "1"],
                "The --last option cannot be used with --sections.",
            ),
            (
                ["session", "--offline", "--id", "abc", "--sections", "daily"],
                "The --sections and --by-agent options cannot be used with session --id.",
            ),
            (
                ["session", "--offline", "--id", "abc", "--by-agent"],
                "The --sections and --by-agent options cannot be used with session --id.",
            ),
        ]
        for args, message in cases:
            with self.subTest(args=args):
                result = run_command(fixture, args)
                self.assertEqual(result.returncode, 2, stderr_text(result))
                self.assertEqual(result.stdout, b"")
                self.assertEqual(stderr_text(result), message + HELP_HINT)


class ProjectedOutputContractTests(ReportingTestCase):
    def test_active_block_json_projection_and_token_limit_status(self):
        fixture = self.fixture()
        seed_blocks(fixture)
        result = run_command(fixture, BLOCKS + ["--json"])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(len(report["blocks"]), 1)
        block = report["blocks"][0]
        self.assertTrue(block["isActive"])
        self.assertEqual(block["startTime"], "2026-01-02T08:00:00.000Z")
        self.assertEqual(block["endTime"], "2026-01-02T13:00:00.000Z")
        self.assertEqual(block["actualEndTime"], "2026-01-02T08:30:00.000Z")
        self.assertEqual(block["entries"], 2)
        self.assertEqual(block["totalTokens"], 1500)
        self.assertEqual(block["costUSD"], 1)
        self.assertEqual(
            block["tokenCounts"],
            {
                "cacheCreationInputTokens": 0,
                "cacheReadInputTokens": 400,
                "inputTokens": 800,
                "outputTokens": 300,
            },
        )
        self.assertEqual(
            block["projection"],
            {"remainingMinutes": 60, "totalTokens": 4500, "totalCost": 3.0},
        )
        self.assertEqual(block["burnRate"]["tokensPerMinute"], 50.0)
        self.assertEqual(block["burnRate"]["costPerHour"], 2.0)
        self.assertAlmostEqual(block["burnRate"]["tokensPerMinuteForIndicator"], 36.666666666666664)
        self.assertNotIn("tokenLimitStatus", block)
        for limit, status, percent in [
            (10000, "ok", 45.0),
            (5000, "warning", 90.0),
            (4000, "exceeds", 112.5),
        ]:
            with self.subTest(limit=limit):
                limited = run_command(
                    fixture,
                    BLOCKS + ["--json", "--token-limit", str(limit)],
                )
                self.assertEqual(limited.returncode, 0, stderr_text(limited))
                self.assertEqual(stderr_text(limited), "")
                block = json.loads(stdout_text(limited))["blocks"][0]
                self.assertEqual(
                    block["tokenLimitStatus"],
                    {
                        "limit": limit,
                        "percentUsed": percent,
                        "projectedUsage": 4500,
                        "status": status,
                    },
                )

    def test_projected_table_and_active_detail_respect_limits_and_no_cost(self):
        fixture = self.fixture()
        seed_blocks(fixture)
        table = run_command(fixture, BLOCKS + ["--token-limit", "4000"])
        self.assertEqual(table.returncode, 0, stderr_text(table))
        self.assertEqual(stderr_text(table), "")
        self.assertEqual(stdout_text(table), BLOCKS_TABLE_EXCEEDS)
        active = run_command(
            fixture,
            BLOCKS + ["--active", "--token-limit", "4000"],
        )
        self.assertEqual(active.returncode, 0, stderr_text(active))
        self.assertEqual(stderr_text(active), "")
        active_output = stdout_text(active)
        self.assertTrue(active_output.startswith("Block Started:   2026-01-02 08:00:00\n"))
        self.assertIn("Burn Rate:\n  Tokens/minute:    50\n  Cost/hour:        $2.00\n", active_output)
        self.assertIn("Projected Usage (if current rate continues):\n  Total Tokens:     4,500\n  Total Cost:       $3.00\n", active_output)
        self.assertIn("Projected Usage:  112.5% EXCEEDS LIMIT", active_output)
        for limit, expected_status in [
            (10000, "45.0% OK"),
            (5000, "90.0% WARNING"),
            (4000, "112.5% EXCEEDS LIMIT"),
        ]:
            with self.subTest(limit=limit):
                result = run_command(
                    fixture,
                    BLOCKS + ["--active", "--token-limit", str(limit)],
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertIn(f"Projected Usage:  {expected_status}", stdout_text(result))
        no_cost_table = run_command(fixture, BLOCKS + ["--no-cost"])
        self.assertEqual(no_cost_table.returncode, 0, stderr_text(no_cost_table))
        self.assertNotIn("Cost", stdout_text(no_cost_table))
        self.assertIn("PROJECTED", stdout_text(no_cost_table))
        self.assertIn("4,500", stdout_text(no_cost_table))
        no_cost_json = run_command(fixture, BLOCKS + ["--json", "--no-cost"])
        self.assertEqual(no_cost_json.returncode, 0, stderr_text(no_cost_json))
        report = json.loads(stdout_text(no_cost_json))
        self.assertEqual(collect_keys(report) & COST_KEYS, set())
        self.assertEqual(
            report["blocks"][0]["projection"],
            {"remainingMinutes": 60, "totalTokens": 4500},
        )
        no_cost_active = run_command(fixture, BLOCKS + ["--active", "--no-cost"])
        self.assertEqual(no_cost_active.returncode, 0, stderr_text(no_cost_active))
        active_no_cost_output = stdout_text(no_cost_active)
        self.assertNotIn("Total Cost", active_no_cost_output)
        self.assertNotIn("Cost/hour", active_no_cost_output)
        self.assertIn("Total Tokens:     4,500", active_no_cost_output)

    def test_projected_colour_uses_status_colours(self):
        fixture = self.fixture()
        seed_blocks(fixture)
        table = run_command(
            fixture,
            BLOCKS + ["--token-limit", "4000", "--color"],
            env={"NO_COLOR": None},
        )
        self.assertEqual(table.returncode, 0, stderr_text(table))
        self.assertEqual(stderr_text(table), "")
        output = stdout_text(table)
        for token in [
            "\x1b[32mACTIVE\x1b[0m",
            "\x1b[34mREMAINING\x1b[0m",
            "\x1b[33mPROJECTED\x1b[0m",
            "\x1b[90m(assuming current burn rate)\x1b[0m",
            "\x1b[31m4,500\x1b[0m",
        ]:
            self.assertIn(token, output)
        active = run_command(
            fixture,
            BLOCKS + ["--active", "--token-limit", "4000", "--color"],
            env={"NO_COLOR": None},
        )
        self.assertEqual(active.returncode, 0, stderr_text(active))
        self.assertEqual(stderr_text(active), "")
        active_output = stdout_text(active)
        for token in [
            "\x1b[32m1h 0m\x1b[0m",
            "\x1b[34mProjected Usage (if current rate continues):\x1b[0m",
            "\x1b[34mToken Limit Status:\x1b[0m",
            "\x1b[31mEXCEEDS LIMIT\x1b[0m",
        ]:
            self.assertIn(token, active_output)


class DebugStderrContractTests(ReportingTestCase):
    def test_log_level_zero_silences_warnings_without_debug(self):
        fixture = self.fixture()
        seed_debug(fixture)
        result = run_command(fixture, DAILY + ["--json"], env={"LOG_LEVEL": "0"})
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["daily"][0]["totalTokens"], 5500)
        self.assertEqual(report["daily"][0]["totalCost"], 1.25)

    def test_nonzero_and_default_log_levels_emit_aggregated_warnings(self):
        fixture = self.fixture()
        seed_debug(fixture)
        expected = (
            "WARN  claude: skipped 1 record in 1 input (invalid timestamp)\n"
            "WARN  claude: skipped 3 records in 1 input (invalid data)\n"
        )
        for log_level in ("3", None):
            with self.subTest(log_level=log_level):
                result = run_command(
                    fixture,
                    DAILY + ["--json"],
                    env={"LOG_LEVEL": log_level},
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stderr_text(result), expected)
                self.assertEqual(json.loads(stdout_text(result))["daily"][0]["totalTokens"], 5500)

    def test_debug_details_replace_silenced_summaries_across_report_paths(self):
        fixture = self.fixture()
        seed_debug(fixture)
        expected = "\n".join(debug_details(fixture)) + "\n"
        for args in (DAILY + ["--json", "--debug"], DAILY + ["--debug"], UNIFIED + ["--json", "--debug"]):
            with self.subTest(args=args):
                result = run_command(fixture, args, env={"LOG_LEVEL": "0"})
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stderr_text(result), expected)
                self.assertNotIn("claude: invalid", stdout_text(result))
                if "--json" in args:
                    self.assertEqual(json.loads(stdout_text(result))["daily"][0]["totalTokens"], 5500)

    def test_debug_with_nonzero_or_default_log_level_emits_summary_then_samples(self):
        fixture = self.fixture()
        seed_debug(fixture)
        details = debug_details(fixture)
        expected = "\n".join([
            "WARN  claude: skipped 1 record in 1 input (invalid timestamp)",
            details[0],
            "WARN  claude: skipped 3 records in 1 input (invalid data)",
            *details[1:],
        ]) + "\n"
        for args in (DAILY + ["--json", "--debug"], UNIFIED + ["--json", "--debug"]):
            for log_level in ("3", None):
                with self.subTest(args=args, log_level=log_level):
                    result = run_command(
                        fixture,
                        args,
                        env={"LOG_LEVEL": log_level},
                    )
                    self.assertEqual(result.returncode, 0, stderr_text(result))
                    self.assertEqual(stderr_text(result), expected)
                    self.assertEqual(json.loads(stdout_text(result))["daily"][0]["totalTokens"], 5500)


class PresentationCombinationTests(ReportingTestCase):
    def test_focused_compact_layout_prints_notice_at_all_log_levels(self):
        fixture = self.fixture()
        seed_basic(fixture)
        compact = run_command(
            fixture,
            DAILY + ["--compact", "--no-color"],
            env={"COLUMNS": "200", "LOG_LEVEL": "0"},
        )
        self.assertEqual(compact.returncode, 0, stderr_text(compact))
        self.assertEqual(stdout_text(compact), BASIC_COMPACT_DAILY_TABLE)
        self.assertEqual(stderr_text(compact), COMPACT_NOTICE)
        titled = run_command(
            fixture,
            DAILY + ["--compact", "--no-color"],
            env={"COLUMNS": "200", "LOG_LEVEL": "3"},
        )
        self.assertEqual(titled.returncode, 0, stderr_text(titled))
        self.assertEqual(stderr_text(titled), COMPACT_NOTICE)
        self.assertTrue(stdout_text(titled).startswith("\n╭"), repr(stdout_text(titled)[:40]))
        self.assertIn("Claude Code Token Usage Report - Daily", stdout_text(titled))
        no_cost = run_command(
            fixture,
            DAILY + ["--compact", "--no-cost", "--no-color"],
            env={"COLUMNS": "200", "LOG_LEVEL": "0"},
        )
        self.assertEqual(no_cost.returncode, 0, stderr_text(no_cost))
        self.assertEqual(stderr_text(no_cost), COMPACT_NOTICE)
        self.assertNotIn("Cost (USD)", stdout_text(no_cost))
        self.assertNotIn("$", stdout_text(no_cost))

    def test_auto_narrow_non_tty_and_json_do_not_force_compact_layout(self):
        fixture = self.fixture()
        seed_basic(fixture)
        narrow = run_command(
            fixture,
            DAILY + ["--no-color"],
            env={"COLUMNS": "80", "LOG_LEVEL": "0"},
        )
        self.assertEqual(narrow.returncode, 0, stderr_text(narrow))
        self.assertEqual(stderr_text(narrow), "")
        self.assertEqual(stdout_text(narrow), BASIC_NARROW_DAILY_TABLE)
        self.assertNotIn("Running in Compact Mode", stderr_text(narrow))
        as_json = run_command(
            fixture,
            DAILY + ["--json", "--compact"],
            env={"LOG_LEVEL": "0"},
        )
        self.assertEqual(as_json.returncode, 0, stderr_text(as_json))
        self.assertEqual(stderr_text(as_json), "")
        self.assertEqual(json.loads(stdout_text(as_json))["daily"][0]["totalTokens"], 16400)

    def test_sections_json_ignores_explicit_colour(self):
        fixture = self.fixture()
        seed_basic(fixture)
        result = run_command(
            fixture,
            UNIFIED + ["--sections", "daily,monthly", "--json", "--color"],
            env={"NO_COLOR": None},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        output = stdout_text(result)
        self.assertNotIn("\x1b[", output)
        report = json.loads(output)
        self.assertEqual(list(report), ["daily", "monthly", "totals"])
        self.assertEqual(report["totals"]["totalTokens"], 16400)


if __name__ == "__main__":
    unittest.main()
