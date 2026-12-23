"""Ports of the source-focused Rust CLI tests to stdlib unittest."""

import datetime
import difflib
import json
import math
import os
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
CASES = HERE / "source_cases"
SNAPSHOTS = CASES / "snapshots"
FIXTURES = CASES / "fixtures"
BINARY = Path(os.environ["CCUSAGE_BIN"]).resolve()

HERMETIC_DIRS = ("cwd", "home", "xdg-config", "xdg-data", "xdg-cache", "tmp")
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)
MODEL = '{"id":"gpt-5","providerID":"openai"}'
QWEN_WINDOW_ARGS = [
    "qwen",
    "session",
    "--since",
    "20260223",
    "--until",
    "20260223",
    "--timezone",
    "America/Los_Angeles",
    "--mode",
    "display",
    "--offline",
    "--no-color",
]


def instant(timestamp):
    return datetime.datetime.fromisoformat(timestamp.replace("Z", "+00:00"))


def epoch_delta(timestamp):
    return instant(timestamp) - EPOCH


def instant_millis(timestamp):
    delta = epoch_delta(timestamp)
    return (delta.days * 86_400 + delta.seconds) * 1_000 + delta.microseconds // 1_000


def set_modified(path, timestamp):
    delta = epoch_delta(timestamp)
    nanoseconds = (delta.days * 86_400 + delta.seconds) * 1_000_000_000 + delta.microseconds * 1_000
    os.utime(path, ns=(nanoseconds, nanoseconds))


class Fixture:
    def __init__(self):
        self._directory = tempfile.TemporaryDirectory()
        self.root = Path(self._directory.name).resolve()
        for name in HERMETIC_DIRS:
            (self.root / name).mkdir(parents=True, exist_ok=True)

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.cleanup()

    def cleanup(self):
        self._directory.cleanup()

    def path(self, relative):
        path = self.root / relative
        if not path.resolve().is_relative_to(self.root):
            raise ValueError(f"invalid fixture path {relative}")
        return path

    def create_dir_all(self, relative):
        path = self.path(relative)
        path.mkdir(parents=True, exist_ok=True)
        return path

    def write_file(self, relative, contents):
        path = self.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(contents, str):
            contents = contents.encode("utf-8")
        path.write_bytes(contents)
        return path

    def copy_fixture(self, relative, source_relative):
        return self.write_file(relative, (FIXTURES / source_relative).read_bytes())


def run_command(fixture, args, env=None, remove_env=()):
    root = fixture.root
    environment = {
        "HOME": str(root / "home"),
        "USERPROFILE": str(root / "home"),
        "XDG_CONFIG_HOME": str(root / "xdg-config"),
        "XDG_DATA_HOME": str(root / "xdg-data"),
        "XDG_CACHE_HOME": str(root / "xdg-cache"),
        "TMPDIR": str(root / "tmp"),
        "TZ": "UTC",
        "NO_COLOR": "1",
        "CCUSAGE_TELEMETRY_DISABLED": "1",
        "DO_NOT_TRACK": "1",
    }
    if "TZDIR" in os.environ:
        environment["TZDIR"] = os.environ["TZDIR"]
    if env:
        for key, value in env.items():
            environment[key] = str(value)
    for key in remove_env:
        environment.pop(key, None)
    argv = [str(BINARY), *[str(arg) for arg in args]]
    return subprocess.run(
        argv,
        cwd=root / "cwd",
        env=environment,
        capture_output=True,
        timeout=120,
    )


def stdout_text(result):
    return result.stdout.decode("utf-8")


def stderr_text(result):
    return result.stderr.decode("utf-8")


def snapshot_body(name):
    text = (SNAPSHOTS / name).read_text(encoding="utf-8")
    parts = text.split("\n---\n", 1)
    if len(parts) != 2:
        raise ValueError(f"invalid snapshot header: {name}")
    return parts[1]


def normalise_snapshot_text(text):
    return text.replace("\r\n", "\n").rstrip()


