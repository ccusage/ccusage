"""Black-box SQLite database contracts for the ccusage adapters."""

import contextlib
import hashlib
import json
import os
import sqlite3
import stat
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
    "claude/projects",
)
TEST_NOW = "2026-01-02T12:00:00Z"
CREATED_MILLIS = 1767088800000
DAY = "2025-12-30"
REPLACEMENT = "\ufffd"
AGENTS = ("opencode", "goose", "hermes", "kilo", "openclaw", "zcode")


def opencode_payload(entry):
    model = entry["model"]
    identifier = entry["id"]
    session_id = entry.get("session", identifier)
    input_tokens = entry.get("input", 1000)
    output_tokens = entry.get("output", 200)
    if isinstance(model, bytes):
        return (
            '{"id":"'.encode("utf-8")
            + identifier.encode("utf-8")
            + '","sessionID":"'.encode("utf-8")
            + session_id.encode("utf-8")
            + '","role":"assistant","modelID":"'.encode("utf-8")
            + model
            + '","providerID":"lab","time":{"created":'.encode("utf-8")
            + str(CREATED_MILLIS).encode("ascii")
            + '},"tokens":{"input":'.encode("utf-8")
            + str(input_tokens).encode("ascii")
            + ',"output":'.encode("utf-8")
            + str(output_tokens).encode("ascii")
            + '},"cost":0}'.encode("utf-8")
        )
    return json.dumps(
        {
            "id": identifier,
            "sessionID": session_id,
            "role": "assistant",
            "modelID": model,
            "providerID": entry.get("provider", "lab"),
            "time": {"created": CREATED_MILLIS},
            "tokens": {"input": input_tokens, "output": output_tokens},
            "cost": entry.get("cost", 0),
        },
        ensure_ascii=False,
        separators=(",", ":"),
    )


def openclaw_event(entry):
    model = entry["model"]
    identifier = entry["id"]
    input_tokens = entry.get("input", 1000)
    output_tokens = entry.get("output", 200)
    if isinstance(model, bytes):
        return (
            '{"id":'.encode("utf-8")
            + json.dumps(identifier, ensure_ascii=False).encode("utf-8")
            + ',"type":"message","timestamp":"2025-12-30T10:00:00.000Z",'.encode("utf-8")
            + '"message":{"role":"assistant","model":"'.encode("utf-8")
            + model
            + '","usage":{"input":'.encode("utf-8")
            + str(input_tokens).encode("ascii")
            + ',"output":'.encode("utf-8")
            + str(output_tokens).encode("ascii")
            + "}}}".encode("utf-8")
        )
    return json.dumps(
        {
            "id": identifier,
            "type": "message",
            "timestamp": "2025-12-30T10:00:00.000Z",
            "message": {
                "role": "assistant",
                "model": model,
                "usage": {"input": input_tokens, "output": output_tokens},
            },
        },
        ensure_ascii=False,
        separators=(",", ":"),
    )


def leaf_path(agent, index):
    if agent == "opencode":
        return f"opencode/leaf-{index}/opencode.db"
    if agent == "goose":
        roots = (
            "home/.local/share/goose/sessions/sessions.db",
            "home/Library/Application Support/goose/sessions/sessions.db",
        )
        return roots[index]
    if agent == "hermes":
        return f"hermes/leaf-{index}/state.db"
    if agent == "kilo":
        return f"kilo/leaf-{index}/kilo.db"
    if agent == "openclaw":
        return f"openclaw/state/agents/leaf-{index}/agent/openclaw-agent.sqlite"
    if agent == "zcode":
        return f"zcode/leaf-{index}/cli/db/db.sqlite"
    raise ValueError(f"unknown agent {agent}")


def agent_environment(fixture, agent, indexes):
    root = fixture.root
    if agent == "opencode":
        return {
            "OPENCODE_DATA_DIR": ",".join(
                str(root / f"opencode/leaf-{index}") for index in indexes
            )
        }
    if agent == "goose":
        return {}
    if agent == "hermes":
        return {
            "HERMES_HOME": ",".join(
                str(root / f"hermes/leaf-{index}") for index in indexes
            )
        }
    if agent == "kilo":
        return {
            "KILO_DATA_DIR": ",".join(
                str(root / f"kilo/leaf-{index}") for index in indexes
            )
        }
    if agent == "openclaw":
        return {"OPENCLAW_DIR": str(root / "openclaw/state")}
    if agent == "zcode":
        return {
            "ZCODE_HOME": ",".join(
                str(root / f"zcode/leaf-{index}") for index in indexes
            )
        }
    raise ValueError(f"unknown agent {agent}")


