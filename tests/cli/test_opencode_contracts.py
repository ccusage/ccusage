"""Black-box contracts for OpenCode JSON/SQLite loading, pricing and Claude claims."""

import datetime
import json
import math
import os
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path

try:
    BINARY = Path(os.environ["CCUSAGE_BIN"]).resolve(strict=True)
except (KeyError, FileNotFoundError) as exc:
    raise RuntimeError("CCUSAGE_BIN must point at a ccusage binary") from exc

HERMETIC_DIRS = (
    "cwd",
    "home",
    "xdg-config",
    "xdg-data",
    "xdg-cache",
    "tmp",
    "claude",
    "opencode",
)
TEST_NOW = "2026-01-02T12:00:00Z"
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)


def epoch_millis(timestamp):
    instant = datetime.datetime.fromisoformat(timestamp.replace("Z", "+00:00"))
    delta = instant - EPOCH
    return (delta.days * 86_400 + delta.seconds) * 1_000 + delta.microseconds // 1_000


def legacy_payload(
    message_id,
    session_id,
    created,
    input_tokens,
    output_tokens,
    *,
    model="gpt-5",
    provider="openai",
    extra=None,
):
    record = {
        "id": message_id,
        "sessionID": session_id,
        "role": "assistant",
        "modelID": model,
        "providerID": provider,
        "time": {"created": created},
        "tokens": {"input": input_tokens, "output": output_tokens},
    }
    if extra:
        record.update(extra)
    return record


def v2_payload(
    created,
    input_tokens,
    output_tokens,
    *,
    model="gpt-5",
    provider="openai",
    content=None,
    extra=None,
):
    record = {
        "model": {"id": model, "providerID": provider},
        "time": {"created": created},
        "tokens": {"input": input_tokens, "output": output_tokens},
        "content": content if content is not None else [],
    }
    if extra:
        record.update(extra)
    return record


class OpenCodeFixture:
    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(prefix="ccusage-opencode-")
        self.root = Path(self._directory.name).resolve()
        for relative in HERMETIC_DIRS:
            (self.root / relative).mkdir(parents=True, exist_ok=True)
        (self.root / "claude" / "projects").mkdir(parents=True, exist_ok=True)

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

    def write_file(self, relative, contents):
        path = self.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(contents, bytes):
            path.write_bytes(contents)
        else:
            path.write_text(contents, encoding="utf-8")
        return path.resolve()

    def write_json(self, relative, value):
        return self.write_file(relative, json.dumps(value, separators=(",", ":")))

    def database(self, relative):
        path = self.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        return sqlite3.connect(str(path))

    def run(self, args, *, env=None, remove_env=()):
        root = self.root
        environment = {
            "HOME": str(root / "home"),
            "USERPROFILE": str(root / "home"),
            "XDG_CONFIG_HOME": str(root / "xdg-config"),
            "XDG_DATA_HOME": str(root / "xdg-data"),
            "XDG_CACHE_HOME": str(root / "xdg-cache"),
            "TMPDIR": str(root / "tmp"),
            "TZ": "UTC",
            "NO_COLOR": "1",
            "DO_NOT_TRACK": "1",
            "CCUSAGE_TELEMETRY_DISABLED": "1",
            "CCUSAGE_TEST_NOW": TEST_NOW,
            "LOG_LEVEL": "0",
            "COLUMNS": "200",
            "CLAUDE_CONFIG_DIR": str(root / "claude"),
            "OPENCODE_DATA_DIR": str(root / "opencode"),
        }
        if "TZDIR" in os.environ:
            environment["TZDIR"] = os.environ["TZDIR"]
        if env:
            for key, value in env.items():
                if value is None:
                    environment.pop(key, None)
                else:
                    environment[key] = str(value)
        for key in remove_env:
            environment.pop(key, None)
        return subprocess.run(
            [str(BINARY), *[str(arg) for arg in args]],
            cwd=root / "cwd",
            env=environment,
            input=b"",
            capture_output=True,
            timeout=60,
        )

    def run_json(self, args, *, env=None, remove_env=()):
        result = self.run(args, env=env, remove_env=remove_env)
        assert_success(result)
        error_text = result.stderr.decode("utf-8", errors="replace")
        if error_text:
            raise AssertionError(f"unexpected stderr for {args}: {error_text!r}")
        return json.loads(result.stdout.decode("utf-8"))


def assert_success(result):
    if result.returncode != 0:
        stderr = result.stderr.decode("utf-8", errors="replace")
        raise AssertionError(f"ccusage exited {result.returncode}: {stderr}")


def stdout_text(result):
    return result.stdout.decode("utf-8")


def stderr_text(result):
    return result.stderr.decode("utf-8", errors="replace")


def focused_args(report, *extra):
    return [
        "opencode",
        report,
        "--offline",
        "--json",
        "--mode",
        "display",
        "--timezone",
        "UTC",
        *extra,
    ]


def unified_args(report, *extra):
    return [
        report,
        "--offline",
        "--json",
        "--mode",
        "display",
        "--timezone",
        "UTC",
        *extra,
    ]


class OpenCodeContractTestCase(unittest.TestCase):
    maxDiff = None

    def fixture(self):
        fixture = OpenCodeFixture()
        self.addCleanup(fixture.cleanup)
        return fixture

    def assertMoney(self, actual, expected, message=None):
        if isinstance(actual, (int, float)) and math.isclose(
            float(actual), expected, rel_tol=1e-12, abs_tol=1e-12
        ):
            return
        detail = f"expected {expected!r}, got {actual!r}"
        self.fail(f"{message}: {detail}" if message else detail)

    def totals(self, report):
        return report["totals"]


