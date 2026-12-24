"""Black-box contracts for Codex statusline formats, flags, windows and local MCP provider."""

import json
import math
import os
import queue
import shutil
import subprocess
import tempfile
import threading
import time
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
    "empty-path",
    "codex/sessions",
)
TEST_NOW = "2026-01-02T12:00:00Z"
HELP_HINT = "\nRun 'ccusage --help' for usage.\n"
SESSION_UUID = "11111111-1111-4111-8111-111111111111"
OTHER_UUID = "22222222-2222-4222-8222-222222222222"
REPLACEMENT_UUID = "33333333-3333-4333-8333-333333333333"
UNKNOWN_MODEL = "unknown-statusline-model"
ESTIMATED_MODEL = "kyma/glm-4.7-flash"
BASE = ["--offline", "--no-color", "--timezone", "UTC", "codex", "statusline"]
PROVIDER_BASE = ["codex", "statusline", "--mcp", "--offline", "--timezone", "UTC"]
RESOURCE_URI = "ui://ccusage/codex-statusline"
LOADING_TEXT = "Codex | Loading usage..."
JQ = shutil.which("jq")
JQ_PATH = str(Path(JQ).parent) if JQ else None

CODEX_STATUSLINE_HELP = """Show a Codex usage summary, or serve its native statusline with --mcp

USAGE:
  ccusage codex statusline <OPTIONS>

OPTIONS:
  --mcp                                Serve a local stdio MCP provider for Codex's native statusline (always offline)
  -i, --id <id>                        Show one session instead of today's usage
  -s, --since <since>                  Filter from date (YYYY-MM-DD or YYYYMMDD)
  -u, --until <until>                  Filter until date (inclusive)
  -z, --timezone <timezone>            Timezone for today's date and date filtering (IANA or local)
  -O, --offline                        Use embedded pricing without a network request (default: true)
  --no-offline                         Allow fetching updated pricing
  --speed [speed]                      Cost speed tier: auto uses recorded settings, then Codex config.toml (default: auto, choices: auto | standard | flex | fast)
  --no-cost                            Hide cost information in text and JSON output
  -j, --json                           Output the usage summary as JSON
  -q, --jq <jq>                        Apply a jq filter to the JSON summary
  --config <config>                    Path to configuration file (default: auto-discovery)
  -h, --help                           Display this help message
"""

EXPECTED_STATUSLINE_TOOL = {
    "_meta": {
        "openai/ui": {
            "entrypoints": [
                {"resourceUri": RESOURCE_URI, "type": "statusline"}
            ]
        },
        "ui": {"visibility": ["app"]},
    },
    "annotations": {
        "destructiveHint": False,
        "openWorldHint": False,
        "readOnlyHint": True,
    },
    "description": "Summarize local Codex token usage and estimated cost.",
    "inputSchema": {
        "additionalProperties": False,
        "properties": {},
        "type": "object",
    },
    "name": "ccusage_codex_statusline",
    "title": "ccusage Codex usage",
}


def compact_json(value):
    return json.dumps(value, ensure_ascii=True, separators=(",", ":"), sort_keys=True)


def pretty_json(value):
    return json.dumps(value, ensure_ascii=True, indent=2) + "\n"


class Fixture:
    """A temporary synthetic Codex source root detached from host state."""

    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(
            prefix="ccusage-codex-statusline-contracts-"
        )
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

    def write_file(self, relative, contents):
        path = self.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(contents, bytes):
            path.write_bytes(contents)
        else:
            path.write_text(contents, encoding="utf-8")
        return path.resolve()

    def write_json(self, relative, value):
        return self.write_file(relative, compact_json(value))


def build_env(fixture, env=None, path=None):
    root = fixture.root
    environment = {
        "HOME": str(root / "home"),
        "USERPROFILE": str(root / "home"),
        "XDG_CONFIG_HOME": str(root / "xdg-config"),
        "XDG_DATA_HOME": str(root / "xdg-data"),
        "XDG_CACHE_HOME": str(root / "xdg-cache"),
        "TMPDIR": str(root / "tmp"),
        "CODEX_HOME": str(root / "codex"),
        "TZ": "UTC",
        "NO_COLOR": "1",
        "DO_NOT_TRACK": "1",
        "CCUSAGE_TELEMETRY_DISABLED": "1",
        "CCUSAGE_TEST_NOW": TEST_NOW,
        "PATH": str(root / "empty-path"),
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
    return environment


def run_command(fixture, args, *, input_bytes=b"", env=None, path=None, timeout=60):
    return subprocess.run(
        [str(BINARY), *[str(arg) for arg in args]],
        cwd=fixture.root / "cwd",
        env=build_env(fixture, env=env, path=path),
        input=input_bytes,
        capture_output=True,
        timeout=timeout,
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


def assert_success(testcase, result):
    testcase.assertEqual(result.returncode, 0, stderr_text(result))
    testcase.assertEqual(stderr_text(result), "")


def assert_text_output(testcase, result, expected):
    assert_success(testcase, result)
    testcase.assertEqual(stdout_text(result), expected)


def assert_json_output(testcase, result, expected, expected_text=None):
    assert_success(testcase, result)
    output = stdout_text(result)
    if expected_text is None:
        expected_text = pretty_json(expected)
    testcase.assertEqual(output, expected_text)
    testcase.assertEqual(json.loads(output), expected)


def assert_cost_close(testcase, actual, expected, message=None):
    if not isinstance(actual, (int, float)) or isinstance(actual, bool) or not math.isclose(
        actual, expected, rel_tol=1e-12, abs_tol=1e-10
    ):
        detail = f"expected {expected!r}, got {actual!r}"
        testcase.fail(f"{message}: {detail}" if message else detail)


def assert_usage_error(testcase, fixture, args, message):
    result = run_command(fixture, args)
    stderr = stderr_text(result)
    testcase.assertEqual(result.returncode, 2, (args, stderr))
    testcase.assertEqual(result.stdout, b"", args)
    testcase.assertIn(message, stderr, args)
    testcase.assertTrue(stderr.endswith(HELP_HINT), (args, stderr))


def meta_record(timestamp, session_id):
    return compact_json({
        "timestamp": timestamp,
        "type": "session_meta",
        "payload": {"id": session_id},
    })


def usage_record(
    timestamp,
    input_tokens,
    output_tokens,
    *,
    model="gpt-5",
    cache_read=0,
    reasoning=0,
):
    return compact_json({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "model": model,
                "last_token_usage": {
                    "input_tokens": input_tokens,
                    "cached_input_tokens": cache_read,
                    "output_tokens": output_tokens,
                    "reasoning_output_tokens": reasoning,
                    "total_tokens": input_tokens + output_tokens,
                },
            },
        },
    })