def json_difference(actual, expected, path="$"):
    if isinstance(expected, dict):
        if not isinstance(actual, dict):
            return f"{path}: expected object, got {type(actual).__name__}"
        expected_keys = set(expected)
        actual_keys = set(actual)
        if expected_keys != actual_keys:
            return (
                f"{path}: keys differ (missing {sorted(expected_keys - actual_keys)}, "
                f"unexpected {sorted(actual_keys - expected_keys)})"
            )
        for key in sorted(expected):
            problem = json_difference(actual[key], expected[key], f"{path}.{key}")
            if problem:
                return problem
        return None
    if isinstance(expected, list):
        if not isinstance(actual, list):
            return f"{path}: expected array, got {type(actual).__name__}"
        if len(actual) != len(expected):
            return f"{path}: expected {len(expected)} items, got {len(actual)}"
        for index, (actual_item, expected_item) in enumerate(zip(actual, expected)):
            problem = json_difference(actual_item, expected_item, f"{path}[{index}]")
            if problem:
                return problem
        return None
    if isinstance(expected, bool) or isinstance(actual, bool):
        if type(expected) is not type(actual) or expected != actual:
            return f"{path}: expected {expected!r}, got {actual!r}"
        return None
    if isinstance(expected, (int, float)) and isinstance(actual, (int, float)):
        if isinstance(expected, int) and isinstance(actual, int):
            if expected != actual:
                return f"{path}: expected {expected!r}, got {actual!r}"
            return None
        if isinstance(expected, float) and isinstance(actual, float):
            if not math.isclose(actual, expected, rel_tol=1e-15, abs_tol=0.0):
                return f"{path}: expected {expected!r}, got {actual!r}"
            return None
        return f"{path}: number type differs: expected {expected!r}, got {actual!r}"
    if expected != actual:
        return f"{path}: expected {expected!r}, got {actual!r}"
    return None


class SourceCliTestCase(unittest.TestCase):
    maxDiff = None

    def assert_raw_snapshot(self, name, actual):
        expected = snapshot_body(name)
        normalised_expected = normalise_snapshot_text(expected)
        normalised_actual = normalise_snapshot_text(actual)
        if normalised_expected == normalised_actual:
            return
        diff = "\n".join(
            difflib.unified_diff(
                normalised_expected.splitlines(),
                normalised_actual.splitlines(),
                f"snapshot {name}",
                "actual",
                lineterm="",
            )
        )
        self.fail(diff or f"snapshot {name} differs in trailing whitespace")

    def assert_json_snapshot(self, name, actual):
        expected_value = json.loads(snapshot_body(name))
        actual_value = json.loads(actual)
        problem = json_difference(actual_value, expected_value)
        if problem:
            self.fail(f"JSON snapshot {name} differs: {problem}")


def cline_fixture():
    fixture = Fixture()
    for destination, source in (
        ("tasks/session-a/ui_messages.json", "cline/extension/ui_messages.json"),
        ("tasks/session-a/task_metadata.json", "cline/extension/task_metadata.json"),
        (
            "tasks/session-a/api_conversation_history.json",
            "cline/extension/api_conversation_history.json",
        ),
        (
            "data/sessions/session-a/session-a.messages.json",
            "cline/cli/session.messages.json",
        ),
    ):
        fixture.copy_fixture(destination, source)
    rejected = {
        "version": 1,
        "sessionId": "rejected-cache",
        "messages": [
            {
                "role": "assistant",
                "ts": instant_millis("2026-11-01T00:01:00Z"),
                "id": "cache-exceeds-input-session",
                "modelInfo": {"id": "claude-sonnet-4-20250514", "provider": "anthropic"},
                "metrics": {
                    "inputTokens": 5,
                    "outputTokens": 2,
                    "cacheReadTokens": 4,
                    "cacheWriteTokens": 2,
                    "cost": 0.5,
                },
            }
        ],
    }
    fixture.write_file(
        "data/sessions/rejected-cache/rejected-cache.messages.json",
        json.dumps(rejected, separators=(",", ":")),
    )
    return fixture


def run_cline_cli(fixture, kind, as_json):
    args = [
        "cline",
        kind,
        "--since",
        "20261001",
        "--until",
        "20261101",
        "--offline",
        "--no-color",
        "--timezone",
        "UTC",
    ]
    if as_json:
        args.append("--json")
    result = run_command(
        fixture,
        args,
        env={
            "CLINE_DATA_DIR": fixture.root,
            "COLUMNS": "120",
            "LOG_LEVEL": "0",
        },
    )
    if result.returncode != 0:
        raise AssertionError(f"ccusage cline {kind} failed: {stderr_text(result)}")
    stdout = stdout_text(result)
    stderr = stderr_text(result)
    if as_json:
        if stderr:
            raise AssertionError(f"JSON report should not write to stderr: {stderr}")
        return stdout
    return f"stdout:\n{stdout}\nstderr:\n{stderr}"


