'''Offline black-box price contract tests for the ccusage CLI.

Synthetic fixtures live only in temporary directories. Expected costs and
diagnostics follow the frozen catalogue embedded in the Rust oracle.
'''

import datetime
import json
import math
import os
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path

BINARY = Path(os.environ["CCUSAGE_BIN"]).resolve()
HERMETIC_DIRS = ("cwd", "home", "tmp", "xdg-config", "xdg-data", "xdg-cache")
DEFAULT_NOW = "2027-02-01T12:00:00Z"
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)


def instant_millis(timestamp):
    moment = datetime.datetime.fromisoformat(timestamp.replace("Z", "+00:00"))
    delta = moment.astimezone(datetime.timezone.utc) - EPOCH
    return (delta.days * 86_400 + delta.seconds) * 1_000 + delta.microseconds // 1_000


class Fixture:
    def __init__(self):
        self._temp = tempfile.TemporaryDirectory(prefix="ccusage-prices-")
        self.root = Path(self._temp.name).resolve()
        for name in HERMETIC_DIRS:
            (self.root / name).mkdir(parents=True, exist_ok=True)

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
        if isinstance(contents, str):
            contents = contents.encode("utf-8")
        path.write_bytes(contents)
        return path

    def write_json(self, relative, value):
        path = self.write_file(relative, json.dumps(value, separators=(",", ":")))
        return path


def run_command(fixture, args, env=None, config=None, log_level="0"):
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
        "CCUSAGE_TEST_NOW": DEFAULT_NOW,
        "LOG_LEVEL": str(log_level),
    }
    if "TZDIR" in os.environ:
        environment["TZDIR"] = os.environ["TZDIR"]
    if env:
        environment.update({key: str(value) for key, value in env.items()})
    argv = [str(BINARY), *[str(arg) for arg in args]]
    if config is not None:
        argv.extend(["--config", str(fixture.write_json("config.json", config))])
    if "--offline" not in argv:
        argv.append("--offline")
    if "--no-color" not in argv:
        argv.append("--no-color")
    return subprocess.run(
        argv,
        cwd=root / "cwd",
        env=environment,
        capture_output=True,
        timeout=60,
    )


def run_json(fixture, args, env=None, config=None, log_level="0"):
    args = list(args)
    if "--json" not in args:
        args.append("--json")
    result = run_command(fixture, args, env=env, config=config, log_level=log_level)
    stdout = result.stdout.decode("utf-8")
    stderr = result.stderr.decode("utf-8")
    if result.returncode != 0:
        raise AssertionError(f"ccusage {args!r} failed with {result.returncode}: {stderr}")
    return json.loads(stdout), stderr


def pricing_config(overrides):
    return {"defaults": {"pricingOverrides": overrides}}


def seed_claude(fixture, records):
    lines = []
    for index, (model, timestamp, usage) in enumerate(records):
        lines.append(json.dumps({
            "timestamp": timestamp,
            "sessionId": "session-1",
            "requestId": f"request-{index}",
            "message": {"id": f"message-{index}", "model": model, "usage": usage},
        }, separators=(",", ":")))
    fixture.write_file("claude/projects/project/session.jsonl", "\n".join(lines) + "\n")
    return {"CLAUDE_CONFIG_DIR": str(fixture.path("claude"))}


def seed_pi(fixture, records):
    lines = []
    for index, (model, timestamp, usage) in enumerate(records):
        lines.append(json.dumps({
            "type": "message",
            "id": f"entry-{index}",
            "timestamp": timestamp,
            "message": {"role": "assistant", "model": model, "usage": usage},
        }, separators=(",", ":")))
    fixture.write_file("pi/sessions/project/session.jsonl", "\n".join(lines) + "\n")
    return {"PI_AGENT_DIR": str(fixture.path("pi/sessions"))}


def seed_opencode(fixture, records):
    for index, (model, provider, timestamp, tokens) in enumerate(records):
        session_id = "session-1"
        message_id = f"message-{index}"
        record = {
            "id": message_id,
            "sessionID": session_id,
            "role": "assistant",
            "modelID": model,
            "providerID": provider,
            "time": {"created": instant_millis(timestamp)},
            "tokens": tokens,
        }
        fixture.write_file(
            f"opencode/storage/message/{session_id}/{message_id}.json",
            json.dumps(record, separators=(",", ":")),
        )
    return {"OPENCODE_DATA_DIR": str(fixture.path("opencode"))}


def seed_zcode(fixture, rows):
    path = fixture.path("zcode/cli/db/db.sqlite")
    path.parent.mkdir(parents=True, exist_ok=True)
    db = sqlite3.connect(path)
    try:
        db.execute("CREATE TABLE model_usage (id TEXT, session_id TEXT, started_at INTEGER, model_id TEXT, provider_id TEXT, status TEXT, input_tokens INTEGER, output_tokens INTEGER, cache_creation_input_tokens INTEGER, cache_read_input_tokens INTEGER, computed_total_tokens INTEGER, raw_usage TEXT, prompt TEXT)")
        db.execute("CREATE TABLE session (id TEXT, directory TEXT, version TEXT, title TEXT)")
        db.execute("INSERT INTO session VALUES ('session-1', '/workspace', '1.0', 'synthetic')")
        for row in rows:
            input_tokens = row["input"]
            output_tokens = row["output"]
            cache_creation = row.get("cache_creation", 0)
            cache_read = row.get("cache_read", 0)
            total = row.get("total", input_tokens + output_tokens)
            db.execute(
                "INSERT INTO model_usage VALUES (?, 'session-1', ?, ?, ?, 'completed', ?, ?, ?, ?, ?, '', '')",
                (
                    row["id"],
                    instant_millis(row["timestamp"]),
                    row["model"],
                    row.get("provider"),
                    input_tokens,
                    output_tokens,
                    cache_creation,
                    cache_read,
                    total,
                ),
            )
        db.commit()
    finally:
        db.close()
    return {"ZCODE_HOME": str(fixture.path("zcode"))}