def write_session(fixture, relative, lines):
    return fixture.write_file(relative, "\n".join(lines) + "\n")


def seed_basic(fixture):
    write_session(
        fixture,
        f"codex/sessions/2026/01/01/rollout-2026-01-01T23-00-00-{SESSION_UUID}.jsonl",
        [
            meta_record("2026-01-01T23:00:00Z", SESSION_UUID),
            usage_record("2026-01-01T23:00:00Z", 100, 50),
        ],
    )
    write_session(
        fixture,
        f"codex/sessions/2026/01/02/rollout-2026-01-02T02-00-00-{SESSION_UUID}_{REPLACEMENT_UUID}.jsonl",
        [
            meta_record("2026-01-02T02:00:00Z", SESSION_UUID),
            usage_record("2026-01-02T02:00:00Z", 200, 30),
        ],
    )
    write_session(
        fixture,
        f"codex/sessions/2026/01/02/rollout-2026-01-02T01-00-00-{OTHER_UUID}.jsonl",
        [
            meta_record("2026-01-02T01:00:00Z", OTHER_UUID),
            usage_record(
                "2026-01-02T01:00:00Z",
                1000,
                50,
                cache_read=10,
                reasoning=5,
            ),
        ],
    )


def seed_single_usage(
    fixture,
    model,
    *,
    input_tokens=100,
    output_tokens=50,
    timestamp="2026-01-02T10:00:00Z",
):
    write_session(
        fixture,
        f"codex/sessions/2026/01/02/rollout-2026-01-02T10-00-00-{SESSION_UUID}.jsonl",
        [
            meta_record(timestamp, SESSION_UUID),
            usage_record(
                timestamp,
                input_tokens,
                output_tokens,
                model=model,
            ),
        ],
    )


def pricing_config(fixture, relative="pricing.json"):
    return fixture.write_json(
        relative,
        {
            "codex": {
                "commands": {
                    "statusline": {
                        "pricingOverrides": {
                            "gpt-5": {
                                "inputCostPerToken": 0.01,
                                "outputCostPerToken": 0.02,
                                "cacheReadInputTokenCost": 0.005,
                            }
                        }
                    }
                }
            }
        },
    )


def run_provider_lines(fixture, lines, *, args=()):
    payload = b"".join(
        (line if isinstance(line, bytes) else line.encode("utf-8")) + b"\n"
        for line in lines
    )
    return run_command(fixture, [*PROVIDER_BASE, *args], input_bytes=payload)


def provider_replies(testcase, result):
    assert_success(testcase, result)
    lines = stdout_text(result).splitlines()
    return [json.loads(line) for line in lines]


def resource_read_request(request_id, thread_id, model=None):
    thread = {"id": thread_id}
    if model is not None:
        thread["model"] = model
    return {
        "jsonrpc": "2.0",
        "id": request_id,
        "method": "resources/read",
        "params": {
            "uri": RESOURCE_URI,
            "_meta": {
                "com.openai/codex-statusline-state": {"thread": thread}
            },
        },
    }


def read_provider_line(fixture, thread_id, *, model=None, args=(), timeout=5.0):
    process = subprocess.Popen(
        [str(BINARY), *PROVIDER_BASE, *[str(arg) for arg in args]],
        cwd=fixture.root / "cwd",
        env=build_env(fixture),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        bufsize=0,
    )
    replies = queue.Queue()

    def pump():
        try:
            while True:
                raw = process.stdout.readline()
                if not raw:
                    break
                replies.put(raw)
        finally:
            replies.put(None)

    reader = threading.Thread(target=pump, daemon=True)
    reader.start()
    try:
        deadline = time.monotonic() + timeout
        request_id = 1
        while True:
            request = resource_read_request(request_id, thread_id, model)
            try:
                process.stdin.write((compact_json(request) + "\n").encode("utf-8"))
                process.stdin.flush()
            except (BrokenPipeError, OSError) as error:
                raise AssertionError("MCP provider stdin closed") from error
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise AssertionError("Codex statusline remained in the loading state")
            try:
                raw = replies.get(timeout=remaining)
            except queue.Empty as error:
                raise AssertionError("MCP provider did not reply in time") from error
            if raw is None:
                raise AssertionError("MCP provider exited before replying")
            reply = json.loads(raw)
            if reply.get("id") != request_id:
                raise AssertionError(f"unexpected MCP reply id: {reply!r}")
            if "error" in reply:
                raise AssertionError(f"unexpected MCP error: {reply!r}")
            text = reply["result"]["contents"][0]["text"]
            value = json.loads(text)
            if value != LOADING_TEXT:
                return value
            request_id += 1
            time.sleep(0.01)
    finally:
        if process.stdin is not None:
            try:
                process.stdin.close()
            except OSError:
                pass
        try:
            process.wait(timeout=2)
        except subprocess.TimeoutExpired:
            process.kill()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                pass
        reader.join(timeout=5)
        if process.stdout is not None:
            try:
                process.stdout.close()
            except OSError:
                pass


class CodexStatuslineTestCase(unittest.TestCase):
    maxDiff = None

    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.cleanup)
        return fixture