def display_model(agent, model):
    return f"[openclaw] {model}" if agent == "openclaw" else model


def report_args(agent, report, *extra):
    return [
        agent,
        report,
        "--offline",
        "--json",
        "--mode",
        "display",
        "--timezone",
        "UTC",
        *extra,
    ]


def tree_snapshot(root):
    entries = {}
    for path in sorted(root.rglob("*")):
        relative = str(path.relative_to(root))
        info = path.lstat()
        if stat.S_ISLNK(info.st_mode):
            entries[relative] = ("link", os.readlink(path))
        elif stat.S_ISDIR(info.st_mode):
            entries[relative] = ("dir", stat.S_IMODE(info.st_mode))
        elif stat.S_ISREG(info.st_mode):
            entries[relative] = (
                "file",
                stat.S_IMODE(info.st_mode),
                info.st_size,
                hashlib.sha256(path.read_bytes()).hexdigest(),
                info.st_mtime_ns,
            )
    return entries


class Fixture:
    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(
            prefix="ccusage-database-contracts-"
        )
        self.root = Path(self._directory.name).resolve()
        for relative in HERMETIC_DIRS:
            (self.root / relative).mkdir(parents=True, exist_ok=True)

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.cleanup()

    def cleanup(self):
        for path in sorted(self.root.rglob("*"), reverse=True):
            try:
                if path.is_symlink():
                    continue
                if path.is_dir():
                    os.chmod(path, 0o700)
                else:
                    os.chmod(path, 0o600)
            except OSError:
                pass
        self._directory.cleanup()

    def path(self, relative):
        path = self.root / relative
        if not path.resolve().is_relative_to(self.root):
            raise ValueError(f"invalid fixture path {relative}")
        return path

    @contextlib.contextmanager
    def database(self, relative, encoding="UTF-8"):
        path = self.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        connection = sqlite3.connect(str(path))
        try:
            if encoding != "UTF-8":
                connection.execute(f"PRAGMA encoding = '{encoding}'")
            yield connection
            connection.commit()
        finally:
            connection.close()
        check = sqlite3.connect(str(path))
        try:
            actual = check.execute("PRAGMA encoding").fetchone()[0]
        finally:
            check.close()
        if actual != encoding:
            raise AssertionError(f"expected {encoding} database, got {actual}")

    def run(self, args, *, env=None, log_level="0"):
        environment = {
            "HOME": str(self.root / "home"),
            "USERPROFILE": str(self.root / "home"),
            "XDG_CONFIG_HOME": str(self.root / "xdg-config"),
            "XDG_DATA_HOME": str(self.root / "xdg-data"),
            "XDG_CACHE_HOME": str(self.root / "xdg-cache"),
            "TMPDIR": str(self.root / "tmp"),
            "TZ": "UTC",
            "NO_COLOR": "1",
            "DO_NOT_TRACK": "1",
            "CCUSAGE_TELEMETRY_DISABLED": "1",
            "CCUSAGE_TEST_NOW": TEST_NOW,
            "LOG_LEVEL": log_level,
            "COLUMNS": "200",
            "CLAUDE_CONFIG_DIR": str(self.root / "claude"),
        }
        if "TZDIR" in os.environ:
            environment["TZDIR"] = os.environ["TZDIR"]
        if env:
            environment.update(env)
        return subprocess.run(
            [str(BINARY), *[str(arg) for arg in args]],
            cwd=self.root / "cwd",
            env=environment,
            input=b"",
            capture_output=True,
            timeout=60,
        )


def stderr_text(result):
    return result.stderr.decode("utf-8", errors="replace")


