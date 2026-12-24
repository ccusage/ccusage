"""Black-box contracts for the Pi usage adapter.

These tests cover custom Pi stores, replayed fork branches, logged versus
calculated billing modes and diagnostics. Fixtures are synthetic, live only
in isolated temporary directories and never read real user logs or the
network.
"""

import datetime
import json
import math
import os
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
    "codex",
    "codex/sessions",
    "opencode",
    "pi/sessions",
)
TEST_NOW = "2026-02-01T12:00:00Z"
HELP_HINT = "\nRun 'ccusage --help' for usage.\n"


def json_line(value):
    return json.dumps(value, separators=(",", ":"))


def session_record(session_id, timestamp, *, parent=None, inherited_through=None):
    record = {"type": "session", "id": session_id, "timestamp": timestamp}
    if parent is not None:
        record["parentSession"] = str(parent)
    if inherited_through is not None:
        record["inheritedThroughEntryId"] = inherited_through
    return record


def omp_session_record(session_id, timestamp, *, parent=None, inherited_through=None):
    record = {
        "type": "session",
        "version": 3,
        "id": session_id,
        "timestamp": timestamp,
        "cwd": "/work",
    }
    if parent is not None:
        record["parentSession"] = parent
    if inherited_through is not None:
        record["inheritedThroughEntryId"] = inherited_through
    return record


def user_record(entry_id, parent_id, timestamp):
    return {
        "type": "message",
        "id": entry_id,
        "parentId": parent_id,
        "timestamp": timestamp,
        "message": {"role": "user", "content": "hello"},
    }


def usage_payload(
    input_tokens,
    output_tokens=10,
    *,
    cache_read=0,
    cache_write=0,
    total_tokens=None,
    cost=None,
):
    payload = {
        "input": input_tokens,
        "output": output_tokens,
        "cacheRead": cache_read,
        "cacheWrite": cache_write,
        "totalTokens": (
            total_tokens
            if total_tokens is not None
            else input_tokens + output_tokens + cache_read + cache_write
        ),
    }
    if cost is not None:
        payload["cost"] = cost if isinstance(cost, dict) else {"total": cost}
    return payload


def assistant_record(
    timestamp,
    input_tokens,
    *,
    output_tokens=10,
    model="gpt-5",
    cost=None,
    cache_read=0,
    cache_write=0,
    total_tokens=None,
    entry_id=None,
    parent_id=None,
):
    message = {
        "role": "assistant",
        "model": model,
        "usage": usage_payload(
            input_tokens,
            output_tokens,
            cache_read=cache_read,
            cache_write=cache_write,
            total_tokens=total_tokens,
            cost=cost,
        ),
    }
    record = {"type": "message", "message": message}
    if timestamp is not None:
        record["timestamp"] = timestamp
    if entry_id is not None:
        record["id"] = entry_id
        record["parentId"] = parent_id
    return record


def side_record(
    carrier,
    entry_id,
    parent_id,
    timestamp,
    input_tokens,
    cost,
    *,
    model="gpt-5-mini",
):
    usage = {
        "input": input_tokens,
        "output": 5,
        "cacheRead": 0,
        "cacheWrite": 0,
        "totalTokens": input_tokens + 5,
        "cost": {"total": cost},
    }
    if carrier == "model_usage":
        record = {
            "type": "model_usage",
            "purpose": "title",
            "role": "tiny",
            "model": model,
        }
    elif carrier == "usage":
        record = {"type": "usage", "kind": "cache_warm", "model": model}
    elif carrier == "toolResult":
        record = {
            "type": "message",
            "message": {
                "role": "toolResult",
                "toolCallId": "call-1",
                "toolName": "advisor",
                "content": [],
                "isError": False,
            },
        }
    elif carrier == "compaction":
        record = {"type": "compaction", "summary": "compacted", "tokensBefore": 1000}
    elif carrier == "branch_summary":
        record = {"type": "branch_summary", "summary": "abandoned"}
    else:
        raise ValueError(f"unknown carrier {carrier}")
    record.update({"id": entry_id, "parentId": parent_id, "timestamp": timestamp})
    if carrier == "toolResult":
        record["message"]["usage"] = usage
    else:
        record["usage"] = usage
    return record


class Fixture:
    def __init__(self):
        self._temp = tempfile.TemporaryDirectory(prefix="ccusage-pi-")
        self.root = Path(self._temp.name).resolve()
        for relative in HERMETIC_DIRS:
            (self.root / relative).mkdir(parents=True, exist_ok=True)

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.cleanup()

    def cleanup(self):
        self._temp.cleanup()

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

    def write_records(self, relative, records):
        lines = [item if isinstance(item, str) else json_line(item) for item in records]
        return self.write_file(relative, "\n".join(lines) + "\n")


