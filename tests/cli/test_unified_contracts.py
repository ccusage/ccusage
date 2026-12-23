"""Black-box contract tests for the unified ccusage CLI reports."""

import datetime
import json
import math
import os
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CATALOGUE_PATH = ROOT / "tests" / "prices" / "litellm-pricing.json"
try:
    BINARY = Path(os.environ["CCUSAGE_BIN"]).resolve(strict=True)
except (KeyError, FileNotFoundError) as exc:
    raise RuntimeError("CCUSAGE_BIN must point at a ccusage binary") from exc

HERMETIC_DIRS = ("cwd", "home", "xdg-config", "xdg-data", "xdg-cache", "tmp")
SOURCE_DIRS = ("claude/projects", "codex/sessions", "opencode")
TEST_NOW = "2099-02-15T12:00:00Z"
PROJECT_NOTE = "The project filter applies only to Claude Code usage."
COST_KEYS = {"cost", "totalCost", "costUSD", "storedCost"}

with CATALOGUE_PATH.open(encoding="utf-8") as catalogue_file:
    FROZEN_CATALOGUE = json.load(catalogue_file)


def frozen_gpt5_cost(input_tokens, output_tokens, cache_read_tokens=0):
    entry = FROZEN_CATALOGUE["gpt-5"]
    return (
        input_tokens * entry["input_cost_per_token"]
        + output_tokens * entry["output_cost_per_token"]
        + cache_read_tokens * entry["cache_read_input_token_cost"]
    )


def epoch_millis(timestamp):
    parsed = datetime.datetime.fromisoformat(timestamp.replace("Z", "+00:00"))
    return int(round(parsed.timestamp() * 1000))


def codex_stamp(timestamp):
    base = timestamp[:-1] if timestamp.endswith("Z") else timestamp
    return base.split(".", 1)[0].replace(":", "-")


class Fixture:
    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(prefix="ccusage-unified-")
        self.root = Path(self._directory.name).resolve()
        for relative in (*HERMETIC_DIRS, *SOURCE_DIRS):
            (self.root / relative).mkdir(parents=True, exist_ok=True)

    def cleanup(self):
        self._directory.cleanup()

    def path(self, relative):
        path = self.root / relative
        if not path.resolve().is_relative_to(self.root):
            raise ValueError(f"invalid fixture path {relative}")
        return path

    def write_file(self, relative, contents):
        path = self.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(contents, bytes):
            path.write_bytes(contents)
        else:
            path.write_text(contents, encoding="utf-8")
        return path


def run_command(fixture, args, *, env=None, stdin=None, check=True):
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
        "DO_NOT_TRACK": "1",
        "CCUSAGE_TELEMETRY_DISABLED": "1",
        "CCUSAGE_TEST_NOW": TEST_NOW,
        "CLAUDE_CONFIG_DIR": str(root / "claude"),
        "CODEX_HOME": str(root / "codex"),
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
    data = None if stdin is None else stdin.encode("utf-8")
    completed = subprocess.run(
        [str(BINARY), *[str(arg) for arg in args]],
        cwd=root / "cwd",
        env=environment,
        input=data,
        capture_output=True,
        timeout=60,
    )
    if check and completed.returncode != 0:
        stderr = completed.stderr.decode("utf-8", errors="replace")
        raise AssertionError(f"ccusage {args!r} failed with {completed.returncode}: {stderr}")
    return completed


def stdout_text(result):
    return result.stdout.decode("utf-8")


def stderr_text(result):
    return result.stderr.decode("utf-8", errors="replace")


def run_json(fixture, args, *, env=None, stdin=None):
    return json.loads(stdout_text(run_command(fixture, args, env=env, stdin=stdin)))


def write_config(fixture, value, relative="config.json"):
    return fixture.write_file(relative, json.dumps(value, separators=(",", ":")))


def claude_record(
    session,
    timestamp,
    message_id,
    input_tokens,
    output_tokens,
    *,
    cost=None,
    model="shared-model",
    request_id=None,
    is_sidechain=False,
    cache_read_tokens=0,
    cache_creation_tokens=0,
):
    usage = {"input_tokens": input_tokens, "output_tokens": output_tokens}
    if cache_read_tokens:
        usage["cache_read_input_tokens"] = cache_read_tokens
    if cache_creation_tokens:
        usage["cache_creation_input_tokens"] = cache_creation_tokens
    record = {
        "timestamp": timestamp,
        "sessionId": session,
        "requestId": request_id or f"req-{message_id}",
        "message": {"id": message_id, "model": model, "usage": usage},
    }
    if cost is not None:
        record["costUSD"] = cost
    if is_sidechain:
        record["isSidechain"] = True
    return record


def write_claude(fixture, project, session, *records, relative=None):
    target = relative or f"claude/projects/{project}/{session}.jsonl"
    rendered = "\n".join(json.dumps(record, separators=(",", ":")) for record in records)
    return fixture.write_file(target, rendered)


def codex_lines(session, timestamp, model, input_tokens, output_tokens, *, cached_input_tokens=0):
    total = input_tokens + output_tokens
    last_usage = {
        "input_tokens": input_tokens,
        "cached_input_tokens": cached_input_tokens,
        "output_tokens": output_tokens,
        "total_tokens": total,
    }
    return "\n".join(
        json.dumps(record, separators=(",", ":"))
        for record in [
            {"timestamp": timestamp, "type": "session_meta", "payload": {"id": session, "cli_version": "0.144.0"}},
            {"timestamp": timestamp, "type": "turn_context", "payload": {"model": model}},
            {
                "timestamp": timestamp,
                "type": "event_msg",
                "payload": {"type": "thread_settings_applied", "thread_settings": {"service_tier": "default"}},
            },
            {
                "timestamp": timestamp,
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {"model": model, "last_token_usage": last_usage, "total_token_usage": last_usage},
                },
            },
        ]
    )


def write_codex(fixture, session, timestamp, model, input_tokens, output_tokens, *, cached_input_tokens=0):
    date_path = timestamp[:10].replace("-", "/")
    relative = f"codex/sessions/{date_path}/rollout-{codex_stamp(timestamp)}-{session}.jsonl"
    return fixture.write_file(
        relative,
        codex_lines(session, timestamp, model, input_tokens, output_tokens, cached_input_tokens=cached_input_tokens),
    )


def opencode_data(
    timestamp,
    *,
    input_tokens,
    output_tokens,
    cost=0.0,
    model="shared-model",
    provider="anthropic",
    native_session=None,
):
    created = epoch_millis(timestamp)
    content = [{"type": "text", "text": "hi"}]
    if native_session is not None:
        content[0]["native"] = {"sessionID": native_session, "messageID": "m"}
    return {
        "time": {"created": created},
        "model": {"id": model, "providerID": provider},
        "content": content,
        "tokens": {"input": input_tokens, "output": output_tokens},
        "cost": cost,
    }