class ClineCliTest(SourceCliTestCase):
    def assert_only_accepted_requests_are_reported(self, report, kind):
        totals = report["totals"]
        for key, expected in (
            ("inputTokens", 255),
            ("outputTokens", 51),
            ("cacheCreationTokens", 30),
            ("cacheReadTokens", 50),
            ("totalTokens", 386),
        ):
            self.assertEqual(totals.get(key), expected, f"{key} totals")
        self.assertLess(abs(totals["totalCost"] - 0.0012), 1e-12)
        self.assertNotIn("unpricedModels", totals)
        table = {
            "daily": ("daily", "date", ["2026-10-01", "2026-11-01"]),
            "weekly": ("weekly", "week", ["2026-09-28", "2026-10-26"]),
            "monthly": ("monthly", "month", ["2026-10", "2026-11"]),
            "session": (
                "sessions",
                "sessionId",
                ["cli:session-a", "task:session-a"],
            ),
        }
        rows_key, period_key, expected_periods = table[kind]
        rows = report[rows_key]
        periods = sorted(row[period_key] for row in rows)
        self.assertEqual(periods, expected_periods)
        models = {model for row in rows for model in row["modelsUsed"]}
        self.assertEqual(models, {"claude-sonnet-4-20250514"})

    def test_snapshots_cline_focused_json_and_table_reports_for_all_kinds(self):
        with cline_fixture() as fixture:
            for kind in ("daily", "weekly", "monthly", "session"):
                json_output = run_cline_cli(fixture, kind, True)
                report = json.loads(json_output)
                self.assert_only_accepted_requests_are_reported(report, kind)
                self.assert_json_snapshot(
                    f"cline_cli__cline_cli_{kind}_json.snap", json_output
                )
                table_output = run_cline_cli(fixture, kind, False)
                self.assert_raw_snapshot(
                    f"cline_cli__cline_cli_{kind}_table.snap", table_output
                )

    def test_table_reports_render_recorded_costs(self):
        costly = {
            "version": 1,
            "sessionId": "costly",
            "messages": [
                {
                    "role": "assistant",
                    "ts": instant_millis("2026-11-01T00:01:00Z"),
                    "id": "costly-1",
                    "modelInfo": {
                        "id": "claude-sonnet-4-20250514",
                        "provider": "anthropic",
                    },
                    "metrics": {
                        "inputTokens": 1000,
                        "outputTokens": 200,
                        "cacheReadTokens": 0,
                        "cacheWriteTokens": 0,
                        "cost": 1.25,
                    },
                },
                {
                    "role": "assistant",
                    "ts": instant_millis("2026-11-01T00:02:00Z"),
                    "id": "costly-2",
                    "modelInfo": {
                        "id": "claude-sonnet-4-20250514",
                        "provider": "anthropic",
                    },
                    "metrics": {
                        "inputTokens": 500,
                        "outputTokens": 100,
                        "cacheReadTokens": 0,
                        "cacheWriteTokens": 0,
                        "cost": 2.5,
                    },
                },
            ],
        }
        with Fixture() as fixture:
            fixture.write_file(
                "data/sessions/costly/costly.messages.json",
                json.dumps(costly, separators=(",", ":")),
            )
            for kind in ("daily", "weekly", "monthly", "session"):
                output = run_cline_cli(fixture, kind, False)
                total_row = next(
                    (
                        line
                        for line in output.splitlines()
                        if line.startswith("│ Total ")
                    ),
                    None,
                )
                if total_row is None:
                    self.fail(f"{kind} table should have a Total row:\n{output}")
                self.assertIn(
                    "$3.75",
                    total_row,
                    f"{kind} Total row should render the recorded cost: {total_row}",
                )


def copilot_fixture():
    fixture = Fixture()
    for relative in (
        "copilot/session-state/session-a/events.jsonl",
        "copilot/session-state/session-b/events.jsonl",
        "copilot/session-state/session-credits/events.jsonl",
        "copilot/otel/trace.jsonl",
    ):
        fixture.copy_fixture(relative, relative)
    return fixture