class CodexStatuslineFormatTests(CodexStatuslineTestCase):
    def test_today_text_and_json_formats(self):
        fixture = self.fixture()
        seed_basic(fixture)
        text_result = run_command(fixture, BASE)
        assert_text_output(
            self, text_result, "Codex | Today: 1,280 tokens | Est. $0.00\n"
        )
        json_result = run_command(fixture, [*BASE, "--json"])
        assert_json_output(
            self,
            json_result,
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 10,
                "costUSD": 0.00228875,
                "inputTokens": 1190,
                "outputTokens": 80,
                "reasoningOutputTokens": 5,
                "scope": "today",
                "totalTokens": 1280,
            },
        )

    def test_half_cent_cost_matches_the_report_and_native_statusline(self):
        fixture = self.fixture()
        write_session(
            fixture,
            f"codex/sessions/2025/12/30/rollout-2025-12-30T10-00-00-{SESSION_UUID}.jsonl",
            [
                meta_record("2025-12-30T10:00:00Z", SESSION_UUID),
                usage_record("2025-12-30T10:01:00Z", 60000, 5000),
            ],
        )
        args = [*BASE, "--id", SESSION_UUID]
        result = run_command(fixture, [*args, "--json"])
        assert_success(self, result)
        self.assertEqual(json.loads(stdout_text(result))["costUSD"], 0.125)
        assert_text_output(
            self,
            run_command(fixture, args),
            "Codex | Session: 65,000 tokens | Est. $0.12\n",
        )
        self.assertEqual(
            read_provider_line(fixture, SESSION_UUID),
            "Codex | Est. $0.12 session / $0.00 today | 65,000 tokens",
        )

    def test_session_text_and_json_formats(self):
        fixture = self.fixture()
        seed_basic(fixture)
        session_args = [*BASE, "--id", SESSION_UUID]
        assert_text_output(
            self,
            run_command(fixture, session_args),
            "Codex | Session: 380 tokens | Est. $0.00\n",
        )
        assert_json_output(
            self,
            run_command(fixture, [*session_args, "--json"]),
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 0,
                "costUSD": 0.001175,
                "inputTokens": 300,
                "outputTokens": 80,
                "reasoningOutputTokens": 0,
                "scope": "session",
                "sessionId": SESSION_UUID,
                "totalTokens": 380,
            },
        )
        normalised_ids = (
            f"codex://threads/{SESSION_UUID}",
            f"{SESSION_UUID}.jsonl",
            f"{SESSION_UUID}.zst",
            f"codex://threads/{SESSION_UUID}.jsonl",
        )
        for requested_id in normalised_ids:
            with self.subTest(requested_id=requested_id):
                assert_text_output(
                    self,
                    run_command(
                        fixture,
                        [*BASE, "--id", requested_id, "--no-cost"],
                    ),
                    "Codex | Session: 380 tokens\n",
                )
        physical_yesterday = (
            f"2026/01/01/rollout-2026-01-01T23-00-00-{SESSION_UUID}"
        )
        physical_replacement = (
            f"2026/01/02/rollout-2026-01-02T02-00-00-{SESSION_UUID}_{REPLACEMENT_UUID}"
        )
        for requested_id, expected_tokens in (
            (physical_yesterday, "150"),
            (physical_replacement, "230"),
            (physical_replacement + ".jsonl", "230"),
        ):
            with self.subTest(requested_id=requested_id):
                assert_text_output(
                    self,
                    run_command(
                        fixture,
                        [*BASE, "--id", requested_id, "--no-cost"],
                    ),
                    f"Codex | Session: {expected_tokens} tokens\n",
                )

    def test_range_text_and_json_formats(self):
        fixture = self.fixture()
        seed_basic(fixture)
        assert_text_output(
            self,
            run_command(
                fixture,
                [*BASE, "--since", "20260101", "--until", "20260101"],
            ),
            "Codex | Usage: 150 tokens | Est. $0.00\n",
        )
        assert_text_output(
            self,
            run_command(
                fixture,
                [*BASE, "--since", "20260102", "--until", "20260102"],
            ),
            "Codex | Usage: 1,280 tokens | Est. $0.00\n",
        )
        range_january_first = run_command(
            fixture,
            [
                *BASE,
                "--since",
                "20260101",
                "--until",
                "20260101",
                "--json",
            ],
        )
        assert_json_output(
            self,
            range_january_first,
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 0,
                "costUSD": 0.000625,
                "inputTokens": 100,
                "outputTokens": 50,
                "reasoningOutputTokens": 0,
                "scope": "range",
                "totalTokens": 150,
            },
        )
        assert_json_output(
            self,
            run_command(
                fixture,
                [
                    *BASE,
                    "--since",
                    "20260102",
                    "--until",
                    "20260102",
                    "--json",
                ],
            ),
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 10,
                "costUSD": 0.00228875,
                "inputTokens": 1190,
                "outputTokens": 80,
                "reasoningOutputTokens": 5,
                "scope": "range",
                "totalTokens": 1280,
            },
        )
        assert_json_output(
            self,
            run_command(
                fixture,
                [
                    *BASE,
                    "--since",
                    "20260101",
                    "--until",
                    "20260102",
                    "--json",
                ],
            ),
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 10,
                "costUSD": 0.00291375,
                "inputTokens": 1290,
                "outputTokens": 130,
                "reasoningOutputTokens": 5,
                "scope": "range",
                "totalTokens": 1430,
            },
        )
        open_ended_cases = [
            (["--since", "20260102"], 1280, 0.00228875),
            (["--until", "20260101"], 150, 0.000625),
            (["--since", "2026-01-01", "--until", "2026-01-01"], 150, 0.000625),
        ]
        for bounds, total_tokens, expected_cost in open_ended_cases:
            with self.subTest(bounds=bounds):
                result = run_command(fixture, [*BASE, *bounds, "--json"])
                assert_success(self, result)
                summary = json.loads(stdout_text(result))
                self.assertEqual(summary["scope"], "range")
                self.assertEqual(summary["totalTokens"], total_tokens)
                assert_cost_close(self, summary["costUSD"], expected_cost)
        daily = run_command(
            fixture,
            [
                "--offline",
                "--no-color",
                "--timezone",
                "UTC",
                "codex",
                "daily",
                "--json",
                "--since",
                "20260101",
                "--until",
                "20260101",
            ],
        )
        assert_success(self, daily)
        daily_summary = json.loads(stdout_text(daily))
        summary = json.loads(stdout_text(range_january_first))
        for field, value in daily_summary["totals"].items():
            self.assertEqual(summary[field], value, field)

    def test_cost_formatting_and_pricing_overrides(self):
        fixture = self.fixture()
        seed_basic(fixture)
        config = pricing_config(fixture)
        config_args = ["--config", str(config)]
        today_text = run_command(
            fixture,
            ["--offline", "--no-color", "--timezone", "UTC", *config_args, "codex", "statusline"],
        )
        assert_text_output(
            self, today_text, "Codex | Today: 1,280 tokens | Est. $13.55\n"
        )
        assert_json_output(
            self,
            run_command(
                fixture,
                [
                    "--offline",
                    "--no-color",
                    "--timezone",
                    "UTC",
                    *config_args,
                    "codex",
                    "statusline",
                    "--json",
                ],
            ),
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 10,
                "costUSD": 13.55,
                "inputTokens": 1190,
                "outputTokens": 80,
                "reasoningOutputTokens": 5,
                "scope": "today",
                "totalTokens": 1280,
            },
        )
        session_text = run_command(
            fixture,
            [
                "--offline",
                "--no-color",
                "--timezone",
                "UTC",
                *config_args,
                "codex",
                "statusline",
                "--id",
                SESSION_UUID,
            ],
        )
        assert_text_output(
            self, session_text, "Codex | Session: 380 tokens | Est. $4.60\n"
        )
        session_json = run_command(
            fixture,
            [
                "--offline",
                "--no-color",
                "--timezone",
                "UTC",
                *config_args,
                "codex",
                "statusline",
                "--id",
                SESSION_UUID,
                "--json",
            ],
        )
        assert_json_output(
            self,
            session_json,
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 0,
                "costUSD": 4.6,
                "inputTokens": 300,
                "outputTokens": 80,
                "reasoningOutputTokens": 0,
                "scope": "session",
                "sessionId": SESSION_UUID,
                "totalTokens": 380,
            },
        )
        layered = fixture.write_json(
            "layered.json",
            {
                "defaults": {
                    "pricingOverrides": {
                        "gpt-5": {
                            "inputCostPerToken": 0.5,
                            "outputCostPerToken": 0.6,
                        }
                    }
                },
                "codex": {
                    "defaults": {
                        "pricingOverrides": {
                            "gpt-5": {
                                "inputCostPerToken": 0.2,
                                "outputCostPerToken": 0.3,
                            }
                        }
                    },
                    "commands": {
                        "statusline": {
                            "pricingOverrides": {
                                "gpt-5": {
                                    "inputCostPerToken": 0.01,
                                    "outputCostPerToken": 0.02,
                                    "cacheReadInputTokenCost": 0.005,
                                }
                            }
                        }
                    },
                },
            },
        )
        layered_result = run_command(
            fixture,
            [
                *BASE,
                "--json",
                "--config",
                str(layered),
            ],
        )
        assert_success(self, layered_result)
        assert_cost_close(
            self, json.loads(stdout_text(layered_result))["costUSD"], 13.55
        )

    def test_no_cost_output_omits_costs(self):
        fixture = self.fixture()
        seed_basic(fixture)
        assert_text_output(
            self,
            run_command(fixture, [*BASE, "--no-cost"]),
            "Codex | Today: 1,280 tokens\n",
        )
        assert_text_output(
            self,
            run_command(
                fixture,
                [*BASE, "--id", SESSION_UUID, "--no-cost"],
            ),
            "Codex | Session: 380 tokens\n",
        )
        json_result = run_command(fixture, [*BASE, "--json", "--no-cost"])
        assert_success(self, json_result)
        report = json.loads(stdout_text(json_result))
        self.assertEqual(
            report,
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 10,
                "inputTokens": 1190,
                "outputTokens": 80,
                "reasoningOutputTokens": 5,
                "scope": "today",
                "totalTokens": 1280,
            },
        )
        self.assertNotIn("costUSD", collect_keys(report))

    def test_unpriced_models_mark_incomplete_pricing(self):
        fixture = self.fixture()
        seed_single_usage(fixture, UNKNOWN_MODEL)
        assert_text_output(
            self,
            run_command(fixture, BASE),
            "Codex | Today: 150 tokens | Est. $0.00 (incomplete pricing)\n",
        )
        assert_json_output(
            self,
            run_command(fixture, [*BASE, "--json"]),
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 0,
                "costUSD": 0,
                "inputTokens": 100,
                "outputTokens": 50,
                "reasoningOutputTokens": 0,
                "scope": "today",
                "totalTokens": 150,
                "unpricedModels": [UNKNOWN_MODEL],
            },
        )
        no_cost = run_command(fixture, [*BASE, "--json", "--no-cost"])
        assert_success(self, no_cost)
        no_cost_report = json.loads(stdout_text(no_cost))
        self.assertEqual(no_cost_report["unpricedModels"], [UNKNOWN_MODEL])
        self.assertNotIn("costUSD", collect_keys(no_cost_report))
        assert_text_output(
            self,
            run_command(
                fixture,
                ["--mode", "display", *BASE],
            ),
            "Codex | Today: 150 tokens | Est. $0.00\n",
        )
        display_json = run_command(
            fixture,
            ["--mode", "display", *BASE, "--json"],
        )
        assert_success(self, display_json)
        display_report = json.loads(stdout_text(display_json))
        self.assertNotIn("unpricedModels", display_report)
        self.assertNotIn("estimatedModels", display_report)
        self.assertEqual(display_report["costUSD"], 0)
        calculate_result = run_command(
            fixture,
            ["--mode", "calculate", *BASE, "--json"],
        )
        assert_success(self, calculate_result)
        self.assertEqual(
            json.loads(stdout_text(calculate_result))["unpricedModels"],
            [UNKNOWN_MODEL],
        )

    def test_estimated_models_are_reported_in_json(self):
        fixture = self.fixture()
        seed_single_usage(
            fixture,
            ESTIMATED_MODEL,
            input_tokens=100,
            output_tokens=5,
        )
        expected = {
            "cacheCreationTokens": 0,
            "cacheReadTokens": 0,
            "costUSD": 0.00001039,
            "estimatedModels": [ESTIMATED_MODEL],
            "inputTokens": 100,
            "outputTokens": 5,
            "reasoningOutputTokens": 0,
            "scope": "today",
            "totalTokens": 105,
        }
        expected_text = """{
  "cacheCreationTokens": 0,
  "cacheReadTokens": 0,
  "costUSD": 0.00001039,
  "estimatedModels": [
    "kyma/glm-4.7-flash"
  ],
  "inputTokens": 100,
  "outputTokens": 5,
  "reasoningOutputTokens": 0,
  "scope": "today",
  "totalTokens": 105
}
"""
        assert_json_output(
            self,
            run_command(fixture, [*BASE, "--json"]),
            expected,
            expected_text,
        )
        assert_json_output(
            self,
            run_command(fixture, ["--mode", "calculate", *BASE, "--json"]),
            expected,
            expected_text,
        )
        display_result = run_command(
            fixture,
            ["--mode", "display", *BASE, "--json"],
        )
        assert_success(self, display_result)
        display_report = json.loads(stdout_text(display_result))
        self.assertNotIn("estimatedModels", display_report)
        self.assertEqual(display_report["costUSD"], 0)
        assert_text_output(
            self,
            run_command(fixture, BASE),
            "Codex | Today: 105 tokens | Est. $0.00\n",
        )

    def test_help_lists_standalone_options(self):
        fixture = self.fixture()
        result = run_command(fixture, ["codex", "statusline", "--help"])
        assert_text_output(self, result, CODEX_STATUSLINE_HELP)

    def test_short_aliases_and_equals_forms(self):
        fixture = self.fixture()
        seed_basic(fixture)
        cases = [
            (
                [
                    "-O",
                    "-z",
                    "UTC",
                    "codex",
                    "statusline",
                    "-i",
                    SESSION_UUID,
                    "--no-cost",
                ],
                "Codex | Session: 380 tokens\n",
            ),
            (
                [
                    "codex",
                    "statusline",
                    "--offline",
                    "--timezone=UTC",
                    "--since=20260101",
                    "--until=20260101",
                    "--no-cost",
                ],
                "Codex | Usage: 150 tokens\n",
            ),
            (
                [
                    "codex",
                    "statusline",
                    "--offline",
                    "--timezone",
                    "UTC",
                    f"--id={SESSION_UUID}",
                    "--no-cost",
                ],
                "Codex | Session: 380 tokens\n",
            ),
        ]
        for args, expected in cases:
            with self.subTest(args=args):
                assert_text_output(self, run_command(fixture, args), expected)
        short_json = run_command(fixture, ["-O", "codex", "statusline", "-j"])
        long_json = run_command(fixture, [*BASE, "--json"])
        assert_success(self, short_json)
        assert_success(self, long_json)
        self.assertEqual(stdout_text(short_json), stdout_text(long_json))
        assert_text_output(
            self,
            run_command(
                fixture,
                [
                    "-O",
                    "-z",
                    "UTC",
                    "codex",
                    "statusline",
                    "-s=20260102",
                    "-u=20260102",
                    "--no-cost",
                ],
            ),
            "Codex | Usage: 1,280 tokens\n",
        )

    def test_usage_errors_for_flags_and_values(self):
        fixture = self.fixture()
        cases = [
            (
                ["codex", "statusline", "--bogus"],
                "Unknown codex option '--bogus'",
            ),
            (["codex", "statusline", "--id"], "Missing value for --id"),
            (["codex", "statusline", "--since"], "Missing value for --since"),
            (["codex", "statusline", "--jq"], "Missing value for --jq"),
            (["codex", "statusline", "--speed"], "Missing value for --speed"),
            (
                ["codex", "statusline", "--since", "bad"],
                "Invalid value for --since 'bad'. Expected YYYY-MM-DD or YYYYMMDD.",
            ),
            (
                [
                    "codex",
                    "statusline",
                    "--since",
                    "20260102",
                    "--until",
                    "20260101",
                ],
                "The --since date '20260102' is later than the --until date '20260101'.",
            ),
            (
                ["codex", "statusline", "--timezone", "Bad/Zone"],
                "Invalid value for --timezone 'Bad/Zone'. Expected an IANA timezone name such as UTC or America/New_York, or 'local' for the system timezone.",
            ),
            (
                ["codex", "statusline", "--speed", "warp"],
                "Invalid speed option 'warp'",
            ),
            (
                ["codex", "statusline", "--mode", "bogus"],
                "Invalid cost mode 'bogus'",
            ),
            (
                ["codex", "statusline", "--json=true"],
                "--json does not take a value",
            ),
            (
                ["codex", "statusline", "--last", "1"],
                "The --last option is only available for the daily, weekly, and monthly reports.",
            ),
            (
                ["codex", "statusline", "--sections", "daily"],
                "Unknown codex option '--sections'",
            ),
            (
                ["codex", "statusline", "--all"],
                "Unknown codex option '--all'",
            ),
            (
                ["codex", "statusline", "--by-agent"],
                "Unknown codex option '--by-agent'",
            ),
        ]
        for args, message in cases:
            with self.subTest(args=args):
                assert_usage_error(self, fixture, args, message)

    def test_empty_option_values_are_rejected(self):
        fixture = self.fixture()
        seed_basic(fixture)
        with self.subTest(option="--id"):
            result = run_command(fixture, [*BASE, "--id", ""])
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, b"")
            self.assertEqual(
                stderr_text(result),
                "Error: CliError(\"No Codex session found with ID: \")\n",
            )
        with self.subTest(option="--timezone"):
            assert_usage_error(
                self,
                fixture,
                [
                    "--offline",
                    "--no-color",
                    "codex",
                    "statusline",
                    "--timezone",
                    "",
                ],
                "Invalid value for --timezone ''. Expected an IANA timezone name such as UTC or America/New_York, or 'local' for the system timezone.",
            )

    def test_explicit_config_applies_options_and_flags_override(self):
        fixture = self.fixture()
        seed_basic(fixture)
        config = fixture.write_json(
            "explicit.json",
            {
                "defaults": {
                    "pricingOverrides": {
                        "gpt-5": {
                            "inputCostPerToken": 0.5,
                            "outputCostPerToken": 0.6,
                        }
                    }
                },
                "codex": {
                    "defaults": {
                        "pricingOverrides": {
                            "gpt-5": {
                                "inputCostPerToken": 0.2,
                                "outputCostPerToken": 0.3,
                            }
                        }
                    },
                    "commands": {
                        "statusline": {
                            "pricingOverrides": {
                                "gpt-5": {
                                    "inputCostPerToken": 0.01,
                                    "outputCostPerToken": 0.02,
                                    "cacheReadInputTokenCost": 0.005,
                                }
                            },
                            "timezone": "UTC",
                            "since": "20260102",
                            "until": "20260102",
                            "json": True,
                        }
                    },
                },
            },
        )
        assert_json_output(
            self,
            run_command(
                fixture,
                [
                    "--offline",
                    "--no-color",
                    "--config",
                    str(config),
                    "codex",
                    "statusline",
                ],
            ),
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 10,
                "costUSD": 13.55,
                "inputTokens": 1190,
                "outputTokens": 80,
                "reasoningOutputTokens": 5,
                "scope": "range",
                "totalTokens": 1280,
            },
        )
        assert_json_output(
            self,
            run_command(
                fixture,
                [
                    "--offline",
                    "--no-color",
                    "--config",
                    str(config),
                    "codex",
                    "statusline",
                    "--since",
                    "20260101",
                    "--until",
                    "20260101",
                    "--no-cost",
                ],
            ),
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 0,
                "inputTokens": 100,
                "outputTokens": 50,
                "reasoningOutputTokens": 0,
                "scope": "range",
                "totalTokens": 150,
            },
        )
        discovered = self.fixture()
        seed_basic(discovered)
        discovered.write_json(
            "cwd/.ccusage/ccusage.json",
            {
                "codex": {
                    "commands": {
                        "statusline": {
                            "noCost": True,
                            "timezone": "Asia/Tokyo",
                            "json": True,
                        }
                    }
                }
            },
        )
        discovered_result = run_command(
            discovered, ["--offline", "--no-color", "codex", "statusline"]
        )
        assert_success(self, discovered_result)
        discovered_report = json.loads(stdout_text(discovered_result))
        self.assertEqual(discovered_report["scope"], "today")
        self.assertEqual(discovered_report["totalTokens"], 1430)
        self.assertNotIn("costUSD", collect_keys(discovered_report))

    def test_bad_explicit_config_is_a_usage_error(self):
        fixture = self.fixture()
        config = fixture.write_file("bad.json", "{bad")
        result = run_command(
            fixture,
            [
                "--offline",
                "--no-color",
                "--config",
                str(config),
                "codex",
                "statusline",
            ],
        )
        stderr = stderr_text(result)
        self.assertEqual(result.returncode, 2, stderr)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(
            stderr.startswith(f"Invalid ccusage config: {config}: "), stderr
        )
        self.assertTrue(stderr.endswith(HELP_HINT), stderr)

    @unittest.skipUnless(JQ, "jq is required on PATH")
    def test_jq_filters_statusline_json(self):
        fixture = self.fixture()
        seed_basic(fixture)
        cases = [
            ([*BASE, "--jq", ".totalTokens"], "1280\n"),
            ([*BASE, "--json", "--jq", ".scope"], "\"today\"\n"),
            (
                [*BASE, "--no-cost", "--jq", "has(\"costUSD\")"],
                "false\n",
            ),
            (
                [*BASE, "--id", SESSION_UUID, "--jq", ".sessionId"],
                f"\"{SESSION_UUID}\"\n",
            ),
        ]
        for args, expected in cases:
            with self.subTest(args=args):
                assert_text_output(
                    self,
                    run_command(fixture, args, path=JQ_PATH),
                    expected,
                )
        failed = run_command(fixture, [*BASE, "--jq", "bad("], path=JQ_PATH)
        stderr = stderr_text(failed)
        self.assertEqual(failed.returncode, 1)
        self.assertEqual(failed.stdout, b"")
        self.assertTrue(stderr.startswith("jq:"), stderr)
        self.assertTrue(stderr.endswith('Error: CliError("jq failed")\n'), stderr)