class OpenCodeSchemaContractTests(OpenCodeContractTestCase):
    def test_missing_sqlite_columns_skip_only_the_damaged_record(self):
        when = epoch_millis(TEST_NOW)
        for table, usage in (
            ("message", {"role": "assistant", "modelID": "gpt-5", "providerID": "openai",
                         "time": {"created": when}, "tokens": {"input": 10, "output": 1}}),
            ("session_message", v2_payload(when, 10, 1)),
        ):
            with self.subTest(table=table):
                fixture = self.fixture()
                db = fixture.database("opencode/opencode.db")
                try:
                    db.execute(f"CREATE TABLE {table} (id, session_id, type, time_created, data)")
                    raw = json.dumps(usage)
                    db.executemany(
                        f"INSERT INTO {table} VALUES (?, ?, 'assistant', ?, ?)",
                        [(None, "s", when, raw), ("broken", None, when, raw), ("empty", "s", when, ""),
                         ("null", "s", when, None), ("good", "s", when, raw)],
                    )
                    db.commit()
                finally:
                    db.close()
                result = fixture.run(focused_args("daily", "--debug"), env={"LOG_LEVEL": None})
                assert_success(result)
                self.assertEqual(json.loads(result.stdout)["totals"]["totalTokens"], 11)
                errors = stderr_text(result)
                self.assertIn("skipped 4 records in 1 input (invalid data)", errors)
                self.assertIn(f"{table}:1: database column read failed", errors)
                self.assertNotIn(raw, errors)

    def test_missing_usage_keeps_the_session_message_row_count_in_debug_output(self):
        fixture = self.fixture()
        db = fixture.database("opencode/opencode.db")
        try:
            db.execute("CREATE TABLE session_message (id, session_id, type, data)")
            db.execute("INSERT INTO session_message VALUES ('a', 's', 'user', 'ignored')")
            db.execute("INSERT INTO session_message VALUES ('b', 's', 'assistant', NULL)")
            db.commit()
        finally:
            db.close()
        result = fixture.run(focused_args("daily", "--debug"), env={"LOG_LEVEL": None})
        assert_success(result)
        self.assertIn("OpenCode v2 rows produced no usage entries: 2 rows", stderr_text(result))
        self.assertIn("session_message:b: database column read failed", stderr_text(result))

    def test_sqlite_timestamp_columns_preserve_numeric_types_and_truncation(self):
        fixture = self.fixture()
        db = fixture.database("opencode/opencode.db")
        try:
            db.execute("CREATE TABLE session_message (id, session_id, type, time_created, data)")
            for i, when in enumerate(("1.7673552e12", 1767355200000.75, 1767355200000, b"1767355200000", None)):
                body = v2_payload(None, 10 << i, 1)
                del body["time"]
                db.execute(
                    "INSERT INTO session_message VALUES (?, 's', 'assistant', ?, ?)",
                    (f"m{i}", when, json.dumps(body)),
                )
            db.commit()
        finally:
            db.close()
        daily = fixture.run_json(focused_args("daily"))
        self.assertEqual([row["date"] for row in daily["daily"]], ["2026-01-02"])
        self.assertEqual(daily["totals"]["inputTokens"], 70)
        self.assertEqual(daily["totals"]["outputTokens"], 3)

    def test_multiple_readers_match_the_ordered_scan_across_sparse_rowids(self):
        fixture = self.fixture()
        db = fixture.database("opencode/opencode.db")
        try:
            db.execute("PRAGMA journal_mode = WAL")
            db.execute(
                "CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, "
                "time_created INTEGER, seq INTEGER, data TEXT)"
            )
            when = epoch_millis(TEST_NOW)
            db.execute(
                "INSERT INTO session_message VALUES ('ignore', 's', 'user', ?, 1, zeroblob(34603008))",
                (when,),
            )
            for i, rowid in enumerate((-(1 << 63), -10000, 0, 5, 1 << 61, (1 << 63) - 1)):
                raw = json.dumps(v2_payload(when, 10 << i, 1))
                db.execute(
                    "INSERT INTO session_message (rowid, id, session_id, type, time_created, seq, data) "
                    "VALUES (?, ?, 's', 'assistant', ?, ?, ?)",
                    (rowid, f"m{i % 5}", when, i, raw + "\0ignored"),
                )
            db.commit()
        finally:
            db.close()
        direct = fixture.run_json(focused_args("daily", "--single-thread"))
        self.assertEqual(direct["totals"]["inputTokens"], 310)
        self.assertEqual(direct["totals"]["outputTokens"], 5)
        self.assertEqual(fixture.run_json(focused_args("daily")), direct)

    def test_v2_schema_without_time_created_uses_payload_timestamps_and_skips_incomplete_compactions(self):
        fixture = self.fixture()
        database = fixture.database("opencode/opencode.db")
        try:
            database.execute(
                "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
                "seq INTEGER NOT NULL DEFAULT 0, data TEXT)"
            )
            rows = [
                (
                    "v2-a",
                    "sess-a",
                    "assistant",
                    0,
                    json.dumps(
                        v2_payload(epoch_millis("2026-01-02T10:00:00Z"), 10, 2),
                        separators=(",", ":"),
                    ),
                ),
                (
                    "v2-compaction",
                    "sess-b",
                    "compaction",
                    0,
                    json.dumps(
                        v2_payload(
                            epoch_millis("2026-01-02T11:00:00Z"),
                            100,
                            20,
                            extra={"status": "completed"},
                        ),
                        separators=(",", ":"),
                    ),
                ),
                (
                    "v2-running-compaction",
                    "sess-b",
                    "compaction",
                    1,
                    json.dumps(
                        v2_payload(
                            epoch_millis("2026-01-02T11:00:00Z"),
                            999,
                            999,
                            extra={"status": "running"},
                        ),
                        separators=(",", ":"),
                    ),
                ),
                (
                    "v2-user",
                    "sess-a",
                    "user",
                    2,
                    json.dumps(
                        v2_payload(epoch_millis("2026-01-02T11:00:00Z"), 999, 999),
                        separators=(",", ":"),
                    ),
                ),
                (
                    "v2-outside-window",
                    "sess-a",
                    "assistant",
                    3,
                    json.dumps(
                        v2_payload(epoch_millis("2026-01-03T10:00:00Z"), 500, 500),
                        separators=(",", ":"),
                    ),
                ),
            ]
            database.executemany(
                "INSERT INTO session_message (id, session_id, type, seq, data) "
                "VALUES (?, ?, ?, ?, ?)",
                rows,
            )
            database.commit()
        finally:
            database.close()
        for report_name in ("daily", "weekly", "monthly", "session"):
            with self.subTest(report=report_name):
                report = fixture.run_json(focused_args(report_name))
                totals = self.totals(report)
                self.assertEqual(totals["inputTokens"], 610)
                self.assertEqual(totals["outputTokens"], 522)
                self.assertEqual(totals["totalTokens"], 1132)
                self.assertEqual(totals["totalCost"], 0.0)
        bounded = fixture.run_json(
            focused_args("daily", "--since", "20260102", "--until", "20260102")
        )
        totals = self.totals(bounded)
        self.assertEqual(totals["inputTokens"], 110)
        self.assertEqual(totals["outputTokens"], 22)
        self.assertEqual(totals["totalTokens"], 132)
        self.assertEqual(len(bounded["daily"]), 1)
        self.assertEqual(bounded["daily"][0]["date"], "2026-01-02")

    def test_v1_message_schema_without_time_created_filters_by_payload_and_warns_on_unsupported_v2(self):
        fixture = self.fixture()
        database = fixture.database("opencode/opencode.db")
        try:
            database.execute(
                "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT)"
            )
            database.execute(
                "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, seq INTEGER)"
            )
            database.executemany(
                "INSERT INTO message (id, session_id, data) VALUES (?, ?, ?)",
                [
                    (
                        "inside",
                        "s",
                        json.dumps(
                            legacy_payload(
                                "inside",
                                "s",
                                epoch_millis("2026-01-02T10:00:00Z"),
                                10,
                                1,
                            ),
                            separators=(",", ":"),
                        ),
                    ),
                    (
                        "outside",
                        "s",
                        json.dumps(
                            legacy_payload(
                                "outside",
                                "s",
                                epoch_millis("2026-01-03T10:00:00Z"),
                                20,
                                2,
                            ),
                            separators=(",", ":"),
                        ),
                    ),
                ],
            )
            database.commit()
        finally:
            database.close()
        bounded = fixture.run_json(
            focused_args("daily", "--since", "20260102", "--until", "20260102")
        )
        totals = self.totals(bounded)
        self.assertEqual(totals["inputTokens"], 10)
        self.assertEqual(totals["outputTokens"], 1)
        self.assertEqual(totals["totalTokens"], 11)
        unbounded = fixture.run_json(focused_args("daily"))
        totals = self.totals(unbounded)
        self.assertEqual(totals["inputTokens"], 30)
        self.assertEqual(totals["outputTokens"], 3)
        self.assertEqual(totals["totalTokens"], 33)
        database_path = fixture.path("opencode/opencode.db")
        result = fixture.run(
            focused_args("daily", "--since", "20260102", "--until", "20260102", "--debug"),
            env={"LOG_LEVEL": "3"},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(
            stderr_text(result),
            "\n".join([
                "OpenCode message.time_created is not OpenCode's indexed millisecond time; "
                f"scanning unfiltered: {database_path}",
                "WARN  opencode: skipped 1 input (unexpected shape)",
                f"opencode: unexpected shape: {database_path}: database schema is not supported",
            ]) + "\n",
        )
        self.assertEqual(json.loads(stdout_text(result))["totals"]["totalTokens"], 11)

    def test_stale_time_created_column_without_index_scans_unfiltered_and_uses_payload_timestamp(self):
        fixture = self.fixture()
        database = fixture.database("opencode/opencode.db")
        try:
            database.execute(
                "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT)"
            )
            database.executemany(
                "INSERT INTO message (id, session_id, time_created, data) VALUES (?, ?, ?, ?)",
                [
                    (
                        "inside",
                        "s",
                        epoch_millis("2025-12-01T00:00:00Z"),
                        json.dumps(
                            legacy_payload(
                                "inside",
                                "s",
                                epoch_millis("2026-01-02T10:00:00Z"),
                                10,
                                1,
                            ),
                            separators=(",", ":"),
                        ),
                    ),
                    (
                        "outside",
                        "s",
                        epoch_millis("2026-01-02T10:00:00Z"),
                        json.dumps(
                            legacy_payload(
                                "outside",
                                "s",
                                epoch_millis("2025-12-01T00:00:00Z"),
                                20,
                                2,
                            ),
                            separators=(",", ":"),
                        ),
                    ),
                ],
            )
            database.commit()
        finally:
            database.close()
        database_path = fixture.path("opencode/opencode.db")
        result = fixture.run(
            focused_args("daily", "--since", "20260102", "--until", "20260102", "--debug"),
            env={"LOG_LEVEL": "3"},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(json.loads(stdout_text(result))["totals"]["totalTokens"], 11)
        self.assertEqual(
            stderr_text(result).splitlines()[0],
            "OpenCode message.time_created is not OpenCode's indexed millisecond time; "
            f"scanning unfiltered: {database_path}",
        )

    def test_legacy_channel_database_is_sorted_and_default_database_takes_precedence(self):
        fixture = self.fixture()
        for name, message_id, input_tokens in [
            ("opencode-beta.db", "ch-beta", 20),
            ("opencode-zeta.db", "ch-zeta", 777),
        ]:
            database = fixture.database(f"opencode/{name}")
            try:
                database.execute(
                    "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT)"
                )
                database.execute(
                    "INSERT INTO message (id, session_id, data) VALUES (?, ?, ?)",
                    (
                        message_id,
                        "s",
                        json.dumps(
                            legacy_payload(
                                message_id,
                                "s",
                                epoch_millis("2026-01-02T10:00:00Z"),
                                input_tokens,
                                0,
                            ),
                            separators=(",", ":"),
                        ),
                    ),
                )
                database.commit()
            finally:
                database.close()
        fixture.write_json(
            "opencode/storage/message/s/json-sidecar.json",
            legacy_payload(
                "json-sidecar",
                "s",
                epoch_millis("2026-01-02T10:00:00Z"),
                11,
                1,
            ),
        )
        channel = fixture.run_json(focused_args("daily"))
        totals = self.totals(channel)
        self.assertEqual(totals["inputTokens"], 31)
        self.assertEqual(totals["outputTokens"], 1)
        self.assertEqual(totals["totalTokens"], 32)
        database = fixture.database("opencode/opencode.db")
        try:
            database.execute(
                "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT)"
            )
            database.execute(
                "INSERT INTO message (id, session_id, data) VALUES (?, ?, ?)",
                (
                    "default",
                    "s",
                    json.dumps(
                        legacy_payload(
                            "default",
                            "s",
                            epoch_millis("2026-01-02T10:00:00Z"),
                            5,
                            0,
                        ),
                        separators=(",", ":"),
                    ),
                ),
            )
            database.commit()
        finally:
            database.close()
        default_database = fixture.run_json(focused_args("daily"))
        totals = self.totals(default_database)
        self.assertEqual(totals["inputTokens"], 16)
        self.assertEqual(totals["outputTokens"], 1)
        self.assertEqual(totals["totalTokens"], 17)

    def test_corrupt_database_falls_back_to_legacy_json_with_sanitised_diagnostics(self):
        fixture = self.fixture()
        database_path = fixture.write_file("opencode/opencode.db", "SECRET_CANARY")
        fixture.write_json(
            "opencode/storage/message/s1/good.json",
            legacy_payload(
                "good",
                "s1",
                epoch_millis("2026-01-02T10:00:00Z"),
                10,
                2,
            ),
        )
        bad_path = fixture.write_file(
            "opencode/storage/message/s1/bad.json", "{SECRET_CANARY"
        )
        result = fixture.run(
            focused_args("daily", "--debug"),
            env={"LOG_LEVEL": "3"},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(
            stderr_text(result),
            "\n".join([
                "WARN  opencode: skipped 2 inputs (invalid data)",
                f"opencode: invalid data: {database_path}: database is corrupt or invalid",
                f"opencode: invalid data: {bad_path}: JSON syntax error at line 1, column 2",
            ]) + "\n",
        )
        self.assertNotIn("SECRET_CANARY", stdout_text(result))
        self.assertNotIn("SECRET_CANARY", stderr_text(result))
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 12)
        self.assertEqual(report["totals"]["inputTokens"], 10)
        self.assertEqual(report["totals"]["outputTokens"], 2)

    def test_missing_optional_source_is_quiet_even_with_debug_diagnostics(self):
        fixture = self.fixture()
        result = fixture.run(
            focused_args("daily", "--debug"),
            env={
                "OPENCODE_DATA_DIR": str(fixture.path("missing-opencode")),
                "LOG_LEVEL": "3",
            },
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["daily"], [])
        self.assertEqual(report["totals"]["totalTokens"], 0)


class OpenCodeDeduplicationContractTests(OpenCodeContractTestCase):
    def test_database_and_legacy_json_deduplicate_message_ids_across_directories(self):
        fixture = self.fixture()
        first = fixture.directory("stores/first")
        second = fixture.directory("stores/second")
        database = fixture.database("stores/first/opencode.db")
        try:
            database.execute(
                "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT)"
            )
            database.executemany(
                "INSERT INTO message (id, session_id, time_created, data) VALUES (?, ?, ?, ?)",
                [
                    (
                        "dup-db",
                        "s1",
                        epoch_millis("2026-01-02T10:00:00Z"),
                        json.dumps(
                            legacy_payload(
                                "dup-db",
                                "s1",
                                epoch_millis("2026-01-02T10:00:00Z"),
                                100,
                                10,
                            ),
                            separators=(",", ":"),
                        ),
                    ),
                    (
                        "only-db",
                        "s1",
                        epoch_millis("2026-01-02T10:01:00Z"),
                        json.dumps(
                            legacy_payload(
                                "only-db",
                                "s1",
                                epoch_millis("2026-01-02T10:01:00Z"),
                                50,
                                5,
                            ),
                            separators=(",", ":"),
                        ),
                    ),
                ],
            )
            database.commit()
        finally:
            database.close()
        fixture.write_json(
            "stores/first/storage/message/s1/dup-db.json",
            legacy_payload(
                "dup-db",
                "s1",
                epoch_millis("2026-01-02T10:00:00Z"),
                999,
                99,
            ),
        )
        fixture.write_json(
            "stores/first/storage/message/s1/dup-json-a.json",
            legacy_payload(
                "same-json",
                "s1",
                epoch_millis("2026-01-02T10:02:00Z"),
                7,
                3,
            ),
        )
        fixture.write_json(
            "stores/first/storage/message/s2/dup-json-b.json",
            legacy_payload(
                "same-json",
                "s2",
                epoch_millis("2026-01-02T10:02:00Z"),
                8,
                4,
            ),
        )
        fixture.write_json(
            "stores/second/storage/message/s2/dup-json-c.json",
            legacy_payload(
                "same-json",
                "s2",
                epoch_millis("2026-01-02T10:02:00Z"),
                9,
                5,
            ),
        )
        fixture.write_json(
            "stores/second/storage/message/s3/xdir.json",
            legacy_payload(
                "xdir-id",
                "s3",
                epoch_millis("2026-01-02T10:03:00Z"),
                11,
                1,
            ),
        )
        channel = fixture.database("stores/second/opencode-beta.db")
        try:
            channel.execute("CREATE TABLE message (id TEXT, session_id TEXT, data TEXT)")
            channel.executemany(
                "INSERT INTO message (id, session_id, data) VALUES (?, ?, ?)",
                [
                    (
                        "ch1",
                        "s4",
                        json.dumps(
                            legacy_payload(
                                "ch1",
                                "s4",
                                epoch_millis("2026-01-02T10:04:00Z"),
                                20,
                                2,
                            ),
                            separators=(",", ":"),
                        ),
                    ),
                    (
                        "same-json",
                        "s4",
                        json.dumps(
                            legacy_payload(
                                "same-json",
                                "s4",
                                epoch_millis("2026-01-02T10:04:00Z"),
                                999,
                                999,
                            ),
                            separators=(",", ":"),
                        ),
                    ),
                ],
            )
            channel.commit()
        finally:
            channel.close()
        zeta = fixture.database("stores/second/opencode-zeta.db")
        try:
            zeta.execute("CREATE TABLE message (id TEXT, session_id TEXT, data TEXT)")
            zeta.execute(
                "INSERT INTO message (id, session_id, data) VALUES (?, ?, ?)",
                (
                    "z1",
                    "s5",
                    json.dumps(
                        legacy_payload(
                            "z1",
                            "s5",
                            epoch_millis("2026-01-02T10:05:00Z"),
                            777,
                            7,
                        ),
                        separators=(",", ":"),
                    ),
                ),
            )
            zeta.commit()
        finally:
            zeta.close()
        env = {
            "OPENCODE_DATA_DIR": f"{first},{second},{first},{fixture.path('stores/missing')}"
        }
        daily = fixture.run_json(focused_args("daily"), env=env)
        totals = self.totals(daily)
        self.assertEqual(totals["inputTokens"], 188)
        self.assertEqual(totals["outputTokens"], 21)
        self.assertEqual(totals["totalTokens"], 209)
        self.assertEqual(totals["totalCost"], 0.0)
        session = fixture.run_json(focused_args("session"), env=env)
        rows = {
            row["sessionId"]: (row["inputTokens"], row["outputTokens"], row["totalTokens"])
            for row in session["sessions"]
        }
        self.assertEqual(
            rows,
            {
                "s1": (157, 18, 175),
                "s3": (11, 1, 12),
                "s4": (20, 2, 22),
            },
        )
        self.assertEqual(session["totals"]["totalTokens"], 209)

    def test_message_wins_over_compaction_with_same_id_in_earlier_directory(self):
        fixture = self.fixture()
        first = fixture.directory("stores/first")
        second = fixture.directory("stores/second")
        for directory, row_type, input_tokens, output_tokens, status in [
            (first, "compaction", 100, 20, "completed"),
            (second, "assistant", 5, 1, None),
        ]:
            database = fixture.database(f"{directory.relative_to(fixture.root)}/opencode.db")
            try:
                database.execute(
                    "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
                    "seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT)"
                )
                extra = {"status": status} if status is not None else None
                payload = v2_payload(
                    epoch_millis("2026-01-02T10:00:00Z"),
                    input_tokens,
                    output_tokens,
                    extra=extra,
                )
                database.execute(
                    "INSERT INTO session_message (id, session_id, type, seq, time_created, data) "
                    "VALUES (?, ?, ?, ?, ?, ?)",
                    (
                        "shared-id",
                        "s",
                        row_type,
                        0,
                        epoch_millis("2026-01-02T10:00:00Z"),
                        json.dumps(payload, separators=(",", ":")),
                    ),
                )
                database.commit()
            finally:
                database.close()
        report = fixture.run_json(
            focused_args("daily"),
            env={"OPENCODE_DATA_DIR": f"{first},{second}"},
        )
        totals = self.totals(report)
        self.assertEqual(totals["inputTokens"], 5)
        self.assertEqual(totals["outputTokens"], 1)
        self.assertEqual(totals["totalTokens"], 6)

    def test_session_aggregate_fallback_is_session_only_unbounded_and_suppressed_by_messages_anywhere(self):
        fixture = self.fixture()
        main = fixture.directory("stores/main")
        other = fixture.directory("stores/other")
        database = fixture.database("stores/main/opencode.db")
        try:
            database.executescript(
                "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
                "seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT);"
                "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_created INTEGER, cost REAL, "
                "tokens_input INTEGER, tokens_output INTEGER, tokens_cache_read INTEGER, "
                "tokens_cache_write INTEGER, tokens_reasoning INTEGER, model TEXT);"
                "CREATE TABLE session (id TEXT PRIMARY KEY, time_created INTEGER, cost REAL, "
                "tokens_input INTEGER, tokens_output INTEGER, tokens_cache_read INTEGER, "
                "tokens_cache_write INTEGER, tokens_reasoning INTEGER, model TEXT);"
            )
            now = epoch_millis("2026-01-02T10:00:00Z")
            database.execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, data) "
                "VALUES (?, ?, ?, ?, ?, ?)",
                (
                    "m-mixed",
                    "s-mixed",
                    "assistant",
                    0,
                    now,
                    json.dumps(
                        v2_payload(now, 10, 2),
                        separators=(",", ":"),
                    ),
                ),
            )
            database.executemany(
                "INSERT INTO session_v2 (id, time_created, cost, tokens_input, tokens_output, "
                "tokens_cache_read, tokens_cache_write, tokens_reasoning, model) "
                "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                [
                    (
                        "s-agg",
                        now,
                        0.4,
                        400,
                        80,
                        900,
                        100,
                        20,
                        json.dumps({"modelID": "claude-haiku-4.5", "provider": "anthropic"}),
                    ),
                    ("s-cost", now, 0.33, 0, 0, 0, 0, 0, "gpt-5"),
                    ("s-zero", now, 0.0, 0, 0, 0, 0, 0, "gpt-5"),
                    ("s-untimed", None, 0.88, 8888, 8888, 0, 0, 0, "gpt-5"),
                    ("s-mixed", now, 9.99, 9999, 9999, 0, 0, 0, "gpt-5"),
                    ("s-crossdir", now, 0.5, 100, 10, 0, 0, 0, "gpt-5"),
                ],
            )
            database.execute(
                "INSERT INTO session (id, time_created, cost, tokens_input, tokens_output, "
                "tokens_cache_read, tokens_cache_write, tokens_reasoning, model) "
                "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (
                    "s-legacy",
                    now,
                    0.05,
                    300,
                    40,
                    30,
                    5,
                    7,
                    json.dumps({"id": "gpt-5", "providerID": "openai"}),
                ),
            )
            database.commit()
        finally:
            database.close()
        fixture.write_json(
            "stores/other/storage/message/s-crossdir/cross-m.json",
            legacy_payload(
                "cross-m",
                "s-crossdir",
                epoch_millis("2026-01-02T10:00:00Z"),
                20,
                2,
            ),
        )
        env = {"OPENCODE_DATA_DIR": f"{main},{other}"}
        session = fixture.run_json(focused_args("session"), env=env)
        rows = {
            row["sessionId"]: (
                row["inputTokens"],
                row["outputTokens"],
                row["cacheCreationTokens"],
                row["cacheReadTokens"],
                row["totalTokens"],
                row["totalCost"],
            )
            for row in session["sessions"]
        }
        self.assertEqual(
            rows,
            {
                "s-agg": (400, 80, 100, 900, 1500, 0.4),
                "s-cost": (0, 0, 0, 0, 0, 0.33),
                "s-legacy": (300, 40, 5, 30, 382, 0.05),
                "s-mixed": (10, 2, 0, 0, 12, 0.0),
                "s-crossdir": (20, 2, 0, 0, 22, 0.0),
            },
        )
        totals = self.totals(session)
        self.assertEqual(totals["inputTokens"], 730)
        self.assertEqual(totals["outputTokens"], 124)
        self.assertEqual(totals["cacheCreationTokens"], 105)
        self.assertEqual(totals["cacheReadTokens"], 930)
        self.assertEqual(totals["totalTokens"], 1916)
        self.assertMoney(totals["totalCost"], 0.78)
        daily = fixture.run_json(focused_args("daily"), env=env)
        totals = self.totals(daily)
        self.assertEqual(totals["inputTokens"], 30)
        self.assertEqual(totals["outputTokens"], 4)
        self.assertEqual(totals["totalTokens"], 34)
        bounded = fixture.run_json(
            focused_args("session", "--since", "20260102", "--until", "20260102"),
            env=env,
        )
        totals = self.totals(bounded)
        self.assertEqual(totals["inputTokens"], 30)
        self.assertEqual(totals["outputTokens"], 4)
        self.assertEqual(totals["totalTokens"], 34)
        self.assertEqual({row["sessionId"] for row in bounded["sessions"]}, {"s-mixed", "s-crossdir"})

    def test_fork_copied_rows_are_skipped_and_fork_local_aggregate_remains_available(self):
        fixture = self.fixture()
        database = fixture.database("opencode/opencode.db")
        try:
            database.executescript(
                "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
                "seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT);"
                "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_created INTEGER, cost REAL, "
                "tokens_input INTEGER, tokens_output INTEGER, tokens_cache_read INTEGER, "
                "tokens_cache_write INTEGER, tokens_reasoning INTEGER, model TEXT, "
                "fork_session_id TEXT, fork_boundary TEXT);"
            )
            start = epoch_millis("2026-01-02T10:00:00Z")

            def add_row(message_id, session_id, row_type, seq, created, input_tokens, status=None):
                extra = {"status": status} if status is not None else None
                payload = v2_payload(created, input_tokens, 0, extra=extra)
                database.execute(
                    "INSERT INTO session_message (id, session_id, type, seq, time_created, data) "
                    "VALUES (?, ?, ?, ?, ?, ?)",
                    (
                        message_id,
                        session_id,
                        row_type,
                        seq,
                        created,
                        json.dumps(payload, separators=(",", ":")),
                    ),
                )

            for index, input_tokens in enumerate([10, 20, 30]):
                add_row(f"p{index}", "parent", "assistant", index, start + index * 1000, input_tokens)
            add_row("p-compaction", "parent", "compaction", 3, start + 3000, 40, status="completed")
            for seq, message_id, input_tokens in [
                (0, "through-copy-0", 9001),
                (1, "through-copy-1", 9002),
                (5, "through-own", 105),
            ]:
                add_row(message_id, "fork-through", "assistant", seq, start + 4000 + seq, input_tokens)
            for seq, message_id, input_tokens in [
                (0, "before-copy-0", 9004),
                (1, "before-copy-1", 9005),
                (3, "before-own", 203),
            ]:
                add_row(message_id, "fork-before", "assistant", seq, start + 5000 + seq, input_tokens)
            add_row("lost-copy", "fork-lost", "assistant", 0, start + 6000, 300)
            add_row("idle-copy", "fork-idle", "assistant", 1, start + 7000, 9006)
            for session_id, input_tokens, cost in [
                ("fork-through", 999, 99.0),
                ("fork-before", 999, 99.0),
                ("fork-idle", 55, 0.05),
            ]:
                database.execute(
                    "INSERT INTO session_v2 (id, time_created, cost, tokens_input, tokens_output, "
                    "tokens_cache_read, tokens_cache_write, tokens_reasoning, model) "
                    "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (
                        session_id,
                        start + 9000,
                        cost,
                        input_tokens,
                        5 if session_id == "fork-idle" else 0,
                        0,
                        0,
                        0,
                        json.dumps({"id": "gpt-5", "providerID": "openai"}),
                    ),
                )
            database.execute(
                "UPDATE session_v2 SET fork_session_id = ?, fork_boundary = ? WHERE id = ?",
                ("parent", json.dumps({"type": "through", "messageID": "p1"}), "fork-through"),
            )
            database.execute(
                "UPDATE session_v2 SET fork_session_id = ?, fork_boundary = ? WHERE id = ?",
                ("parent", json.dumps({"type": "before", "messageID": "p2"}), "fork-before"),
            )
            database.execute(
                "UPDATE session_v2 SET fork_session_id = ?, fork_boundary = ? WHERE id = ?",
                ("parent", json.dumps({"type": "through", "messageID": "p1"}), "fork-idle"),
            )
            database.commit()
        finally:
            database.close()
        session = fixture.run_json(focused_args("session"))
        rows = {
            row["sessionId"]: (row["inputTokens"], row["outputTokens"], row["totalTokens"], row["totalCost"])
            for row in session["sessions"]
        }
        self.assertEqual(
            rows,
            {
                "fork-idle": (55, 5, 60, 0.05),
                "fork-before": (203, 0, 203, 0.0),
                "fork-lost": (300, 0, 300, 0.0),
                "fork-through": (105, 0, 105, 0.0),
                "parent": (100, 0, 100, 0.0),
            },
        )
        totals = self.totals(session)
        self.assertEqual(totals["inputTokens"], 763)
        self.assertEqual(totals["outputTokens"], 5)
        self.assertEqual(totals["totalTokens"], 768)
        self.assertMoney(totals["totalCost"], 0.05)
        for args in [focused_args("daily"), focused_args("daily", "--since", "20260102", "--until", "20260102")]:
            with self.subTest(args=args):
                daily = fixture.run_json(args)
                totals = self.totals(daily)
                self.assertEqual(totals["inputTokens"], 708)
                self.assertEqual(totals["outputTokens"], 0)
                self.assertEqual(totals["totalTokens"], 708)
                self.assertEqual(totals["totalCost"], 0.0)