def run_copilot_cli(fixture, args):
    result = run_command(
        fixture,
        [
            *args,
            "--offline",
            "--no-color",
            "--timezone",
            "UTC",
            "--since",
            "20260101",
            "--until",
            "20260228",
        ],
        env={
            "COPILOT_HOME": fixture.path("copilot"),
            "LOG_LEVEL": "0",
            "COLUMNS": "120",
        },
    )
    if result.returncode != 0:
        raise AssertionError(f"ccusage CLI failed: {stderr_text(result)}")
    return stdout_text(result)


class CopilotCliTest(SourceCliTestCase):
    def test_snapshots_copilot_focused_daily_stdout(self):
        with copilot_fixture() as fixture:
            self.assert_raw_snapshot(
                "copilot_cli__focused_daily_json.snap",
                "Daily JSON\n" + run_copilot_cli(fixture, ["copilot", "daily", "--json"]),
            )
            self.assert_raw_snapshot(
                "copilot_cli__focused_daily_table.snap",
                "Daily\n" + run_copilot_cli(fixture, ["copilot", "daily"]),
            )

    def test_snapshots_copilot_focused_monthly_and_session_stdout(self):
        with copilot_fixture() as fixture:
            monthly_json = run_copilot_cli(
                fixture, ["copilot", "monthly", "--json"]
            )
            session_json = run_copilot_cli(
                fixture, ["copilot", "session", "--json"]
            )
            self.assert_raw_snapshot(
                "copilot_cli__focused_monthly_and_session_json.snap",
                f"Monthly JSON\n{monthly_json}\nSession JSON\n{session_json}",
            )
            monthly_table = run_copilot_cli(fixture, ["copilot", "monthly"])
            session_table = run_copilot_cli(fixture, ["copilot", "session"])
            self.assert_raw_snapshot(
                "copilot_cli__focused_monthly_and_session_table.snap",
                f"Monthly\n{monthly_table}\n\nSession\n{session_table}",
            )

    def test_snapshots_copilot_unified_monthly_and_session_stdout(self):
        with copilot_fixture() as fixture:
            monthly_json = run_copilot_cli(fixture, ["monthly", "--json"])
            session_json = run_copilot_cli(fixture, ["session", "--json"])
            self.assert_raw_snapshot(
                "copilot_cli__unified_monthly_and_session_json.snap",
                f"Monthly JSON\n{monthly_json}\nSession JSON\n{session_json}",
            )
            monthly_table = run_copilot_cli(fixture, ["monthly"])
            session_table = run_copilot_cli(fixture, ["session"])
            self.assert_raw_snapshot(
                "copilot_cli__unified_monthly_and_session_table.snap",
                f"Monthly\n{monthly_table}\n\nSession\n{session_table}",
            )

    def test_reports_copilot_daily_usage_from_usage_records(self):
        with Fixture() as fixture:
            for relative in (
                "copilot/session-state/session-receipts/events.jsonl",
                "copilot/session-state/session-resumed-receipts/events.jsonl",
            ):
                fixture.copy_fixture(relative, relative)
            output = json.loads(
                run_copilot_cli(fixture, ["copilot", "daily", "--json"])
            )
            days = [
                (
                    day["date"],
                    day["inputTokens"],
                    day["outputTokens"],
                    day["cacheCreationTokens"],
                    day["cacheReadTokens"],
                )
                for day in output["daily"]
            ]
            self.assertEqual(
                days,
                [
                    ("2026-02-05", 200, 120, 100, 1200),
                    ("2026-02-06", 50, 60, 50, 400),
                    ("2026-02-07", 100, 40, 100, 300),
                    ("2026-02-08", 50, 30, 0, 200),
                ],
            )

    def test_reports_the_credits_copilot_recorded_for_a_resumed_session(self):
        with Fixture() as fixture:
            fixture.copy_fixture(
                "copilot/session-state/session-recorded-credits/events.jsonl",
                "copilot/session-state/session-recorded-credits/events.jsonl",
            )

            def session(mode):
                output = json.loads(
                    run_copilot_cli(
                        fixture,
                        ["copilot", "session", "--json", "--mode", mode],
                    )
                )
                entry = output["sessions"][0]
                return (
                    entry["totalCost"],
                    [
                        entry["inputTokens"],
                        entry["cacheCreationTokens"],
                        entry["cacheReadTokens"],
                        entry["outputTokens"],
                    ],
                )

            recorded = 0.004_024_719
            tokens = [6, 16_517, 16_473, 10]
            auto_cost, auto_tokens = session("auto")
            display_cost, display_tokens = session("display")
            calculated_cost, calculated_tokens = session("calculate")
            self.assertLess(abs(auto_cost - recorded), 1e-12, str(auto_cost))
            self.assertLess(abs(display_cost - recorded), 1e-12, str(display_cost))
            token_priced = (
                6.0 * 2.5e-6
                + 16_517.0 * 2.5e-6
                + 16_473.0 * 2.5e-7
                + 10.0 * 1.5e-5
            )
            self.assertLess(
                abs(calculated_cost - token_priced), 1e-12, str(calculated_cost)
            )
            self.assertEqual(auto_tokens, tokens)
            self.assertEqual(display_tokens, tokens)
            self.assertEqual(calculated_tokens, tokens)