def write_leaf(fixture, agent, index, encoding, rows):
    relative = leaf_path(agent, index)
    with fixture.database(relative, encoding) as db:
        if agent in ("opencode", "kilo"):
            if agent == "opencode":
                db.execute(
                    "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, "
                    "time_created INTEGER, data TEXT)"
                )
            else:
                db.execute(
                    "CREATE TABLE message (id TEXT, session_id TEXT, "
                    "time_created INTEGER, time_updated INTEGER, data TEXT)"
                )
            for entry in rows:
                payload = opencode_payload(entry)
                identifier = entry["id"]
                session_id = entry.get("session", identifier)
                cast = "CAST(? AS TEXT)" if isinstance(payload, bytes) else "?"
                if agent == "opencode":
                    db.execute(
                        f"INSERT INTO message VALUES(?,?,?,{cast})",
                        (identifier, session_id, CREATED_MILLIS, payload),
                    )
                else:
                    db.execute(
                        f"INSERT INTO message VALUES(?,?,?,?,{cast})",
                        (identifier, session_id, 0, 0, payload),
                    )
        elif agent == "goose":
            db.execute(
                "CREATE TABLE sessions (id TEXT PRIMARY KEY, name TEXT, "
                "working_dir TEXT, model_config_json TEXT, provider_name TEXT, "
                "created_at TIMESTAMP, total_tokens INTEGER, input_tokens INTEGER, "
                "output_tokens INTEGER, accumulated_total_tokens INTEGER, "
                "accumulated_input_tokens INTEGER, accumulated_output_tokens INTEGER)"
            )
            for entry in rows:
                model = entry["model"]
                if isinstance(model, bytes):
                    config = b'{"model_name":"' + model + b'"}'
                    cast = "CAST(? AS TEXT)"
                else:
                    config = json.dumps(
                        {"model_name": model},
                        ensure_ascii=False,
                        separators=(",", ":"),
                    )
                    cast = "?"
                input_tokens = entry.get("input", 1000)
                output_tokens = entry.get("output", 200)
                db.execute(
                    f"INSERT INTO sessions VALUES(?,?,?,{cast},?,?,?,?,?,?,?,?)",
                    (
                        entry["id"],
                        "contract",
                        "/work",
                        config,
                        entry.get("provider", "lab"),
                        "2025-12-30 10:00:00",
                        None,
                        None,
                        None,
                        input_tokens + output_tokens,
                        input_tokens,
                        output_tokens,
                    ),
                )
        elif agent == "hermes":
            db.execute(
                "CREATE TABLE sessions (id TEXT PRIMARY KEY, source TEXT NOT NULL, "
                "model TEXT, started_at REAL NOT NULL, message_count INTEGER DEFAULT 0, "
                "input_tokens INTEGER DEFAULT 0, output_tokens INTEGER DEFAULT 0, "
                "cache_read_tokens INTEGER DEFAULT 0, cache_write_tokens INTEGER DEFAULT 0, "
                "reasoning_tokens INTEGER DEFAULT 0, billing_provider TEXT, "
                "estimated_cost_usd REAL, actual_cost_usd REAL, title TEXT)"
            )
            for entry in rows:
                model = entry["model"]
                cast = "CAST(? AS TEXT)" if isinstance(model, bytes) else "?"
                db.execute(
                    f"INSERT INTO sessions VALUES(?,?,{cast},?,?,?,?,0,0,0,?,?,?,?)",
                    (
                        entry["id"],
                        "cli",
                        model,
                        entry.get("started_at", 1767088800.0),
                        entry.get("count", 1),
                        entry.get("input", 1000),
                        entry.get("output", 200),
                        entry.get("provider", "lab"),
                        entry.get("estimated", 0.0),
                        entry.get("actual"),
                        entry.get("title", "日本語タイトル"),
                    ),
                )
        elif agent == "openclaw":
            db.execute(
                "CREATE TABLE transcript_events (session_id TEXT NOT NULL, "
                "seq INTEGER NOT NULL, event_json TEXT NOT NULL, "
                "created_at INTEGER NOT NULL, PRIMARY KEY (session_id, seq))"
            )
            for seq, entry in enumerate(rows):
                event = openclaw_event(entry)
                cast = "CAST(? AS TEXT)" if isinstance(event, bytes) else "?"
                db.execute(
                    f"INSERT INTO transcript_events VALUES(?,?,{cast},?)",
                    (
                        entry.get("session", entry["id"]),
                        seq,
                        event,
                        0,
                    ),
                )
        elif agent == "zcode":
            db.execute(
                "CREATE TABLE model_usage (id TEXT, session_id TEXT, "
                "started_at INTEGER, model_id TEXT, provider_id TEXT, status TEXT, "
                "input_tokens INTEGER, output_tokens INTEGER, "
                "cache_creation_input_tokens INTEGER, cache_read_input_tokens INTEGER, "
                "computed_total_tokens INTEGER, raw_usage TEXT, prompt TEXT)"
            )
            db.execute(
                "CREATE TABLE session (id TEXT, directory TEXT, version TEXT, title TEXT)"
            )
            sessions = set()
            for entry in rows:
                session_id = entry.get("session", entry["id"])
                if session_id not in sessions:
                    sessions.add(session_id)
                    db.execute(
                        "INSERT INTO session VALUES(?,?,?,?)",
                        (session_id, "/work", "1", entry.get("title", "日本語タイトル")),
                    )
                model = entry["model"]
                cast = "CAST(? AS TEXT)" if isinstance(model, bytes) else "?"
                db.execute(
                    f"INSERT INTO model_usage VALUES(?,?,?,{cast},?,?,?,?,0,0,?,?,?)",
                    (
                        entry["id"],
                        session_id,
                        CREATED_MILLIS,
                        model,
                        entry.get("provider", "lab"),
                        "completed",
                        entry.get("input", 1000),
                        entry.get("output", 200),
                        None,
                        None,
                        None,
                    ),
                )
        else:
            raise ValueError(f"unknown agent {agent}")