def seed_codex(fixture, model, tier=None, input_tokens=1000, output_tokens=1000, timestamp="2026-11-17T10:00:00Z"):
    lines = [json.dumps({
        "timestamp": timestamp,
        "type": "turn_context",
        "payload": {"model": model},
    }, separators=(",", ":"))]
    if tier is not None:
        lines.append(json.dumps({
            "timestamp": timestamp,
            "type": "event_msg",
            "payload": {"type": "thread_settings_applied", "thread_settings": {"service_tier": tier}},
        }, separators=(",", ":")))
    lines.append(json.dumps({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "last_token_usage": {
                    "input_tokens": input_tokens,
                    "cached_input_tokens": 0,
                    "output_tokens": output_tokens,
                    "reasoning_output_tokens": 0,
                    "total_tokens": input_tokens + output_tokens,
                },
            },
        },
    }, separators=(",", ":")))
    fixture.write_file(
        "codex/sessions/2026/11/17/rollout-2026-11-17T10-00-00-11111111-1111-4111-8111-111111111111.jsonl",
        "\n".join(lines) + "\n",
    )
    return {"CODEX_HOME": str(fixture.path("codex"))}


def opencode_tokens(input_tokens, output_tokens, cache_read=0, cache_write=0):
    return {
        "input": input_tokens,
        "output": output_tokens,
        "cache": {"read": cache_read, "write": cache_write},
    }