class IncompleteInputCliTest(SourceCliTestCase):
    def test_an_unchanged_incomplete_document_is_skipped_at_any_report_clock(self):
        with Fixture() as fixture:
            broken = fixture.write_file(
                "opencode/storage/message/session/broken.json",
                '{"id":"broken","role":"assistant","modelID":"gpt-5","tokens":{"input":',
            )
            set_modified(broken, "2026-01-02T11:59:30Z")

            def run(now):
                result = run_command(
                    fixture,
                    [
                        "opencode",
                        "daily",
                        "--json",
                        "--offline",
                        "--debug",
                        "--mode",
                        "display",
                    ],
                    env={
                        "OPENCODE_DATA_DIR": fixture.path("opencode"),
                        "CCUSAGE_TEST_NOW": now,
                        "LOG_LEVEL": "3",
                    },
                )
                if result.returncode != 0:
                    raise AssertionError(
                        f"ccusage failed: {stderr_text(result)}"
                    )
                return stdout_text(result), stderr_text(result)

            fresh, fresh_diagnostics = run("2026-01-02T12:00:00Z")
            stale, stale_diagnostics = run("2026-01-02T12:01:30Z")
            for diagnostics in (fresh_diagnostics, stale_diagnostics):
                self.assertIn(
                    "WARN  opencode: skipped 1 input (invalid data)", diagnostics
                )
                self.assertNotIn("still being written", diagnostics)
            self.assertEqual(fresh, stale)


class InvalidTimestampCliTest(SourceCliTestCase):
    def test_undated_usage_is_dropped_with_one_warning_line_on_stderr(self):
        lines = [
            '{"type":"gemini","timestamp":"2026-02-24T02:00:00.000Z","model":"gemini-2.5-pro","tokens":{"input":100,"output":20}}',
            '{"type":"gemini","model":"gemini-2.5-pro","tokens":{"input":7777,"output":7777}}',
            '{"type":"gemini","timestamp":"yesterday","model":"gemini-2.5-pro","tokens":{"input":7777,"output":7777}}',
        ]
        with Fixture() as fixture:
            fixture.write_file(
                "gemini/chats/session.jsonl", "\n".join(lines) + "\n"
            )
            result = run_command(
                fixture,
                [
                    "gemini",
                    "daily",
                    "--json",
                    "--offline",
                    "--no-color",
                    "--timezone",
                    "UTC",
                ],
                env={"GEMINI_DATA_DIR": fixture.path("gemini")},
            )
            stderr = stderr_text(result)
            if result.returncode != 0:
                raise AssertionError(f"ccusage failed: {stderr}")
            report = json.loads(stdout_text(result))
            self.assertEqual(report["totals"]["totalTokens"], 120)
            self.assertEqual(
                stderr.splitlines(),
                ["WARN  gemini: skipped 2 records in 1 input (invalid timestamp)"],
            )