class DatabaseFixtureTestCase(unittest.TestCase):
    maxDiff = None

    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.cleanup)
        return fixture

    def run_json(self, fixture, args, *, env, log_level="0", stderr=""):
        result = fixture.run(args, env=env, log_level=log_level)
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), stderr)
        return json.loads(result.stdout.decode("utf-8"))

    def assert_models(self, report, expected, expected_totals=(1300, 250, 1550)):
        self.assertEqual(len(report["daily"]), 1)
        day = report["daily"][0]
        self.assertEqual(day["date"], DAY)
        models = {
            item["modelName"]: (item["inputTokens"], item["outputTokens"])
            for item in day["modelBreakdowns"]
        }
        self.assertEqual(models, expected)
        self.assertCountEqual(day["modelsUsed"], list(expected))
        input_tokens, output_tokens, total_tokens = expected_totals
        self.assertEqual(report["totals"]["inputTokens"], input_tokens)
        self.assertEqual(report["totals"]["outputTokens"], output_tokens)
        self.assertEqual(report["totals"]["totalTokens"], total_tokens)

    def test_non_ascii_utf8_text_and_identifiers_are_preserved(self):
        for agent in AGENTS:
            with self.subTest(agent=agent), Fixture() as fixture:
                session_id = f"{agent}-東京"
                model = "mystery-模型"
                write_leaf(
                    fixture,
                    agent,
                    0,
                    "UTF-8",
                    [
                        {
                            "id": session_id,
                            "model": model,
                            "input": 1000,
                            "output": 200,
                            "provider": "lab",
                            "count": 2,
                            "estimated": 0.1,
                            "title": "日本語タイトル",
                        }
                    ],
                )
                report = self.run_json(
                    fixture,
                    report_args(agent, "session", "--breakdown"),
                    env=agent_environment(fixture, agent, [0]),
                    log_level="3",
                )
                self.assertEqual(len(report["sessions"]), 1)
                session = report["sessions"][0]
                self.assertEqual(session["sessionId"], session_id)
                expected_model = display_model(agent, model)
                self.assertEqual(session["modelsUsed"], [expected_model])
                self.assertEqual(
                    session["modelBreakdowns"][0]["modelName"], expected_model
                )
                self.assertEqual(report["totals"]["inputTokens"], 1000)
                self.assertEqual(report["totals"]["outputTokens"], 200)
                self.assertEqual(report["totals"]["totalTokens"], 1200)

    def test_invalid_utf8_text_is_decoded_with_replacement_characters(self):
        for agent in AGENTS:
            with self.subTest(agent=agent), Fixture() as fixture:
                write_leaf(
                    fixture,
                    agent,
                    0,
                    "UTF-8",
                    [
                        {
                            "id": "good",
                            "model": "gpt-5",
                            "input": 1000,
                            "output": 200,
                            "provider": "openai",
                            "count": 2,
                            "estimated": 0.1,
                        },
                        {
                            "id": "bad",
                            "model": b"bad-\xff-model",
                            "input": 300,
                            "output": 50,
                            "provider": "lab",
                            "count": 1,
                            "estimated": 0.05,
                        },
                    ],
                )
                report = self.run_json(
                    fixture,
                    report_args(agent, "daily"),
                    env=agent_environment(fixture, agent, [0]),
                    log_level="3",
                )
                self.assert_models(
                    report,
                    {
                        display_model(agent, "gpt-5"): (1000, 200),
                        display_model(agent, f"bad-{REPLACEMENT}-model"): (300, 50),
                    },
                )
                if agent == "hermes":
                    self.assertEqual(report["daily"][0]["messageCount"], 3)
                    self.assertAlmostEqual(report["totals"]["totalCost"], 0.15)

    def test_utf16_databases_are_skipped_as_invalid_input_leaves(self):
        for agent in AGENTS:
            for encoding in ("UTF-16le", "UTF-16be"):
                with self.subTest(agent=agent, encoding=encoding), Fixture() as fixture:
                    write_leaf(
                        fixture,
                        agent,
                        0,
                        "UTF-8",
                        [
                            {
                                "id": "good",
                                "model": "gpt-5",
                                "input": 1000,
                                "output": 200,
                                "provider": "openai",
                            }
                        ],
                    )
                    write_leaf(
                        fixture,
                        agent,
                        1,
                        encoding,
                        [
                            {
                                "id": "wide-模型",
                                "model": "mystery-模型",
                                "input": 9999,
                                "output": 9999,
                                "provider": "lab",
                                "title": "日本語タイトル",
                            }
                        ],
                    )
                    report = self.run_json(
                        fixture,
                        report_args(agent, "daily"),
                        env=agent_environment(fixture, agent, [0, 1]),
                        log_level="3",
                        stderr=f"WARN  {agent}: skipped 1 input (invalid data)\n",
                    )
                    self.assert_models(
                        report,
                        {display_model(agent, "gpt-5"): (1000, 200)},
                        expected_totals=(1000, 200, 1200),
                    )

    def test_read_only_database_leaves_are_unchanged(self):
        for agent in AGENTS:
            with self.subTest(agent=agent), Fixture() as fixture:
                write_leaf(
                    fixture,
                    agent,
                    0,
                    "UTF-8",
                    [
                        {
                            "id": "ses-東京",
                            "model": "gpt-5",
                            "input": 1000,
                            "output": 200,
                            "provider": "openai",
                        }
                    ],
                )
                database = fixture.path(leaf_path(agent, 0))
                os.chmod(database, 0o444)
                os.chmod(database.parent, 0o555)
                before = tree_snapshot(fixture.root)
                report = self.run_json(
                    fixture,
                    report_args(agent, "daily"),
                    env=agent_environment(fixture, agent, [0]),
                    log_level="3",
                )
                self.assertEqual(report["totals"]["totalTokens"], 1200)
                self.assertEqual(tree_snapshot(fixture.root), before)

    def test_wal_sidecar_leaves_are_read_without_modification(self):
        fixture = self.fixture()
        relative = leaf_path("opencode", 0)
        path = fixture.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        writer = sqlite3.connect(str(path))
        self.addCleanup(writer.close)
        writer.execute("PRAGMA journal_mode = WAL")
        writer.execute("PRAGMA wal_autocheckpoint = 0")
        writer.execute(
            "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, "
            "time_created INTEGER, data TEXT)"
        )
        writer.execute(
            "INSERT INTO message VALUES(?,?,?,?)",
            (
                "msg-1",
                "ses-1",
                CREATED_MILLIS,
                opencode_payload({"id": "msg-1", "model": "gpt-5"}),
            ),
        )
        writer.commit()
        sidecars = [path, Path(f"{path}-wal"), Path(f"{path}-shm")]
        for file_path in sidecars:
            self.assertTrue(file_path.is_file(), str(file_path))
            os.chmod(file_path, 0o444)
        os.chmod(path.parent, 0o555)
        before = tree_snapshot(fixture.root)
        try:
            report = self.run_json(
                fixture,
                report_args("opencode", "daily"),
                env=agent_environment(fixture, "opencode", [0]),
                log_level="3",
            )
            self.assertEqual(report["totals"]["totalTokens"], 1200)
            self.assertEqual(tree_snapshot(fixture.root), before)
        finally:
            os.chmod(path.parent, 0o755)
            for file_path in sidecars:
                if file_path.exists():
                    os.chmod(file_path, 0o600)

    def test_symlink_database_leaf_does_not_change_target(self):
        fixture = self.fixture()
        relative = leaf_path("opencode", 0)
        path = fixture.path(relative)
        target = path.with_name("real.db")
        write_leaf(
            fixture,
            "opencode",
            0,
            "UTF-8",
            [{"id": "msg-1", "model": "gpt-5", "input": 1000, "output": 200}],
        )
        path.rename(target)
        os.symlink("real.db", path)
        os.chmod(target, 0o444)
        before = tree_snapshot(fixture.root)
        report = self.run_json(
            fixture,
            report_args("opencode", "daily"),
            env=agent_environment(fixture, "opencode", [0]),
            log_level="3",
        )
        self.assertEqual(report["totals"]["totalTokens"], 1200)
        self.assertEqual(tree_snapshot(fixture.root), before)

    def test_corrupt_and_empty_database_leaves_are_diagnosed(self):
        for agent in AGENTS:
            with self.subTest(agent=agent, state="corrupt"), Fixture() as fixture:
                path = fixture.path(leaf_path(agent, 0))
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"not a sqlite database")
                report = self.run_json(
                    fixture,
                    report_args(agent, "daily"),
                    env=agent_environment(fixture, agent, [0]),
                    log_level="3",
                    stderr=f"WARN  {agent}: skipped 1 input (invalid data)\n",
                )
                self.assertEqual(report["daily"], [])
                self.assertEqual(report["totals"]["totalTokens"], 0)

            with self.subTest(agent=agent, state="empty"), Fixture() as fixture:
                path = fixture.path(leaf_path(agent, 0))
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"")
                report = self.run_json(
                    fixture,
                    report_args(agent, "daily"),
                    env=agent_environment(fixture, agent, [0]),
                    log_level="3",
                )
                self.assertEqual(report["daily"], [])
                self.assertEqual(report["totals"]["totalTokens"], 0)

    def test_directory_and_missing_table_leaves_are_ignored(self):
        with Fixture() as fixture:
            path = fixture.path(leaf_path("hermes", 0))
            path.mkdir(parents=True)
            report = self.run_json(
                fixture,
                report_args("hermes", "daily"),
                env=agent_environment(fixture, "hermes", [0]),
                log_level="3",
            )
            self.assertEqual(report["totals"]["totalTokens"], 0)

        with Fixture() as fixture:
            with fixture.database(leaf_path("opencode", 0)) as db:
                db.execute("CREATE TABLE unrelated (value INTEGER)")
                db.execute("INSERT INTO unrelated VALUES (7)")
            report = self.run_json(
                fixture,
                report_args("opencode", "daily"),
                env=agent_environment(fixture, "opencode", [0]),
                log_level="3",
            )
            self.assertEqual(report["totals"]["totalTokens"], 0)

    def test_unreadable_database_leaf_is_reported(self):
        if hasattr(os, "geteuid") and os.geteuid() == 0:
            self.skipTest("root ignores file permission bits")
        with Fixture() as fixture:
            write_leaf(
                fixture,
                "opencode",
                0,
                "UTF-8",
                [{"id": "msg-1", "model": "gpt-5"}],
            )
            os.chmod(fixture.path(leaf_path("opencode", 0)), 0o000)
            report = self.run_json(
                fixture,
                report_args("opencode", "daily"),
                env=agent_environment(fixture, "opencode", [0]),
                log_level="3",
                stderr="WARN  opencode: skipped 1 input (unreadable)\n",
            )
            self.assertEqual(report["totals"]["totalTokens"], 0)


if __name__ == "__main__":
    unittest.main()