class OpenCodePathFallbackContractTests(OpenCodeContractTestCase):
    def test_data_directory_precedence_and_xdg_home_fallback(self):
        fixture = self.fixture()
        timestamp = epoch_millis("2026-01-02T10:00:00Z")
        fixture.write_json(
            "home/.local/share/opencode/storage/message/s/home.json",
            legacy_payload("home", "s", timestamp, 1, 1),
        )
        fixture.write_json(
            "xdg-data/opencode/storage/message/s/xdg.json",
            legacy_payload("xdg", "s", timestamp, 2, 2),
        )
        fixture.write_json(
            "custom/storage/message/s/custom.json",
            legacy_payload("custom", "s", timestamp, 4, 4),
        )
        fixture.write_json(
            "extra/storage/message/s/extra.json",
            legacy_payload("extra", "s", timestamp, 8, 8),
        )
        custom = fixture.path("custom")
        extra = fixture.path("extra")
        cases = [
            (
                "explicit directory wins",
                {"OPENCODE_DATA_DIR": str(custom)},
                4,
            ),
            (
                "comma list trims duplicates and ignores missing entries",
                {
                    "OPENCODE_DATA_DIR": (
                        f" {custom} , {extra} , {custom} , {fixture.path('missing')} "
                    )
                },
                12,
            ),
            (
                "xdg data home wins over home fallback",
                {"OPENCODE_DATA_DIR": None},
                2,
            ),
            (
                "empty xdg data home falls back to home",
                {"OPENCODE_DATA_DIR": None, "XDG_DATA_HOME": ""},
                1,
            ),
            (
                "relative xdg data home falls back to home",
                {"OPENCODE_DATA_DIR": None, "XDG_DATA_HOME": "relative-xdg-data"},
                1,
            ),
            (
                "empty opencode data dir falls back to xdg data home",
                {"OPENCODE_DATA_DIR": ""},
                2,
            ),
            (
                "existing empty opencode directory disables fallback",
                {"OPENCODE_DATA_DIR": str(fixture.directory("opencode"))},
                0,
            ),
        ]
        for label, env, expected_tokens in cases:
            with self.subTest(case=label):
                report = fixture.run_json(focused_args("daily"), env=env)
                self.assertEqual(report["totals"]["inputTokens"], expected_tokens)

    def test_paid_cloud_host_estimate_and_local_provider_free_fallback(self):
        cases = [
            (
                "novita-ai",
                "glm-4.7-flash",
                0.000558,
                True,
                ["glm-4.7-flash"],
                False,
            ),
            ("ollama", "glm-4.7-flash", 0.0, False, None, False),
            ("openai", "gpt-5", 0.01125, False, None, False),
            ("unknown", "opencode-mystery-1", 0.0, False, None, True),
        ]
        for provider, model, expected_cost, estimated, estimated_models, unpriced in cases:
            with self.subTest(provider=provider, model=model):
                fixture = self.fixture()
                timestamp = "2026-11-17T10:00:00Z"
                fixture.write_json(
                    "opencode/storage/message/s1/m1.json",
                    legacy_payload(
                        "m1",
                        "s1",
                        epoch_millis(timestamp),
                        1000,
                        1000,
                        model=model,
                        provider=provider,
                    ),
                )
                report = fixture.run_json(
                    [
                        "opencode",
                        "daily",
                        "--offline",
                        "--json",
                        "--mode",
                        "calculate",
                        "--timezone",
                        "UTC",
                    ]
                )
                totals = report["totals"]
                self.assertMoney(totals["totalCost"], expected_cost)
                breakdown = report["daily"][0]["modelBreakdowns"][0]
                self.assertEqual(breakdown["modelName"], model)
                self.assertMoney(breakdown["cost"], expected_cost)
                if estimated:
                    self.assertTrue(breakdown.get("estimatedPricing"))
                    self.assertNotIn("missingPricing", breakdown)
                    self.assertEqual(totals.get("estimatedModels"), estimated_models)
                    self.assertNotIn("unpricedModels", totals)
                elif unpriced:
                    self.assertTrue(breakdown.get("missingPricing"))
                    self.assertNotIn("estimatedPricing", breakdown)
                    self.assertEqual(totals.get("unpricedModels"), [model])
                    self.assertNotIn("estimatedModels", totals)
                else:
                    self.assertNotIn("estimatedPricing", breakdown)
                    self.assertNotIn("missingPricing", breakdown)
                    self.assertNotIn("estimatedModels", totals)
                    self.assertNotIn("unpricedModels", totals)

    def test_recorded_cost_and_zero_sentinel_fallback_by_cost_mode(self):
        fixture = self.fixture()
        database = fixture.database("opencode/opencode.db")
        try:
            database.execute(
                "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
                "seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT)"
            )
            created = epoch_millis("2026-01-02T10:00:00Z")
            rows = []
            for message_id, cost in [("paid", 2.5), ("zero", 0.0), ("missing", None)]:
                extra = {"cost": cost} if cost is not None else None
                payload = v2_payload(created, 1000, 1000, extra=extra)
                rows.append(
                    (
                        message_id,
                        "s",
                        "assistant",
                        0,
                        created,
                        json.dumps(payload, separators=(",", ":")),
                    )
                )
            database.executemany(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, data) "
                "VALUES (?, ?, ?, ?, ?, ?)",
                rows,
            )
            database.commit()
        finally:
            database.close()
        for mode, expected_cost in [("auto", 2.5225), ("display", 2.5), ("calculate", 0.03375)]:
            with self.subTest(mode=mode):
                report = fixture.run_json(
                    [
                        "opencode",
                        "daily",
                        "--offline",
                        "--json",
                        "--mode",
                        mode,
                        "--timezone",
                        "UTC",
                    ]
                )
                totals = report["totals"]
                self.assertEqual(totals["inputTokens"], 3000)
                self.assertEqual(totals["outputTokens"], 3000)
                self.assertEqual(totals["totalTokens"], 6000)
                self.assertMoney(totals["totalCost"], expected_cost)