def opencode_fixture():
    fixture = Fixture()
    fixture.create_dir_all("opencode")
    database = sqlite3.connect(str(fixture.path("opencode/opencode.db")))
    try:
        database.executescript(
            "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
            "seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT);"
            "CREATE TABLE session (id TEXT PRIMARY KEY, time_created INTEGER, cost REAL, "
            "tokens_input INTEGER, tokens_output INTEGER, tokens_cache_read INTEGER, "
            "tokens_cache_write INTEGER, tokens_reasoning INTEGER, model TEXT);"
        )
        assistant = (
            '{"model":%s,"time":{"created":%d},"content":[],"tokens":'
            '{"input":10,"output":2,"reasoning":0,"cache":{"read":0,"write":0}},'
            '"cost":0.01}'
            % (MODEL, instant_millis("2026-01-02T00:00:00Z"))
        )

        def compaction(created):
            return (
                '{"status":"completed","reason":"auto","summary":"s","model":%s,'
                '"time":{"created":%d},"tokens":{"input":100,"output":20,'
                '"reasoning":7,"cache":{"read":30,"write":5}},"cost":0.02}'
                % (MODEL, created)
            )

        rows = [
            (
                "mixed-assistant",
                "mixed-session",
                "assistant",
                0,
                instant_millis("2026-01-02T00:00:00Z"),
                assistant,
            ),
            (
                "mixed-compaction",
                "mixed-session",
                "compaction",
                1,
                instant_millis("2026-01-02T00:00:00.001Z"),
                compaction(instant_millis("2026-01-02T00:00:00.001Z")),
            ),
            (
                "lone-compaction",
                "lone-session",
                "compaction",
                5,
                instant_millis("2026-02-02T00:00:00Z"),
                compaction(instant_millis("2026-02-02T00:00:00Z")),
            ),
        ]
        database.executemany(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, data) "
            "VALUES (?, ?, ?, ?, ?, ?)",
            rows,
        )
        database.executemany(
            "INSERT INTO session (id, time_created, cost, tokens_input, tokens_output, "
            "tokens_cache_read, tokens_cache_write, tokens_reasoning, model) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            [
                (
                    "mixed-session",
                    instant_millis("2026-01-02T00:00:00Z"),
                    9.99,
                    9999,
                    9999,
                    0,
                    0,
                    0,
                    MODEL,
                ),
                (
                    "lone-session",
                    instant_millis("2026-02-02T00:00:00Z"),
                    0.05,
                    300,
                    40,
                    30,
                    5,
                    7,
                    MODEL,
                ),
            ],
        )
        database.commit()
    finally:
        database.close()
    return fixture


def run_opencode_cli(fixture, args):
    result = run_command(
        fixture,
        [
            "opencode",
            *args,
            "--mode",
            "display",
            "--offline",
            "--no-color",
            "--timezone",
            "UTC",
        ],
        env={
            "OPENCODE_DATA_DIR": fixture.path("opencode"),
            "LOG_LEVEL": "0",
            "COLUMNS": "120",
        },
    )
    if result.returncode != 0:
        raise AssertionError(f"ccusage CLI failed: {stderr_text(result)}")
    return stdout_text(result)


def opencode_totals(json_text):
    report = json.loads(json_text)
    totals = report["totals"]
    return totals["totalTokens"], totals["totalCost"]


class OpencodeCliTest(SourceCliTestCase):
    def test_opencode_period_reports_count_compaction_usage(self):
        with opencode_fixture() as fixture:
            for kind in ("daily", "weekly", "monthly"):
                tokens, cost = opencode_totals(
                    run_opencode_cli(fixture, [kind, "--json"])
                )
                self.assertEqual(tokens, 336, f"{kind} total tokens")
                self.assertLess(abs(cost - 0.05), 1e-9, f"{kind} total cost {cost}")

    def test_opencode_session_report_counts_compaction_once(self):
        with opencode_fixture() as fixture:
            json_output = run_opencode_cli(fixture, ["session", "--json"])
            tokens, cost = opencode_totals(json_output)
            self.assertEqual(tokens, 556)
            self.assertLess(abs(cost - 0.08), 1e-9, f"session total cost {cost}")

    def test_opencode_compaction_report_tables_snapshot(self):
        with opencode_fixture() as fixture:
            for kind in ("daily", "weekly", "monthly", "session"):
                self.assert_raw_snapshot(
                    f"opencode_cli__opencode_compaction_{kind}_table.snap",
                    run_opencode_cli(fixture, [kind]),
                )

    def test_opencode_logs_an_unindexed_date_window_once_when_the_parallel_read_falls_back(
        self,
    ):
        with Fixture() as fixture:
            fixture.create_dir_all("opencode")
            database = sqlite3.connect(
                str(fixture.path("opencode/opencode.db"))
            )
            try:
                database.executescript(
                    "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, "
                    "type TEXT, seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, "
                    "data TEXT) WITHOUT ROWID;"
                    "CREATE TABLE padding (bytes BLOB);"
                    "INSERT INTO padding VALUES (zeroblob(70000000));"
                )
                database.commit()
            finally:
                database.close()
            result = run_command(
                fixture,
                [
                    "opencode",
                    "daily",
                    "--since",
                    "20260101",
                    "--debug",
                    "--json",
                    "--offline",
                    "--timezone",
                    "UTC",
                ],
                env={"OPENCODE_DATA_DIR": fixture.path("opencode")},
            )
            stderr = result.stderr.decode("utf-8", errors="replace")
            if result.returncode != 0:
                raise AssertionError(f"ccusage CLI failed: {stderr}")
            self.assertEqual(
                stderr.count("scanning unfiltered"), 1, stderr
            )