class CodexStatuslineSessionAndWindowTests(CodexStatuslineTestCase):
    def test_empty_usage_and_unknown_session(self):
        fixture = self.fixture()
        fixture.write_file("codex/sessions/.keep", "")
        assert_text_output(
            self,
            run_command(fixture, BASE),
            "Codex | Today: 0 tokens | Est. $0.00\n",
        )
        assert_text_output(
            self,
            run_command(fixture, [*BASE, "--no-cost"]),
            "Codex | Today: 0 tokens\n",
        )
        assert_json_output(
            self,
            run_command(fixture, [*BASE, "--json"]),
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 0,
                "costUSD": 0,
                "inputTokens": 0,
                "outputTokens": 0,
                "reasoningOutputTokens": 0,
                "scope": "today",
                "totalTokens": 0,
            },
        )
        no_cost = run_command(fixture, [*BASE, "--json", "--no-cost"])
        assert_success(self, no_cost)
        self.assertEqual(
            json.loads(stdout_text(no_cost)),
            {
                "cacheCreationTokens": 0,
                "cacheReadTokens": 0,
                "inputTokens": 0,
                "outputTokens": 0,
                "reasoningOutputTokens": 0,
                "scope": "today",
                "totalTokens": 0,
            },
        )
        missing = run_command(fixture, [*BASE, "--id", "missing"])
        self.assertEqual(missing.returncode, 1)
        self.assertEqual(missing.stdout, b"")
        self.assertEqual(
            stderr_text(missing),
            'Error: CliError("No Codex session found with ID: missing")\n',
        )

    def test_current_session_includes_replacement_and_ignores_date_filters(self):
        fixture = self.fixture()
        seed_basic(fixture)
        args = [
            *BASE,
            "--id",
            SESSION_UUID,
            "--since",
            "20990101",
            "--until",
            "20990101",
        ]
        assert_text_output(
            self,
            run_command(fixture, args),
            "Codex | Session: 380 tokens | Est. $0.00\n",
        )
        json_result = run_command(fixture, [*args, "--json"])
        assert_success(self, json_result)
        summary = json.loads(stdout_text(json_result))
        self.assertEqual(summary["scope"], "session")
        self.assertEqual(summary["sessionId"], SESSION_UUID)
        self.assertEqual(summary["totalTokens"], 380)
        assert_cost_close(self, summary["costUSD"], 0.001175)

    def test_today_window_follows_selected_timezone(self):
        fixture = self.fixture()
        seed_basic(fixture)
        assert_text_output(
            self,
            run_command(
                fixture,
                ["--offline", "--no-color", "--timezone", "Asia/Tokyo", "codex", "statusline"],
            ),
            "Codex | Today: 1,430 tokens | Est. $0.00\n",
        )
        json_result = run_command(
            fixture,
            ["--offline", "--no-color", "--timezone", "Asia/Tokyo", "codex", "statusline", "--json"],
        )
        assert_success(self, json_result)
        summary = json.loads(stdout_text(json_result))
        self.assertEqual(summary["scope"], "today")
        self.assertEqual(summary["totalTokens"], 1430)
        self.assertEqual(summary["inputTokens"], 1290)
        self.assertEqual(summary["cacheReadTokens"], 10)
        self.assertEqual(summary["outputTokens"], 130)
        self.assertEqual(summary["reasoningOutputTokens"], 5)
        assert_cost_close(self, summary["costUSD"], 0.00291375)

    def test_dst_day_window_uses_local_midnight(self):
        fixture = self.fixture()
        events = [
            ("2026-03-08T04:30:00Z", 10, 1),
            ("2026-03-08T05:30:00Z", 20, 2),
            ("2026-03-08T06:59:00Z", 30, 3),
            ("2026-03-08T07:00:00Z", 40, 4),
            ("2026-03-09T03:59:00Z", 50, 5),
            ("2026-03-09T04:00:00Z", 60, 6),
        ]
        for index, (timestamp, input_tokens, output_tokens) in enumerate(events):
            write_session(
                fixture,
                f"codex/sessions/2026/03/08/event-{index}.jsonl",
                [
                    meta_record(timestamp, SESSION_UUID),
                    usage_record(timestamp, input_tokens, output_tokens),
                ],
            )
        env = {"CCUSAGE_TEST_NOW": "2026-03-08T12:00:00Z"}
        for timezone, expected_tokens, expected_cost in (
            ("America/New_York", 154, 0.000315),
            ("UTC", 110, 0.000225),
        ):
            with self.subTest(timezone=timezone):
                result = run_command(
                    fixture,
                    [
                        "--offline",
                        "--no-color",
                        "--timezone",
                        timezone,
                        "codex",
                        "statusline",
                        "--json",
                    ],
                    env=env,
                )
                assert_success(self, result)
                summary = json.loads(stdout_text(result))
                self.assertEqual(summary["scope"], "today")
                self.assertEqual(summary["totalTokens"], expected_tokens)
                assert_cost_close(self, summary["costUSD"], expected_cost)
                range_result = run_command(
                    fixture,
                    [
                        "--offline",
                        "--no-color",
                        "--timezone",
                        timezone,
                        "codex",
                        "statusline",
                        "--since",
                        "20260308",
                        "--until",
                        "20260308",
                        "--json",
                    ],
                    env=env,
                )
                assert_success(self, range_result)
                range_summary = json.loads(stdout_text(range_result))
                self.assertEqual(range_summary["scope"], "range")
                self.assertEqual(range_summary["totalTokens"], expected_tokens)

    def test_speed_tiers_and_codex_config_toml(self):
        fixture = self.fixture()
        seed_single_usage(
            fixture,
            "gpt-5.6-sol",
            input_tokens=10000,
            output_tokens=0,
        )
        fixture.write_file("codex/config.toml", "service_tier = 'standard'\n")
        cases = [
            ([], "$0.04"),
            (["--speed", "auto"], "$0.04"),
            (["--speed", "standard"], "$0.04"),
            (["--speed", "flex"], "$0.02"),
            (["--speed", "fast"], "$0.08"),
        ]
        for speed_args, expected_cost in cases:
            with self.subTest(speed_args=speed_args):
                assert_text_output(
                    self,
                    run_command(fixture, [*BASE, *speed_args]),
                    f"Codex | Today: 10,000 tokens | Est. {expected_cost}\n",
                )
        fixture.write_file("codex/config.toml", "service_tier = 'fast'\n")
        assert_text_output(
            self,
            run_command(fixture, BASE),
            "Codex | Today: 10,000 tokens | Est. $0.08\n",
        )
        assert_text_output(
            self,
            run_command(fixture, [*BASE, "--speed", "standard"]),
            "Codex | Today: 10,000 tokens | Est. $0.04\n",
        )
        assert_text_output(
            self,
            run_command(fixture, [*BASE, "--speed", "flex"]),
            "Codex | Today: 10,000 tokens | Est. $0.02\n",
        )
        fixture.write_file(
            "codex/config.toml",
            "service_tier = 'standard'\nprofile = 'work'\n[profiles.work]\nservice_tier = 'flex'\n",
        )
        assert_text_output(
            self,
            run_command(fixture, BASE),
            "Codex | Today: 10,000 tokens | Est. $0.02\n",
        )
        fixture.write_file("codex/config.toml", "service_tier = 'fast")
        assert_text_output(
            self,
            run_command(fixture, BASE),
            "Codex | Today: 10,000 tokens | Est. $0.04\n",
        )
        speed_config = fixture.write_json(
            "speed.json",
            {"codex": {"commands": {"statusline": {"speed": "fast"}}}},
        )
        assert_text_output(
            self,
            run_command(
                fixture,
                [
                    "--offline",
                    "--no-color",
                    "--timezone",
                    "UTC",
                    "--config",
                    str(speed_config),
                    "codex",
                    "statusline",
                ],
            ),
            "Codex | Today: 10,000 tokens | Est. $0.08\n",
        )
        assert_text_output(
            self,
            run_command(
                fixture,
                [
                    "--offline",
                    "--no-color",
                    "--timezone",
                    "UTC",
                    "--config",
                    str(speed_config),
                    "codex",
                    "statusline",
                    "--speed",
                    "standard",
                ],
            ),
            "Codex | Today: 10,000 tokens | Est. $0.04\n",
        )