class OpenCodeProviderKeysContractTests(OpenCodeContractTestCase):
    def test_v2_and_aggregate_provider_model_key_variants(self):
        fixture = self.fixture()
        database = fixture.database("opencode/opencode.db")
        try:
            database.executescript(
                "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
                "seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT);"
                "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_created INTEGER, cost REAL, "
                "tokens_input INTEGER, tokens_output INTEGER, tokens_cache_read INTEGER, "
                "tokens_cache_write INTEGER, tokens_reasoning INTEGER, model TEXT);"
            )
            created = epoch_millis("2026-01-02T10:00:00Z")
            payloads = [
                ("nested-id", {}, {"model": {"id": "gpt-5", "providerID": "openai"}}),
                ("nested-model-id", {}, {"model": {"modelID": "gpt-5", "providerID": "openai"}}),
                ("mixed-model", {"providerID": "openai"}, {"model": {"id": "gpt-5"}}),
                ("mixed-provider", {"modelID": "gpt-5"}, {"model": {"providerID": "openai"}}),
                ("flat", {"modelID": "gpt-5", "providerID": "openai"}, {}),
                ("no-provider", {}, {"model": {"id": "gpt-5"}}),
                ("no-model", {"providerID": "openai"}, {}),
                ("time-column-only", {"model": {"id": "gpt-5", "providerID": "openai"}}, {}),
            ]
            tokens = {
                "nested-id": (10, 1),
                "nested-model-id": (20, 2),
                "mixed-model": (30, 3),
                "mixed-provider": (40, 4),
                "flat": (50, 5),
                "no-provider": (999, 999),
                "no-model": (999, 999),
                "time-column-only": (60, 6),
            }
            for message_id, top_level, model_keys in payloads:
                input_tokens, output_tokens = tokens[message_id]
                payload = {
                    **model_keys,
                    **top_level,
                    "time": {"created": created},
                    "tokens": {"input": input_tokens, "output": output_tokens},
                    "content": [],
                }
                if message_id == "time-column-only":
                    payload.pop("time")
                database.execute(
                    "INSERT INTO session_message (id, session_id, type, seq, time_created, data) "
                    "VALUES (?, ?, ?, ?, ?, ?)",
                    (
                        message_id,
                        "s",
                        "assistant",
                        0,
                        created,
                        json.dumps(payload, separators=(",", ":")),
                    ),
                )
            for aggregate_id, model_value in [
                ("agg-object", json.dumps({"id": "gpt-5", "providerID": "openai"})),
                ("agg-model-keys", json.dumps({"modelID": "claude-haiku-4.5", "provider": "anthropic"})),
                ("agg-json-string", json.dumps("gpt-5")),
                ("agg-plain", "gpt-5"),
            ]:
                database.execute(
                    "INSERT INTO session_v2 (id, time_created, cost, tokens_input, tokens_output, "
                    "tokens_cache_read, tokens_cache_write, tokens_reasoning, model) "
                    "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (aggregate_id, created, 0.01, 100, 10, 0, 0, 0, model_value),
                )
            database.commit()
        finally:
            database.close()
        daily = fixture.run_json(focused_args("daily"))
        totals = self.totals(daily)
        self.assertEqual(totals["inputTokens"], 210)
        self.assertEqual(totals["outputTokens"], 21)
        self.assertEqual(totals["totalTokens"], 231)
        session = fixture.run_json(focused_args("session"))
        rows = {
            row["sessionId"]: (row["inputTokens"], row["outputTokens"], row["totalTokens"])
            for row in session["sessions"]
        }
        self.assertEqual(
            rows,
            {
                "agg-object": (100, 10, 110),
                "agg-model-keys": (100, 10, 110),
                "agg-json-string": (100, 10, 110),
                "agg-plain": (100, 10, 110),
                "s": (210, 21, 231),
            },
        )
        totals = self.totals(session)
        self.assertEqual(totals["inputTokens"], 610)
        self.assertEqual(totals["outputTokens"], 61)
        self.assertEqual(totals["totalTokens"], 671)
        self.assertMoney(totals["totalCost"], 0.04)

    def test_provider_qualified_candidates_aliases_and_model_normalisation_costs(self):
        cases = [
            ("claude-sonnet-4.5", "github-copilot", 0.018),
            ("k2p6", "moonshot", 0.00495),
            ("k2p6", "kimi-for-coding", 0.00495),
            ("gemini-3-pro-high", "google", 0.014),
            ("claude-haiku-4.5", "anthropic", 0.006),
            ("deepseek.v3.2", "bedrock", 0.00247),
            ("deepseek.v3.2", "deepseek", 0.0007),
        ]
        for model, provider, expected_cost in cases:
            with self.subTest(model=model, provider=provider):
                fixture = self.fixture()
                fixture.write_json(
                    "opencode/storage/message/s1/m1.json",
                    legacy_payload(
                        "m1",
                        "s1",
                        epoch_millis("2026-11-17T10:00:00Z"),
                        1000,
                        1000,
                        model=model,
                        provider=provider,
                    ),
                )
                report = fixture.run_json(
                    [
                        "opencode",
                        "daily",
                        "--offline",
                        "--json",
                        "--mode",
                        "calculate",
                        "--timezone",
                        "UTC",
                    ]
                )
                totals = report["totals"]
                self.assertMoney(totals["totalCost"], expected_cost)
                breakdown = report["daily"][0]["modelBreakdowns"][0]
                self.assertEqual(breakdown["modelName"], model)
                self.assertMoney(breakdown["cost"], expected_cost)
                self.assertNotIn("missingPricing", breakdown)
                self.assertNotIn("estimatedPricing", breakdown)
                self.assertNotIn("unpricedModels", totals)
                self.assertNotIn("estimatedModels", totals)