class PricingCliTest(SourceCliTestCase):
    def test_unified_calculate_uses_the_logged_host_listing_for_droid_and_hermes(self):
        model = "deepinfra/zai-org/GLM-4.7-Flash"
        with Fixture() as fixture:
            droid = fixture.root / "droid"
            hermes = fixture.root / "hermes"
            droid.mkdir()
            hermes.mkdir()
            fixture.write_file(
                "droid/test.settings.json",
                json.dumps(
                    {
                        "model": model,
                        "providerLock": "deepinfra",
                        "providerLockTimestamp": "2026-11-17T10:00:00Z",
                        "tokenUsage": {
                            "inputTokens": 1_000_000,
                            "outputTokens": 1_000_000,
                        },
                    },
                    separators=(",", ":"),
                ),
            )
            database = sqlite3.connect(str(hermes / "state.db"))
            try:
                database.executescript(
                    "CREATE TABLE sessions (id TEXT, model TEXT, billing_provider TEXT, "
                    "started_at REAL, message_count INTEGER, input_tokens INTEGER, "
                    "output_tokens INTEGER, cache_read_tokens INTEGER, "
                    "cache_write_tokens INTEGER, reasoning_tokens INTEGER, "
                    "estimated_cost_usd REAL, actual_cost_usd REAL);"
                )
                database.execute(
                    "INSERT INTO sessions (id, model, started_at, message_count, "
                    "input_tokens, output_tokens) VALUES (?, ?, ?, ?, ?, ?)",
                    ("test", model, 1794909600.0, 1, 1_000_000, 1_000_000),
                )
                database.commit()
            finally:
                database.close()
            result = run_command(
                fixture,
                [
                    "daily",
                    "--json",
                    "--offline",
                    "--mode",
                    "calculate",
                    "--by-agent",
                ],
                env={
                    "DROID_SESSIONS_DIR": droid,
                    "HERMES_HOME": hermes,
                },
            )
            if result.returncode != 0:
                raise AssertionError(
                    f"ccusage failed: {stderr_text(result)}"
                )
            report = json.loads(stdout_text(result))
            day = report["daily"][0]
            rows = day["agents"]
            self.assertEqual(len(rows), 2, str(report))
            total = day["totalCost"]
            for agent in ("droid", "hermes"):
                row = next(row for row in rows if row["agent"] == agent)
                cost = row["totalCost"]
                self.assertLess(
                    abs(cost - 0.46), 1e-12, f"{agent} billed cost {cost}: {report}"
                )
            self.assertLess(abs(total - 0.92), 1e-12, str(report))


def qwen_fixture():
    fixture = Fixture()
    fixture.write_file(
        "qwen/projects/myProject/chats/until-day.jsonl",
        '{"type":"assistant","model":"qwen3-coder-plus","timestamp":"2026-02-24T02:00:00.000Z","sessionId":"until-day","usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":50}}',
    )
    fixture.write_file(
        "qwen/projects/myProject/chats/after-day.jsonl",
        '{"type":"assistant","model":"qwen3-coder-plus","timestamp":"2026-02-24T18:00:00.000Z","sessionId":"after-day","usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":5}}',
    )
    return fixture


def run_qwen_cli(fixture, args):
    result = run_command(
        fixture,
        args,
        env={
            "QWEN_DATA_DIR": fixture.path("qwen"),
            "COLUMNS": "240",
        },
    )
    if result.returncode != 0:
        raise AssertionError(
            f"ccusage {args!r} failed: {stderr_text(result)}"
        )
    return stdout_text(result)