class CodexStatuslineProviderTests(CodexStatuslineTestCase):
    def test_provider_advertises_statusline_tool_and_resource_contracts(self):
        fixture = self.fixture()
        fixture.write_file("codex/sessions/.keep", "")
        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize"},
            {"jsonrpc": "2.0", "id": 2, "method": "ping"},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/list"},
            {"jsonrpc": "2.0", "id": 4, "method": "resources/list"},
            {"jsonrpc": "2.0", "id": 5, "method": "resources/templates/list"},
            {
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {"name": "ccusage_codex_statusline"},
            },
            {
                "jsonrpc": "2.0",
                "id": 7,
                "method": "resources/read",
                "params": {"uri": RESOURCE_URI},
            },
            {
                "jsonrpc": "2.0",
                "id": 8,
                "method": "resources/read",
                "params": {"uri": "ui://other"},
            },
            {
                "jsonrpc": "2.0",
                "id": 9,
                "method": "resources/read",
                "params": {
                    "uri": RESOURCE_URI,
                    "_meta": {
                        "com.openai/codex-statusline-state": {
                            "thread": {"id": "not-a-uuid"}
                        }
                    },
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {"name": "unknown"},
            },
            {"jsonrpc": "2.0", "id": 11, "method": "unknown"},
        ]
        result = run_provider_lines(
            fixture, [compact_json(request) for request in requests]
        )
        replies = provider_replies(self, result)
        self.assertEqual(len(replies), len(requests))
        self.assertEqual(
            replies[0],
            {
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "capabilities": {"resources": {}, "tools": {}},
                    "protocolVersion": "2025-06-18",
                    "serverInfo": {
                        "name": "ccusage-codex-statusline",
                        "version": "0.0.0",
                    },
                },
            },
        )
        self.assertEqual(
            replies[1],
            {"jsonrpc": "2.0", "id": 2, "result": {}},
        )
        self.assertEqual(
            replies[2],
            {
                "jsonrpc": "2.0",
                "id": 3,
                "result": {"tools": [EXPECTED_STATUSLINE_TOOL]},
            },
        )
        self.assertEqual(
            replies[3],
            {
                "jsonrpc": "2.0",
                "id": 4,
                "result": {
                    "resources": [
                        {
                            "mimeType": "application/json",
                            "name": "Codex usage statusline",
                            "uri": RESOURCE_URI,
                        }
                    ]
                },
            },
        )
        self.assertEqual(
            replies[4],
            {
                "jsonrpc": "2.0",
                "id": 5,
                "result": {"resourceTemplates": []},
            },
        )
        self.assertEqual(
            replies[5],
            {
                "jsonrpc": "2.0",
                "id": 6,
                "result": {
                    "content": [
                        {
                            "text": "Select ccusage Codex usage in Codex's /statusline picker.",
                            "type": "text",
                        }
                    ]
                },
            },
        )
        self.assertEqual(
            replies[6],
            {
                "jsonrpc": "2.0",
                "id": 7,
                "result": {
                    "contents": [
                        {
                            "mimeType": "application/json",
                            "text": "null",
                            "uri": RESOURCE_URI,
                        }
                    ]
                },
            },
        )
        expected_errors = [
            (8, -32602, "Unknown resource URI"),
            (9, -32602, "Invalid Codex thread ID"),
            (10, -32602, "Unknown tool name"),
            (11, -32601, "Method not found"),
        ]
        for reply, (request_id, code, message) in zip(replies[7:], expected_errors):
            self.assertEqual(
                reply,
                {
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "error": {"code": code, "message": message},
                },
            )

    def test_provider_handles_protocol_errors_and_notifications(self):
        fixture = self.fixture()
        fixture.write_file("codex/sessions/.keep", "")
        lines = [
            "{broken-json}",
            compact_json(
                {"jsonrpc": "2.0", "method": "notifications/initialized"}
            ),
            compact_json({"jsonrpc": "2.0", "method": "unknown"}),
            compact_json({"jsonrpc": "1.0", "id": 1, "method": "ping"}),
            compact_json({"jsonrpc": "2.0", "id": True, "method": "ping"}),
            compact_json({"jsonrpc": "2.0", "id": 2, "method": "unknown"}),
            compact_json({"jsonrpc": "2.0", "id": None, "method": "unknown"}),
        ]
        replies = provider_replies(self, run_provider_lines(fixture, lines))
        self.assertEqual(
            replies,
            [
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {"code": -32700, "message": "Parse error"},
                },
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {"code": -32600, "message": "Invalid request"},
                },
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {"code": -32600, "message": "Invalid request"},
                },
                {
                    "jsonrpc": "2.0",
                    "id": 2,
                    "error": {"code": -32601, "message": "Method not found"},
                },
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {"code": -32601, "message": "Method not found"},
                },
            ],
        )

    def test_provider_reports_synthetic_session_today_and_model_labels(self):
        fixture = self.fixture()
        seed_basic(fixture)
        config = pricing_config(fixture)
        cost_line = read_provider_line(
            fixture,
            SESSION_UUID,
            args=(
                "--config",
                str(config),
                "--since",
                "20990101",
                "--until",
                "20990101",
            ),
        )
        self.assertEqual(
            cost_line,
            "Codex | Est. $4.60 session / $13.55 today | 380 tokens",
        )
        model = {
            "display_name": "GPT-5" + chr(9) + "stub" + chr(27) + "[31m",
            "reasoning_level": "high",
        }
        labelled_line = read_provider_line(
            fixture,
            SESSION_UUID,
            model=model,
            args=("--no-cost",),
        )
        escaped_tab = chr(92) + "t"
        escaped_escape = chr(92) + "u{1b}"
        self.assertEqual(
            labelled_line,
            "🤖 GPT-5"
            + escaped_tab
            + "stub"
            + escaped_escape
            + "[31m (high) | Session: 380 tokens | Today: 1,280 tokens",
        )
        tokyo_line = read_provider_line(
            fixture,
            SESSION_UUID,
            args=("--timezone", "Asia/Tokyo", "--no-cost"),
        )
        self.assertEqual(
            tokyo_line,
            "Codex | Session: 380 tokens | Today: 1,430 tokens",
        )
        empty_session_line = read_provider_line(
            fixture,
            "99999999-9999-4999-8999-999999999999",
            args=("--no-cost",),
        )
        self.assertEqual(
            empty_session_line,
            "Codex | Session: 0 tokens | Today: 1,280 tokens",
        )


if __name__ == "__main__":
    unittest.main()