class PriceContractsTest(unittest.TestCase):
    maxDiff = None

    def assert_money(self, actual, expected, message=None):
        if isinstance(actual, (int, float)) and math.isclose(float(actual), expected, rel_tol=1e-12, abs_tol=1e-12):
            return
        detail = f"expected {expected!r}, got {actual!r}"
        self.fail(f"{message}: {detail}" if message else detail)

    def breakdown_by_model(self, report):
        self.assertEqual(len(report["daily"]), 1, report)
        return {item["modelName"]: item for item in report["daily"][0]["modelBreakdowns"]}

    def test_configured_model_alias_prices_and_names_the_target(self):
        with Fixture() as fixture:
            env = seed_claude(fixture, [("private-gpt-55", "2026-11-17T10:00:00Z", {"input_tokens": 1000, "output_tokens": 1000})])
            env["CCUSAGE_MODEL_ALIASES"] = json.dumps({"private-gpt-55": "gpt-5.5"})
            report, stderr = run_json(fixture, ["claude", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            self.assert_money(report["totals"]["totalCost"], 0.035)
            self.assertNotIn("unpricedModels", report["totals"])
            self.assertEqual(report["daily"][0]["modelsUsed"], ["gpt-5.5"])
            breakdowns = self.breakdown_by_model(report)
            self.assertEqual(list(breakdowns), ["gpt-5.5"])
            self.assert_money(breakdowns["gpt-5.5"]["cost"], 0.035)

    def test_malformed_model_alias_json_falls_back_to_delimited_pairs(self):
        with Fixture() as fixture:
            env = seed_claude(fixture, [
                ("private-alpha", "2026-11-17T10:00:00Z", {"input_tokens": 1000, "output_tokens": 1000}),
                ("other-alpha", "2026-11-17T10:01:00Z", {"input_tokens": 1000, "output_tokens": 1000}),
            ])
            env["CCUSAGE_MODEL_ALIASES"] = "{private-alpha=gpt-5.5, other-alpha=claude-sonnet-4}"
            report, stderr = run_json(fixture, ["claude", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            self.assert_money(report["totals"]["totalCost"], 0.053)
            breakdowns = self.breakdown_by_model(report)
            self.assertEqual(set(breakdowns), {"gpt-5.5", "claude-sonnet-4"})
            self.assert_money(breakdowns["gpt-5.5"]["cost"], 0.035)
            self.assert_money(breakdowns["claude-sonnet-4"]["cost"], 0.018)

    def test_configured_alias_fast_suffix_maps_to_listed_fast_model(self):
        with Fixture() as fixture:
            env = seed_claude(fixture, [
                ("private-sol", "2026-11-17T10:00:00Z", {"input_tokens": 1000, "output_tokens": 1000}),
                ("private-sol-fast", "2026-11-17T10:01:00Z", {"input_tokens": 1000, "output_tokens": 1000}),
            ])
            env["CCUSAGE_MODEL_ALIASES"] = json.dumps({"private-sol": "gpt-6.1-sol"})
            report, stderr = run_json(fixture, ["claude", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            breakdowns = self.breakdown_by_model(report)
            self.assertEqual(set(breakdowns), {"gpt-6.1-sol", "gpt-6.1-sol-fast"})
            self.assert_money(breakdowns["gpt-6.1-sol"]["cost"], 0.012)
            self.assert_money(breakdowns["gpt-6.1-sol-fast"]["cost"], 0.024)
            self.assert_money(report["totals"]["totalCost"], 0.036)

    def test_builtin_alias_respellings_share_listed_rates(self):
        with Fixture() as fixture:
            env = seed_pi(fixture, [
                ("gpt-5-3-spark", "2026-11-17T10:00:00Z", {"input": 1000, "output": 1000}),
                ("gpt-5.3-spark", "2026-11-17T10:01:00Z", {"input": 1000, "output": 1000}),
                ("gpt-5-6", "2026-11-17T10:02:00Z", {"input": 1000, "output": 1000}),
                ("gpt@reserve", "2026-11-17T10:03:00Z", {"input": 1000, "output": 1000}),
            ])
            report, stderr = run_json(fixture, ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            breakdowns = self.breakdown_by_model(report)
            expected = {
                "[pi] gpt-5-3-spark": 0.01575,
                "[pi] gpt-5.3-spark": 0.01575,
                "[pi] gpt-5-6": 0.024,
                "[pi] gpt@reserve": 0.0014,
            }
            self.assertEqual(set(breakdowns), set(expected))
            for model, cost in expected.items():
                self.assert_money(breakdowns[model]["cost"], cost, model)
            self.assert_money(report["totals"]["totalCost"], 0.0569)

    def test_alias_target_wins_but_unpriced_target_falls_back_to_logged_rate(self):
        cases = [
            ("claude-opus-5-turbo", {"claude-opus-5-turbo": "gpt-5.3-spark"}, 0.01575, "gpt-5.3-spark"),
            ("gpt-5.5", {"gpt-5.5": "unlisted-alias-target"}, 0.035, "unlisted-alias-target"),
        ]
        for model, aliases, expected, display in cases:
            with self.subTest(model=model), Fixture() as fixture:
                env = seed_claude(fixture, [(model, "2026-11-17T10:00:00Z", {"input_tokens": 1000, "output_tokens": 1000})])
                env["CCUSAGE_MODEL_ALIASES"] = json.dumps(aliases)
                report, stderr = run_json(fixture, ["claude", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [display])
                self.assert_money(breakdowns[display]["cost"], expected)
                self.assertNotIn("unpricedModels", report["totals"])

    def test_reported_model_override_beats_provider_qualified_override(self):
        cases = [
            ("deepseek.v4.flash", "deepseek", "deepseek-v4-flash", "deepseek/deepseek-v4-flash"),
            ("glm-4.7", "zai", "glm-4.7", "zai/glm-4.7"),
        ]
        for model, provider, reported_key, provider_key in cases:
            overrides = {
                reported_key: {"inputCostPerToken": 0.00005, "outputCostPerToken": 0.00005},
                provider_key: {"inputCostPerToken": 0.000099, "outputCostPerToken": 0.000099},
            }
            with self.subTest(model=model), Fixture() as fixture:
                env = seed_opencode(fixture, [(model, provider, "2026-11-17T10:00:00Z", opencode_tokens(1000, 1000))])
                report, stderr = run_json(
                    fixture,
                    ["opencode", "daily", "--mode", "calculate", "--timezone", "UTC"],
                    env=env,
                    config=pricing_config(overrides),
                )
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], 0.1)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [model])
                self.assert_money(breakdowns[model]["cost"], 0.1)

    def test_provider_override_beats_alias_and_alias_prices_without_override(self):
        aliases = json.dumps({"alias-source-model": "gpt-5.5"})
        cases = [
            ({"openai/alias-source-model": {"inputCostPerToken": 0.000001, "outputCostPerToken": 0.000002}}, 0.003),
            (None, 0.035),
        ]
        for overrides, expected in cases:
            with self.subTest(expected=expected), Fixture() as fixture:
                env = seed_opencode(fixture, [("alias-source-model", "openai", "2026-11-17T10:00:00Z", opencode_tokens(1000, 1000))])
                env["CCUSAGE_MODEL_ALIASES"] = aliases
                config = pricing_config(overrides) if overrides is not None else None
                report, stderr = run_json(
                    fixture,
                    ["opencode", "daily", "--mode", "calculate", "--timezone", "UTC"],
                    env=env,
                    config=config,
                )
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), ["gpt-5.5"])
                self.assert_money(breakdowns["gpt-5.5"]["cost"], expected)

    def test_provider_qualified_override_applies_and_bare_override_wins_when_present(self):
        cases = [
            ("gpt-5.5", "azure", {"azure/gpt-5.5": {"inputCostPerToken": 0.000007, "outputCostPerToken": 0.000007}}, 0.014),
            ("gpt-5.5", "azure", {
                "gpt-5.5": {"inputCostPerToken": 0.00005, "outputCostPerToken": 0.00005},
                "azure/gpt-5.5": {"inputCostPerToken": 0.000007, "outputCostPerToken": 0.000007},
            }, 0.1),
            ("glm-4.7", "openrouter", {"openrouter/glm-4.7": {"inputCostPerToken": 0.00005, "outputCostPerToken": 0.00005}}, 0.1),
        ]
        for model, provider, overrides, expected in cases:
            with self.subTest(model=model, provider=provider, expected=expected), Fixture() as fixture:
                env = seed_opencode(fixture, [(model, provider, "2026-11-17T10:00:00Z", opencode_tokens(1000, 1000))])
                report, stderr = run_json(
                    fixture,
                    ["opencode", "daily", "--mode", "calculate", "--timezone", "UTC"],
                    env=env,
                    config=pricing_config(overrides),
                )
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)

    def test_bare_override_prices_provider_request_above_long_context_split(self):
        overrides = {"glm-4.7": {"inputCostPerToken": 0.00005, "outputCostPerToken": 0.00005}}
        with Fixture() as fixture:
            env = seed_opencode(fixture, [("glm-4.7", "zai", "2026-11-17T10:00:00Z", opencode_tokens(150000, 150000))])
            report, stderr = run_json(
                fixture,
                ["opencode", "daily", "--mode", "calculate", "--timezone", "UTC"],
                env=env,
                config=pricing_config(overrides),
            )
            self.assertEqual(stderr, "")
            self.assert_money(report["totals"]["totalCost"], 15.0)
            self.assertNotIn("unpricedModels", report["totals"])

    def test_anthropic_46_beta_cutoff_and_base_override_precedence(self):
        override = {"claude-sonnet-4-6": {"inputCostPerToken": 0.000004, "outputCostPerToken": 0.00002}}
        cases = [
            ("claude-sonnet-4-6", "2026-03-12T23:59:59Z", None, 1.8225),
            ("claude-sonnet-4-6", "2026-03-13T00:00:00Z", None, 0.915),
            ("claude-opus-4-6", "2026-03-12T23:59:59Z", None, 3.0375),
            ("claude-sonnet-4-6", "2026-03-12T00:00:00Z", override, 1.22),
            ("claude-sonnet-4-6", "2026-03-13T00:00:00Z", override, 1.22),
        ]
        for model, timestamp, overrides, expected in cases:
            with self.subTest(model=model, timestamp=timestamp), Fixture() as fixture:
                env = seed_pi(fixture, [(model, timestamp, {"input": 300000, "output": 1000})])
                config = pricing_config(overrides) if overrides is not None else None
                report, stderr = run_json(
                    fixture,
                    ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"],
                    env=env,
                    config=config,
                )
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [f"[pi] {model}"])

    def test_provider_route_applies_only_the_vendors_schedule(self):
        cases = [
            ("claude-sonnet-4-6", "anthropic", "2026-03-12T23:59:59Z", 300000, 1000, 1.8225),
            ("claude-sonnet-4-6", "openrouter", "2026-03-12T23:59:59Z", 300000, 1000, 0.915),
            ("gemini-4-argon", "google", "2026-11-30T23:59:59Z", 1000000, 1000000, 12.0),
            ("gemini-4-argon", "google", "2026-12-01T00:00:00Z", 1000000, 1000000, 24.0),
            ("gemini-4-argon", "gemini", "2026-12-01T00:00:00Z", 1000000, 1000000, 24.0),
            ("gemini-4-argon", "openrouter", "2026-12-01T00:00:00Z", 1000000, 1000000, 12.0),
            ("deepseek-v4-flash", "deepseek", "2026-08-17T01:00:00Z", 1000000, 1000000, 1.76),
            ("deepseek-v4-flash", "deepseek", "2026-08-17T04:00:00Z", 1000000, 1000000, 0.88),
            ("deepseek-v4-flash", "openrouter", "2026-08-17T01:00:00Z", 1000000, 1000000, 1.5),
        ]
        for model, provider, timestamp, input_tokens, output_tokens, expected in cases:
            with self.subTest(model=model, provider=provider, timestamp=timestamp), Fixture() as fixture:
                env = seed_opencode(fixture, [(model, provider, timestamp, opencode_tokens(input_tokens, output_tokens))])
                report, stderr = run_json(fixture, ["opencode", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [model])

    def test_google_dated_schedules_and_gemini_long_context_rebilling(self):
        cases = [
            ("gemini-4-argon", "2026-11-30T23:59:59Z", 1000000, 1000000, 12.0),
            ("gemini-4-argon", "2026-12-01T00:00:00Z", 1000000, 1000000, 24.0),
            ("google/gemini-4-argon", "2026-12-01T00:00:00Z", 1000000, 1000000, 24.0),
            ("gemini-2.5-pro", "2026-11-30T23:59:59Z", 300000, 1000, 0.765),
            ("gemini-2.5-pro", "2026-12-02T00:00:00Z", 300000, 1000, 0.22875),
            ("gemini-2.5-pro", "2027-01-02T00:00:00Z", 300000, 1000, 0.4575),
            ("gemini-3.8-flash", "2026-12-31T23:59:59Z", 1000000, 1000000, 4.5),
            ("gemini-3.8-flash", "2027-01-01T00:00:00Z", 1000000, 1000000, 9.0),
        ]
        for model, timestamp, input_tokens, output_tokens, expected in cases:
            with self.subTest(model=model, timestamp=timestamp), Fixture() as fixture:
                env = seed_pi(fixture, [(model, timestamp, {"input": input_tokens, "output": output_tokens})])
                report, stderr = run_json(fixture, ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)

    def test_deepseek_v4_and_flash_schedules_cover_cutoff_peak_off_peak_and_handoff(self):
        usage = {"input": 1000000, "output": 1000000, "cacheRead": 1000000, "cacheWrite": 1000000}
        cases = [
            ("deepseek-v4-flash", "2026-08-16T15:59:59Z", 0.5628),
            ("deepseek-v4-flash", "2026-08-17T01:00:00Z", 2.214),
            ("deepseek-v4-flash", "2026-08-17T04:00:00Z", 1.107),
            ("deepseek-v4-flash", "2026-09-10T04:00:00Z", 0.903),
            ("deepseek-v4-flash", "2026-09-10T07:00:00Z", 1.806),
            ("deepseek-v4-pro", "2026-09-14T02:00:00Z", 6.644),
            ("deepseek-v4-pro", "2026-11-17T10:00:00Z", 3.322),
            ("deepseek-flash", "2026-11-18T01:00:00Z", 1.806),
            ("deepseek-flash", "2026-11-18T04:00:00Z", 0.903),
            ("deepseek-v4-flash", "2026-08-17T09:00:00+08:00", 2.214),
        ]
        for model, timestamp, expected in cases:
            with self.subTest(model=model, timestamp=timestamp), Fixture() as fixture:
                env = seed_pi(fixture, [(model, timestamp, usage)])
                report, stderr = run_json(fixture, ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)
                totals = report["totals"]
                self.assertEqual(totals["inputTokens"], 1000000)
                self.assertEqual(totals["outputTokens"], 1000000)
                self.assertEqual(totals["cacheReadTokens"], 1000000)
                self.assertEqual(totals["cacheCreationTokens"], 1000000)

    def test_deepseek_partial_override_keeps_scheduled_fields(self):
        usage = {"input": 1000000, "output": 1000000, "cacheRead": 1000000, "cacheWrite": 1000000}
        overrides = {"deepseek-v4-flash": {"inputCostPerToken": 0.000009}}
        cases = [("2026-08-17T01:00:00Z", 10.774), ("2026-08-17T04:00:00Z", 9.887)]
        for timestamp, expected in cases:
            with self.subTest(timestamp=timestamp), Fixture() as fixture:
                env = seed_pi(fixture, [("deepseek-v4-flash", timestamp, usage)])
                report, stderr = run_json(
                    fixture,
                    ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"],
                    env=env,
                    config=pricing_config(overrides),
                )
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)

    def test_configured_alias_to_google_spelling_follows_schedule_and_override_base(self):
        alias = json.dumps({"private-model": "google/gemini-4-argon"})
        cases = [(None, 24.0), ({"private-model": {"inputCostPerToken": 0.00005}}, 70.0)]
        for overrides, expected in cases:
            with self.subTest(expected=expected), Fixture() as fixture:
                env = seed_claude(fixture, [("private-model", "2026-12-02T00:00:00Z", {"input_tokens": 1000000, "output_tokens": 1000000})])
                env["CCUSAGE_MODEL_ALIASES"] = alias
                config = pricing_config(overrides) if overrides is not None else None
                report, stderr = run_json(
                    fixture,
                    ["claude", "daily", "--mode", "calculate", "--timezone", "UTC"],
                    env=env,
                    config=config,
                )
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), ["google/gemini-4-argon"])

    def test_gpt_long_context_272000_threshold_and_untiered_mini(self):
        cases = [
            ("gpt-5.5", 272000, 1.39),
            ("gpt-5.5", 273000, 2.775),
            ("gpt-5.4-mini", 300000, 0.2295),
        ]
        for model, input_tokens, expected in cases:
            with self.subTest(model=model, input_tokens=input_tokens), Fixture() as fixture:
                env = seed_pi(fixture, [(model, "2026-11-17T10:00:00Z", {"input": input_tokens, "output": 1000})])
                report, stderr = run_json(fixture, ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)

    def test_anthropic_whole_request_long_context_thresholds(self):
        cases = [
            ("claude-sonnet-4-5-20250929", 200000, 0.615),
            ("claude-sonnet-4-5-20250929", 200001, 1.222506),
            ("claude-sonnet-4.5", 200001, 1.222506),
            ("claude-haiku-5-5", 100000, 0.0105),
            ("claude-haiku-5-5", 100001, 0.0525005),
        ]
        for model, input_tokens, expected in cases:
            with self.subTest(model=model, input_tokens=input_tokens), Fixture() as fixture:
                env = seed_pi(fixture, [(model, "2026-11-17T10:00:00Z", {"input": input_tokens, "output": 1000})])
                report, stderr = run_json(fixture, ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)

    def test_xai_grok_long_context_threshold_is_199999(self):
        cases = [(199999, 0.405998), (200000, 0.812)]
        for input_tokens, expected in cases:
            with self.subTest(input_tokens=input_tokens), Fixture() as fixture:
                env = seed_pi(fixture, [("grok-4.5", "2026-11-17T10:00:00Z", {"input": input_tokens, "output": 1000})])
                report, stderr = run_json(fixture, ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)

    def test_override_long_context_tiers_use_catalogue_metadata(self):
        base = {"inputCostPerToken": 0.00005, "outputCostPerToken": 0.00005}
        with_tier = {**base, "inputCostPerTokenAbove200kTokens": 0.00008}
        cases = [(base, 15.05), (with_tier, 24.05)]
        for overrides, expected in cases:
            with self.subTest(overrides=overrides), Fixture() as fixture:
                env = seed_pi(fixture, [("gpt-5.5", "2026-11-17T10:00:00Z", {"input": 300000, "output": 1000})])
                report, stderr = run_json(
                    fixture,
                    ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"],
                    env=env,
                    config=pricing_config({"gpt-5.5": overrides}),
                )
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)

    def test_gpt_56_alias_override_replaces_alias_identity_and_drops_tier(self):
        overrides = {"gpt-5.6": {"inputCostPerToken": 0.000042, "maxInputTokens": 654321}}
        cases = [(None, 2.43), (overrides, 12.62)]
        for patch, expected in cases:
            with self.subTest(expected=expected), Fixture() as fixture:
                env = seed_pi(fixture, [("gpt-5.6", "2026-11-17T10:00:00Z", {"input": 300000, "output": 1000})])
                report, stderr = run_json(
                    fixture,
                    ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"],
                    env=env,
                    config=pricing_config(patch) if patch is not None else None,
                )
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)
                self.assertNotIn("unpricedModels", report["totals"])

    def test_claude_fast_mode_uses_flat_rates_for_opus_46_before_ga(self):
        cases = [
            ({"input_tokens": 300000, "output_tokens": 1000, "speed": "fast"}, 9.15, "claude-opus-4-6-fast"),
            ({"input_tokens": 300000, "output_tokens": 1000}, 3.0375, "claude-opus-4-6"),
        ]
        for usage, expected, display in cases:
            with self.subTest(display=display), Fixture() as fixture:
                env = seed_claude(fixture, [("claude-opus-4-6", "2026-03-12T12:00:00Z", usage)])
                report, stderr = run_json(fixture, ["claude", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [display])
                self.assert_money(breakdowns[display]["cost"], expected)

    def test_claude_fast_multiplier_applies_only_to_published_models(self):
        cases = [
            ("claude-opus-4-8", "claude-opus-4-8-fast", 60.0),
            ("claude-sonnet-4-5-20250929", "claude-sonnet-4-5-20250929-fast", 28.5),
        ]
        for model, display, expected in cases:
            with self.subTest(model=model), Fixture() as fixture:
                usage = {"input_tokens": 1000000, "output_tokens": 1000000, "speed": "fast"}
                env = seed_claude(fixture, [(model, "2026-11-17T12:00:00Z", usage)])
                report, stderr = run_json(fixture, ["claude", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["totalCost"], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [display])

    def test_codex_speed_tiers_scale_rates_and_long_context(self):
        cases = [
            (None, 1000, 1000, 0.012, None),
            ("priority", 1000, 1000, 0.024, "fast"),
            ("flex", 1000, 1000, 0.006, "flex"),
            ("ultrafast", 1000, 1000, 0.072, "ultrafast"),
            ("ultrafast", 1000000, 1000000, 114.0, "ultrafast"),
        ]
        for tier, input_tokens, output_tokens, expected, label in cases:
            with self.subTest(tier=tier, input_tokens=input_tokens), Fixture() as fixture:
                env = seed_codex(fixture, "gpt-6.1-sol", tier=tier, input_tokens=input_tokens, output_tokens=output_tokens)
                report, stderr = run_json(fixture, ["codex", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["costUSD"], expected)
                model_data = report["daily"][0]["models"]["gpt-6.1-sol"]
                if label is None:
                    self.assertNotIn("tierBreakdowns", model_data)
                else:
                    tiers = [item["tier"] for item in model_data["tierBreakdowns"]]
                    self.assertEqual(tiers, [label])

    def test_codex_fast_priced_model_is_not_multiplied_again(self):
        with Fixture() as fixture:
            env = seed_codex(fixture, "gpt-6.2-sol-fast", tier="priority")
            report, stderr = run_json(fixture, ["codex", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            self.assert_money(report["totals"]["costUSD"], 0.024)
            model_data = report["daily"][0]["models"]["gpt-6.2-sol-fast"]
            self.assertEqual([item["tier"] for item in model_data["tierBreakdowns"]], ["fast"])

    def test_codex_speed_flag_and_price_override_keep_multipliers(self):
        cases = [
            ("gpt-5.5", ["--speed", "fast"], None, None, 0.0875, "gpt-5.5"),
            ("gpt-5.5", ["--speed", "flex"], None, None, 0.0175, "gpt-5.5"),
            ("private-sol", ["--speed", "fast"], json.dumps({"private-sol": "gpt-6.1-sol"}),
             {"private-sol": {"inputCostPerToken": 0.000003}}, 0.026, "private-sol"),
        ]
        for model, extra_args, aliases, overrides, expected, display in cases:
            with self.subTest(model=model, extra_args=extra_args), Fixture() as fixture:
                env = seed_codex(fixture, model)
                if aliases is not None:
                    env["CCUSAGE_MODEL_ALIASES"] = aliases
                config = pricing_config(overrides) if overrides is not None else None
                report, stderr = run_json(
                    fixture,
                    ["codex", "daily", "--mode", "calculate", "--timezone", "UTC", *extra_args],
                    env=env,
                    config=config,
                )
                self.assertEqual(stderr, "")
                self.assert_money(report["totals"]["costUSD"], expected)
                self.assertEqual(list(report["daily"][0]["models"]), [display])

    def test_zcode_bills_zai_cache_creation_tokens_at_input_rate(self):
        cases = [("GLM-5.3", 0.0001555), ("GLM-5.2", 0.0001555), ("glm-4.5", 0.00006975)]
        for model, expected in cases:
            with self.subTest(model=model), Fixture() as fixture:
                env = seed_zcode(fixture, [{
                    "id": "usage-1",
                    "timestamp": "2026-08-16T19:37:22.666Z",
                    "model": model,
                    "provider": "builtin:zai-coding-plan",
                    "input": 100,
                    "output": 10,
                    "cache_creation": 15,
                    "cache_read": 25,
                    "total": 110,
                }])
                report, stderr = run_json(fixture, ["zcode", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
                self.assertEqual(stderr, "")
                totals = report["totals"]
                self.assertEqual(totals["inputTokens"], 60)
                self.assertEqual(totals["outputTokens"], 10)
                self.assertEqual(totals["cacheCreationTokens"], 15)
                self.assertEqual(totals["cacheReadTokens"], 25)
                self.assertEqual(totals["totalTokens"], 110)
                self.assert_money(totals["totalCost"], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [model])
                self.assert_money(breakdowns[model]["cost"], expected)

    def test_zai_catalogue_cache_writes_are_free_without_zcode_reclassification(self):
        usage = {"input": 1000, "output": 1000, "cacheRead": 1000, "cacheWrite": 1000}
        with Fixture() as fixture:
            env = seed_pi(fixture, [
                ("glm-4.5", "2026-11-17T10:00:00Z", usage),
                ("glm-5.3", "2026-11-17T10:01:00Z", usage),
                ("gpt-5.5", "2026-11-17T10:02:00Z", usage),
            ])
            report, stderr = run_json(fixture, ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            breakdowns = self.breakdown_by_model(report)
            expected = {
                "[pi] glm-4.5": 0.00291,
                "[pi] glm-5.3": 0.00606,
                "[pi] gpt-5.5": 0.0405,
            }
            self.assertEqual(set(breakdowns), set(expected))
            for model, cost in expected.items():
                self.assert_money(breakdowns[model]["cost"], cost, model)
            self.assert_money(report["totals"]["totalCost"], 0.04947)

    def test_missing_pricing_json_fields_and_display_mode_omission(self):
        records = [
            ("alpha-unknown", "2026-11-17T10:00:00Z", {"input": 1000, "output": 100}),
            ("zeta-unknown", "2026-11-17T10:01:00Z", {"input": 1000, "output": 100}),
            ("alpha-unknown", "2026-11-17T10:02:00Z", {"input": 1000, "output": 100}),
        ]
        with Fixture() as fixture:
            env = seed_pi(fixture, records)
            report, stderr = run_json(fixture, ["pi", "daily", "--json", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            self.assert_money(report["totals"]["totalCost"], 0.0)
            self.assertEqual(report["totals"]["unpricedModels"], ["[pi] alpha-unknown", "[pi] zeta-unknown"])
            self.assertEqual(report["totals"]["inputTokens"], 3000)
            breakdowns = self.breakdown_by_model(report)
            self.assertTrue(breakdowns["[pi] alpha-unknown"]["missingPricing"])
            self.assertTrue(breakdowns["[pi] zeta-unknown"]["missingPricing"])
            self.assertEqual(breakdowns["[pi] alpha-unknown"]["inputTokens"], 2000)
            self.assertNotIn("estimatedPricing", breakdowns["[pi] alpha-unknown"])
            display, display_stderr = run_json(fixture, ["pi", "daily", "--json", "--mode", "display", "--timezone", "UTC"], env=env)
            self.assertEqual(display_stderr, "")
            self.assertNotIn("unpricedModels", display["totals"])
            self.assert_money(display["totals"]["totalCost"], 0.0)
            for breakdown in display["daily"][0]["modelBreakdowns"]:
                self.assertNotIn("missingPricing", breakdown)
                self.assertNotIn("estimatedPricing", breakdown)

    def test_missing_pricing_table_warnings_dedupe_and_ignore_log_level(self):
        records = [
            ("zeta-unknown", "2026-11-17T10:00:00Z", {"input": 1000, "output": 100}),
            ("alpha-unknown", "2026-11-17T10:01:00Z", {"input": 1000, "output": 100}),
            ("zeta-unknown", "2026-11-17T10:02:00Z", {"input": 1000, "output": 100}),
        ]
        warnings = (
            "WARN  Missing embedded pricing for [pi] alpha-unknown; cost excludes this model. Run without --offline or update ccusage after pricing is added.\n"
            "WARN  Missing embedded pricing for [pi] zeta-unknown; cost excludes this model. Run without --offline or update ccusage after pricing is added.\n"
        )
        for log_level in ("0", "3"):
            with self.subTest(log_level=log_level), Fixture() as fixture:
                env = seed_pi(fixture, records)
                result = run_command(fixture, ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env, log_level=log_level)
                self.assertEqual(result.returncode, 0, result.stderr.decode("utf-8"))
                self.assertEqual(result.stderr.decode("utf-8"), warnings)
                self.assertIn("$0.00", result.stdout.decode("utf-8"))
                _, json_stderr = run_json(fixture, ["pi", "daily", "--json", "--mode", "calculate", "--timezone", "UTC"], env=env, log_level=log_level)
                self.assertEqual(json_stderr, "")

    def test_recorded_cost_suppresses_missing_pricing_in_auto_but_not_calculate(self):
        usage = {"input": 1000, "output": 1000, "cost": {"total": 0.05}}
        warning = "WARN  Missing embedded pricing for [pi] unlisted-fixture-model; cost excludes this model. Run without --offline or update ccusage after pricing is added.\n"
        with Fixture() as fixture:
            env = seed_pi(fixture, [("unlisted-fixture-model", "2026-11-17T10:00:00Z", usage)])
            auto, stderr = run_json(fixture, ["pi", "daily", "--json", "--mode", "auto", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            self.assert_money(auto["totals"]["totalCost"], 0.05)
            self.assertNotIn("unpricedModels", auto["totals"])
            self.assertNotIn("missingPricing", auto["daily"][0]["modelBreakdowns"][0])
            auto_table = run_command(fixture, ["pi", "daily", "--mode", "auto", "--timezone", "UTC"], env=env)
            self.assertEqual(auto_table.stderr.decode("utf-8"), "")
            calculate, calc_stderr = run_json(fixture, ["pi", "daily", "--json", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(calc_stderr, "")
            self.assert_money(calculate["totals"]["totalCost"], 0.0)
            self.assertEqual(calculate["totals"]["unpricedModels"], ["[pi] unlisted-fixture-model"])
            self.assertTrue(calculate["daily"][0]["modelBreakdowns"][0]["missingPricing"])
            calculate_table = run_command(fixture, ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(calculate_table.stderr.decode("utf-8"), warning)

    def test_estimated_pricing_json_and_table_note(self):
        note = "INFO  Estimated pricing for glm-4.7-flash: no listed rate covers this usage as logged; cost uses the closest listing.\n"
        with Fixture() as fixture:
            env = seed_opencode(fixture, [("glm-4.7-flash", "openrouter", "2026-11-17T10:00:00Z", opencode_tokens(1000, 1000))])
            report, stderr = run_json(fixture, ["opencode", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            self.assert_money(report["totals"]["totalCost"], 0.000558)
            self.assertEqual(report["totals"]["estimatedModels"], ["glm-4.7-flash"])
            self.assertNotIn("unpricedModels", report["totals"])
            breakdown = report["daily"][0]["modelBreakdowns"][0]
            self.assertTrue(breakdown["estimatedPricing"])
            self.assertNotIn("missingPricing", breakdown)
            for log_level in ("0", "3"):
                result = run_command(fixture, ["opencode", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env, log_level=log_level)
                self.assertEqual(result.returncode, 0, result.stderr.decode("utf-8"))
                self.assertEqual(result.stderr.decode("utf-8"), note)

    def test_direct_free_vendor_row_is_not_estimated(self):
        with Fixture() as fixture:
            env = seed_opencode(fixture, [("glm-4.7-flash", "zai", "2026-11-17T10:00:00Z", opencode_tokens(1000, 1000))])
            report, stderr = run_json(fixture, ["opencode", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            self.assert_money(report["totals"]["totalCost"], 0.0)
            self.assertNotIn("estimatedModels", report["totals"])
            self.assertNotIn("unpricedModels", report["totals"])
            breakdown = report["daily"][0]["modelBreakdowns"][0]
            self.assertNotIn("estimatedPricing", breakdown)
            self.assertNotIn("missingPricing", breakdown)
            table = run_command(fixture, ["opencode", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(table.stderr.decode("utf-8"), "")

    def test_config_warnings_follow_log_level(self):
        config = {"defaults": {"json": True, "jsoon": True}}
        with Fixture() as fixture:
            env = seed_pi(fixture, [("gpt-5", "2026-11-17T10:00:00Z", {"input": 1000, "output": 100})])
            for log_level, expected in (("0", ""), ("1", "WARN [ROOT]/config.json: Unknown ccusage config key: defaults.jsoon\n"), ("3", "WARN [ROOT]/config.json: Unknown ccusage config key: defaults.jsoon\n")):
                with self.subTest(log_level=log_level):
                    result = run_command(fixture, ["pi", "daily", "--timezone", "UTC", "--mode", "calculate"], env=env, config=config, log_level=log_level)
                    self.assertEqual(result.returncode, 0, result.stderr.decode("utf-8"))
                    stderr = result.stderr.decode("utf-8").replace(str(fixture.root), "[ROOT]")
                    self.assertEqual(stderr, expected)
                    report = json.loads(result.stdout.decode("utf-8"))
                    self.assert_money(report["totals"]["totalCost"], 0.00225)

    def test_input_diagnostics_follow_log_level_and_debug(self):
        good = json.dumps({"type": "message", "id": "entry-0", "timestamp": "2026-11-17T10:00:00Z", "message": {"role": "assistant", "model": "gpt-5", "usage": {"input": 1000, "output": 100}}}, separators=(",", ":"))
        bad = '{"type":"message","id":"entry-1","timestamp":"2026-11-17T10:00:01Z","message":{"role":"assistant","model":"gpt-5","usage":{"input":1},"usage":{"input":2}}}'
        with Fixture() as fixture:
            fixture.write_file("pi/sessions/project/session.jsonl", good + "\n" + bad + "\n")
            env = {"PI_AGENT_DIR": str(fixture.path("pi/sessions"))}
            args = ["pi", "daily", "--mode", "calculate", "--timezone", "UTC"]
            self.assertEqual(run_command(fixture, args, env=env, log_level="0").stderr.decode("utf-8"), "")
            warned = run_command(fixture, args, env=env, log_level="1")
            self.assertEqual(warned.stderr.decode("utf-8"), "WARN  pi: skipped 1 record in 1 input (invalid data)\n")
            debug = run_command(fixture, [*args, "--debug"], env=env, log_level="0")
            debug_stderr = debug.stderr.decode("utf-8").replace(str(fixture.root), "[ROOT]")
            self.assertEqual(debug_stderr, "pi: invalid data: [ROOT]/pi/sessions/project/session.jsonl:2: pi usage appears more than once\n")

    def test_codex_missing_pricing_json_and_display_mode(self):
        warning = "WARN  Missing embedded pricing for unknown-codex-model; cost excludes this model. Run without --offline or update ccusage after pricing is added.\n"
        with Fixture() as fixture:
            env = seed_codex(fixture, "unknown-codex-model")
            calculate, stderr = run_json(fixture, ["codex", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(stderr, "")
            self.assert_money(calculate["totals"]["costUSD"], 0.0)
            self.assertEqual(calculate["totals"]["unpricedModels"], ["unknown-codex-model"])
            self.assertTrue(calculate["daily"][0]["models"]["unknown-codex-model"]["missingPricing"])
            display, display_stderr = run_json(fixture, ["codex", "daily", "--mode", "display", "--timezone", "UTC"], env=env)
            self.assertEqual(display_stderr, "")
            self.assertNotIn("unpricedModels", display["totals"])
            self.assertNotIn("missingPricing", display["daily"][0]["models"]["unknown-codex-model"])
            table = run_command(fixture, ["codex", "daily", "--mode", "calculate", "--timezone", "UTC"], env=env)
            self.assertEqual(table.stderr.decode("utf-8"), warning)


if __name__ == "__main__":
    unittest.main()