class QwenCliTest(SourceCliTestCase):
    def test_no_qwen_rows_has_null_totals_for_every_report(self):
        with qwen_fixture() as fixture:
            for report in ("daily", "weekly", "monthly", "session"):
                with self.subTest(report=report):
                    args = ["qwen", report, "--since", "20260301", "--offline", "--json"]
                    rows = "sessions" if report == "session" else report
                    self.assertEqual(
                        json.loads(run_qwen_cli(fixture, args)),
                        {rows: [], "totals": None},
                    )

    def test_qwen_session_window_keeps_sessions_last_active_on_the_until_day(self):
        with qwen_fixture() as fixture:
            report = json.loads(
                run_qwen_cli(fixture, [*QWEN_WINDOW_ARGS, "--json"])
            )
            self.assertEqual(len(report["sessions"]), 1)
            self.assertEqual(report["sessions"][0]["sessionId"], "until-day")
            self.assertEqual(
                report["sessions"][0]["lastActivity"],
                "2026-02-24T02:00:00.000Z",
            )
            self.assertEqual(report["totals"]["totalTokens"], 150)
            self.assert_raw_snapshot(
                "qwen_cli__qwen_cli_session_window_table.snap",
                run_qwen_cli(fixture, QWEN_WINDOW_ARGS),
            )

    def test_qwen_session_includes_archived_chat_files(self):
        with Fixture() as fixture:
            fixture.write_file(
                "qwen/projects/myProject/chats/live.jsonl",
                '{"type":"assistant","model":"qwen3-coder-plus","timestamp":"2026-02-24T02:00:00.000Z","sessionId":"live","usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":50}}',
            )
            fixture.write_file(
                "qwen/projects/myProject/chats/archive/archived.jsonl",
                '{"type":"assistant","model":"qwen3-coder-plus","timestamp":"2026-02-24T03:00:00.000Z","sessionId":"archived","usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":5}}',
            )
            report = json.loads(
                run_qwen_cli(
                    fixture,
                    [
                        "qwen",
                        "session",
                        "--since",
                        "20260224",
                        "--until",
                        "20260224",
                        "--timezone",
                        "UTC",
                        "--mode",
                        "display",
                        "--offline",
                        "--no-color",
                        "--json",
                    ],
                )
            )
            sessions = report["sessions"]
            ids = [session["sessionId"] for session in sessions]
            self.assertIn("live", ids)
            self.assertIn("archived", ids)
            self.assertEqual(report["totals"]["totalTokens"], 165)

    def test_qwen_session_keeps_an_archived_stale_part_of_a_session_active_in_the_window(
        self,
    ):
        def usage(timestamp, prompt):
            return (
                '{"type":"assistant","model":"qwen3-coder-plus","timestamp":"%s",'
                '"sessionId":"split","usageMetadata":{"promptTokenCount":%d,'
                '"candidatesTokenCount":0}}' % (timestamp, prompt)
            )

        with Fixture() as fixture:
            archived = fixture.write_file(
                "qwen/projects/myProject/chats/archive/split.jsonl",
                usage("2026-01-01T00:00:00.000Z", 10),
            )
            current = fixture.write_file(
                "qwen/projects/myProject/chats/split.jsonl",
                usage("2099-01-05T00:00:00.000Z", 100),
            )
            set_modified(archived, "2099-01-01T00:00:00Z")
            set_modified(current, "2099-01-05T01:00:00Z")
            result = run_command(
                fixture,
                [
                    "qwen",
                    "session",
                    "--since",
                    "20990104",
                    "--timezone",
                    "UTC",
                    "--mode",
                    "display",
                    "--offline",
                    "--json",
                ],
                env={
                    "QWEN_DATA_DIR": fixture.path("qwen"),
                    "CCUSAGE_TEST_NOW": "2099-01-06T00:00:00Z",
                },
            )
            if result.returncode != 0:
                raise AssertionError(
                    f"ccusage failed: {stderr_text(result)}"
                )
            report = json.loads(stdout_text(result))
            self.assertEqual(report["totals"]["totalTokens"], 110)


class RootsCliTest(SourceCliTestCase):
    def test_debug_reports_missing_home_once_for_every_default_root_reader(self):
        with Fixture() as fixture:
            for agent in ("zcode", "goose", "antigravity"):
                result = run_command(
                    fixture,
                    [agent, "daily", "--debug", "--offline", "--json"],
                    env={"LOG_LEVEL": "0"},
                    remove_env=("HOME", "USERPROFILE", "XDG_CONFIG_HOME"),
                )
                stderr = stderr_text(result)
                self.assertEqual(
                    stderr.count(
                        "Unable to resolve default data roots: home directory is not set"
                    ),
                    1,
                    f"{agent}: {stderr}",
                )


if __name__ == "__main__":
    unittest.main()