class OpenCodeClaudeClaimContractTests(OpenCodeContractTestCase):
    def test_focused_opencode_report_tolerates_unusable_claude_configuration(self):
        fixture = self.fixture()
        fixture.write_json(
            "opencode/storage/message/s/m.json",
            legacy_payload(
                "m",
                "s",
                epoch_millis("2026-01-02T10:00:00Z"),
                10,
                2,
            ),
        )
        cases = [
            ("existing directory without projects", fixture.directory("claude-empty")),
            ("missing directory", fixture.path("claude-missing")),
        ]
        for label, config_dir in cases:
            with self.subTest(case=label):
                report = fixture.run_json(
                    focused_args("daily"),
                    env={"CLAUDE_CONFIG_DIR": str(config_dir)},
                )
                totals = self.totals(report)
                self.assertEqual(totals["inputTokens"], 10)
                self.assertEqual(totals["outputTokens"], 2)
                self.assertEqual(totals["totalTokens"], 12)

    def write_claude_record(self, fixture, session_id, timestamp, input_tokens, output_tokens, cost, model):
        record = {
            "type": "assistant",
            "timestamp": timestamp,
            "sessionId": session_id,
            "requestId": f"request-{timestamp}",
            "version": "2.0.14",
            "message": {
                "role": "assistant",
                "id": f"message-{timestamp}",
                "model": model,
                "usage": {"input_tokens": input_tokens, "output_tokens": output_tokens},
            },
            "costUSD": cost,
        }
        return fixture.write_file(
            "claude/projects/project-a/native-a.jsonl",
            json.dumps(record, separators=(",", ":")) + "\n",
        )

    def test_session_part_links_claim_claude_agent_turns_in_focused_and_unified_reports(self):
        fixture = self.fixture()
        database = fixture.database("opencode/opencode.db")
        try:
            database.executescript(
                "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
                "seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT);"
                "CREATE TABLE session_part (id TEXT PRIMARY KEY, message_id TEXT, ordinal INTEGER, data TEXT);"
            )
            created = epoch_millis("2026-01-02T10:00:00Z")
            payload = v2_payload(created, 100, 50, model="opus", provider="claude-agent")
            database.execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, data) "
                "VALUES (?, ?, ?, ?, ?, ?)",
                (
                    "m-agent",
                    "ses-agent",
                    "assistant",
                    0,
                    created,
                    json.dumps(payload, separators=(",", ":")),
                ),
            )
            database.executemany(
                "INSERT INTO session_part (id, message_id, ordinal, data) VALUES (?, ?, ?, ?)",
                [
                    ("part-other", "m-agent", 4, json.dumps({"native": {"sessionID": "other-session"}})),
                    ("part-valid", "m-agent", 3, json.dumps({"native": {"sessionID": "native-a"}})),
                    ("part-blank", "m-agent", 2, json.dumps({"native": {"sessionID": "   "}})),
                    ("part-bad", "m-agent", 1, "{not-json"),
                    ("part-none", "m-agent", 0, json.dumps({"type": "text", "text": "hi"})),
                ],
            )
            database.commit()
        finally:
            database.close()
        self.write_claude_record(
            fixture,
            "native-a",
            "2026-01-02T10:00:00.000Z",
            100,
            50,
            1.0,
            "claude-sonnet-4-20250514",
        )
        for report_name in ("daily", "session"):
            with self.subTest(report=report_name):
                unified = fixture.run_json(unified_args(report_name))
                totals = self.totals(unified)
                self.assertEqual(totals["inputTokens"], 100)
                self.assertEqual(totals["outputTokens"], 50)
                self.assertEqual(totals["totalTokens"], 150)
                self.assertMoney(totals["totalCost"], 1.0)
                if report_name == "daily":
                    daily = unified["daily"][0]
                    self.assertEqual(daily["metadata"]["agents"], ["claude"])
                    self.assertEqual(daily["modelsUsed"], ["claude-sonnet-4-20250514"])
                filtered = fixture.run_json(focused_args(report_name))
                self.assertEqual(filtered["totals"]["totalTokens"], 0)
                included = fixture.run_json(focused_args(report_name, "--include-claude-agent"))
                totals = self.totals(included)
                self.assertEqual(totals["inputTokens"], 100)
                self.assertEqual(totals["outputTokens"], 50)
                self.assertEqual(totals["totalTokens"], 150)
                self.assertEqual(totals["totalCost"], 0.0)

    def test_only_claude_agent_rows_claim_and_missing_native_sessions_stay_in_opencode(self):
        fixture = self.fixture()
        database = fixture.database("opencode/opencode.db")
        try:
            database.executescript(
                "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
                "seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT);"
                "CREATE TABLE session_part (id TEXT PRIMARY KEY, message_id TEXT, ordinal INTEGER, data TEXT);"
            )
            created = epoch_millis("2026-01-02T10:00:00Z")
            rows = [
                (
                    "m-openai-content",
                    v2_payload(
                        created,
                        8,
                        1,
                        content=[{"native": {"sessionID": "native-a"}}],
                    ),
                ),
                (
                    "m-openai-part",
                    v2_payload(created, 7, 1),
                ),
                (
                    "m-agent-missing",
                    v2_payload(
                        created,
                        6,
                        1,
                        model="opus",
                        provider="claude-agent",
                        content=[{"native": {"sessionID": "native-missing"}}],
                    ),
                ),
                (
                    "m-agent-claimed",
                    v2_payload(
                        created,
                        50,
                        10,
                        model="opus",
                        provider="claude-agent",
                        content=[{"native": {"sessionID": "native-a"}}],
                    ),
                ),
            ]
            database.executemany(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, data) "
                "VALUES (?, ?, ?, ?, ?, ?)",
                [
                    (message_id, "s", "assistant", 0, created, json.dumps(payload, separators=(",", ":")))
                    for message_id, payload in rows
                ],
            )
            database.execute(
                "INSERT INTO session_part (id, message_id, ordinal, data) VALUES (?, ?, ?, ?)",
                (
                    "part-openai",
                    "m-openai-part",
                    0,
                    json.dumps({"native": {"sessionID": "native-a", "messageID": "m"}}),
                ),
            )
            database.commit()
        finally:
            database.close()
        self.write_claude_record(
            fixture,
            "native-a",
            "2026-01-02T10:00:00.000Z",
            100,
            50,
            1.0,
            "claude-sonnet-4-20250514",
        )
        filtered = fixture.run_json(focused_args("daily"))
        totals = self.totals(filtered)
        self.assertEqual(totals["inputTokens"], 21)
        self.assertEqual(totals["outputTokens"], 3)
        self.assertEqual(totals["totalTokens"], 24)
        self.assertEqual(totals["totalCost"], 0.0)
        models = {
            item["modelName"]: (item["inputTokens"], item["outputTokens"])
            for item in filtered["daily"][0]["modelBreakdowns"]
        }
        self.assertEqual(models, {"gpt-5": (15, 2), "opus": (6, 1)})
        included = fixture.run_json(focused_args("daily", "--include-claude-agent"))
        totals = self.totals(included)
        self.assertEqual(totals["inputTokens"], 71)
        self.assertEqual(totals["outputTokens"], 13)
        self.assertEqual(totals["totalTokens"], 84)
        unified = fixture.run_json(unified_args("daily"))
        totals = self.totals(unified)
        self.assertEqual(totals["inputTokens"], 121)
        self.assertEqual(totals["outputTokens"], 53)
        self.assertEqual(totals["totalTokens"], 174)
        self.assertMoney(totals["totalCost"], 1.0)
        day = unified["daily"][0]
        self.assertEqual(day["metadata"]["agents"], ["claude", "opencode"])
        self.assertEqual(set(day["modelsUsed"]), {"claude-sonnet-4-20250514", "gpt-5", "opus"})

    def test_date_bounded_claim_discovery_extends_one_day_after_until_and_keeps_unclaimed_rows(self):
        fixture = self.fixture()
        database = fixture.database("opencode/opencode.db")
        try:
            database.execute(
                "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, "
                "seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT)"
            )
            rows = []
            for message_id, timestamp, input_tokens in [
                ("m-jan2", "2026-01-02T12:00:00Z", 60),
                ("m-jan3", "2026-01-03T12:00:00Z", 70),
                ("m-jan4", "2026-01-04T12:00:00Z", 80),
            ]:
                created = epoch_millis(timestamp)
                payload = v2_payload(
                    created,
                    input_tokens,
                    10,
                    model="opus",
                    provider="claude-agent",
                    content=[{"native": {"sessionID": "native-a", "messageID": "m"}}],
                )
                rows.append(
                    (
                        message_id,
                        "s",
                        "assistant",
                        0,
                        created,
                        json.dumps(payload, separators=(",", ":")),
                    )
                )
            database.executemany(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, data) "
                "VALUES (?, ?, ?, ?, ?, ?)",
                rows,
            )
            database.commit()
        finally:
            database.close()
        transcript = fixture.path("claude/projects/project-a/native-a.jsonl")
        transcript.parent.mkdir(parents=True, exist_ok=True)
        records = []
        for timestamp, input_tokens, output_tokens, cost in [
            ("2026-01-02T23:55:00.000Z", 10, 5, 1.0),
            ("2026-01-03T00:05:00.000Z", 20, 5, 2.0),
        ]:
            records.append(
                json.dumps(
                    {
                        "type": "assistant",
                        "timestamp": timestamp,
                        "sessionId": "native-a",
                        "requestId": f"request-{timestamp}",
                        "version": "2.0.14",
                        "message": {
                            "role": "assistant",
                            "id": f"message-{timestamp}",
                            "model": "claude-sonnet-4-20250514",
                            "usage": {
                                "input_tokens": input_tokens,
                                "output_tokens": output_tokens,
                            },
                        },
                        "costUSD": cost,
                    },
                    separators=(",", ":"),
                )
            )
        transcript.write_text("\n".join(records) + "\n", encoding="utf-8")
        bounded = fixture.run_json(
            focused_args("daily", "--since", "20260102", "--until", "20260102")
        )
        self.assertEqual(self.totals(bounded)["totalTokens"], 0)
        included = fixture.run_json(
            focused_args(
                "daily",
                "--since",
                "20260102",
                "--until",
                "20260102",
                "--include-claude-agent",
            )
        )
        totals = self.totals(included)
        self.assertEqual(totals["inputTokens"], 60)
        self.assertEqual(totals["outputTokens"], 10)
        self.assertEqual(totals["totalTokens"], 70)
        unified = fixture.run_json(
            unified_args("daily", "--since", "20260102", "--until", "20260102")
        )
        totals = self.totals(unified)
        self.assertEqual(totals["inputTokens"], 10)
        self.assertEqual(totals["outputTokens"], 5)
        self.assertEqual(totals["totalTokens"], 15)
        self.assertMoney(totals["totalCost"], 1.0)
        self.assertEqual(unified["daily"][0]["metadata"]["agents"], ["claude"])
        later_focused = fixture.run_json(
            focused_args("daily", "--since", "20260104", "--until", "20260104")
        )
        totals = self.totals(later_focused)
        self.assertEqual(totals["inputTokens"], 80)
        self.assertEqual(totals["outputTokens"], 10)
        self.assertEqual(totals["totalTokens"], 90)
        later_unified = fixture.run_json(
            unified_args("daily", "--since", "20260104", "--until", "20260104")
        )
        totals = self.totals(later_unified)
        self.assertEqual(totals["inputTokens"], 80)
        self.assertEqual(totals["outputTokens"], 10)
        self.assertEqual(totals["totalTokens"], 90)
        self.assertEqual(totals["totalCost"], 0.0)
        self.assertEqual(later_unified["daily"][0]["metadata"]["agents"], ["opencode"])


if __name__ == "__main__":
    unittest.main()