def run_command(
    fixture,
    args,
    *,
    env=None,
    config=None,
    log_level="0",
    debug=False,
    now=TEST_NOW,
):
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
        "CCUSAGE_TEST_NOW": now,
        "LOG_LEVEL": str(log_level),
        "COLUMNS": "200",
        "CLAUDE_CONFIG_DIR": str(root / "claude"),
        "CODEX_HOME": str(root / "codex"),
        "OPENCODE_DATA_DIR": str(root / "opencode"),
        "PI_AGENT_DIR": str(root / "pi/sessions"),
    }
    if "TZDIR" in os.environ:
        environment["TZDIR"] = os.environ["TZDIR"]
    if env:
        for key, value in env.items():
            if value is None:
                environment.pop(key, None)
            else:
                environment[key] = str(value)
    argv = [str(BINARY), *[str(arg) for arg in args]]
    if config is not None:
        path = fixture.write_file("config.json", json.dumps(config, separators=(",", ":")))
        argv.extend(["--config", str(path)])
    for flag in ("--offline", "--no-color"):
        if flag not in argv:
            argv.append(flag)
    if "--timezone" not in argv:
        argv.extend(["--timezone", "UTC"])
    if debug:
        argv.append("--debug")
    return subprocess.run(
        argv,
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


def run_json(fixture, args, **kwargs):
    result = run_command(fixture, args, **kwargs)
    stderr = stderr_text(result)
    if result.returncode != 0:
        raise AssertionError(
            f"ccusage {args!r} failed with {result.returncode}: {stderr}"
        )
    return json.loads(stdout_text(result)), stderr


def normalised(text, fixture):
    return text.replace(str(fixture.root), "[ROOT]")


class PiContractTestCase(unittest.TestCase):
    maxDiff = None

    def assert_money(self, actual, expected, message=None):
        if isinstance(actual, (int, float)) and math.isclose(
            float(actual), float(expected), rel_tol=1e-12, abs_tol=1e-12
        ):
            return
        detail = f"expected {expected!r}, got {actual!r}"
        self.fail(f"{message}: {detail}" if message else detail)

    def pi_env(self, fixture, extra=None):
        env = {"PI_AGENT_DIR": str(fixture.path("pi/sessions"))}
        if extra:
            env.update(extra)
        return env

    def session_entries_by_input(self, report):
        return {
            row["sessionId"]: (
                row["inputTokens"],
                row["outputTokens"],
                row["totalCost"],
            )
            for row in report["sessions"]
        }


class PiBillingContracts(PiContractTestCase):
    def test_logged_costs_and_modes_choose_recorded_or_calculated_billing(self):
        calculated = 0.00325
        cases = [
            (
                "positive total",
                {"total": 1.25},
                {
                    "auto": (1.25, 1.25),
                    "display": (1.25, None),
                    "calculate": (calculated, None),
                },
            ),
            (
                "zero total",
                {"total": 0.0},
                {
                    "auto": (0.0, 0.0),
                    "display": (0.0, None),
                    "calculate": (calculated, None),
                },
            ),
            (
                "negative total",
                {"total": -1.5},
                {
                    "auto": (calculated, None),
                    "display": (-1.5, None),
                    "calculate": (calculated, None),
                },
            ),
            (
                "components without total",
                {"input": 0.5, "output": 0.25},
                {
                    "auto": (calculated, None),
                    "display": (0.0, None),
                    "calculate": (calculated, None),
                },
            ),
            (
                "non-numeric total",
                {"total": "1.5"},
                {
                    "auto": (calculated, None),
                    "display": (0.0, None),
                    "calculate": (calculated, None),
                },
            ),
        ]
        for label, cost, expected_by_mode in cases:
            for mode, (expected_cost, expected_stored) in expected_by_mode.items():
                with self.subTest(label=label, mode=mode), Fixture() as fixture:
                    fixture.write_records(
                        "pi/sessions/project-a/agent_s.jsonl",
                        [
                            assistant_record(
                                "2026-01-02T10:00:00Z",
                                1000,
                                output_tokens=200,
                                cost=cost,
                                entry_id="entry-1",
                            )
                        ],
                    )
                    report, stderr = run_json(
                        fixture,
                        ["pi", "daily", "--json", "--mode", mode],
                        env=self.pi_env(fixture),
                    )
                    self.assertEqual(stderr, "")
                    self.assertEqual(len(report["daily"]), 1)
                    day = report["daily"][0]
                    breakdown = day["modelBreakdowns"][0]
                    self.assertEqual(breakdown["modelName"], "[pi] gpt-5")
                    self.assertEqual(
                        (breakdown["inputTokens"], breakdown["outputTokens"]),
                        (1000, 200),
                    )
                    self.assert_money(breakdown["cost"], expected_cost, f"{label}:{mode}")
                    self.assert_money(day["totalCost"], expected_cost, f"{label}:{mode}")
                    self.assert_money(
                        report["totals"]["totalCost"], expected_cost, f"{label}:{mode}"
                    )
                    if expected_stored is None:
                        self.assertNotIn("storedCost", breakdown)
                    else:
                        self.assert_money(
                            breakdown["storedCost"], expected_stored, f"{label}:{mode}"
                        )
                    self.assertNotIn("missingPricing", breakdown)
                    self.assertNotIn("estimatedPricing", breakdown)
                    self.assertNotIn("unpricedModels", report["totals"])

    def test_zero_token_logged_cost_is_kept_only_in_recorded_modes(self):
        with Fixture() as fixture:
            fixture.write_records(
                "pi/sessions/project-a/agent_s.jsonl",
                [
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        0,
                        output_tokens=0,
                        cost=2.5,
                        entry_id="zero",
                    )
                ],
            )
            env = self.pi_env(fixture)
            for mode, kept in (("auto", True), ("display", True), ("calculate", False)):
                with self.subTest(mode=mode):
                    report, stderr = run_json(
                        fixture,
                        ["pi", "daily", "--json", "--mode", mode],
                        env=env,
                    )
                    self.assertEqual(stderr, "")
                    if not kept:
                        self.assertEqual(report["daily"], [])
                        self.assertEqual(report["totals"]["inputTokens"], 0)
                        self.assert_money(report["totals"]["totalCost"], 0.0)
                        continue
                    self.assertEqual(len(report["daily"]), 1)
                    breakdown = report["daily"][0]["modelBreakdowns"][0]
                    self.assertEqual(
                        (breakdown["inputTokens"], breakdown["outputTokens"]),
                        (0, 0),
                    )
                    self.assert_money(breakdown["cost"], 2.5, mode)
                    self.assert_money(report["totals"]["totalCost"], 2.5, mode)
                    if mode == "auto":
                        self.assert_money(breakdown["storedCost"], 2.5, mode)
                    else:
                        self.assertNotIn("storedCost", breakdown)

    def test_pi_overrides_force_calculation_in_auto_and_calculate_but_not_display(self):
        config = {
            "defaults": {
                "pricingOverrides": {
                    "[pi] gpt-5": {
                        "inputCostPerToken": 0.001,
                        "outputCostPerToken": 0.002,
                    }
                }
            }
        }
        with Fixture() as fixture:
            fixture.write_records(
                "pi/sessions/project-a/agent_s.jsonl",
                [
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        1000,
                        output_tokens=200,
                        cost=1.25,
                        entry_id="entry-1",
                    )
                ],
            )
            env = self.pi_env(fixture)
            for mode, expected in (
                ("auto", 1.4),
                ("display", 1.25),
                ("calculate", 1.4),
            ):
                with self.subTest(mode=mode):
                    report, stderr = run_json(
                        fixture,
                        ["pi", "daily", "--json", "--mode", mode],
                        env=env,
                        config=config,
                    )
                    self.assertEqual(stderr, "")
                    breakdown = report["daily"][0]["modelBreakdowns"][0]
                    self.assert_money(breakdown["cost"], expected, mode)
                    self.assert_money(report["totals"]["totalCost"], expected, mode)
                    self.assertNotIn("storedCost", breakdown)

    def test_pi_command_mode_config_is_overridden_by_cli_mode(self):
        config = {
            "defaults": {"mode": "display"},
            "pi": {"commands": {"daily": {"mode": "calculate"}}},
        }
        with Fixture() as fixture:
            fixture.write_records(
                "pi/sessions/project-a/agent_s.jsonl",
                [
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        1000,
                        output_tokens=200,
                        cost=1.25,
                        entry_id="entry-1",
                    )
                ],
            )
            env = self.pi_env(fixture)
            configured, stderr = run_json(
                fixture,
                ["pi", "daily", "--json"],
                env=env,
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assert_money(configured["totals"]["totalCost"], 0.00325, "configured")

            displayed, stderr = run_json(
                fixture,
                ["pi", "daily", "--json", "--mode", "display"],
                env=env,
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assert_money(displayed["totals"]["totalCost"], 1.25, "cli display")

            automatic, stderr = run_json(
                fixture,
                ["pi", "daily", "--json", "--mode", "auto"],
                env=env,
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assert_money(automatic["totals"]["totalCost"], 1.25, "cli auto")

    def test_unified_modes_include_pi_and_named_stores(self):
        with Fixture() as fixture:
            fixture.write_records(
                "pi/sessions/project-pi/agent_pi-session.jsonl",
                [
                    session_record("pi-session", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        1000,
                        output_tokens=200,
                        cost=1.0,
                        entry_id="pi-entry",
                    ),
                ],
            )
            fixture.write_records(
                "omp/sessions/proj-omp/agent_omp-session.jsonl",
                [
                    session_record("omp-session", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T11:00:00Z",
                        1000,
                        output_tokens=200,
                        cost=2.0,
                        entry_id="omp-entry",
                    ),
                ],
            )
            fixture.write_records(
                "fork/sessions/proj-fork/agent_fork-session.jsonl",
                [
                    session_record("fork-session", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T12:00:00Z",
                        1000,
                        output_tokens=200,
                        entry_id="fork-entry",
                    ),
                ],
            )
            config = {
                "pi": {
                    "stores": [
                        {"name": "omp", "path": str(fixture.path("omp/sessions"))},
                        {"name": "fork", "path": str(fixture.path("fork/sessions"))},
                    ]
                }
            }
            env = self.pi_env(fixture)
            expectations = {
                "auto": (
                    {"pi": 1.0, "omp": 2.0, "fork": 0.00325},
                    3.00325,
                    {"pi", "omp"},
                ),
                "display": (
                    {"pi": 1.0, "omp": 2.0, "fork": 0.0},
                    3.0,
                    set(),
                ),
                "calculate": (
                    {"pi": 0.00325, "omp": 0.00325, "fork": 0.00325},
                    0.00975,
                    set(),
                ),
            }
            for mode, (agent_costs, expected_total, stored_agents) in expectations.items():
                with self.subTest(mode=mode):
                    report, stderr = run_json(
                        fixture,
                        [
                            "daily",
                            "--json",
                            "--by-agent",
                            "--since",
                            "20260102",
                            "--until",
                            "20260102",
                            "--mode",
                            mode,
                        ],
                        env=env,
                        config=config,
                    )
                    self.assertEqual(stderr, "")
                    self.assertEqual([row["period"] for row in report["daily"]], ["2026-01-02"])
                    day = report["daily"][0]
                    self.assertEqual(day["metadata"]["agents"], ["fork", "omp", "pi"])
                    agents = {row["agent"]: row for row in day["agents"]}
                    self.assertEqual(set(agents), {"pi", "omp", "fork"})
                    for name, expected in agent_costs.items():
                        with self.subTest(mode=mode, agent=name):
                            row = agents[name]
                            self.assertEqual(row["modelsUsed"], [f"[{name}] gpt-5"])
                            breakdown = row["modelBreakdowns"][0]
                            self.assertEqual(breakdown["modelName"], f"[{name}] gpt-5")
                            self.assert_money(breakdown["cost"], expected, f"{mode}:{name}")
                            self.assert_money(row["totalCost"], expected, f"{mode}:{name}")
                            if name in stored_agents:
                                self.assert_money(
                                    breakdown["storedCost"], expected, f"{mode}:{name}"
                                )
                            else:
                                self.assertNotIn("storedCost", breakdown)
                    self.assert_money(report["totals"]["totalCost"], expected_total, mode)


class PiCustomStoreContracts(PiContractTestCase):
    def write_store_fixture(self, fixture):
        fixture.write_records(
            "pi/sessions/project-a/agent_pi-session.jsonl",
            [
                session_record("pi-session", "2026-01-01T00:00:00Z"),
                assistant_record(
                    "2026-01-02T10:00:00Z",
                    100,
                    cost=1.0,
                    entry_id="p1",
                ),
            ],
        )
        fixture.write_records(
            "omp/sessions/proj-o/agent_omp-session.jsonl",
            [
                session_record("omp-session", "2026-01-01T00:00:00Z"),
                assistant_record(
                    "2026-01-02T11:00:00Z",
                    200,
                    cost=2.0,
                    entry_id="o1",
                ),
            ],
        )
        fixture.write_records(
            "fork/sessions/proj-f/agent_fork-session.jsonl",
            [
                session_record("fork-session", "2026-01-01T00:00:00Z"),
                assistant_record(
                    "2026-01-02T12:00:00Z",
                    300,
                    entry_id="f1",
                ),
            ],
        )

    def test_focused_pi_reports_ignore_named_stores_and_store_collisions(self):
        with Fixture() as fixture:
            self.write_store_fixture(fixture)
            env = self.pi_env(fixture)
            config = {
                "pi": {
                    "stores": [
                        {"name": "omp", "path": str(fixture.path("omp/sessions"))},
                        {"name": "fork", "path": str(fixture.path("fork/sessions"))},
                    ]
                }
            }
            with self.subTest(report="daily"):
                daily, stderr = run_json(
                    fixture,
                    ["pi", "daily", "--json"],
                    env=env,
                    config=config,
                )
                self.assertEqual(stderr, "")
                self.assertEqual(len(daily["daily"]), 1)
                self.assertEqual(daily["daily"][0]["inputTokens"], 100)
                self.assertEqual(daily["daily"][0]["modelsUsed"], ["[pi] gpt-5"])
                self.assert_money(daily["totals"]["totalCost"], 1.0)

            with self.subTest(report="session"):
                sessions, stderr = run_json(
                    fixture,
                    ["pi", "session", "--json"],
                    env=env,
                    config=config,
                )
                self.assertEqual(stderr, "")
                self.assertEqual(
                    [(row["sessionId"], row["inputTokens"]) for row in sessions["sessions"]],
                    [("pi-session", 100)],
                )

            colliding = {
                "pi": {
                    "stores": [
                        {
                            "name": "omp",
                            "path": str(fixture.path("pi/sessions/project-a")),
                        }
                    ]
                }
            }
            with self.subTest(report="colliding config"):
                focused, stderr = run_json(
                    fixture,
                    ["pi", "daily", "--json"],
                    env=env,
                    config=colliding,
                )
                self.assertEqual(stderr, "")
                self.assertEqual(focused["totals"]["inputTokens"], 100)
                self.assertEqual(focused["daily"][0]["modelsUsed"], ["[pi] gpt-5"])
    def test_unified_reports_expose_named_stores_as_separate_agents(self):
        with Fixture() as fixture:
            self.write_store_fixture(fixture)
            env = self.pi_env(fixture)
            config = {
                "pi": {
                    "stores": [
                        {"name": "omp", "path": str(fixture.path("omp/sessions"))},
                        {"name": "fork", "path": str(fixture.path("fork/sessions"))},
                    ]
                }
            }
            args = ["--json", "--since", "20260102", "--until", "20260102"]
            report, stderr = run_json(
                fixture,
                ["daily", *args],
                env=env,
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assertEqual(report["daily"][0]["metadata"]["agents"], ["fork", "omp", "pi"])
            self.assertEqual(report["daily"][0]["modelsUsed"], ["[fork] gpt-5", "[omp] gpt-5", "[pi] gpt-5"])
            breakdowns = {
                item["modelName"]: item
                for item in report["daily"][0]["modelBreakdowns"]
            }
            self.assertEqual(
                set(breakdowns),
                {"[fork] gpt-5", "[omp] gpt-5", "[pi] gpt-5"},
            )
            self.assert_money(breakdowns["[omp] gpt-5"]["cost"], 2.0)
            self.assert_money(breakdowns["[pi] gpt-5"]["cost"], 1.0)
            self.assert_money(breakdowns["[fork] gpt-5"]["cost"], 0.000475)
            self.assert_money(report["totals"]["totalCost"], 3.000475)
            self.assertEqual(report["totals"]["inputTokens"], 600)

            sessions, stderr = run_json(
                fixture,
                ["session", *args],
                env=env,
                config=config,
            )
            self.assertEqual(stderr, "")
            rows = {
                (row["agent"], row["period"]): row
                for row in sessions["session"]
            }
            self.assertEqual(
                set(rows),
                {
                    ("omp", "omp-session"),
                    ("pi", "pi-session"),
                    ("fork", "fork-session"),
                },
            )
            expected = {
                ("omp", "omp-session"): (200, "proj-o", "[omp] gpt-5", 2.0),
                ("pi", "pi-session"): (100, "project-a", "[pi] gpt-5", 1.0),
                ("fork", "fork-session"): (300, "proj-f", "[fork] gpt-5", 0.000475),
            }
            for key, (input_tokens, project, model, cost) in expected.items():
                with self.subTest(key=key):
                    row = rows[key]
                    self.assertEqual(row["inputTokens"], input_tokens)
                    self.assertEqual(row["metadata"]["projectPath"], project)
                    self.assertEqual(row["modelsUsed"], [model])
                    self.assertEqual(row["modelBreakdowns"][0]["modelName"], model)
                    self.assert_money(row["totalCost"], cost)

    def test_named_store_paths_expand_home_dedupe_and_skip_artefacts(self):
        with Fixture() as fixture:
            root_parent = fixture.write_records(
                "home/.omp/agent/sessions/proj-home/agent_root.jsonl",
                [
                    session_record("root", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        cost=0.1,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T11:00:00Z",
                        200,
                        cost=0.2,
                        entry_id="b",
                        parent_id="a",
                    ),
                ],
            )
            fixture.write_records(
                "home/.omp/agent/sessions/proj-home/root/subagent-artifacts/run1_agent_0_transcript.jsonl",
                [assistant_record("2026-01-02T10:00:00Z", 999, cost=9.0)],
            )
            fixture.write_records(
                "home/.omp/agent/sessions/proj-home/root/run-abc/run-0/session.jsonl",
                [assistant_record("2026-01-03T00:00:00Z", 40, cost=0.04)],
            )
            fixture.write_records(
                "named/more/proj-more/agent_child.jsonl",
                [
                    session_record(
                        "child",
                        "2026-01-03T00:00:00Z",
                        parent=root_parent,
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        cost=0.1,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T11:00:00Z",
                        200,
                        cost=0.2,
                        entry_id="b",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2026-01-03T01:00:00Z",
                        300,
                        cost=0.3,
                        entry_id="c",
                        parent_id="b",
                    ),
                ],
            )
            config = {
                "pi": {
                    "stores": [
                        {
                            "name": "omp",
                            "path": (
                                f" ~/.omp/agent/sessions , {fixture.path('missing')} ,"
                                f" {fixture.path('named/more')} , ~/.omp/agent/sessions "
                            ),
                        }
                    ]
                }
            }
            env = self.pi_env(fixture)
            report, stderr = run_json(
                fixture,
                [
                    "daily",
                    "--json",
                    "--since",
                    "20260102",
                    "--until",
                    "20260103",
                ],
                env=env,
                config=config,
            )
            self.assertEqual(stderr, "")
            days = {row["period"]: row for row in report["daily"]}
            self.assertEqual(set(days), {"2026-01-02", "2026-01-03"})
            self.assertEqual(days["2026-01-02"]["inputTokens"], 300)
            self.assert_money(days["2026-01-02"]["totalCost"], 0.3)
            self.assertEqual(days["2026-01-03"]["inputTokens"], 340)
            self.assert_money(days["2026-01-03"]["totalCost"], 0.34)
            self.assert_money(report["totals"]["totalCost"], 0.64)
            self.assertEqual(report["totals"]["inputTokens"], 640)
            self.assertEqual(report["daily"][0]["metadata"]["agents"], ["omp"])
            self.assertEqual(report["daily"][0]["modelsUsed"], ["[omp] gpt-5"])

            sessions, stderr = run_json(
                fixture,
                [
                    "session",
                    "--json",
                    "--since",
                    "20260102",
                    "--until",
                    "20260103",
                ],
                env=env,
                config=config,
            )
            self.assertEqual(stderr, "")
            rows = {
                (row["agent"], row["period"]): row
                for row in sessions["session"]
            }
            self.assertEqual(
                set(rows),
                {("omp", "root"), ("omp", "child"), ("omp", "session")},
            )
            expected = {
                ("omp", "root"): (300, "proj-home", 0.3),
                ("omp", "child"): (300, "proj-more", 0.3),
                ("omp", "session"): (40, "proj-home", 0.04),
            }
            for key, (input_tokens, project, cost) in expected.items():
                with self.subTest(key=key):
                    row = rows[key]
                    self.assertEqual(row["inputTokens"], input_tokens)
                    self.assertEqual(row["metadata"]["projectPath"], project)
                    self.assert_money(row["totalCost"], cost)

    def test_named_store_table_detects_custom_agent(self):
        with Fixture() as fixture:
            self.write_store_fixture(fixture)
            config = {
                "pi": {
                    "stores": [
                        {"name": "omp", "path": str(fixture.path("omp/sessions"))}
                    ]
                }
            }
            result = run_command(
                fixture,
                ["daily", "--since", "20260102", "--until", "20260102"],
                env=self.pi_env(fixture),
                config=config,
                log_level="1",
            )
            self.assertEqual(result.returncode, 0, stderr_text(result))
            stdout = stdout_text(result)
            self.assertIn("Detected: omp, pi-agent", stdout)
            self.assertIn("- omp", stdout)
            self.assertIn("- pi-agent", stdout)
            self.assertEqual(stderr_text(result), "")

    def test_named_store_configuration_validation_and_path_collisions(self):
        with Fixture() as fixture:
            self.write_store_fixture(fixture)
            env = self.pi_env(fixture)
            base_store = {"name": "omp", "path": str(fixture.path("omp/sessions"))}
            cases = [
                (
                    "overlap default",
                    {"pi": {"stores": [{"name": "omp", "path": str(fixture.path("pi/sessions"))}]}},
                    ["daily", "--json"],
                    1,
                    'Error: CliError("Invalid ccusage config: pi.stores name \'omp\' paths overlap default pi store")\n',
                ),
                (
                    "nested default",
                    {
                        "pi": {
                            "stores": [
                                {
                                    "name": "omp",
                                    "path": str(fixture.path("pi/sessions/project-a")),
                                }
                            ]
                        }
                    },
                    ["daily", "--json"],
                    1,
                    'Error: CliError("Invalid ccusage config: pi.stores name \'omp\' paths overlap default pi store")\n',
                ),
                (
                    "overlap another store",
                    {
                        "pi": {
                            "stores": [
                                base_store,
                                {
                                    "name": "fork",
                                    "path": (
                                        f"{fixture.path('fork/sessions')},"
                                        f"{fixture.path('omp/sessions')}"
                                    ),
                                },
                            ]
                        }
                    },
                    ["daily", "--json"],
                    1,
                    'Error: CliError("Invalid ccusage config: pi.stores name \'fork\' paths overlap pi.stores name \'omp\'")\n',
                ),
                (
                    "reserved name",
                    {
                        "pi": {
                            "stores": [
                                {
                                    "name": "codex",
                                    "path": str(fixture.path("omp/sessions")),
                                }
                            ]
                        }
                    },
                    ["daily", "--json"],
                    2,
                    "Invalid ccusage config: [ROOT]/config.json: pi.stores name 'codex' collides with a built-in agent",
                ),
                (
                    "invalid pattern",
                    {
                        "pi": {
                            "stores": [
                                {
                                    "name": "Omp",
                                    "path": str(fixture.path("omp/sessions")),
                                }
                            ]
                        }
                    },
                    ["daily", "--json"],
                    2,
                    "Invalid ccusage config: [ROOT]/config.json: pi.stores[0].name must match ^[a-z][a-z0-9_-]{0,31}$",
                ),
                (
                    "duplicate name",
                    {
                        "pi": {
                            "stores": [
                                base_store,
                                {
                                    "name": "omp",
                                    "path": str(fixture.path("fork/sessions")),
                                },
                            ]
                        }
                    },
                    ["daily", "--json"],
                    2,
                    "Invalid ccusage config: [ROOT]/config.json: duplicate pi.stores name 'omp'",
                ),
                (
                    "blank path",
                    {"pi": {"stores": [{"name": "omp", "path": "  "}]}},
                    ["daily", "--json"],
                    2,
                    "Invalid ccusage config: [ROOT]/config.json: pi.stores[0] ('omp'): path must be a non-empty string",
                ),
            ]
            for label, config, args, expected_code, expected_stderr in cases:
                with self.subTest(label=label):
                    result = run_command(
                        fixture,
                        args,
                        env=env,
                        config=config,
                    )
                    self.assertEqual(result.returncode, expected_code, label)
                    self.assertEqual(stdout_text(result), "", label)
                    stderr = normalised(stderr_text(result), fixture)
                    if expected_code == 2:
                        expected_stderr += HELP_HINT
                    self.assertEqual(stderr, expected_stderr, label)

    def test_named_store_pricing_overrides_use_store_label(self):
        with Fixture() as fixture:
            fixture.write_records(
                "pi/sessions/project-pi/agent_pi.jsonl",
                [assistant_record("2026-01-02T10:00:00Z", 1000, output_tokens=200)],
            )
            fixture.write_records(
                "omp/sessions/proj-omp/agent_omp.jsonl",
                [assistant_record("2026-01-02T11:00:00Z", 1000, output_tokens=200)],
            )
            config = {
                "defaults": {
                    "pricingOverrides": {
                        "[omp] gpt-5": {
                            "inputCostPerToken": 0.001,
                            "outputCostPerToken": 0.002,
                        }
                    }
                },
                "pi": {
                    "stores": [
                        {"name": "omp", "path": str(fixture.path("omp/sessions"))}
                    ]
                },
            }
            report, stderr = run_json(
                fixture,
                [
                    "daily",
                    "--json",
                    "--by-agent",
                    "--since",
                    "20260102",
                    "--until",
                    "20260102",
                    "--mode",
                    "calculate",
                ],
                env=self.pi_env(fixture),
                config=config,
            )
            self.assertEqual(stderr, "")
            agents = {
                row["agent"]: row
                for row in report["daily"][0]["agents"]
            }
            self.assert_money(agents["omp"]["totalCost"], 1.4, "omp")
            self.assert_money(agents["pi"]["totalCost"], 0.00325, "pi")
            self.assert_money(report["totals"]["totalCost"], 1.40325)

    def test_default_env_cli_and_config_pi_paths(self):
        def write_store(fixture, relative, marker, input_tokens, cost):
            fixture.write_records(
                relative,
                [
                    session_record("s", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        input_tokens,
                        cost=cost,
                        entry_id=marker,
                    ),
                ],
            )
        with Fixture() as fixture:
            write_store(
                fixture,
                "home/.pi/agent/sessions/project-a/agent_home.jsonl",
                "home",
                100,
                1.0,
            )
            write_store(
                fixture,
                "pi/sessions/project-e/agent_env.jsonl",
                "env",
                120,
                1.2,
            )
            report, stderr = run_json(
                fixture,
                ["pi", "daily", "--json"],
                env={"PI_AGENT_DIR": None},
            )
            self.assertEqual(stderr, "")
            self.assertEqual(report["totals"]["inputTokens"], 100)
            self.assert_money(report["totals"]["totalCost"], 1.0)

            report, stderr = run_json(
                fixture,
                ["pi", "daily", "--json"],
                env={
                    "PI_AGENT_DIR": (
                        f" {fixture.path('pi/sessions')} , {fixture.path('missing')} , "
                    )
                },
            )
            self.assertEqual(stderr, "")
            self.assertEqual(report["totals"]["inputTokens"], 120)
            self.assert_money(report["totals"]["totalCost"], 1.2)

            report, stderr = run_json(
                fixture,
                ["pi", "daily", "--json"],
                env={"PI_AGENT_DIR": "  ,  "},
            )
            self.assertEqual(stderr, "")
            self.assertEqual(report["totals"]["inputTokens"], 100)
            self.assert_money(report["totals"]["totalCost"], 1.0)

            report, stderr = run_json(
                fixture,
                ["pi", "daily", "--json"],
                env={"PI_AGENT_DIR": str(fixture.path("missing"))},
            )
            self.assertEqual(stderr, "")
            self.assertEqual(report["daily"], [])
            self.assertEqual(report["totals"]["inputTokens"], 0)
            self.assert_money(report["totals"]["totalCost"], 0.0)

        with Fixture() as fixture:
            write_store(
                fixture,
                "manual/project-m/agent_manual.jsonl",
                "manual",
                200,
                2.0,
            )
            write_store(
                fixture,
                "agent/sessions/project-a/agent_agent.jsonl",
                "agent",
                300,
                3.0,
            )
            report, stderr = run_json(
                fixture,
                [
                    "pi",
                    "daily",
                    "--json",
                    "--pi-path",
                    str(fixture.path("manual")),
                    "--pi-agent-dir",
                    str(fixture.path("agent")),
                ],
            )
            self.assertEqual(stderr, "")
            self.assertEqual(report["totals"]["inputTokens"], 500)
            self.assert_money(report["totals"]["totalCost"], 5.0)

            deduped, stderr = run_json(
                fixture,
                [
                    "pi",
                    "daily",
                    "--json",
                    "--pi-path",
                    str(fixture.path("agent/sessions")),
                    "--pi-agent-dir",
                    str(fixture.path("agent")),
                ],
            )
            self.assertEqual(stderr, "")
            self.assertEqual(deduped["totals"]["inputTokens"], 300)
            self.assert_money(deduped["totals"]["totalCost"], 3.0)

        with Fixture() as fixture:
            write_store(
                fixture,
                "home/.pi/agent/sessions/project-a/agent_home.jsonl",
                "home",
                300,
                3.0,
            )
            write_store(
                fixture,
                "store-a/proj-a/agent_a.jsonl",
                "store-a",
                100,
                1.0,
            )
            write_store(
                fixture,
                "store-b/proj-b/agent_b.jsonl",
                "store-b",
                200,
                2.0,
            )
            write_store(
                fixture,
                "home/.agent/sessions/proj-c/agent_c.jsonl",
                "agent-dir",
                400,
                4.0,
            )
            env = {"PI_AGENT_DIR": None}
            config = {
                "pi": {
                    "defaults": {"piPath": str(fixture.path("store-a"))},
                    "commands": {
                        "daily": {"piPath": str(fixture.path("store-b"))}
                    },
                }
            }
            report, stderr = run_json(
                fixture,
                ["pi", "daily", "--json"],
                env=env,
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assertEqual(report["totals"]["inputTokens"], 200)
            self.assert_money(report["totals"]["totalCost"], 2.0)

            selected, stderr = run_json(
                fixture,
                [
                    "pi",
                    "daily",
                    "--json",
                    "--pi-path",
                    str(fixture.path("store-a")),
                ],
                env=env,
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assertEqual(selected["totals"]["inputTokens"], 100)
            self.assert_money(selected["totals"]["totalCost"], 1.0)

            agent_dir, stderr = run_json(
                fixture,
                ["pi", "daily", "--json"],
                env={"PI_AGENT_DIR": str(fixture.path("missing"))},
                config={"pi": {"defaults": {"piAgentDir": "~/.agent"}}},
            )
            self.assertEqual(stderr, "")
            self.assertEqual(agent_dir["totals"]["inputTokens"], 400)
            self.assert_money(agent_dir["totals"]["totalCost"], 4.0)


class PiReplayContracts(PiContractTestCase):
    def test_broken_link_blocks_replay_even_when_message_cannot_be_read(self):
        marker = '{"type":"message","id":"u","parentId":"missing","message":"x"}'
        for row, expected in [(marker, 220), (marker[:-1], 110)]:
            with self.subTest(row=row), Fixture() as fixture:
                copied = assistant_record("2026-01-02T10:00:00Z", 100, entry_id="a")
                parent = fixture.write_records(
                    "pi/sessions/p/root.jsonl",
                    [session_record("root", "2026-01-01T00:00:00Z"), copied],
                )
                fixture.write_records(
                    "pi/sessions/p/child.jsonl",
                    [
                        session_record("child", "2026-01-03T00:00:00Z", parent=parent),
                        copied,
                        row,
                    ],
                )
                report, _ = run_json(fixture, ["pi", "daily", "--json"])
                self.assertEqual(report["totals"]["totalTokens"], expected)

    def test_forked_session_suppresses_only_matching_parent_prefix(self):
        with Fixture() as fixture:
            parent = fixture.path("pi/sessions/project-a/agent_root.jsonl")
            fixture.write_records(
                "pi/sessions/project-a/agent_root.jsonl",
                [
                    session_record("root", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        cost=0.1,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-03T00:00:00Z",
                        200,
                        cost=0.2,
                        entry_id="b",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2026-01-04T00:00:00Z",
                        50,
                        cost=0.3,
                        entry_id="c",
                        parent_id="b",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/agent_child.jsonl",
                [
                    session_record(
                        "child",
                        "2026-01-03T00:00:00Z",
                        parent=parent,
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        cost=0.1,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-03T00:00:00Z",
                        200,
                        cost=0.2,
                        entry_id="b",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2026-01-04T00:00:00Z",
                        50,
                        cost=0.3,
                        entry_id="c",
                        parent_id="b",
                    ),
                    assistant_record(
                        "2026-01-03T01:00:00Z",
                        70,
                        cost=0.4,
                        entry_id="d",
                        parent_id="c",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/agent_child_b.jsonl",
                [
                    session_record(
                        "child-b",
                        "2026-01-03T00:00:00Z",
                        parent=parent,
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        cost=0.9,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-03T00:00:00Z",
                        200,
                        cost=0.2,
                        entry_id="b",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2026-01-04T00:00:00Z",
                        50,
                        cost=0.3,
                        entry_id="c",
                        parent_id="b",
                    ),
                    assistant_record(
                        "2026-01-03T01:00:00Z",
                        70,
                        cost=0.4,
                        entry_id="d",
                        parent_id="c",
                    ),
                ],
            )
            env = self.pi_env(fixture)
            for mode in ("display", "auto", "calculate"):
                with self.subTest(mode=mode):
                    report, stderr = run_json(
                        fixture,
                        ["pi", "session", "--json", "--mode", mode],
                        env=env,
                    )
                    self.assertEqual(stderr, "")
                    rows = self.session_entries_by_input(report)
                    self.assertEqual(
                        set(rows),
                        {"root", "child", "child_b"},
                    )
                    self.assertEqual(rows["root"][:2], (350, 30), mode)
                    self.assertEqual(rows["child"][:2], (120, 20), mode)
                    if mode == "calculate":
                        self.assertEqual(rows["child_b"][:2], (120, 20), mode)
                    else:
                        self.assertEqual(rows["child_b"][:2], (420, 40), mode)
                        self.assert_money(rows["root"][2], 0.6, mode)
                        self.assert_money(rows["child"][2], 0.7, mode)
                        self.assert_money(rows["child_b"][2], 1.8, mode)

    def test_replayed_branches_keep_child_only_entries(self):
        def build_branch_fixture(fixture):
            parent = fixture.path("pi/sessions/project-a/agent_root.jsonl")
            fixture.write_records(
                "pi/sessions/project-a/agent_root.jsonl",
                [
                    session_record("root", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T11:00:00Z",
                        200,
                        entry_id="x",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T12:00:00Z",
                        300,
                        entry_id="y",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T13:00:00Z",
                        400,
                        entry_id="z",
                        parent_id="y",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/agent_child.jsonl",
                [
                    session_record(
                        "child",
                        "2026-01-03T00:00:00Z",
                        parent=parent,
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T12:00:00Z",
                        300,
                        entry_id="y",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T13:00:00Z",
                        400,
                        entry_id="z",
                        parent_id="y",
                    ),
                    assistant_record(
                        "2026-01-03T01:00:00Z",
                        500,
                        entry_id="child-only",
                        parent_id="z",
                    ),
                ],
            )

        with self.subTest(case="active branch after abandoned sibling"), Fixture() as fixture:
            build_branch_fixture(fixture)
            report, stderr = run_json(
                fixture,
                ["pi", "session", "--json", "--mode", "display"],
                env=self.pi_env(fixture),
            )
            self.assertEqual(stderr, "")
            rows = self.session_entries_by_input(report)
            self.assertEqual(rows["root"][:2], (1000, 40))
            self.assertEqual(rows["child"][:2], (500, 10))

        def build_disconnected_fixture(fixture):
            parent = fixture.path("pi/sessions/project-a/agent_root.jsonl")
            fixture.write_records(
                "pi/sessions/project-a/agent_root.jsonl",
                [
                    session_record("root", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T09:00:00Z",
                        50,
                        entry_id="unrelated-root",
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        entry_id="active-root",
                    ),
                    assistant_record(
                        "2026-01-02T11:00:00Z",
                        200,
                        entry_id="active-leaf",
                        parent_id="active-root",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/agent_child.jsonl",
                [
                    session_record(
                        "child",
                        "2026-01-03T00:00:00Z",
                        parent=parent,
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        entry_id="active-root",
                    ),
                    assistant_record(
                        "2026-01-02T11:00:00Z",
                        200,
                        entry_id="active-leaf",
                        parent_id="active-root",
                    ),
                    assistant_record(
                        "2026-01-03T01:00:00Z",
                        300,
                        entry_id="child-only",
                        parent_id="active-leaf",
                    ),
                ],
            )

        with self.subTest(case="disconnected parent roots"), Fixture() as fixture:
            build_disconnected_fixture(fixture)
            report, stderr = run_json(
                fixture,
                ["pi", "session", "--json", "--mode", "display"],
                env=self.pi_env(fixture),
            )
            self.assertEqual(stderr, "")
            rows = self.session_entries_by_input(report)
            self.assertEqual(rows["root"][:2], (350, 30))
            self.assertEqual(rows["child"][:2], (300, 10))

    def test_tan_clones_suppress_inherited_zero_cost_prefix_only_when_marked(self):
        with Fixture() as fixture:
            def title():
                return {
                    "type": "title",
                    "v": 1,
                    "title": "repro",
                    "updatedAt": "2026-01-01T10:00:00.000Z",
                }

            def boundary(entry_id, parent_id, timestamp):
                return {
                    "type": "custom",
                    "customType": "tan-fork-boundary",
                    "id": entry_id,
                    "parentId": parent_id,
                    "timestamp": timestamp,
                }

            fixture.write_records(
                "pi/sessions/store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
                [
                    title(),
                    omp_session_record("parent", "2026-01-01T10:00:00.000Z"),
                    user_record("u1", None, "2026-01-01T10:00:01.000Z"),
                    assistant_record(
                        "2026-01-01T10:00:05.000Z",
                        1000,
                        cost=0.5,
                        entry_id="a1",
                        parent_id="u1",
                    ),
                ],
            )

            def clone(session_id, inherited, timestamp, input_tokens):
                return [
                    title(),
                    omp_session_record(
                        session_id,
                        "2026-01-01T11:00:00.000Z",
                        parent="parent",
                        inherited_through=inherited,
                    ),
                    user_record("u1", None, "2026-01-01T10:00:01.000Z"),
                    assistant_record(
                        "2026-01-01T10:00:05.000Z",
                        1000,
                        cost=0.0,
                        entry_id="a1",
                        parent_id="u1",
                    ),
                    boundary("t1", "a1", "2026-01-01T11:00:00.000Z"),
                    user_record("u2", "t1", timestamp),
                    assistant_record(
                        timestamp,
                        input_tokens,
                        cost=0.25,
                        entry_id="b1",
                        parent_id="u2",
                    ),
                ]

            fixture.write_records(
                "pi/sessions/store/--work--/2026-01-01T10-00-00-000Z_parent/marked.jsonl",
                clone("marked", "a1", "2026-01-01T11:00:05.000Z", 200),
            )
            fixture.write_records(
                "pi/sessions/store/--work--/2026-01-01T10-00-00-000Z_parent/legacy.jsonl",
                clone("legacy", None, "2026-01-01T12:00:05.000Z", 300),
            )
            fixture.write_records(
                "pi/sessions/store/--work--/2026-01-01T10-00-00-000Z_parent/dangling.jsonl",
                clone("dangling", "missing", "2026-01-01T13:00:05.000Z", 400),
            )
            env = {"PI_AGENT_DIR": str(fixture.path("pi/sessions/store"))}
            expected_by_mode = {
                "display": {
                    "parent": (1000, 0.5),
                    "marked": (200, 0.25),
                    "legacy": (300, 0.25),
                    "dangling": (1400, 0.25),
                },
                "auto": {
                    "parent": (1000, 0.5),
                    "marked": (200, 0.25),
                    "legacy": (300, 0.25),
                    "dangling": (1400, 0.25),
                },
                "calculate": {
                    "parent": (1000, 0.00135),
                    "marked": (200, 0.00035),
                    "legacy": (300, 0.000475),
                    "dangling": (400, 0.0006),
                },
            }
            for mode, expected in expected_by_mode.items():
                with self.subTest(mode=mode):
                    report, stderr = run_json(
                        fixture,
                        ["pi", "session", "--json", "--mode", mode],
                        env=env,
                    )
                    self.assertEqual(stderr, "")
                    rows = {
                        row["sessionId"]: (
                            row["inputTokens"],
                            row["totalCost"],
                        )
                        for row in report["sessions"]
                    }
                    self.assertEqual(set(rows), set(expected))
                    for session_id, (input_tokens, cost) in expected.items():
                        self.assertEqual(rows[session_id][0], input_tokens, f"{mode}:{session_id}")
                        self.assert_money(rows[session_id][1], cost, f"{mode}:{session_id}")

    def test_discarded_turn_replacement_suppresses_fork_copy(self):
        with Fixture() as fixture:
            title = {
                "type": "title",
                "v": 1,
                "title": "repro",
                "updatedAt": "2026-01-01T10:00:00.000Z",
            }
            first = assistant_record(
                "2026-01-01T10:00:05.000Z",
                1000,
                cost=0.2,
                entry_id="a1",
                parent_id="u1",
            )
            discarded = assistant_record(
                "2026-01-01T10:00:07.000Z",
                100,
                cost=0.1,
                entry_id="t1",
                parent_id="a1",
            )
            side = side_record(
                "model_usage",
                "m1",
                "u1",
                "2026-01-01T10:00:08.000Z",
                50,
                0.05,
            )
            replacement = {
                "type": "model_usage",
                "id": "r1",
                "parentId": "a1",
                "timestamp": "2026-01-01T10:00:07.000Z",
                "activeLeafId": "a1",
                "purpose": "discarded-turn",
                "api": "openai-responses",
                "provider": "openai",
                "model": "gpt-5",
                "usage": discarded["message"]["usage"],
                "stopReason": "stop",
            }
            marker = {
                "type": "branch_summary",
                "id": "r1-marker",
                "parentId": "a1",
                "timestamp": "2026-01-01T12:00:00.000Z",
                "fromId": "a1",
                "summary": "",
                "details": {
                    "kind": "discarded-entry-branch",
                    "discardedEntryId": "t1",
                },
            }
            fixture.write_records(
                "pi/sessions/store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
                [
                    title,
                    omp_session_record("parent", "2026-01-01T10:00:00.000Z"),
                    user_record("u1", None, "2026-01-01T10:00:01.000Z"),
                    first,
                    side,
                    replacement,
                    marker,
                ],
            )
            fixture.write_records(
                "pi/sessions/store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
                [
                    title,
                    omp_session_record(
                        "fork",
                        "2026-01-01T11:00:00.000Z",
                        parent="parent",
                    ),
                    user_record("u1", None, "2026-01-01T10:00:01.000Z"),
                    first,
                    discarded,
                    side,
                    assistant_record(
                        "2026-01-01T11:00:05.000Z",
                        300,
                        cost=0.3,
                        entry_id="b1",
                        parent_id="t1",
                    ),
                ],
            )
            env = {"PI_AGENT_DIR": str(fixture.path("pi/sessions/store"))}
            for mode in ("display", "auto", "calculate"):
                with self.subTest(mode=mode):
                    report, stderr = run_json(
                        fixture,
                        ["pi", "session", "--json", "--mode", mode],
                        env=env,
                    )
                    self.assertEqual(stderr, "")
                    rows = {
                        row["sessionId"]: (
                            row["inputTokens"],
                            row["totalCost"],
                        )
                        for row in report["sessions"]
                    }
                    self.assertEqual(set(rows), {"parent", "fork"})
                    self.assertEqual(rows["parent"][0], 1150)
                    self.assertEqual(rows["fork"][0], 300)
                    if mode != "calculate":
                        self.assert_money(rows["parent"][1], 0.35, mode)
                        self.assert_money(rows["fork"][1], 0.3, mode)

    def test_side_usage_carriers_survive_fork_replay(self):
        for carrier in (
            "model_usage",
            "usage",
            "toolResult",
            "compaction",
            "branch_summary",
        ):
            with self.subTest(carrier=carrier), Fixture() as fixture:
                title = {
                    "type": "title",
                    "v": 1,
                    "title": "repro",
                    "updatedAt": "2026-01-01T10:00:00.000Z",
                }
                parent_lines = [
                    title,
                    omp_session_record("parent", "2026-01-01T10:00:00.000Z"),
                    user_record("u1", None, "2026-01-01T10:00:01.000Z"),
                    assistant_record(
                        "2026-01-01T10:00:05.000Z",
                        1000,
                        cost=0.5,
                        entry_id="a1",
                        parent_id="u1",
                    ),
                    side_record(
                        carrier,
                        "m1",
                        "u1",
                        "2026-01-01T10:00:06.000Z",
                        50,
                        0.25,
                    ),
                ]
                fixture.write_records(
                    "pi/sessions/store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
                    parent_lines,
                )
                fixture.write_records(
                    "pi/sessions/store/--other--/2026-01-01T11-00-00-000Z_fork.jsonl",
                    [
                        title,
                        omp_session_record(
                            "fork",
                            "2026-01-01T11:00:00.000Z",
                            parent="parent",
                        ),
                        parent_lines[2],
                        parent_lines[3],
                        parent_lines[4],
                        user_record("u2", "a1", "2026-01-01T11:00:01.000Z"),
                        side_record(
                            carrier,
                            "m2",
                            "u2",
                            "2026-01-01T11:00:02.000Z",
                            60,
                            0.125,
                        ),
                        assistant_record(
                            "2026-01-01T11:00:05.000Z",
                            200,
                            cost=0.5,
                            entry_id="b1",
                            parent_id="u2",
                        ),
                    ],
                )
                env = {"PI_AGENT_DIR": str(fixture.path("pi/sessions/store"))}
                for mode in ("display", "auto", "calculate"):
                    with self.subTest(carrier=carrier, mode=mode):
                        report, stderr = run_json(
                            fixture,
                            ["pi", "session", "--json", "--mode", mode],
                            env=env,
                        )
                        self.assertEqual(stderr, "")
                        rows = {
                            row["sessionId"]: row
                            for row in report["sessions"]
                        }
                        self.assertEqual(set(rows), {"parent", "fork"})
                        self.assertEqual(rows["parent"]["inputTokens"], 1050)
                        self.assertEqual(rows["fork"]["inputTokens"], 260)
                        if carrier in ("model_usage", "usage"):
                            self.assertEqual(
                                set(rows["parent"]["modelsUsed"]),
                                {"[pi] gpt-5", "[pi] gpt-5-mini"},
                            )
                            self.assertEqual(
                                set(rows["fork"]["modelsUsed"]),
                                {"[pi] gpt-5", "[pi] gpt-5-mini"},
                            )
                        else:
                            self.assertEqual(rows["parent"]["modelsUsed"], ["[pi] gpt-5"])
                            self.assertEqual(rows["fork"]["modelsUsed"], ["[pi] gpt-5"])
                        if mode != "calculate":
                            self.assert_money(rows["parent"]["totalCost"], 0.75, mode)
                            self.assert_money(rows["fork"]["totalCost"], 0.625, mode)

    def test_nested_forks_and_stale_parent_header_keep_lineage(self):
        with self.subTest(case="nested forks"), Fixture() as fixture:
            root_file = fixture.path("pi/sessions/project-a/agent_root.jsonl")
            child_file = fixture.path("pi/sessions/project-a/agent_child.jsonl")
            fixture.write_records(
                "pi/sessions/project-a/agent_root.jsonl",
                [
                    session_record("root", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T11:00:00Z",
                        200,
                        entry_id="b",
                        parent_id="a",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/agent_child.jsonl",
                [
                    session_record(
                        "child",
                        "2026-01-03T00:00:00Z",
                        parent=root_file,
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T11:00:00Z",
                        200,
                        entry_id="b",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2026-01-03T01:00:00Z",
                        300,
                        entry_id="c",
                        parent_id="b",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/agent_grandchild.jsonl",
                [
                    session_record(
                        "grandchild",
                        "2026-01-04T00:00:00Z",
                        parent=child_file,
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-02T11:00:00Z",
                        200,
                        entry_id="b",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2026-01-03T01:00:00Z",
                        300,
                        entry_id="c",
                        parent_id="b",
                    ),
                    assistant_record(
                        "2026-01-04T01:00:00Z",
                        400,
                        entry_id="d",
                        parent_id="c",
                    ),
                ],
            )
            report, stderr = run_json(
                fixture,
                ["pi", "session", "--json", "--mode", "display"],
                env=self.pi_env(fixture),
            )
            self.assertEqual(stderr, "")
            rows = self.session_entries_by_input(report)
            self.assertEqual(rows["root"][:2], (300, 20))
            self.assertEqual(rows["child"][:2], (300, 10))
            self.assertEqual(rows["grandchild"][:2], (400, 10))

        with self.subTest(case="stale parent header"), Fixture() as fixture:
            root_file = fixture.path("pi/sessions/project-a/agent_root.jsonl")
            child_file = fixture.path("pi/sessions/project-a/agent_child.jsonl")
            fixture.write_records(
                "pi/sessions/project-a/agent_root.jsonl",
                [
                    session_record("root", "2099-01-01T00:00:00Z"),
                    assistant_record(
                        "2099-01-11T01:00:00Z",
                        100,
                        entry_id="a",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/agent_child.jsonl",
                [
                    session_record(
                        "child",
                        "2099-01-11T02:00:00Z",
                        parent=root_file,
                    ),
                    assistant_record(
                        "2099-01-11T01:00:00Z",
                        100,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2099-01-11T03:00:00Z",
                        300,
                        entry_id="b",
                        parent_id="a",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/agent_grandchild.jsonl",
                [
                    session_record(
                        "grandchild",
                        "2099-01-11T04:00:00Z",
                        parent=child_file,
                    ),
                    assistant_record(
                        "2099-01-11T01:00:00Z",
                        100,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2099-01-11T03:00:00Z",
                        300,
                        entry_id="b",
                        parent_id="a",
                    ),
                    assistant_record(
                        "2099-01-11T05:00:00Z",
                        400,
                        entry_id="c",
                        parent_id="b",
                    ),
                ],
            )
            old = datetime.datetime(2098, 12, 1, tzinfo=datetime.timezone.utc).timestamp()
            live = datetime.datetime(2099, 1, 11, 12, tzinfo=datetime.timezone.utc).timestamp()
            os.utime(root_file, (old, old))
            os.utime(child_file, (live, live))
            os.utime(
                fixture.path("pi/sessions/project-a/agent_grandchild.jsonl"),
                (live, live),
            )
            report, stderr = run_json(
                fixture,
                [
                    "pi",
                    "session",
                    "--json",
                    "--since",
                    "20990110",
                    "--until",
                    "20990111",
                    "--mode",
                    "display",
                ],
                env=self.pi_env(fixture),
                now="2099-12-31T00:00:00Z",
            )
            self.assertEqual(stderr, "")
            rows = self.session_entries_by_input(report)
            self.assertEqual(set(rows), {"child", "grandchild"})
            self.assertEqual(rows["child"][:2], (400, 20))
            self.assertEqual(rows["grandchild"][:2], (400, 10))

    def test_relative_parent_paths_resolve_against_the_child_directory(self):
        with Fixture() as fixture:
            fixture.write_records(
                "pi/sessions/project-a/agent_root.jsonl",
                [
                    session_record("root", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        cost=0.1,
                        entry_id="a",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/agent_child_one.jsonl",
                [
                    session_record(
                        "child-one",
                        "2026-01-03T00:00:00Z",
                        parent="agent_root.jsonl",
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        cost=0.1,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-03T01:00:00Z",
                        50,
                        cost=0.05,
                        entry_id="own",
                        parent_id="a",
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-b/agent_child_two.jsonl",
                [
                    session_record(
                        "child-two",
                        "2026-01-03T00:00:00Z",
                        parent="../project-a/agent_root.jsonl",
                    ),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        cost=0.1,
                        entry_id="a",
                    ),
                    assistant_record(
                        "2026-01-03T01:00:00Z",
                        70,
                        cost=0.07,
                        entry_id="own",
                        parent_id="a",
                    ),
                ],
            )
            report, stderr = run_json(
                fixture,
                ["pi", "session", "--json", "--mode", "display"],
                env=self.pi_env(fixture),
            )
            self.assertEqual(stderr, "")
            rows = self.session_entries_by_input(report)
            self.assertEqual(set(rows), {"root", "child_one", "child_two"})
            self.assertEqual(rows["root"][:2], (100, 10))
            self.assertEqual(rows["child_one"][:2], (50, 10))
            self.assertEqual(rows["child_two"][:2], (70, 10))

    def test_invalid_entry_links_keep_copied_usage_while_valid_links_suppress_it(self):
        with Fixture() as fixture:
            parent = fixture.path("pi/sessions/project/agent_parent.jsonl")
            usage = assistant_record(
                "2026-01-02T10:00:00Z",
                12,
                entry_id="root",
            )
            fixture.write_records(
                "pi/sessions/project/agent_parent.jsonl",
                [
                    session_record("parent", "2026-01-02T09:00:00Z"),
                    usage,
                ],
            )
            for child, next_parent in (
                ("valid", "root"),
                ("cycle", "a"),
                ("broken", "missing"),
            ):
                fixture.write_records(
                    f"pi/sessions/project/agent_{child}.jsonl",
                    [
                        session_record(
                            child,
                            "2026-01-02T11:00:00Z",
                            parent=parent,
                        ),
                        usage,
                        user_record("a", "b", "2026-01-02T11:01:00Z"),
                        user_record("b", next_parent, "2026-01-02T11:02:00Z"),
                    ],
                )
            report, stderr = run_json(
                fixture,
                ["pi", "session", "--json", "--mode", "display"],
                env=self.pi_env(fixture),
            )
            self.assertEqual(stderr, "")
            rows = self.session_entries_by_input(report)
            self.assertEqual(set(rows), {"parent", "cycle", "broken"})
            for session_id in ("parent", "cycle", "broken"):
                self.assertEqual(rows[session_id][:2], (12, 10), session_id)

    def test_migrated_journal_copies_deduplicate_with_and_without_entry_ids(self):
        with Fixture() as fixture:
            timestamp = "2026-01-02T10:00:00.000Z"

            def unnamed():
                return assistant_record(timestamp, 50, output_tokens=5, cache_read=0, cache_write=0, total_tokens=55)

            def identified(entry_id, parent_id=None):
                return assistant_record(
                    timestamp,
                    50,
                    output_tokens=5,
                    cache_read=0,
                    cache_write=0,
                    total_tokens=55,
                    entry_id=entry_id,
                    parent_id=parent_id,
                )

            fixture.write_records(
                "pi/sessions/project-a/2026-01-02T09-00-00-000Z_shared.jsonl",
                [
                    session_record("shared", "2026-01-02T09:00:00.000Z"),
                    unnamed(),
                    assistant_record(
                        "2026-01-02T11:00:00.000Z",
                        70,
                        output_tokens=5,
                        cache_read=0,
                        cache_write=0,
                        total_tokens=75,
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-a/2026-01-02T12-00-00-000Z_shared.jsonl",
                [
                    session_record("shared", "2026-01-02T09:00:00.000Z"),
                    identified("e1"),
                    assistant_record(
                        "2026-01-02T11:00:00.000Z",
                        70,
                        output_tokens=5,
                        cache_read=0,
                        cache_write=0,
                        total_tokens=75,
                    ),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-b/2026-01-02T09-00-00-000Z_split.jsonl",
                [
                    session_record("split", "2026-01-02T09:00:00.000Z"),
                    unnamed(),
                ],
            )
            fixture.write_records(
                "pi/sessions/project-b/2026-01-02T12-00-00-000Z_split.jsonl",
                [
                    session_record("split", "2026-01-02T09:00:00.000Z"),
                    identified("s1"),
                    identified("s2", "s1"),
                ],
            )
            report, stderr = run_json(
                fixture,
                ["pi", "session", "--json", "--mode", "display"],
                env=self.pi_env(fixture),
            )
            self.assertEqual(stderr, "")
            rows = self.session_entries_by_input(report)
            self.assertEqual(set(rows), {"shared", "split"})
            self.assertEqual(rows["shared"][:2], (120, 10))
            self.assertEqual(rows["split"][:2], (100, 10))


class PiDiagnosticsContracts(PiContractTestCase):
    def test_malformed_json_and_schema_diagnostics_follow_log_levels(self):
        with Fixture() as fixture:
            good = json_line(
                assistant_record(
                    "2026-01-02T10:00:00Z",
                    100,
                    entry_id="ok",
                )
            )
            bad_usage_record = assistant_record(
                "2026-01-02T11:00:00Z",
                1000,
                cost=0,
                entry_id="bad",
            )
            bad_usage_record["message"]["usage"] = "SECRET_CANARY"
            bad_usage = json_line(bad_usage_record)
            bad_syntax = '{"type":"message","message":{"role":"assistant","usage":{"input":1}'
            bad_data = (
                '{"type":"message","timestamp":"2026-01-02T11:00:00Z",'
                '"message":{"role":"assistant","usage":{"input":1},"model":"gpt-5"},'
                '"message":{"role":"assistant","model":"gpt-5","usage":{"input":2}}}'
            )
            bad_undecoded = (
                '{"type":"message","timestamp":"2026-01-02T11:00:00Z",'
                '"message":{"role":"assistant"},"message":"x"}'
            )
            overflow = json_line(
                assistant_record(
                    "2026-01-02T11:00:00Z",
                    18446744073709551615,
                    output_tokens=1,
                    entry_id="overflow",
                )
            )
            fixture.write_file(
                "pi/sessions/project-a/agent_s.jsonl",
                "\n".join(
                    [
                        json_line(
                            session_record("s", "2026-01-01T00:00:00Z")
                        ),
                        good,
                        bad_syntax,
                        "not json",
                        bad_data,
                        bad_undecoded,
                        overflow,
                        bad_usage,
                    ]
                )
                + "\n",
            )
            env = self.pi_env(fixture)
            args = ["pi", "daily", "--json"]

            with self.subTest(log="quiet"):
                quiet, quiet_stderr = run_json(fixture, args, env=env, log_level="0")
                self.assertEqual(quiet_stderr, "")
                self.assertEqual(quiet["totals"]["inputTokens"], 100)
                self.assertEqual(quiet["totals"]["outputTokens"], 10)

            with self.subTest(log="warned"):
                warned, warned_stderr = run_json(fixture, args, env=env, log_level="1")
                self.assertEqual(
                    warned_stderr,
                    "WARN  pi: skipped 4 records in 1 input (invalid data)\n",
                )
                self.assertEqual(warned["totals"]["inputTokens"], 100)
                self.assertNotIn("SECRET_CANARY", warned_stderr)

            with self.subTest(log="debug"):
                debugged, debug_stderr = run_json(
                    fixture,
                    args,
                    env=env,
                    log_level="0",
                    debug=True,
                )
                path = "[ROOT]/pi/sessions/project-a/agent_s.jsonl"
                expected_debug = "\n".join(
                    [
                        f"pi: undecoded usage: {path}:6: JSON data error at column 93",
                        f"pi: invalid data: {path}:3: JSON EOF error at column 67",
                        f"pi: invalid data: {path}:5: JSON data error at column 129",
                        f"pi: invalid data: {path}:7: Pi token counts exceed the u64 range",
                        f"pi: invalid data: {path}:8: pi usage is not an object",
                    ]
                ) + "\n"
                self.assertEqual(normalised(debug_stderr, fixture), expected_debug)
                self.assertEqual(debugged["totals"]["inputTokens"], 100)
                self.assertNotIn("SECRET_CANARY", debug_stderr)

    def test_invalid_timestamp_diagnostics_follow_mode_and_usage(self):
        with Fixture() as fixture:
            fixture.write_records(
                "pi/sessions/project-a/agent_s.jsonl",
                [
                    session_record("s", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        None,
                        0,
                        output_tokens=0,
                        cost=2.5,
                        entry_id="zero-token",
                    ),
                    assistant_record(
                        None,
                        10,
                        output_tokens=0,
                        entry_id="with-tokens",
                    ),
                ],
            )
            env = self.pi_env(fixture)
            path = "[ROOT]/pi/sessions/project-a/agent_s.jsonl"
            for mode, expected_warning, expected_lines in (
                (
                    "display",
                    "WARN  pi: skipped 2 records in 1 input (invalid timestamp)\n",
                    [
                        f"pi: invalid timestamp: {path}:2: pi usage has no valid timestamp",
                        f"pi: invalid timestamp: {path}:3: pi usage has no valid timestamp",
                    ],
                ),
                (
                    "auto",
                    "WARN  pi: skipped 2 records in 1 input (invalid timestamp)\n",
                    [
                        f"pi: invalid timestamp: {path}:2: pi usage has no valid timestamp",
                        f"pi: invalid timestamp: {path}:3: pi usage has no valid timestamp",
                    ],
                ),
                (
                    "calculate",
                    "WARN  pi: skipped 1 record in 1 input (invalid timestamp)\n",
                    [
                        f"pi: invalid timestamp: {path}:3: pi usage has no valid timestamp",
                    ],
                ),
            ):
                with self.subTest(mode=mode):
                    args = ["pi", "daily", "--json", "--mode", mode]
                    report, warning_stderr = run_json(
                        fixture,
                        args,
                        env=env,
                        log_level="1",
                    )
                    self.assertEqual(warning_stderr, expected_warning)
                    self.assertEqual(report["daily"], [])
                    self.assertEqual(report["totals"]["inputTokens"], 0)
                    self.assert_money(report["totals"]["totalCost"], 0.0)

                    debugged, debug_stderr = run_json(
                        fixture,
                        args,
                        env=env,
                        log_level="0",
                        debug=True,
                    )
                    self.assertEqual(
                        normalised(debug_stderr, fixture),
                        "\n".join(expected_lines) + "\n",
                    )
                    self.assertEqual(debugged["daily"], [])

    def test_named_store_diagnostics_use_store_name_without_leaking_payload(self):
        with Fixture() as fixture:
            fixture.write_records(
                "pi/sessions/project-a/agent_pi.jsonl",
                [
                    session_record("pi", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T10:00:00Z",
                        100,
                        cost=1.0,
                        entry_id="pi-entry",
                    ),
                ],
            )
            bad = assistant_record(
                "2026-01-02T11:00:00Z",
                1000,
                cost=0,
                entry_id="bad",
            )
            bad["message"]["usage"] = "SECRET_CANARY"
            fixture.write_records(
                "omp/sessions/proj-o/agent_omp.jsonl",
                [
                    session_record("omp", "2026-01-01T00:00:00Z"),
                    assistant_record(
                        "2026-01-02T10:30:00Z",
                        200,
                        cost=2.0,
                        entry_id="omp-entry",
                    ),
                    bad,
                ],
            )
            config = {
                "pi": {
                    "stores": [
                        {"name": "omp", "path": str(fixture.path("omp/sessions"))}
                    ]
                }
            }
            args = [
                "daily",
                "--json",
                "--since",
                "20260102",
                "--until",
                "20260102",
            ]
            env = self.pi_env(fixture)
            report, warned_stderr = run_json(
                fixture,
                args,
                env=env,
                config=config,
                log_level="1",
            )
            self.assertEqual(
                warned_stderr,
                "WARN  omp: skipped 1 record in 1 input (invalid data)\n",
            )
            self.assertNotIn("SECRET_CANARY", warned_stderr)
            self.assertNotIn("pi: skipped", warned_stderr)
            self.assertEqual(report["totals"]["inputTokens"], 300)

            debugged, debug_stderr = run_json(
                fixture,
                args,
                env=env,
                config=config,
                log_level="0",
                debug=True,
            )
            self.assertEqual(
                normalised(debug_stderr, fixture),
                "omp: invalid data: [ROOT]/omp/sessions/proj-o/agent_omp.jsonl:3: pi usage is not an object\n",
            )
            self.assertNotIn("SECRET_CANARY", debug_stderr)
            self.assertEqual(debugged["totals"]["inputTokens"], 300)


if __name__ == "__main__":
    unittest.main()