def write_opencode_db(fixture, rows):
    path = fixture.path("opencode/opencode.db")
    database = sqlite3.connect(path)
    try:
        database.execute(
            "CREATE TABLE IF NOT EXISTS session_message ("
            "id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INTEGER NOT NULL DEFAULT 0, "
            "time_created INTEGER, data TEXT)"
        )
        for message_id, session_id, timestamp, data in rows:
            rendered = data if isinstance(data, str) else json.dumps(data, separators=(",", ":"))
            database.execute(
                "INSERT INTO session_message VALUES (?, ?, ?, 0, ?, ?)",
                (message_id, session_id, "assistant", epoch_millis(timestamp), rendered),
            )
        database.commit()
    finally:
        database.close()
    return path


def cost_paths(value, path="$"):
    found = []
    if isinstance(value, dict):
        for key, child in value.items():
            child_path = f"{path}.{key}"
            if key in COST_KEYS:
                found.append(child_path)
            found.extend(cost_paths(child, child_path))
    elif isinstance(value, list):
        for index, child in enumerate(value):
            found.extend(cost_paths(child, f"{path}[{index}]"))
    return found


class UnifiedContractTests(unittest.TestCase):
    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.cleanup)
        return fixture

    def assertCostClose(self, actual, expected, message=None):
        if math.isclose(actual, expected, rel_tol=1e-12, abs_tol=1e-12):
            return
        detail = f"expected {expected!r}, got {actual!r}"
        self.fail(f"{message}: {detail}" if message else detail)

    def mirror_fixture(self):
        fixture = self.fixture()
        write_claude(
            fixture,
            "project-a",
            "claude-native-a",
            claude_record(
                "claude-native-a",
                "2099-01-02T00:00:00.000Z",
                "msg-a",
                100,
                70,
                cost=1.0,
                model="claude-sonnet-4-20250514",
            ),
        )
        write_claude(
            fixture,
            "project-b",
            "claude-native-b",
            claude_record(
                "claude-native-b",
                "2099-01-02T00:00:00.000Z",
                "msg-b",
                10,
                5,
                cost=0.5,
                model="claude-sonnet-4-20250514",
            ),
        )
        write_opencode_db(
            fixture,
            [
                (
                    "m-dup",
                    "ses-agent",
                    "2099-01-02T00:00:00.000Z",
                    opencode_data(
                        "2099-01-02T00:00:00.000Z",
                        input_tokens=100,
                        output_tokens=50,
                        model="opus",
                        provider="claude-agent",
                        native_session="claude-native-a",
                    ),
                ),
                (
                    "m-no-log",
                    "ses-agent-old",
                    "2099-01-02T00:00:00.000Z",
                    opencode_data(
                        "2099-01-02T00:00:00.000Z",
                        input_tokens=7,
                        output_tokens=50,
                        model="opus",
                        provider="claude-agent",
                        native_session="claude-native-missing",
                    ),
                ),
                (
                    "m-api",
                    "ses-api",
                    "2099-01-02T00:00:00.000Z",
                    opencode_data(
                        "2099-01-02T00:00:00.000Z",
                        input_tokens=20,
                        output_tokens=5,
                        cost=0.5,
                        model="claude-opus-4-20250514",
                        provider="anthropic",
                    ),
                ),
            ],
        )
        return fixture

    def test_mirror_suppression_deduplicates_opencode_claude_agent_turns(self):
        fixture = self.mirror_fixture()
        for report_name in ["daily", "weekly", "monthly", "session"]:
            report = run_json(fixture, [report_name, "--offline", "--json", "--mode", "display"])
            totals = report["totals"]
            self.assertEqual(totals["inputTokens"], 137, report_name)
            self.assertEqual(totals["outputTokens"], 130, report_name)
            self.assertEqual(totals["totalTokens"], 267, report_name)
            self.assertCostClose(totals["totalCost"], 2.0, report_name)
        daily = run_json(fixture, ["daily", "--offline", "--json", "--mode", "display"])
        self.assertEqual(len(daily["daily"]), 1)
        day = daily["daily"][0]
        self.assertEqual(day["period"], "2099-01-02")
        self.assertEqual(day["metadata"]["agents"], ["claude", "opencode"])
        self.assertEqual(day["modelsUsed"], ["claude-opus-4-20250514", "claude-sonnet-4-20250514", "opus"])
        models = {item["modelName"]: item for item in day["modelBreakdowns"]}
        self.assertEqual(set(models), {"claude-opus-4-20250514", "claude-sonnet-4-20250514", "opus"})
        self.assertEqual((models["claude-sonnet-4-20250514"]["inputTokens"], models["claude-sonnet-4-20250514"]["outputTokens"]), (110, 75))
        self.assertCostClose(models["claude-sonnet-4-20250514"]["cost"], 1.5)
        self.assertEqual((models["claude-opus-4-20250514"]["inputTokens"], models["claude-opus-4-20250514"]["outputTokens"]), (20, 5))
        self.assertCostClose(models["claude-opus-4-20250514"]["cost"], 0.5)
        self.assertEqual((models["opus"]["inputTokens"], models["opus"]["outputTokens"]), (7, 50))
        self.assertCostClose(models["opus"]["cost"], 0.0)
        session = run_json(fixture, ["session", "--offline", "--json", "--mode", "display"])
        rows = {(row["agent"], row["period"]): row for row in session["session"]}
        self.assertEqual(
            set(rows),
            {
                ("claude", "claude-native-a"),
                ("claude", "claude-native-b"),
                ("opencode", "ses-agent-old"),
                ("opencode", "ses-api"),
            },
        )
        self.assertNotIn(("opencode", "ses-agent"), rows)
        for report_name in ["daily", "weekly", "monthly", "session"]:
            filtered = run_json(
                fixture, ["opencode", report_name, "--offline", "--json", "--mode", "display"]
            )
            self.assertEqual(filtered["totals"]["inputTokens"], 27, report_name)
            self.assertEqual(filtered["totals"]["outputTokens"], 55, report_name)
            self.assertCostClose(filtered["totals"]["totalCost"], 0.5, report_name)
            included = run_json(
                fixture,
                ["opencode", report_name, "--offline", "--json", "--mode", "display", "--include-claude-agent"],
            )
            self.assertEqual(included["totals"]["inputTokens"], 127, report_name)
            self.assertEqual(included["totals"]["outputTokens"], 105, report_name)
            self.assertCostClose(included["totals"]["totalCost"], 0.5, report_name)
            if report_name == "session":
                self.assertEqual(
                    {row["sessionId"] for row in filtered["sessions"]}, {"ses-agent-old", "ses-api"}
                )
                self.assertEqual(
                    {row["sessionId"] for row in included["sessions"]},
                    {"ses-agent", "ses-agent-old", "ses-api"},
                )

    def test_project_filters_preserve_other_agents_without_restoring_mirrors(self):
        fixture = self.mirror_fixture()
        project_b = write_config(fixture, {"claude": {"defaults": {"project": "project-b"}}}, "project-b.json")
        for report_name in ["daily", "weekly", "monthly", "session"]:
            report = run_json(
                fixture,
                [report_name, "--offline", "--json", "--mode", "display", "--config", str(project_b)],
            )
            self.assertEqual(report["totals"]["inputTokens"], 37, report_name)
            self.assertEqual(report["totals"]["outputTokens"], 60, report_name)
            self.assertCostClose(report["totals"]["totalCost"], 1.0, report_name)
            self.assertEqual(report["notes"], [PROJECT_NOTE], report_name)
        session = run_json(
            fixture,
            ["session", "--offline", "--json", "--mode", "display", "--config", str(project_b)],
        )
        rows = {(row["agent"], row["period"]) for row in session["session"]}
        self.assertEqual(
            rows,
            {("claude", "claude-native-b"), ("opencode", "ses-agent-old"), ("opencode", "ses-api")},
        )
        project_a = write_config(fixture, {"claude": {"defaults": {"project": "project-a"}}}, "project-a.json")
        overridden = run_json(
            fixture,
            [
                "session",
                "--offline",
                "--json",
                "--mode",
                "display",
                "--config",
                str(project_a),
                "--project",
                "project-b",
            ],
        )
        self.assertEqual(overridden["totals"]["inputTokens"], 37)
        self.assertEqual(overridden["totals"]["outputTokens"], 60)
        self.assertCostClose(overridden["totals"]["totalCost"], 1.0)
        self.assertEqual(overridden["notes"], [PROJECT_NOTE])
        self.assertEqual(
            {(row["agent"], row["period"]) for row in overridden["session"]},
            {("claude", "claude-native-b"), ("opencode", "ses-agent-old"), ("opencode", "ses-api")},
        )

    def test_mirror_claims_need_main_thread_usage_and_follow_recorded_ids(self):
        fixture = self.fixture()
        fixture.write_file(
            "claude/projects/project-a/claude-native-a.jsonl",
            json.dumps(
                {
                    "timestamp": "2099-01-02T00:00:00.000Z",
                    "sessionId": "claude-native-a",
                    "type": "user",
                    "message": {"role": "user", "content": "hi"},
                },
                separators=(",", ":"),
            ),
        )
        write_opencode_db(
            fixture,
            [
                (
                    "m-agent",
                    "ses-agent",
                    "2099-01-02T00:00:00.000Z",
                    opencode_data(
                        "2099-01-02T00:00:00.000Z",
                        input_tokens=100,
                        output_tokens=50,
                        model="opus",
                        provider="claude-agent",
                        native_session="claude-native-a",
                    ),
                )
            ],
        )
        for report_name in ["daily", "session"]:
            report = run_json(fixture, [report_name, "--offline", "--json", "--mode", "display"])
            self.assertEqual(report["totals"]["inputTokens"], 100, report_name)
            self.assertEqual(report["totals"]["outputTokens"], 50, report_name)
        fixture = self.fixture()
        sidechain = claude_record(
            "claude-native-a",
            "2099-01-02T00:00:00.000Z",
            "msg-sub",
            30,
            20,
            model="claude-sonnet-4-20250514",
            is_sidechain=True,
        )
        fixture.write_file(
            "claude/projects/project-a/claude-native-a/subagents/agent-1.jsonl",
            json.dumps(sidechain, separators=(",", ":")),
        )
        write_opencode_db(
            fixture,
            [
                (
                    "m-agent",
                    "ses-agent",
                    "2099-01-02T00:00:00.000Z",
                    opencode_data(
                        "2099-01-02T00:00:00.000Z",
                        input_tokens=100,
                        output_tokens=50,
                        model="opus",
                        provider="claude-agent",
                        native_session="claude-native-a",
                    ),
                )
            ],
        )
        for report_name in ["daily", "session"]:
            report = run_json(fixture, [report_name, "--offline", "--json", "--mode", "display"])
            self.assertEqual(report["totals"]["inputTokens"], 130, report_name)
            self.assertEqual(report["totals"]["outputTokens"], 70, report_name)
            if report_name == "daily":
                self.assertEqual(set(report["daily"][0]["metadata"]["agents"]), {"claude", "opencode"})
        fixture = self.fixture()
        fixture.write_file(
            "claude-a/projects/project-a/other-session.jsonl",
            json.dumps(
                claude_record(
                    "other-session",
                    "2099-01-02T00:00:00.000Z",
                    "other",
                    10,
                    5,
                    cost=0.1,
                    model="claude-sonnet-4-20250514",
                ),
                separators=(",", ":"),
            ),
        )
        fixture.write_file(
            "claude-b/projects/project-b/claude-native-b.jsonl",
            json.dumps(
                claude_record(
                    "claude-native-b",
                    "2099-01-02T00:00:00.000Z",
                    "native-b",
                    100,
                    70,
                    cost=0.2,
                    model="claude-sonnet-4-20250514",
                ),
                separators=(",", ":"),
            ),
        )
        write_opencode_db(
            fixture,
            [
                (
                    "m-dup",
                    "ses-agent",
                    "2099-01-02T00:00:00.000Z",
                    opencode_data(
                        "2099-01-02T00:00:00.000Z",
                        input_tokens=100,
                        output_tokens=50,
                        model="opus",
                        provider="claude-agent",
                        native_session="claude-native-b",
                    ),
                )
            ],
        )
        env = {"CLAUDE_CONFIG_DIR": f"{fixture.root / 'claude-a'},{fixture.root / 'claude-b'}"}
        for report_name in ["daily", "session"]:
            report = run_json(
                fixture, [report_name, "--offline", "--json", "--mode", "display"], env=env
            )
            self.assertEqual(report["totals"]["inputTokens"], 110, report_name)
            self.assertEqual(report["totals"]["outputTokens"], 75, report_name)
            self.assertCostClose(report["totals"]["totalCost"], 0.3, report_name)
        fixture = self.fixture()
        write_claude(
            fixture,
            "selected",
            "own",
            claude_record("own", "2099-01-02T00:00:00.000Z", "own", 10, 5, cost=0.1),
        )
        write_claude(
            fixture,
            "other",
            "stem",
            claude_record("native", "2099-01-02T00:00:00.000Z", "native", 100, 50, cost=0.2),
        )
        write_opencode_db(
            fixture,
            [
                (
                    "m-native",
                    "ses-native",
                    "2099-01-02T00:00:00.000Z",
                    opencode_data(
                        "2099-01-02T00:00:00.000Z",
                        input_tokens=100,
                        output_tokens=50,
                        model="opus",
                        provider="claude-agent",
                        native_session="native",
                    ),
                ),
                (
                    "m-stem",
                    "ses-stem",
                    "2099-01-02T00:00:00.000Z",
                    opencode_data(
                        "2099-01-02T00:00:00.000Z",
                        input_tokens=7,
                        output_tokens=50,
                        model="opus",
                        provider="claude-agent",
                        native_session="stem",
                    ),
                ),
            ],
        )
        selected = write_config(fixture, {"claude": {"defaults": {"project": "selected"}}})
        for report_name in ["daily", "session"]:
            report = run_json(
                fixture,
                [report_name, "--offline", "--json", "--mode", "display", "--config", str(selected)],
            )
            self.assertEqual(report["totals"]["inputTokens"], 17, report_name)
            self.assertEqual(report["totals"]["outputTokens"], 55, report_name)
            self.assertCostClose(report["totals"]["totalCost"], 0.1, report_name)
        focused = run_json(fixture, ["opencode", "daily", "--offline", "--json", "--mode", "display"])
        self.assertEqual(focused["totals"]["inputTokens"], 7)
        self.assertEqual(focused["totals"]["outputTokens"], 50)

    def test_period_and_session_grouping_merges_cross_agent_models(self):
        fixture = self.fixture()
        write_claude(
            fixture,
            "project-a",
            "shared-session",
            claude_record(
                "shared-session",
                "2099-01-15T12:00:00.000Z",
                "c1",
                10,
                5,
                cost=0.02,
            ),
        )
        write_claude(
            fixture,
            "project-a",
            "zz-expensive",
            claude_record(
                "zz-expensive",
                "2099-01-31T12:00:00.000Z",
                "c2",
                100,
                50,
                cost=0.2,
            ),
        )
        write_opencode_db(
            fixture,
            [
                (
                    "m1",
                    "shared-session",
                    "2099-01-15T12:05:00.000Z",
                    opencode_data(
                        "2099-01-15T12:05:00.000Z",
                        input_tokens=10,
                        output_tokens=5,
                        cost=0.02,
                    ),
                ),
                (
                    "m2",
                    "aa-cheap",
                    "2099-02-01T12:00:00.000Z",
                    opencode_data(
                        "2099-02-01T12:00:00.000Z",
                        input_tokens=10,
                        output_tokens=0,
                        cost=0.01,
                    ),
                ),
            ],
        )
        daily = run_json(fixture, ["daily", "--offline", "--json", "--mode", "display"])
        self.assertEqual([row["period"] for row in daily["daily"]], ["2099-01-15", "2099-01-31", "2099-02-01"])
        first = daily["daily"][0]
        self.assertEqual(first["metadata"]["agents"], ["claude", "opencode"])
        self.assertEqual(first["modelsUsed"], ["shared-model"])
        self.assertEqual((first["inputTokens"], first["outputTokens"], first["totalTokens"]), (20, 10, 30))
        self.assertCostClose(first["totalCost"], 0.04)
        self.assertNotIn("agents", first)
        self.assertEqual(len(first["modelBreakdowns"]), 1)
        breakdown = first["modelBreakdowns"][0]
        self.assertEqual(breakdown["modelName"], "shared-model")
        self.assertEqual((breakdown["inputTokens"], breakdown["outputTokens"]), (20, 10))
        self.assertCostClose(breakdown["cost"], 0.04)
        by_agent = run_json(fixture, ["daily", "--offline", "--json", "--mode", "display", "--by-agent"])
        agents = by_agent["daily"][0]["agents"]
        self.assertEqual([row["agent"] for row in agents], ["claude", "opencode"])
        for row, expected_cost in zip(agents, [0.02, 0.02]):
            self.assertEqual(len(row["modelBreakdowns"]), 1)
            self.assertEqual(row["modelBreakdowns"][0]["modelName"], "shared-model")
            self.assertEqual((row["inputTokens"], row["outputTokens"]), (10, 5))
            self.assertCostClose(row["totalCost"], expected_cost)
        self.assertCostClose(sum(row["totalCost"] for row in agents), by_agent["daily"][0]["totalCost"])
        self.assertEqual(sum(row["inputTokens"] for row in agents), by_agent["daily"][0]["inputTokens"])
        self.assertEqual(sum(row["outputTokens"] for row in agents), by_agent["daily"][0]["outputTokens"])
        monthly = run_json(fixture, ["monthly", "--offline", "--json", "--mode", "display"])
        self.assertEqual([row["period"] for row in monthly["monthly"]], ["2099-01", "2099-02"])
        january = monthly["monthly"][0]
        self.assertEqual(january["metadata"]["agents"], ["claude", "opencode"])
        self.assertEqual((january["inputTokens"], january["outputTokens"]), (120, 60))
        self.assertCostClose(january["totalCost"], 0.24)
        self.assertEqual(len(january["modelBreakdowns"]), 1)
        self.assertEqual(january["modelBreakdowns"][0]["modelName"], "shared-model")
        self.assertCostClose(january["modelBreakdowns"][0]["cost"], 0.24)
        self.assertEqual(monthly["monthly"][1]["metadata"]["agents"], ["opencode"])
        weekly = run_json(fixture, ["weekly", "--offline", "--json", "--mode", "display"])
        self.assertEqual([row["period"] for row in weekly["weekly"]], ["2099-01-12", "2099-01-26"])
        late = weekly["weekly"][1]
        self.assertEqual(late["metadata"]["agents"], ["claude", "opencode"])
        self.assertEqual((late["inputTokens"], late["outputTokens"]), (110, 50))
        self.assertCostClose(late["totalCost"], 0.21)
        self.assertEqual(len(late["modelBreakdowns"]), 1)
        self.assertCostClose(late["modelBreakdowns"][0]["cost"], 0.21)
        sunday = run_json(
            fixture,
            ["weekly", "--offline", "--json", "--mode", "display", "--start-of-week", "sunday"],
        )
        self.assertEqual([row["period"] for row in sunday["weekly"]], ["2099-01-11", "2099-01-25", "2099-02-01"])
        session = run_json(fixture, ["session", "--offline", "--json", "--mode", "display"])
        expected_desc = [
            ("zz-expensive", "claude", 0.2, 150),
            ("shared-session", "claude", 0.02, 15),
            ("shared-session", "opencode", 0.02, 15),
            ("aa-cheap", "opencode", 0.01, 10),
        ]
        self.assertEqual(
            [(row["period"], row["agent"], row["totalTokens"]) for row in session["session"]],
            [(period, agent, tokens) for period, agent, _cost, tokens in expected_desc],
        )
        for row, (_period, _agent, cost, _tokens) in zip(session["session"], expected_desc):
            self.assertCostClose(row["totalCost"], cost)
        self.assertEqual(session["totals"]["totalTokens"], 190)
        self.assertCostClose(session["totals"]["totalCost"], 0.25)
        ascending = run_json(
            fixture, ["session", "--offline", "--json", "--mode", "display", "--order", "asc"]
        )
        self.assertEqual(
            [(row["period"], row["agent"]) for row in ascending["session"]],
            [("aa-cheap", "opencode"), ("shared-session", "claude"), ("shared-session", "opencode"), ("zz-expensive", "claude")],
        )
        session_by_agent = run_json(
            fixture,
            ["session", "--offline", "--json", "--mode", "display", "--by-agent"],
        )
        self.assertEqual(session_by_agent["session"], session["session"])
        for row in session_by_agent["session"]:
            self.assertNotIn("agents", row)

    def test_unified_config_layer_precedence_for_source_options(self):
        fixture = self.fixture()
        for day in range(1, 8):
            timestamp = f"2099-01-0{day}T00:00:00.000Z"
            write_claude(
                fixture,
                "project-a",
                f"day{day}",
                claude_record(
                    f"day{day}",
                    timestamp,
                    f"c{day}",
                    10 * day,
                    5 * day,
                    cost=float(day),
                ),
            )
            write_codex(
                fixture,
                f"0000000{day}-0000-4000-8000-00000000000{day}",
                timestamp,
                "gpt-5",
                10 * day,
                5 * day,
            )
        defaults = {"until": "20990101"}
        commands = {"daily": {"until": "20990102"}}
        series = [
            ({"defaults": dict(defaults)}, [("2099-01-01", ["claude", "codex"])]),
            (
                {"defaults": dict(defaults), "commands": {"daily": {"until": "20990102"}}},
                [("2099-01-01", ["claude", "codex"]), ("2099-01-02", ["claude", "codex"])],
            ),
            (
                {
                    "defaults": dict(defaults),
                    "commands": {
                        "daily": {"until": "20990102"},
                        "codex daily": {"until": "20990103"},
                    },
                },
                [
                    ("2099-01-01", ["claude", "codex"]),
                    ("2099-01-02", ["claude", "codex"]),
                    ("2099-01-03", ["codex"]),
                ],
            ),
            (
                {
                    "defaults": dict(defaults),
                    "commands": {
                        "daily": {"until": "20990102"},
                        "codex daily": {"until": "20990103"},
                        "codex:daily": {"until": "20990104"},
                    },
                },
                [
                    ("2099-01-01", ["claude", "codex"]),
                    ("2099-01-02", ["claude", "codex"]),
                    ("2099-01-03", ["codex"]),
                    ("2099-01-04", ["codex"]),
                ],
            ),
            (
                {
                    "defaults": dict(defaults),
                    "commands": {
                        "daily": {"until": "20990102"},
                        "codex daily": {"until": "20990103"},
                        "codex:daily": {"until": "20990104"},
                    },
                    "codex": {"defaults": {"until": "20990105"}},
                },
                [
                    ("2099-01-01", ["claude", "codex"]),
                    ("2099-01-02", ["claude", "codex"]),
                    ("2099-01-03", ["codex"]),
                    ("2099-01-04", ["codex"]),
                    ("2099-01-05", ["codex"]),
                ],
            ),
            (
                {
                    "defaults": dict(defaults),
                    "commands": {
                        "daily": {"until": "20990102"},
                        "codex daily": {"until": "20990103"},
                        "codex:daily": {"until": "20990104"},
                    },
                    "codex": {
                        "defaults": {"until": "20990105"},
                        "commands": {"daily": {"until": "20990106"}},
                    },
                },
                [
                    ("2099-01-01", ["claude", "codex"]),
                    ("2099-01-02", ["claude", "codex"]),
                    ("2099-01-03", ["codex"]),
                    ("2099-01-04", ["codex"]),
                    ("2099-01-05", ["codex"]),
                    ("2099-01-06", ["codex"]),
                ],
            ),
        ]
        full_config = None
        for index, (config, expected_rows) in enumerate(series):
            path = write_config(fixture, config, f"layer-{index}.json")
            report = run_json(
                fixture,
                ["daily", "--offline", "--json", "--by-agent", "--mode", "display", "--config", str(path)],
            )
            actual_rows = [(row["period"], row["metadata"]["agents"]) for row in report["daily"]]
            self.assertEqual(actual_rows, expected_rows, f"config layer {index}")
            full_config = path
        overridden = run_json(
            fixture,
            [
                "daily",
                "--offline",
                "--json",
                "--mode",
                "display",
                "--config",
                str(full_config),
                "--until",
                "20990107",
            ],
        )
        self.assertEqual(
            [(row["period"], row["metadata"]["agents"]) for row in overridden["daily"]],
            [(f"2099-01-0{day}", ["claude", "codex"]) for day in range(1, 8)],
        )
        windowed = run_json(
            fixture,
            [
                "daily",
                "--offline",
                "--json",
                "--mode",
                "display",
                "--config",
                str(full_config),
                "--since",
                "20990103",
                "--until",
                "20990104",
            ],
        )
        self.assertEqual(
            [(row["period"], row["metadata"]["agents"]) for row in windowed["daily"]],
            [("2099-01-03", ["claude", "codex"]), ("2099-01-04", ["claude", "codex"])],
        )

    def test_unified_per_source_timezone_and_week_start_config(self):
        fixture = self.fixture()
        write_claude(
            fixture,
            "project-a",
            "tz",
            claude_record(
                "tz",
                "2099-01-01T20:00:00.000Z",
                "c1",
                100,
                50,
                cost=1.0,
                model="gpt-5",
            ),
        )
        write_codex(
            fixture,
            "11111111-1111-4111-8111-111111111111",
            "2099-01-01T20:00:00.000Z",
            "gpt-5",
            100,
            50,
        )
        config = write_config(
            fixture,
            {
                "defaults": {"timezone": "UTC", "mode": "display"},
                "claude": {"defaults": {"timezone": "Asia/Tokyo"}},
            },
        )
        report = run_json(
            fixture,
            ["daily", "--offline", "--json", "--by-agent", "--config", str(config)],
        )
        self.assertEqual(
            [(row["period"], row["metadata"]["agents"]) for row in report["daily"]],
            [("2099-01-01", ["codex"]), ("2099-01-02", ["claude"])],
        )
        self.assertEqual(report["totals"]["inputTokens"], 200)
        self.assertEqual(report["totals"]["outputTokens"], 100)
        self.assertCostClose(report["totals"]["totalCost"], 1.0)
        overridden = run_json(
            fixture,
            ["daily", "--offline", "--json", "--by-agent", "--config", str(config), "--timezone", "UTC"],
        )
        self.assertEqual(
            [(row["period"], row["metadata"]["agents"]) for row in overridden["daily"]],
            [("2099-01-01", ["claude", "codex"])],
        )
        self.assertEqual(overridden["totals"]["inputTokens"], 200)
        self.assertCostClose(overridden["totals"]["totalCost"], 1.0)
        fixture = self.fixture()
        write_claude(
            fixture,
            "project-a",
            "jan1",
            claude_record("jan1", "2099-01-01T12:00:00.000Z", "c1", 10, 5, cost=1.0),
        )
        write_claude(
            fixture,
            "project-a",
            "jan4",
            claude_record("jan4", "2099-01-04T12:00:00.000Z", "c2", 10, 5, cost=2.0),
        )
        week_config = write_config(
            fixture,
            {
                "commands": {"weekly": {"startOfWeek": "sunday"}},
                "claude": {"commands": {"weekly": {"startOfWeek": "monday"}}},
            },
            "week.json",
        )
        weekly = run_json(
            fixture,
            ["weekly", "--offline", "--json", "--mode", "display", "--config", str(week_config)],
        )
        self.assertEqual([row["period"] for row in weekly["weekly"]], ["2098-12-28", "2099-01-04"])
        self.assertEqual([row["totalCost"] for row in weekly["weekly"]], [1.0, 2.0])
        monday = run_json(
            fixture,
            [
                "weekly",
                "--offline",
                "--json",
                "--mode",
                "display",
                "--config",
                str(week_config),
                "--start-of-week",
                "monday",
            ],
        )
        self.assertEqual([row["period"] for row in monday["weekly"]], ["2098-12-29"])
        self.assertEqual(monday["weekly"][0]["totalTokens"], 30)
        self.assertCostClose(monday["weekly"][0]["totalCost"], 3.0)

    def test_unified_cost_modes_and_frozen_catalogue_pricing(self):
        fixture = self.fixture()
        write_claude(
            fixture,
            "project-a",
            "recorded",
            claude_record(
                "recorded",
                "2099-01-02T12:00:00.000Z",
                "c1",
                100,
                50,
                cost=5.0,
                model="gpt-5",
            ),
        )
        write_claude(
            fixture,
            "project-a",
            "zero",
            claude_record(
                "zero",
                "2099-01-03T12:00:00.000Z",
                "c2",
                100,
                50,
                cost=0.0,
                model="gpt-5",
            ),
        )
        write_codex(
            fixture,
            "22222222-2222-4222-8222-222222222222",
            "2099-01-02T12:00:00.000Z",
            "gpt-5",
            100,
            50,
        )
        unit = frozen_gpt5_cost(100, 50)
        auto = run_json(fixture, ["daily", "--offline", "--json", "--mode", "auto"])
        self.assertEqual([row["period"] for row in auto["daily"]], ["2099-01-02", "2099-01-03"])
        first, second = auto["daily"]
        self.assertCostClose(first["totalCost"], 5.0 + unit)
        self.assertCostClose(first["modelBreakdowns"][0]["cost"], 5.0 + unit)
        self.assertEqual((first["modelBreakdowns"][0]["inputTokens"], first["modelBreakdowns"][0]["outputTokens"]), (200, 100))
        self.assertCostClose(first["modelBreakdowns"][0]["storedCost"], 5.0)
        self.assertCostClose(second["totalCost"], 0.0)
        self.assertCostClose(second["modelBreakdowns"][0]["cost"], 0.0)
        self.assertCostClose(auto["totals"]["totalCost"], 5.0 + unit)
        display = run_json(fixture, ["daily", "--offline", "--json", "--mode", "display"])
        first, second = display["daily"]
        self.assertCostClose(first["totalCost"], 5.0)
        self.assertCostClose(first["modelBreakdowns"][0]["cost"], 5.0)
        self.assertEqual((first["modelBreakdowns"][0]["inputTokens"], first["modelBreakdowns"][0]["outputTokens"]), (200, 100))
        self.assertCostClose(second["totalCost"], 0.0)
        self.assertCostClose(display["totals"]["totalCost"], 5.0)
        calculate = run_json(fixture, ["daily", "--offline", "--json", "--mode", "calculate"])
        first, second = calculate["daily"]
        self.assertCostClose(first["totalCost"], 2.0 * unit)
        self.assertCostClose(first["modelBreakdowns"][0]["cost"], 2.0 * unit)
        self.assertEqual((first["modelBreakdowns"][0]["inputTokens"], first["modelBreakdowns"][0]["outputTokens"]), (200, 100))
        self.assertCostClose(second["totalCost"], unit)
        self.assertCostClose(second["modelBreakdowns"][0]["cost"], unit)
        self.assertCostClose(calculate["totals"]["totalCost"], 3.0 * unit)
        self.assertEqual(calculate["totals"]["inputTokens"], 300)
        self.assertEqual(calculate["totals"]["outputTokens"], 150)

    def test_unified_source_specific_modes_and_pricing_overrides(self):
        fixture = self.fixture()
        write_claude(
            fixture,
            "project-a",
            "recorded",
            claude_record(
                "recorded",
                "2099-01-02T12:00:00.000Z",
                "c1",
                100,
                50,
                cost=5.0,
                model="gpt-5",
            ),
        )
        write_codex(
            fixture,
            "33333333-3333-4333-8333-333333333333",
            "2099-01-02T12:00:00.000Z",
            "gpt-5",
            100,
            50,
        )
        unit = frozen_gpt5_cost(100, 50)
        global_override = {
            "defaults": {
                "mode": "calculate",
                "pricingOverrides": {
                    "gpt-5": {"inputCostPerToken": 0.001, "outputCostPerToken": 0.002}
                },
            },
        }
        source_override = {
            "defaults": global_override["defaults"],
            "codex": {
                "commands": {
                    "daily": {
                        "pricingOverrides": {
                            "gpt-5": {"inputCostPerToken": 0.01, "outputCostPerToken": 0.02}
                        }
                    }
                }
            },
        }
        source_mode = {
            "defaults": {"mode": "display"},
            "codex": {"commands": {"daily": {"mode": "calculate"}}},
        }
        cases = [
            ("global_override", global_override, [], 0.4, {"claude": 0.2, "codex": 0.2}),
            ("source_override", source_override, [], 2.2, {"claude": 0.2, "codex": 2.0}),
            ("source_mode", source_mode, [], 5.0 + unit, {"claude": 5.0, "codex": unit}),
            ("source_mode_cli", source_mode, ["--mode", "display"], 5.0, {"claude": 5.0, "codex": 0.0}),
            (
                "both_calculated",
                {
                    "defaults": {"mode": "display"},
                    "claude": {"commands": {"daily": {"mode": "calculate"}}},
                    "codex": {"commands": {"daily": {"mode": "calculate"}}},
                },
                [],
                2.0 * unit,
                {"claude": unit, "codex": unit},
            ),
        ]
        for index, (name, config, extra, expected, agent_costs) in enumerate(cases):
            path = write_config(fixture, config, f"case-{index}.json")
            report = run_json(
                fixture,
                ["daily", "--offline", "--json", "--by-agent", "--config", str(path), *extra],
            )
            self.assertCostClose(report["totals"]["totalCost"], expected, name)
            agents = {row["agent"]: row["totalCost"] for row in report["daily"][0]["agents"]}
            for agent, cost in agent_costs.items():
                self.assertCostClose(agents[agent], cost, f"{name}:{agent}")

    def test_unified_unpriced_model_marking_depends_on_mode(self):
        fixture = self.fixture()
        write_codex(
            fixture,
            "44444444-4444-4444-8444-444444444444",
            "2099-01-04T00:00:00.000Z",
            "unknown-model-xyz",
            100,
            50,
        )
        for mode in ["auto", "calculate"]:
            report = run_json(fixture, ["daily", "--offline", "--json", "--mode", mode])
            self.assertEqual(report["daily"][0]["modelsUsed"], ["unknown-model-xyz"], mode)
            breakdown = report["daily"][0]["modelBreakdowns"][0]
            self.assertEqual((breakdown["inputTokens"], breakdown["outputTokens"]), (100, 50), mode)
            self.assertTrue(breakdown["missingPricing"], mode)
            self.assertCostClose(breakdown["cost"], 0.0, mode)
            self.assertCostClose(report["totals"]["totalCost"], 0.0, mode)
            self.assertEqual(report["totals"]["unpricedModels"], ["unknown-model-xyz"], mode)
        display = run_json(fixture, ["daily", "--offline", "--json", "--mode", "display"])
        breakdown = display["daily"][0]["modelBreakdowns"][0]
        self.assertEqual((breakdown["inputTokens"], breakdown["outputTokens"]), (100, 50))
        self.assertNotIn("missingPricing", breakdown)
        self.assertNotIn("unpricedModels", display["totals"])
        self.assertEqual(display["totals"]["inputTokens"], 100)
        self.assertEqual(display["totals"]["outputTokens"], 50)

    def test_unified_by_agent_sections_totals_and_no_cost(self):
        fixture = self.fixture()
        write_claude(
            fixture,
            "project-a",
            "claude-session",
            claude_record(
                "claude-session",
                "2099-01-02T12:00:00.000Z",
                "c1",
                10,
                5,
                cost=1.0,
            ),
        )
        write_opencode_db(
            fixture,
            [
                (
                    "m1",
                    "opencode-session",
                    "2099-01-02T13:00:00.000Z",
                    opencode_data(
                        "2099-01-02T13:00:00.000Z",
                        input_tokens=20,
                        output_tokens=10,
                        cost=2.0,
                    ),
                )
            ],
        )
        config = write_config(fixture, {"claude": {"defaults": {"project": "project-a"}}})
        base = run_json(
            fixture,
            ["daily", "--offline", "--json", "--mode", "display", "--config", str(config)],
        )
        self.assertEqual(base["notes"], [PROJECT_NOTE])
        self.assertEqual(base["totals"]["inputTokens"], 30)
        self.assertEqual(base["totals"]["outputTokens"], 15)
        self.assertEqual(base["totals"]["totalTokens"], 45)
        self.assertCostClose(base["totals"]["totalCost"], 3.0)
        self.assertNotIn("agents", base["daily"][0])
        self.assertEqual(base["daily"][0]["metadata"]["agents"], ["claude", "opencode"])
        self.assertEqual(len(base["daily"][0]["modelBreakdowns"]), 1)
        self.assertEqual(base["daily"][0]["modelBreakdowns"][0]["modelName"], "shared-model")
        self.assertCostClose(base["daily"][0]["modelBreakdowns"][0]["cost"], 3.0)
        by_agent = run_json(
            fixture,
            ["daily", "--offline", "--json", "--mode", "display", "--by-agent", "--config", str(config)],
        )
        agents = by_agent["daily"][0]["agents"]
        self.assertEqual([row["agent"] for row in agents], ["claude", "opencode"])
        self.assertEqual([row["totalCost"] for row in agents], [1.0, 2.0])
        self.assertEqual([row["modelBreakdowns"][0]["modelName"] for row in agents], ["shared-model", "shared-model"])
        self.assertEqual(sum(row["inputTokens"] for row in agents), 30)
        self.assertEqual(sum(row["outputTokens"] for row in agents), 15)
        self.assertCostClose(sum(row["totalCost"] for row in agents), 3.0)
        session = run_json(
            fixture,
            ["session", "--offline", "--json", "--mode", "display", "--by-agent", "--config", str(config)],
        )
        self.assertEqual(
            [(row["period"], row["agent"]) for row in session["session"]],
            [("opencode-session", "opencode"), ("claude-session", "claude")],
        )
        for row in session["session"]:
            self.assertNotIn("agents", row)
        daily_sections = run_json(
            fixture,
            [
                "daily",
                "--offline",
                "--json",
                "--mode",
                "display",
                "--by-agent",
                "--sections",
                "monthly,session",
                "--config",
                str(config),
            ],
        )
        self.assertEqual(list(daily_sections), ["daily", "monthly", "session", "totals", "notes"])
        self.assertEqual(daily_sections["notes"], [PROJECT_NOTE])
        self.assertEqual(daily_sections["totals"], base["totals"])
        self.assertIn("agents", daily_sections["daily"][0])
        self.assertIn("agents", daily_sections["monthly"][0])
        self.assertEqual(daily_sections["monthly"][0]["period"], "2099-01")
        self.assertEqual(daily_sections["monthly"][0]["metadata"]["agents"], ["claude", "opencode"])
        for row in daily_sections["session"]:
            self.assertNotIn("agents", row)
        no_cost = run_json(
            fixture,
            [
                "session",
                "--offline",
                "--json",
                "--mode",
                "display",
                "--by-agent",
                "--sections",
                "monthly,daily",
                "--no-cost",
                "--config",
                str(config),
            ],
        )
        self.assertEqual(list(no_cost), ["session", "daily", "monthly", "totals", "notes"])
        self.assertEqual(cost_paths(no_cost), [])
        self.assertEqual(no_cost["totals"]["inputTokens"], 30)
        self.assertEqual(no_cost["totals"]["outputTokens"], 15)
        self.assertEqual(no_cost["totals"]["totalTokens"], 45)
        self.assertIn("agents", no_cost["daily"][0])
        self.assertIn("agents", no_cost["monthly"][0])
        for row in no_cost["session"]:
            self.assertNotIn("agents", row)
        deduped = run_json(
            fixture,
            [
                "daily",
                "--offline",
                "--json",
                "--mode",
                "display",
                "--sections",
                "daily,daily,monthly,",
                "--config",
                str(config),
            ],
        )
        self.assertEqual(list(deduped), ["daily", "monthly", "totals", "notes"])
        all_flag = run_json(
            fixture,
            ["daily", "--offline", "--json", "--mode", "display", "--all", "--config", str(config)],
        )
        self.assertEqual(all_flag, base)
        implicit = run_json(
            fixture,
            ["--offline", "--json", "--mode", "display", "--all", "--config", str(config)],
        )
        self.assertEqual(implicit, base)
        table = run_command(
            fixture,
            ["daily", "--offline", "--no-cost", "--no-color", "--config", str(config)],
        )
        output = stdout_text(table)
        self.assertIn("Coding (Agent) CLI Usage Report - Daily", output)
        self.assertNotIn("Cost (USD)", output)
        self.assertNotIn("$", output)
        self.assertEqual(stderr_text(table).count(PROJECT_NOTE), 1)

    def test_config_discovery_prefers_local_then_cli_and_user_beside_logs(self):
        fixture = self.fixture()
        write_claude(
            fixture,
            "project-a",
            "recorded",
            claude_record(
                "recorded",
                "2099-01-02T12:00:00.000Z",
                "c1",
                100,
                50,
                cost=5.0,
                model="gpt-5",
            ),
        )
        write_codex(
            fixture,
            "55555555-5555-4555-8555-555555555555",
            "2099-01-02T12:00:00.000Z",
            "gpt-5",
            100,
            50,
        )
        unit = frozen_gpt5_cost(100, 50)
        automatic = run_json(fixture, ["daily", "--offline", "--json"])
        self.assertCostClose(automatic["totals"]["totalCost"], 5.0 + unit)
        fixture.write_file("claude/ccusage.json", json.dumps({"defaults": {"mode": "display"}}))
        user = run_json(fixture, ["daily", "--offline", "--json"])
        self.assertCostClose(user["totals"]["totalCost"], 5.0)
        fixture.write_file("cwd/.ccusage/ccusage.json", json.dumps({"defaults": {"mode": "calculate"}}))
        local = run_json(fixture, ["daily", "--offline", "--json"])
        self.assertCostClose(local["totals"]["totalCost"], 2.0 * unit)
        explicit = write_config(fixture, {"defaults": {"mode": "display"}}, "explicit.json")
        selected = run_json(fixture, ["daily", "--offline", "--json", "--config", str(explicit)])
        self.assertCostClose(selected["totals"]["totalCost"], 5.0)

    def test_unified_option_validation_and_inclusion_flags(self):
        fixture = self.fixture()
        cases = [
            (
                ["daily", "--offline", "--json", "--sections", "daily,yearly"],
                "Invalid --sections value 'yearly'. Expected one or more of: daily, weekly, monthly, session.",
            ),
            (
                ["daily", "--offline", "--json", "--by-agent=false"],
                "--by-agent does not take a value",
            ),
            (
                ["session", "--id", "anything", "--by-agent", "--offline", "--json"],
                "The --sections and --by-agent options cannot be used with session --id.",
            ),
            (
                ["session", "--id", "anything", "--sections", "daily", "--offline", "--json"],
                "The --sections and --by-agent options cannot be used with session --id.",
            ),
            (
                ["codex", "daily", "--by-agent", "--offline", "--json"],
                "Unknown codex option '--by-agent'",
            ),
            (
                ["codex", "daily", "--all", "--offline", "--json"],
                "Unknown codex option '--all'",
            ),
            (
                ["amp", "--include-claude-agent", "--offline", "--json"],
                "Unknown option '--include-claude-agent'",
            ),
            (
                ["daily", "--include-claude-agent", "--offline", "--json"],
                "Unknown option '--include-claude-agent'",
            ),
            (
                ["daily", "--last", "1", "--sections", "monthly", "--offline", "--json"],
                "The --last option cannot be used with --sections.",
            ),
        ]
        for args, message in cases:
            result = run_command(fixture, args, check=False)
            self.assertNotEqual(result.returncode, 0, args)
            stderr = stderr_text(result)
            self.assertIn(message, stderr, args)
            self.assertIn("Run 'ccusage --help' for usage.", stderr, args)

    def test_statusline_cost_source_modes_and_config_precedence(self):
        fixture = self.fixture()
        transcript = write_claude(
            fixture,
            "project-a",
            "session-now",
            claude_record(
                "session-now",
                "2099-02-10T12:00:00.000Z",
                "c1",
                100,
                50,
                cost=5.0,
                model="gpt-5",
            ),
        )
        base_hook = {
            "session_id": "session-now",
            "transcript_path": str(transcript),
            "model": {"display_name": "Model"},
            "context_window": {"total_input_tokens": 1, "context_window_size": 100},
        }
        for has_cost, hook, expectations in [
            (
                False,
                base_hook,
                {
                    "auto": "$5.00 session",
                    "ccusage": "$5.00 session",
                    "cc": "N/A session",
                    "both": "(N/A cc / $5.00 ccusage) session",
                },
            ),
            (
                True,
                {**base_hook, "cost": {"total_cost_usd": 7.0}},
                {
                    "auto": "$7.00 session",
                    "ccusage": "$5.00 session",
                    "cc": "$7.00 session",
                    "both": "($7.00 cc / $5.00 ccusage) session",
                },
            ),
        ]:
            for source, expected in expectations.items():
                result = run_command(
                    fixture,
                    ["statusline", "--offline", "--no-cache", "--cost-source", source, "--timezone", "UTC"],
                    stdin=json.dumps(hook),
                )
                output = stdout_text(result)
                self.assertIn(expected, output, f"{source} cost={has_cost}: {output}")
        calculate_config = write_config(
            fixture,
            {"defaults": {"mode": "calculate"}, "commands": {"statusline": {"costSource": "both"}}},
            "calculate.json",
        )
        hook = json.dumps({**base_hook, "cost": {"total_cost_usd": 7.0}})
        calculated = run_command(
            fixture,
            ["statusline", "--offline", "--no-cache", "--timezone", "UTC", "--config", str(calculate_config)],
            stdin=hook,
        )
        self.assertIn("($7.00 cc / $0.00 ccusage) session", stdout_text(calculated))
        display_config = write_config(
            fixture,
            {"defaults": {"mode": "display"}, "commands": {"statusline": {"costSource": "both"}}},
            "display.json",
        )
        displayed = run_command(
            fixture,
            ["statusline", "--offline", "--no-cache", "--timezone", "UTC", "--config", str(display_config)],
            stdin=hook,
        )
        self.assertIn("($7.00 cc / $5.00 ccusage) session", stdout_text(displayed))
        overridden = run_command(
            fixture,
            [
                "statusline",
                "--offline",
                "--no-cache",
                "--timezone",
                "UTC",
                "--config",
                str(calculate_config),
                "--cost-source",
                "cc",
            ],
            stdin=hook,
        )
        output = stdout_text(overridden)
        self.assertIn("$7.00 session", output)
        self.assertNotIn("ccusage)", output)


if __name__ == "__main__":
    unittest.main()
