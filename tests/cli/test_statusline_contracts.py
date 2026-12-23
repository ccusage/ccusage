"""Black-box Claude statusline contract tests derived from the Rust adapter."""

import copy
import json
import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

try:
    BINARY = Path(os.environ["CCUSAGE_BIN"]).resolve(strict=True)
except (KeyError, FileNotFoundError) as exc:
    raise RuntimeError("CCUSAGE_BIN must point at a ccusage binary") from exc

HERMETIC_DIRS = ("cwd", "home", "xdg-config", "xdg-data", "xdg-cache", "tmp")
TEST_NOW = "2026-09-15T12:00:00Z"
DEFAULT_SESSION = "session-now"
FIXED_MTIME_MS = 1_700_000_000_000
DEAD_PIDS = (None, 0, 2_147_483_648, 4_294_967_295)
HELP_HINT = "\nRun 'ccusage --help' for usage.\n"
STATUSLINE_BASE = ["statusline", "--offline", "--no-cache", "--timezone", "UTC"]
CACHE_BASE = ["statusline", "--offline", "--timezone", "UTC", "--cost-source", "cc"]
RENDERED_BASE = (
    "🤖 Sonnet 4 (high) | 💰 $1.23 session / $1.00 today / "
    "$1.00 block (3h 0m left) | 🧠 50,000 (25%)"
)
CACHE_RENDERED = RENDERED_BASE


class Fixture:
    """A temporary synthetic Claude config root detached from host state."""

    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(
            prefix="ccusage-statusline-contracts-"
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
        return self.write_file(relative, json.dumps(value))


def build_env(fixture, env=None, remove_env=()):
    root = fixture.root
    environment = {
        "HOME": str(root / "home"),
        "USERPROFILE": str(root / "home"),
        "XDG_CONFIG_HOME": str(root / "xdg-config"),
        "XDG_DATA_HOME": str(root / "xdg-data"),
        "XDG_CACHE_HOME": str(root / "xdg-cache"),
        "TMPDIR": str(root / "tmp"),
        "CLAUDE_CONFIG_DIR": str(root),
        "TZ": "UTC",
        "NO_COLOR": "1",
        "DO_NOT_TRACK": "1",
        "CCUSAGE_TELEMETRY_DISABLED": "1",
        "CCUSAGE_TEST_NOW": TEST_NOW,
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
    return environment


def run_command(fixture, args, stdin=None, env=None, remove_env=()):
    data = None if stdin is None else stdin.encode("utf-8")
    return subprocess.run(
        [str(BINARY), *[str(arg) for arg in args]],
        cwd=fixture.root / "cwd",
        env=build_env(fixture, env=env, remove_env=remove_env),
        input=data,
        capture_output=True,
        timeout=30,
    )


def run_hook(fixture, args, hook, **kwargs):
    return run_command(fixture, args, stdin=json.dumps(hook, separators=(",", ":")), **kwargs)


def stdout_text(result):
    return result.stdout.decode("utf-8")


def stderr_text(result):
    return result.stderr.decode("utf-8", errors="replace")


def usage_record(
    timestamp="2026-09-15T10:00:00.000Z",
    *,
    session_id=DEFAULT_SESSION,
    message_id="message-a",
    request_id="request-a",
    cost=1.0,
    model="claude-sonnet-4-20250514",
    input_tokens=10,
    output_tokens=2,
    cache_creation_tokens=0,
    cache_read_tokens=0,
    record_type="assistant",
):
    usage = {"input_tokens": input_tokens, "output_tokens": output_tokens}
    if cache_creation_tokens:
        usage["cache_creation_input_tokens"] = cache_creation_tokens
    if cache_read_tokens:
        usage["cache_read_input_tokens"] = cache_read_tokens
    return {
        "type": record_type,
        "timestamp": timestamp,
        "sessionId": session_id,
        "requestId": request_id,
        "costUSD": cost,
        "message": {"id": message_id, "model": model, "usage": usage},
    }


def make_hook(transcript, **overrides):
    hook = {
        "session_id": DEFAULT_SESSION,
        "transcript_path": str(transcript),
        "model": {
            "id": "claude-sonnet-4-20250514",
            "display_name": "Sonnet 4",
        },
        "cost": {"total_cost_usd": 1.23},
        "context_window": {
            "total_input_tokens": 50000,
            "context_window_size": 200000,
        },
        "effort": {"level": "high"},
    }
    hook.update(overrides)
    return hook


def seed_usage(fixture, records=None, relative=None):
    if records is None:
        records = [usage_record()]
    relative = relative or f"projects/project-a/{DEFAULT_SESSION}.jsonl"
    contents = "\n".join(
        record if isinstance(record, str) else json.dumps(record, separators=(",", ":"))
        for record in records
    )
    return fixture.write_file(relative, contents)


def set_modified_ms(path, millis=FIXED_MTIME_MS):
    nanoseconds = millis * 1_000_000
    os.utime(path, ns=(nanoseconds, nanoseconds))


def now_ms():
    return time.time_ns() // 1_000_000


def cache_path(fixture, session_id=DEFAULT_SESSION):
    return fixture.root / "tmp" / "ccusage-semaphore" / f"{session_id}.lock"


def write_cache(fixture, **overrides):
    payload = {
        "date": "2026-01-01T00:00:00.000Z",
        "lastOutput": "CACHED-FRESH",
        "lastUpdateTime": now_ms(),
        "transcriptPath": str(fixture.path(f"projects/project-a/{DEFAULT_SESSION}.jsonl")),
        "transcriptMtime": FIXED_MTIME_MS,
        "isUpdating": False,
        "pid": None,
    }
    payload.update(overrides)
    for key in [key for key, value in list(payload.items()) if value is _OMIT]:
        payload.pop(key)
    path = cache_path(fixture)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload), encoding="utf-8")
    return path, payload


_OMIT = object()


def reset_cache(fixture):
    directory = fixture.root / "tmp" / "ccusage-semaphore"
    if directory.exists():
        for child in directory.iterdir():
            if child.is_file() or child.is_symlink():
                child.unlink()
        directory.rmdir()


def assert_usage_error(testcase, fixture, args, message, stdin=None):
    result = run_command(fixture, args, stdin=stdin)
    stderr = stderr_text(result)
    testcase.assertEqual(result.returncode, 2, (args, stderr))
    testcase.assertEqual(result.stdout, b"", args)
    testcase.assertIn(message, stderr, args)
    testcase.assertTrue(stderr.endswith(HELP_HINT), (args, stderr))


class StatuslineContractTests(unittest.TestCase):
    maxDiff = None

    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.cleanup)
        return fixture

    def test_valid_hook_renders_the_full_status_line(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        result = run_hook(fixture, STATUSLINE_BASE, make_hook(transcript))
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stdout_text(result), RENDERED_BASE + "\n")
        self.assertEqual(stderr_text(result), "")

    def test_empty_and_whitespace_stdin_fail_with_no_input(self):
        fixture = self.fixture()
        seed_usage(fixture)
        for stdin in (None, "", "  \n\t"):
            with self.subTest(stdin=stdin):
                result = run_command(fixture, STATUSLINE_BASE, stdin=stdin)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                stderr = stderr_text(result)
                self.assertIn("No input provided", stderr)
                self.assertTrue(stderr.startswith('Error: CliError("'), stderr)

    def test_malformed_json_and_non_object_hooks_fail(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(transcript)
        cases = [
            ("{", "Invalid input format"),
            ("[]", "Invalid input format"),
            ("null", "Invalid input format"),
            ('"text"', "Invalid input format"),
            (json.dumps(hook) + "x", "trailing characters"),
            (
                '{"session_id":"a","session_id":"b","transcript_path":"x",'
                '"model":{"display_name":"M"}}',
                "duplicate field `session_id`",
            ),
        ]
        for stdin, message in cases:
            with self.subTest(stdin=stdin):
                result = run_command(fixture, STATUSLINE_BASE, stdin=stdin)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                stderr = stderr_text(result)
                self.assertIn(message, stderr, stdin)
                self.assertTrue(stderr.startswith("Error: CliError("), stderr)

    def test_required_hook_fields_missing_fail(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(transcript)
        missing_cases = []
        for field in ("session_id", "transcript_path", "model"):
            candidate = copy.deepcopy(hook)
            candidate.pop(field)
            missing_cases.append((field, candidate))
        candidate = copy.deepcopy(hook)
        candidate["model"] = {}
        missing_cases.append(("display_name", candidate))
        candidate = copy.deepcopy(hook)
        candidate["cost"] = {}
        missing_cases.append(("total_cost_usd", candidate))
        candidate = copy.deepcopy(hook)
        candidate["context_window"] = {"context_window_size": 200000}
        missing_cases.append(("total_input_tokens", candidate))
        candidate = copy.deepcopy(hook)
        candidate["context_window"] = {"total_input_tokens": 1}
        missing_cases.append(("context_window_size", candidate))
        candidate = copy.deepcopy(hook)
        candidate["effort"] = {}
        missing_cases.append(("level", candidate))
        for field, candidate in missing_cases:
            with self.subTest(field=field):
                result = run_hook(fixture, STATUSLINE_BASE, candidate)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                stderr = stderr_text(result)
                self.assertIn(f"Invalid input format: missing field `{field}`", stderr)
                self.assertTrue(stderr.startswith("Error: CliError("), stderr)

    def test_wrong_hook_field_types_fail(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(transcript)
        cases = []
        candidate = copy.deepcopy(hook)
        candidate["model"] = None
        cases.append(("model null", candidate, "HookModel"))
        for field in ("session_id", "transcript_path"):
            candidate = copy.deepcopy(hook)
            candidate[field] = 5
            cases.append((field, candidate, "expected a string"))
        candidate = copy.deepcopy(hook)
        candidate["model"]["id"] = 5
        cases.append(("model.id int", candidate, "expected a string"))
        candidate = copy.deepcopy(hook)
        candidate["cost"]["total_cost_usd"] = "x"
        cases.append(("cost string", candidate, "expected f64"))
        candidate = copy.deepcopy(hook)
        candidate["context_window"]["total_input_tokens"] = -1
        cases.append(("context negative", candidate, "expected u64"))
        candidate = copy.deepcopy(hook)
        candidate["context_window"]["total_input_tokens"] = 50000.0
        cases.append(("context float", candidate, "expected u64"))
        candidate = copy.deepcopy(hook)
        candidate["context_window"]["context_window_size"] = "100"
        cases.append(("context size string", candidate, "expected u64"))
        candidate = copy.deepcopy(hook)
        candidate["effort"]["level"] = 5
        cases.append(("effort level int", candidate, "expected a string"))
        for name, candidate, detail in cases:
            with self.subTest(name=name):
                result = run_hook(fixture, STATUSLINE_BASE, candidate)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                stderr = stderr_text(result)
                self.assertIn("Invalid input format", stderr)
                self.assertIn(detail, stderr)

    def test_unknown_hook_fields_and_whitespace_are_ignored(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(transcript)
        hook["unknown_top"] = {"nested": True}
        hook["model"]["extra"] = "x"
        hook["cost"]["extra"] = True
        hook["context_window"]["extra"] = 1
        hook["effort"]["extra"] = "x"
        stdin = "\n  " + json.dumps(hook, indent=2) + "\n "
        result = run_command(fixture, STATUSLINE_BASE, stdin=stdin)
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stdout_text(result), RENDERED_BASE + "\n")

    def test_null_optional_hook_fields_are_accepted(self):
        fixture = self.fixture()
        transcript = seed_usage(
            fixture,
            [usage_record(input_tokens=1234, output_tokens=2)],
        )
        hook = make_hook(
            transcript,
            model={"id": None, "display_name": "Sonnet 4"},
            cost=None,
            context_window=None,
            effort=None,
        )
        args = [*STATUSLINE_BASE, "--cost-source", "cc"]
        result = run_hook(fixture, args, hook)
        expected = (
            "🤖 Sonnet 4 | 💰 N/A session / $1.00 today / "
            "$1.00 block (3h 0m left) | 🧠 1,234 (1%)\n"
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stdout_text(result), expected)

    def test_effort_level_is_appended_only_when_non_empty(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        cases = [
            (_OMIT, "🤖 Sonnet 4 |"),
            (None, "🤖 Sonnet 4 |"),
            ({"level": ""}, "🤖 Sonnet 4 |"),
            ({"level": "high"}, "🤖 Sonnet 4 (high) |"),
            ({"level": "max"}, "🤖 Sonnet 4 (max) |"),
        ]
        for effort, prefix in cases:
            with self.subTest(effort=effort):
                hook = make_hook(transcript)
                if effort is _OMIT:
                    hook.pop("effort")
                else:
                    hook["effort"] = effort
                result = run_hook(fixture, STATUSLINE_BASE, hook)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertTrue(stdout_text(result).startswith(prefix), stdout_text(result))

    def test_cost_is_formatted_as_two_decimal_currency(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        for cost, formatted in [(2, "$2.00"), (-1.25, "$-1.25"), (1234.5, "$1234.50")]:
            with self.subTest(cost=cost):
                hook = make_hook(transcript, cost={"total_cost_usd": cost})
                args = [*STATUSLINE_BASE, "--cost-source", "cc"]
                result = run_hook(fixture, args, hook)
                output = stdout_text(result)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertIn(f"💰 {formatted} session / $1.00 today", output)
                self.assertIn("$1.00 block (3h 0m left) | 🧠 50,000 (25%)", output)

    def test_missing_transcript_and_missing_context_render_na(self):
        fixture = self.fixture()
        missing = fixture.path("missing.jsonl")
        hook = make_hook(
            missing,
            model={"id": "claude-sonnet-4-20250514", "display_name": "M"},
            cost=None,
            context_window=None,
            effort=None,
        )
        result = run_hook(fixture, STATUSLINE_BASE, hook)
        expected = (
            "🤖 M | 💰 N/A session / $0.00 today / No active block | 🧠 N/A\n"
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stdout_text(result), expected)
        empty_path_hook = make_hook("", model={"display_name": "M"})
        empty_path_hook["transcript_path"] = ""
        result = run_hook(fixture, STATUSLINE_BASE, empty_path_hook)
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(
            stdout_text(result),
            "🤖 M (high) | 💰 $1.23 session / $0.00 today / No active block | "
            "🧠 50,000 (25%)\n",
        )

    def test_context_percentage_rounding_and_large_values(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        cases = [
            (0, 200000, "🧠 0 (0%)"),
            (999, 200000, "🧠 999 (0%)"),
            (1000, 200000, "🧠 1,000 (1%)"),
            (1001, 200000, "🧠 1,001 (1%)"),
            (1500, 200000, "🧠 1,500 (1%)"),
            (2500, 200000, "🧠 2,500 (1%)"),
            (3000, 200000, "🧠 3,000 (2%)"),
            (99999, 200000, "🧠 99,999 (50%)"),
            (199999, 200000, "🧠 199,999 (100%)"),
            (1234567, 2000000, "🧠 1,234,567 (62%)"),
            (
                18446744073709551615,
                18446744073709551615,
                "🧠 18,446,744,073,709,551,615 (100%)",
            ),
            (
                18446744073709551615,
                1,
                "🧠 18,446,744,073,709,551,615 (18446744073709551615%)",
            ),
            (5, 0, "🧠 5 (0%)"),
            (5, 1, "🧠 5 (500%)"),
        ]
        for tokens, size, expected in cases:
            with self.subTest(tokens=tokens, size=size):
                hook = make_hook(
                    transcript,
                    context_window={
                        "total_input_tokens": tokens,
                        "context_window_size": size,
                    },
                )
                result = run_hook(fixture, STATUSLINE_BASE, hook)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertIn(expected, stdout_text(result))

    def test_context_colour_follows_thresholds_and_ansi_escapes(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        cases = [
            ([], 0, 200000, "(\x1b[32m0%\x1b[0m)"),
            ([], 50000, 200000, "(\x1b[32m25%\x1b[0m)"),
            ([], 100000, 200000, "(\x1b[33m50%\x1b[0m)"),
            ([], 159999, 200000, "(\x1b[31m80%\x1b[0m)"),
            ([], 160000, 200000, "(\x1b[31m80%\x1b[0m)"),
            (
                ["--context-low-threshold", "0", "--context-medium-threshold", "100"],
                0,
                200000,
                "(\x1b[33m0%\x1b[0m)",
            ),
            (
                ["--context-low-threshold", "0", "--context-medium-threshold", "100"],
                199999,
                200000,
                "(\x1b[31m100%\x1b[0m)",
            ),
            (
                ["--context-low-threshold", "50", "--context-medium-threshold", "80"],
                99999,
                200000,
                "(\x1b[33m50%\x1b[0m)",
            ),
            (
                ["--context-low-threshold", "100", "--context-medium-threshold", "101"],
                1,
                1,
                "(\x1b[33m100%\x1b[0m)",
            ),
        ]
        for flags, tokens, size, expected in cases:
            with self.subTest(flags=flags, tokens=tokens, size=size):
                hook = make_hook(
                    transcript,
                    context_window={
                        "total_input_tokens": tokens,
                        "context_window_size": size,
                    },
                )
                args = [
                    "--color",
                    *STATUSLINE_BASE,
                    *flags,
                ]
                result = run_hook(fixture, args, hook, remove_env=("NO_COLOR",))
                output = stdout_text(result)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertIn(expected, output)

    def test_colour_environment_and_no_color_controls(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(transcript)
        cases = [
            (["--color"], None, ("NO_COLOR",), True),
            (["--color"], {"NO_COLOR": "1"}, (), False),
            (["--color"], {"NO_COLOR": ""}, (), False),
            (["--no-color"], None, ("NO_COLOR",), False),
            ([], {"FORCE_COLOR": "1"}, ("NO_COLOR",), True),
            (["--no-color"], {"FORCE_COLOR": "1"}, ("NO_COLOR",), False),
            ([], {"FORCE_COLOR": "1", "NO_COLOR": "1"}, (), False),
        ]
        for root_flags, env, remove_env, coloured in cases:
            with self.subTest(root_flags=root_flags, env=env):
                result = run_hook(
                    fixture,
                    [*root_flags, *STATUSLINE_BASE],
                    hook,
                    env=env,
                    remove_env=remove_env,
                )
                output = stdout_text(result)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual("\x1b[" in output, coloured, output)
                if coloured:
                    self.assertIn("\x1b[32m25%\x1b[0m", output)

    def test_threshold_and_refresh_interval_flag_limits(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(transcript)
        valid_cases = [
            ["--context-low-threshold", "0", "--context-medium-threshold", "1"],
            ["--context-low-threshold", "254", "--context-medium-threshold", "255"],
            ["--context-low-threshold", "100", "--context-medium-threshold", "101"],
            ["--context-low-threshold", "50", "--context-medium-threshold", "255"],
            ["--refresh-interval", "0"],
            ["--refresh-interval=18446744073709551615"],
        ]
        for flags in valid_cases:
            with self.subTest(flags=flags):
                result = run_hook(fixture, [*STATUSLINE_BASE, *flags], hook)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stdout_text(result), RENDERED_BASE + "\n")
        for args, message in [
            (
                ["statusline", "--offline", "--no-cache", "--context-low-threshold=256"],
                "Invalid value for --context-low-threshold",
            ),
            (
                ["statusline", "--offline", "--no-cache", "--context-medium-threshold=256"],
                "Invalid value for --context-medium-threshold",
            ),
            (
                [
                    "statusline",
                    "--offline",
                    "--no-cache",
                    "--context-low-threshold=255",
                ],
                "Context low threshold (255) must be less than medium threshold (80)",
            ),
            (
                [
                    "statusline",
                    "--offline",
                    "--no-cache",
                    "--context-low-threshold=0",
                    "--context-medium-threshold=0",
                ],
                "Context low threshold (0) must be less than medium threshold (0)",
            ),
            (
                ["statusline", "--offline", "--no-cache", "--refresh-interval=-1"],
                "Invalid value for --refresh-interval",
            ),
            (
                ["statusline", "--offline", "--no-cache", "--refresh-interval=x"],
                "Invalid value for --refresh-interval",
            ),
            (
                [
                    "statusline",
                    "--offline",
                    "--no-cache",
                    "--refresh-interval=18446744073709551616",
                ],
                "Invalid value for --refresh-interval",
            ),
        ]:
            with self.subTest(args=args):
                assert_usage_error(self, fixture, args, message, stdin=json.dumps(hook))

    def test_statusline_accepts_both_namespaces_and_debug_positions(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(transcript)
        expected = RENDERED_BASE + "\n"
        for args in [
            STATUSLINE_BASE,
            ["claude", *STATUSLINE_BASE],
            ["--debug", *STATUSLINE_BASE],
            [*STATUSLINE_BASE, "--debug"],
            ["-d", *STATUSLINE_BASE],
        ]:
            with self.subTest(args=args):
                result = run_hook(fixture, args, hook)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stdout_text(result), expected)
                if "--debug" in args or "-d" in args:
                    self.assertIn("Scanning Claude data directories", stderr_text(result))
                else:
                    self.assertEqual(stderr_text(result), "")

    def test_root_only_flags_after_statusline_are_rejected(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(transcript)
        for flag in (["--color"], ["--no-color"], ["--mode", "display"]):
            with self.subTest(flag=flag):
                result = run_hook(fixture, [*STATUSLINE_BASE, *flag], hook)
                stderr = stderr_text(result)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(f"Unknown statusline option '{flag[0]}'", stderr)
                self.assertTrue(stderr.endswith(HELP_HINT), stderr)

    def test_cost_source_auto_cc_ccusage_both_and_mode_precedence(self):
        fixture = self.fixture()
        model = "statusline-cost-model"
        transcript = seed_usage(
            fixture,
            [
                usage_record(
                    cost=5.0,
                    model=model,
                    input_tokens=1_000_000,
                    output_tokens=2,
                )
            ],
        )
        config = fixture.write_json(
            "pricing.json",
            {
                "defaults": {"mode": "calculate"},
                "commands": {
                    "statusline": {
                        "costSource": "both",
                        "pricingOverrides": {
                            model: {
                                "inputCostPerToken": 0.000001,
                                "outputCostPerToken": 0.000002,
                            }
                        },
                    }
                },
            },
        )
        hook = make_hook(
            transcript,
            model={"id": model, "display_name": "Cost Model"},
        )
        cases = [
            ("auto", True, "💰 $1.23 session"),
            ("auto", False, "💰 $5.00 session"),
            ("cc", True, "💰 $1.23 session"),
            ("cc", False, "💰 N/A session"),
            ("ccusage", True, "💰 $5.00 session"),
            ("ccusage", False, "💰 $5.00 session"),
            ("both", True, "💰 ($1.23 cc / $5.00 ccusage) session"),
            ("both", False, "💰 (N/A cc / $5.00 ccusage) session"),
        ]
        for source, has_cost, expected in cases:
            with self.subTest(source=source, has_cost=has_cost):
                candidate = copy.deepcopy(hook)
                if not has_cost:
                    candidate["cost"] = None
                args = [*STATUSLINE_BASE, "--cost-source", source]
                result = run_hook(fixture, args, candidate)
                output = stdout_text(result)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertIn(expected, output)
                self.assertIn("$5.00 today / $5.00 block (3h 0m left)", output)
                self.assertIn("🧠 50,000 (25%)", output)
        calculated = run_hook(
            fixture,
            [
                "--mode",
                "calculate",
                *STATUSLINE_BASE,
                "--cost-source",
                "ccusage",
                "--config",
                str(config),
            ],
            hook,
        )
        self.assertEqual(calculated.returncode, 0, stderr_text(calculated))
        self.assertEqual(
            stdout_text(calculated),
            "🤖 Cost Model (high) | 💰 $1.00 session / $1.00 today / "
            "$1.00 block (3h 0m left) | 🧠 50,000 (25%)\n",
        )
        configured = run_hook(
            fixture,
            [*STATUSLINE_BASE, "--config", str(config)],
            hook,
        )
        self.assertEqual(configured.returncode, 0, stderr_text(configured))
        self.assertIn("💰 ($1.23 cc / $1.00 ccusage) session", stdout_text(configured))
        overridden = run_hook(
            fixture,
            ["--mode", "display", *STATUSLINE_BASE, "--config", str(config)],
            hook,
        )
        self.assertEqual(overridden.returncode, 0, stderr_text(overridden))
        self.assertIn("💰 ($1.23 cc / $5.00 ccusage) session", stdout_text(overridden))
        self.assertIn("$5.00 today / $5.00 block (3h 0m left)", stdout_text(overridden))

    def test_cost_source_both_with_no_history(self):
        fixture = self.fixture()
        missing = fixture.path("missing.jsonl")
        hook = make_hook(
            missing,
            model={"display_name": "M"},
            cost=None,
            context_window=None,
            effort=None,
        )
        for source, expected in [
            ("auto", "💰 N/A session / $0.00 today / No active block | 🧠 N/A"),
            ("cc", "💰 N/A session / $0.00 today / No active block | 🧠 N/A"),
            (
                "ccusage",
                "💰 N/A session / $0.00 today / No active block | 🧠 N/A",
            ),
            (
                "both",
                "💰 (N/A cc / N/A ccusage) session / $0.00 today / No active block | 🧠 N/A",
            ),
        ]:
            with self.subTest(source=source):
                result = run_hook(
                    fixture,
                    [*STATUSLINE_BASE, "--cost-source", source],
                    hook,
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertIn(expected, stdout_text(result))

    def test_timezone_and_short_alias_select_today_window(self):
        fixture = self.fixture()
        transcript = seed_usage(
            fixture,
            [
                usage_record(
                    "2026-09-14T00:30:00.000Z",
                    message_id="msg-a",
                    request_id="req-a",
                    cost=1.0,
                ),
                usage_record(
                    "2026-09-14T16:00:00.000Z",
                    message_id="msg-b",
                    request_id="req-b",
                    cost=2.0,
                ),
                usage_record(
                    "2026-09-14T20:30:00.000Z",
                    message_id="msg-c",
                    request_id="req-c",
                    cost=4.0,
                ),
            ],
        )
        hook = make_hook(
            transcript,
            model={"display_name": "M"},
            effort=None,
        )
        cases = [
            (
                ["statusline", "--offline", "--no-cache", "--timezone", "UTC"],
                "$7.00 today",
            ),
            (
                ["statusline", "--offline", "--no-cache", "--timezone", "Asia/Tokyo"],
                "$6.00 today",
            ),
            (
                ["statusline", "--offline", "--no-cache", "-z", "Asia/Tokyo"],
                "$6.00 today",
            ),
            (
                ["statusline", "--offline", "--no-cache"],
                "$7.00 today",
            ),
        ]
        for args, expected_today in cases:
            with self.subTest(args=args):
                result = run_hook(
                    fixture,
                    args,
                    hook,
                    env={"CCUSAGE_TEST_NOW": "2026-09-14T23:30:00Z"},
                )
                output = stdout_text(result)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertIn(expected_today, output)
                self.assertIn("No active block | 🧠 50,000 (25%)", output)

    def test_visual_burn_rate_modes_and_thresholds(self):
        fixture = self.fixture()
        for total_tokens, emoji, label in [
            (119999, "🟢", "Normal"),
            (120000, "⚠️", "Moderate"),
            (299999, "⚠️", "Moderate"),
            (300000, "🚨", "High"),
        ]:
            half = total_tokens // 2
            transcript = seed_usage(
                fixture,
                [
                    usage_record(
                        "2026-09-15T10:00:00.000Z",
                        message_id="msg-a",
                        request_id="req-a",
                        cost=1.25,
                        input_tokens=half,
                        output_tokens=0,
                    ),
                    usage_record(
                        "2026-09-15T11:00:00.000Z",
                        message_id="msg-b",
                        request_id="req-b",
                        cost=1.25,
                        input_tokens=total_tokens - half,
                        output_tokens=0,
                    ),
                ],
            )
            hook = make_hook(transcript)
            for mode, suffix in [
                ("off", ""),
                ("emoji", f" {emoji}"),
                ("text", f" ({label})"),
                ("emoji-text", f" {emoji} ({label})"),
            ]:
                with self.subTest(total_tokens=total_tokens, mode=mode):
                    result = run_hook(
                        fixture,
                        [*STATUSLINE_BASE, "--visual-burn-rate", mode],
                        hook,
                    )
                    expected = (
                        "🤖 Sonnet 4 (high) | 💰 $1.23 session / $2.50 today / "
                        "$2.50 block (3h 0m left) | 🔥 $2.50/hr"
                        f"{suffix} | 🧠 50,000 (25%)\n"
                    )
                    self.assertEqual(result.returncode, 0, stderr_text(result))
                    self.assertEqual(stdout_text(result), expected)

    def test_visual_burn_rate_config_and_invalid_values(self):
        fixture = self.fixture()
        half = 60000
        transcript = seed_usage(
            fixture,
            [
                usage_record(
                    message_id="msg-a",
                    request_id="req-a",
                    cost=1.25,
                    input_tokens=half,
                    output_tokens=0,
                ),
                usage_record(
                    "2026-09-15T11:00:00.000Z",
                    message_id="msg-b",
                    request_id="req-b",
                    cost=1.25,
                    input_tokens=half,
                    output_tokens=0,
                ),
            ],
        )
        hook = make_hook(transcript)
        config = fixture.write_json(
            "burn.json",
            {"commands": {"statusline": {"visualBurnRate": "emoji-text"}}},
        )
        configured = run_hook(
            fixture,
            [*STATUSLINE_BASE, "--config", str(config)],
            hook,
        )
        self.assertEqual(configured.returncode, 0, stderr_text(configured))
        self.assertIn("🔥 $2.50/hr ⚠️ (Moderate) |", stdout_text(configured))
        overridden = run_hook(
            fixture,
            [
                *STATUSLINE_BASE,
                "--config",
                str(config),
                "--visual-burn-rate",
                "off",
            ],
            hook,
        )
        self.assertEqual(overridden.returncode, 0, stderr_text(overridden))
        self.assertIn("🔥 $2.50/hr | 🧠 50,000 (25%)", stdout_text(overridden))
        for value in ("emoji_text", "loud"):
            with self.subTest(value=value):
                assert_usage_error(
                    self,
                    fixture,
                    [*STATUSLINE_BASE, "--visual-burn-rate", value],
                    f"Invalid visual burn rate '{value}'",
                    stdin=json.dumps(hook),
                )
        assert_usage_error(
            self,
            fixture,
            [*STATUSLINE_BASE, "--cost-source", "bogus"],
            "Invalid cost source 'bogus'",
            stdin=json.dumps(hook),
        )

    def test_model_label_alias_matches_display_name_only(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        config = fixture.write_json(
            "aliases.json",
            {
                "commands": {
                    "statusline": {
                        "modelLabelAliases": {
                            "Sonnet 4": "Short",
                            "claude-sonnet-4-20250514": "IdAlias",
                        }
                    }
                }
            },
        )
        cases = [
            (
                {"id": "claude-sonnet-4-20250514", "display_name": "Sonnet 4"},
                "high",
                "🤖 Short (high) |",
            ),
            (
                {"id": "Sonnet 4", "display_name": "Other"},
                "high",
                "🤖 Other (high) |",
            ),
            (
                {"id": "claude-sonnet-4-20250514", "display_name": "Unmatched"},
                None,
                "🤖 Unmatched |",
            ),
        ]
        for model, effort, prefix in cases:
            with self.subTest(model=model, effort=effort):
                hook = make_hook(transcript, model=model)
                if effort is None:
                    hook.pop("effort")
                result = run_hook(
                    fixture,
                    [*STATUSLINE_BASE, "--config", str(config)],
                    hook,
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertTrue(stdout_text(result).startswith(prefix), stdout_text(result))

    def test_max_context_overrides_apply_to_transcript_context(self):
        fixture = self.fixture()
        model = "statusline-context-model"
        transcript = seed_usage(
            fixture,
            [
                usage_record(
                    model=model,
                    input_tokens=100000,
                    output_tokens=2,
                )
            ],
        )
        base_hook = make_hook(
            transcript,
            model={"id": model, "display_name": "M"},
            context_window=None,
        )
        cases = [
            ("default unknown model", None, base_hook, "🧠 100,000 (50%)"),
            (
                "override 400000",
                {"commands": {"statusline": {"pricingOverrides": {model: {"maxInputTokens": 400000}}}}},
                base_hook,
                "🧠 100,000 (25%)",
            ),
            (
                "override 1000000",
                {"commands": {"statusline": {"pricingOverrides": {model: {"maxInputTokens": 1000000}}}}},
                base_hook,
                "🧠 100,000 (10%)",
            ),
            (
                "commands override wins over defaults",
                {
                    "defaults": {"pricingOverrides": {model: {"maxInputTokens": 500000}}},
                    "commands": {"statusline": {"pricingOverrides": {model: {"maxInputTokens": 400000}}}},
                },
                base_hook,
                "🧠 100,000 (25%)",
            ),
            (
                "defaults rate merges with command limit",
                {
                    "defaults": {"pricingOverrides": {model: {"inputCostPerToken": 0.000001}}},
                    "commands": {"statusline": {"pricingOverrides": {model: {"maxInputTokens": 400000}}}},
                },
                base_hook,
                "🧠 100,000 (25%)",
            ),
            (
                "hook context wins over override",
                {"commands": {"statusline": {"pricingOverrides": {model: {"maxInputTokens": 400000}}}}},
                {
                    **base_hook,
                    "context_window": {
                        "total_input_tokens": 50000,
                        "context_window_size": 100000,
                    },
                },
                "🧠 50,000 (50%)",
            ),
        ]
        for name, config_body, hook, expected in cases:
            with self.subTest(name=name):
                args = [*STATUSLINE_BASE]
                if config_body is not None:
                    config = fixture.write_json(f"context-{name.replace(' ', '-')}.json", config_body)
                    args.extend(["--config", str(config)])
                result = run_hook(fixture, args, hook)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertIn(expected, stdout_text(result))

    def test_published_context_limit_and_rate_only_override_keep_limit(self):
        fixture = self.fixture()
        model = "claude-opus-4-8"
        transcript = seed_usage(
            fixture,
            [
                usage_record(
                    "2026-09-15T10:00:00.000Z",
                    model=model,
                    input_tokens=100000,
                    output_tokens=2,
                )
            ],
        )
        hook = make_hook(
            transcript,
            model={"id": model, "display_name": "Opus"},
            context_window=None,
        )
        published = run_hook(fixture, STATUSLINE_BASE, hook)
        self.assertEqual(published.returncode, 0, stderr_text(published))
        self.assertIn("🧠 100,000 (10%)", stdout_text(published))
        rate_config = fixture.write_json(
            "rate-only.json",
            {
                "commands": {
                    "statusline": {
                        "pricingOverrides": {
                            model: {
                                "inputCostPerToken": 0.00005,
                                "outputCostPerToken": 0.00005,
                            }
                        }
                    }
                }
            },
        )
        rate_only = run_hook(
            fixture,
            [*STATUSLINE_BASE, "--config", str(rate_config)],
            hook,
        )
        self.assertEqual(rate_only.returncode, 0, stderr_text(rate_only))
        self.assertIn("🧠 100,000 (10%)", stdout_text(rate_only))

        sonnet = "claude-sonnet-4-20250514"
        sonnet_transcript = seed_usage(
            fixture,
            [
                usage_record(
                    model=sonnet,
                    input_tokens=100000,
                    output_tokens=2,
                )
            ],
        )
        sonnet_hook = make_hook(
            sonnet_transcript,
            model={"id": sonnet, "display_name": "Sonnet"},
            context_window=None,
        )
        limit_config = fixture.write_json(
            "limit-only.json",
            {
                "commands": {
                    "statusline": {
                        "pricingOverrides": {sonnet: {"maxInputTokens": 400000}}
                    }
                }
            },
        )
        base_calc = run_hook(
            fixture,
            [
                "--mode",
                "calculate",
                *STATUSLINE_BASE,
                "--cost-source",
                "ccusage",
            ],
            sonnet_hook,
        )
        limit_calc = run_hook(
            fixture,
            [
                "--mode",
                "calculate",
                *STATUSLINE_BASE,
                "--cost-source",
                "ccusage",
                "--config",
                str(limit_config),
            ],
            sonnet_hook,
        )
        self.assertEqual(base_calc.returncode, 0, stderr_text(base_calc))
        self.assertEqual(limit_calc.returncode, 0, stderr_text(limit_calc))
        self.assertIn("🧠 100,000 (50%)", stdout_text(base_calc))
        self.assertIn("🧠 100,000 (25%)", stdout_text(limit_calc))
        base_session = stdout_text(base_calc).split(" | ")[1]
        limit_session = stdout_text(limit_calc).split(" | ")[1]
        self.assertEqual(base_session, limit_session)

    def test_discovered_config_thresholds_merge_and_drop_conflicts(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(
            transcript,
            context_window={
                "total_input_tokens": 120000,
                "context_window_size": 200000,
            },
        )
        discovered = fixture.write_json(
            "ccusage.json",
            {"commands": {"statusline": {"contextLowThreshold": 85}}},
        )
        merged = run_hook(
            fixture,
            ["--color", *STATUSLINE_BASE, "--context-medium-threshold", "95"],
            hook,
            remove_env=("NO_COLOR",),
        )
        self.assertEqual(merged.returncode, 0, stderr_text(merged))
        self.assertEqual(stderr_text(merged), "")
        self.assertIn("\x1b[32m60%\x1b[0m", stdout_text(merged))

        fixture.write_json(
            "ccusage.json",
            {"commands": {"statusline": {"contextLowThreshold": 80}}},
        )
        dropped = run_hook(
            fixture,
            ["--color", *STATUSLINE_BASE],
            hook,
            remove_env=("NO_COLOR",),
        )
        self.assertEqual(dropped.returncode, 0, stderr_text(dropped))
        self.assertIn("\x1b[33m60%\x1b[0m", stdout_text(dropped))
        stderr = stderr_text(dropped)
        self.assertIn(
            f"commands.statusline.contextLowThreshold",
            stderr,
        )
        self.assertIn(str(discovered), stderr)
        self.assertIn(
            "Context low threshold (80) must be less than medium threshold (80)",
            stderr,
        )
        silent = run_hook(
            fixture,
            ["--color", *STATUSLINE_BASE],
            hook,
            env={"LOG_LEVEL": "0"},
            remove_env=("NO_COLOR",),
        )
        self.assertEqual(silent.returncode, 0, stderr_text(silent))
        self.assertEqual(stderr_text(silent), "")
        self.assertIn("\x1b[33m60%\x1b[0m", stdout_text(silent))

    def test_discovered_config_fails_open_while_explicit_config_is_strict(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        hook = make_hook(transcript)
        expected = RENDERED_BASE + "\n"
        discovered = fixture.write_file("ccusage.json", "{bad")
        malformed = run_hook(fixture, STATUSLINE_BASE, hook)
        self.assertEqual(malformed.returncode, 0, stderr_text(malformed))
        self.assertEqual(stdout_text(malformed), expected)
        stderr = stderr_text(malformed)
        self.assertIn("WARN Invalid ccusage config:", stderr)
        self.assertIn(str(discovered), stderr)
        self.assertIn("key must be a string", stderr)
        silent = run_hook(
            fixture,
            STATUSLINE_BASE,
            hook,
            env={"LOG_LEVEL": "0"},
        )
        self.assertEqual(silent.returncode, 0, stderr_text(silent))
        self.assertEqual(stdout_text(silent), expected)
        self.assertEqual(stderr_text(silent), "")

        fixture.write_json(
            "ccusage.json",
            {
                "commands": {
                    "statusline": {
                        "bogusKey": True,
                        "modelLabelAliases": {"Sonnet 4": "Alias"},
                    }
                }
            },
        )
        unknown = run_hook(fixture, STATUSLINE_BASE, hook)
        self.assertEqual(unknown.returncode, 0, stderr_text(unknown))
        self.assertTrue(stdout_text(unknown).startswith("🤖 Alias (high) |"))
        self.assertIn(
            "Unknown ccusage config key: commands.statusline.bogusKey",
            stderr_text(unknown),
        )

        explicit = fixture.path("explicit.json")
        explicit.write_text("{bad", encoding="utf-8")
        explicit_bad = run_hook(
            fixture,
            [*STATUSLINE_BASE, "--config", str(explicit)],
            hook,
        )
        self.assertEqual(explicit_bad.returncode, 2)
        self.assertEqual(explicit_bad.stdout, b"")
        stderr = stderr_text(explicit_bad)
        self.assertTrue(stderr.startswith(f"Invalid ccusage config: {explicit}: "), stderr)
        self.assertTrue(stderr.endswith(HELP_HINT), stderr)
        explicit_debug = run_hook(
            fixture,
            ["--debug", *STATUSLINE_BASE, "--config", str(explicit)],
            hook,
        )
        self.assertEqual(explicit_debug.returncode, 2)
        self.assertEqual(explicit_debug.stdout, b"")
        self.assertTrue(
            stderr_text(explicit_debug).startswith(f"Invalid ccusage config: {explicit}: ")
        )

        fixture.write_json(
            "explicit.json",
            {"commands": {"statusline": {"contextLowThreshold": 80}}},
        )
        conflict = run_hook(
            fixture,
            [*STATUSLINE_BASE, "--config", str(explicit)],
            hook,
        )
        self.assertEqual(conflict.returncode, 2)
        self.assertEqual(conflict.stdout, b"")
        stderr = stderr_text(conflict)
        self.assertIn(f"Invalid ccusage config: {explicit}: commands.statusline.contextLowThreshold", stderr)
        self.assertIn(
            "Context low threshold (80) must be less than medium threshold (80)",
            stderr,
        )

        fixture.write_json(
            "explicit.json",
            {
                "commands": {
                    "statusline": {
                        "bogusKey": True,
                        "modelLabelAliases": {"Sonnet 4": "Alias"},
                    }
                }
            },
        )
        explicit_unknown = run_hook(
            fixture,
            [*STATUSLINE_BASE, "--config", str(explicit)],
            hook,
        )
        self.assertEqual(explicit_unknown.returncode, 0, stderr_text(explicit_unknown))
        self.assertTrue(stdout_text(explicit_unknown).startswith("🤖 Alias (high) |"))
        stderr = stderr_text(explicit_unknown)
        self.assertIn(f"WARN {explicit}: Unknown ccusage config key: commands.statusline.bogusKey", stderr)

    def test_debug_fails_open_on_malformed_or_missing_transcripts(self):
        fixture = self.fixture()
        malformed_transcript = fixture.write_file(
            f"projects/project-a/{DEFAULT_SESSION}.jsonl",
            '{"message":{"usage":{"SECRET_CANARY":\n',
        )
        hook = make_hook(
            malformed_transcript,
            cost=None,
            context_window=None,
            effort=None,
        )
        plain = run_hook(fixture, STATUSLINE_BASE, hook)
        self.assertEqual(plain.returncode, 0, stderr_text(plain))
        self.assertTrue(stdout_text(plain).startswith("🤖 Sonnet 4 |"))
        self.assertIn("No active block | 🧠 N/A", stdout_text(plain))
        for debug_flags in (["--debug"], ["-d"]):
            with self.subTest(debug_flags=debug_flags):
                debugged = run_hook(fixture, [*debug_flags, *STATUSLINE_BASE], hook)
                self.assertEqual(debugged.returncode, 0, stderr_text(debugged))
                self.assertEqual(stdout_text(debugged), stdout_text(plain))
                stderr = stderr_text(debugged)
                self.assertIn("skipped 1 record in 1 input", stderr)
                self.assertIn("Scanning Claude data directories", stderr)
                self.assertNotIn("SECRET_CANARY", stderr)
        after_namespace = run_hook(fixture, [*STATUSLINE_BASE, "--debug"], hook)
        self.assertEqual(after_namespace.returncode, 0, stderr_text(after_namespace))
        self.assertEqual(stdout_text(after_namespace), stdout_text(plain))
        self.assertNotIn("SECRET_CANARY", stderr_text(after_namespace))

        missing_fixture = self.fixture()
        missing = missing_fixture.path("missing.jsonl")
        missing_hook = make_hook(
            missing,
            cost=None,
            context_window=None,
            model={"display_name": "M"},
            effort=None,
        )
        missing_result = run_hook(
            missing_fixture,
            ["--debug", "statusline", "--offline", "--no-cache", "--timezone", "UTC"],
            missing_hook,
        )
        self.assertEqual(missing_result.returncode, 0, stderr_text(missing_result))
        self.assertEqual(
            stdout_text(missing_result),
            "🤖 M | 💰 N/A session / $0.00 today / No active block | 🧠 N/A\n",
        )
        self.assertEqual(stderr_text(missing_result), "")

    def test_fresh_cache_is_reused_without_rewriting(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        set_modified_ms(transcript)
        hook = make_hook(transcript)
        path, _ = write_cache(fixture, ignored="unknown-field")
        before = path.read_text(encoding="utf-8")
        result = run_hook(
            fixture,
            [*CACHE_BASE, "--refresh-interval", "60"],
            hook,
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stdout_text(result), "CACHED-FRESH\n")
        self.assertEqual(path.read_text(encoding="utf-8"), before)

        write_cache(
            fixture,
            lastOutput="CACHED-MIN",
            transcriptPath="/ignored/path.jsonl",
            isUpdating=_OMIT,
            pid=_OMIT,
        )
        minimum = run_hook(
            fixture,
            [*CACHE_BASE, "--refresh-interval", "60"],
            hook,
        )
        self.assertEqual(minimum.returncode, 0, stderr_text(minimum))
        self.assertEqual(stdout_text(minimum), "CACHED-MIN\n")

        write_cache(
            fixture,
            lastOutput="CACHED-UPDATING-FRESH",
            isUpdating=True,
            pid=0,
        )
        fresh_updating = run_hook(
            fixture,
            [*CACHE_BASE, "--refresh-interval", "60"],
            hook,
        )
        self.assertEqual(fresh_updating.returncode, 0, stderr_text(fresh_updating))
        self.assertEqual(stdout_text(fresh_updating), "CACHED-UPDATING-FRESH\n")

    def test_cache_expiry_rewrites_completed_cache_with_controlled_age(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        set_modified_ms(transcript)
        hook = make_hook(transcript)
        start_ms = now_ms()
        path, _ = write_cache(
            fixture,
            lastOutput="CACHED-STALE",
            lastUpdateTime=start_ms - 10_000,
            isUpdating=False,
            pid=None,
        )
        result = run_hook(
            fixture,
            [*CACHE_BASE, "--refresh-interval", "1"],
            hook,
        )
        end_ms = now_ms()
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stdout_text(result), CACHE_RENDERED + "\n")
        cache = json.loads(path.read_text(encoding="utf-8"))
        self.assertEqual(cache["lastOutput"], CACHE_RENDERED)
        self.assertFalse(cache["isUpdating"])
        self.assertIsNone(cache["pid"])
        self.assertEqual(cache["transcriptPath"], str(transcript))
        self.assertEqual(cache["transcriptMtime"], FIXED_MTIME_MS)
        self.assertGreaterEqual(cache["lastUpdateTime"], start_ms)
        self.assertLessEqual(cache["lastUpdateTime"], end_ms)
        self.assertRegex(
            cache["date"],
            r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$",
        )

    def test_refresh_interval_zero_expires_future_cache(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        set_modified_ms(transcript)
        hook = make_hook(transcript)
        write_cache(
            fixture,
            lastOutput="CACHED-FUTURE",
            lastUpdateTime=now_ms() + 100_000,
        )
        result = run_hook(
            fixture,
            [*CACHE_BASE, "--refresh-interval", "0"],
            hook,
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stdout_text(result), CACHE_RENDERED + "\n")

    def test_huge_refresh_interval_keeps_fresh_cache(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        set_modified_ms(transcript)
        hook = make_hook(transcript)
        write_cache(fixture, lastUpdateTime=now_ms())
        result = run_hook(
            fixture,
            [*CACHE_BASE, "--refresh-interval=18446744073709551615"],
            hook,
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stdout_text(result), "CACHED-FRESH\n")
        write_cache(fixture, lastOutput="CACHED-FUTURE", lastUpdateTime=now_ms() + 100_000)
        future = run_hook(
            fixture,
            [*CACHE_BASE, "--refresh-interval", "60"],
            hook,
        )
        self.assertEqual(future.returncode, 0, stderr_text(future))
        self.assertEqual(stdout_text(future), "CACHED-FUTURE\n")

    def test_cache_invalidates_on_mtime_change_empty_output_and_bad_cache(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        set_modified_ms(transcript)
        hook = make_hook(transcript)
        path = cache_path(fixture)
        base = [*CACHE_BASE, "--refresh-interval", "60"]
        for name, setup in [
            (
                "mtime mismatch",
                lambda: write_cache(fixture, lastOutput="CACHED-MISMATCH", transcriptMtime=FIXED_MTIME_MS + 123),
            ),
            (
                "empty lastOutput",
                lambda: write_cache(fixture, lastOutput=""),
            ),
        ]:
            with self.subTest(name=name):
                reset_cache(fixture)
                setup()
                result = run_hook(fixture, base, hook)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stdout_text(result), CACHE_RENDERED + "\n")
                cache = json.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(cache["lastOutput"], CACHE_RENDERED)
                self.assertEqual(cache["transcriptMtime"], FIXED_MTIME_MS)
                self.assertFalse(cache["isUpdating"])
                self.assertIsNone(cache["pid"])

        for name, contents in [
            ("malformed json", "{bad"),
            (
                "missing required field",
                json.dumps(
                    {
                        "date": "x",
                        "lastUpdateTime": now_ms(),
                        "transcriptPath": str(transcript),
                        "transcriptMtime": FIXED_MTIME_MS,
                    }
                ),
            ),
        ]:
            with self.subTest(name=name):
                reset_cache(fixture)
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(contents, encoding="utf-8")
                result = run_hook(fixture, base, hook)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stdout_text(result), CACHE_RENDERED + "\n")
                cache = json.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(cache["lastOutput"], CACHE_RENDERED)

        reset_cache(fixture)
        missing = fixture.path("missing.jsonl")
        missing_hook = make_hook(missing)
        write_cache(
            fixture,
            lastOutput="CACHED-MISSING",
            transcriptPath=str(missing),
            transcriptMtime=0,
            lastUpdateTime=now_ms(),
        )
        missing_result = run_hook(fixture, base, missing_hook)
        self.assertEqual(missing_result.returncode, 0, stderr_text(missing_result))
        self.assertEqual(stdout_text(missing_result), "CACHED-MISSING\n")

    def test_stale_cache_with_dead_or_out_of_range_pid_is_not_reused(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        set_modified_ms(transcript)
        hook = make_hook(transcript)
        for pid in DEAD_PIDS:
            with self.subTest(pid=pid):
                reset_cache(fixture)
                path, _ = write_cache(
                    fixture,
                    lastOutput="CACHED-STALE",
                    lastUpdateTime=now_ms() - 10_000,
                    isUpdating=True,
                    pid=pid,
                )
                result = run_hook(
                    fixture,
                    [*CACHE_BASE, "--refresh-interval", "1"],
                    hook,
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stdout_text(result), CACHE_RENDERED + "\n")
                cache = json.loads(path.read_text(encoding="utf-8"))
                self.assertFalse(cache["isUpdating"])
                self.assertIsNone(cache["pid"])
                self.assertEqual(cache["lastOutput"], CACHE_RENDERED)

    def test_no_cache_and_config_cache_controls_skip_reads_and_writes(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        set_modified_ms(transcript)
        hook = make_hook(transcript)
        path = cache_path(fixture)

        reset_cache(fixture)
        write_cache(fixture, lastOutput="CACHED-FRESH")
        before = path.read_text(encoding="utf-8")
        no_cache = run_hook(fixture, [*CACHE_BASE, "--no-cache"], hook)
        self.assertEqual(no_cache.returncode, 0, stderr_text(no_cache))
        self.assertEqual(stdout_text(no_cache), CACHE_RENDERED + "\n")
        self.assertEqual(path.read_text(encoding="utf-8"), before)

        reset_cache(fixture)
        no_cache_absent = run_hook(fixture, [*CACHE_BASE, "--no-cache"], hook)
        self.assertEqual(no_cache_absent.returncode, 0, stderr_text(no_cache_absent))
        self.assertEqual(stdout_text(no_cache_absent), CACHE_RENDERED + "\n")
        self.assertFalse(path.exists())
        self.assertFalse(path.parent.exists())

        cache_config_path = fixture.path("cache.json")
        for body in (
            {"commands": {"statusline": {"cache": False}}},
            {"commands": {"statusline": {"noCache": True}}},
        ):
            with self.subTest(config=body):
                reset_cache(fixture)
                write_cache(fixture, lastOutput="CACHED-FRESH")
                before = path.read_text(encoding="utf-8")
                cache_config_path.write_text(json.dumps(body), encoding="utf-8")
                result = run_hook(
                    fixture,
                    [*CACHE_BASE, "--config", str(cache_config_path)],
                    hook,
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stdout_text(result), CACHE_RENDERED + "\n")
                self.assertEqual(path.read_text(encoding="utf-8"), before)

        reset_cache(fixture)
        write_cache(fixture, lastOutput="CACHED-FRESH")
        before = path.read_text(encoding="utf-8")
        cache_config_path.write_text(
            json.dumps({"commands": {"statusline": {"cache": False}}}),
            encoding="utf-8",
        )
        cli_cache = run_hook(
            fixture,
            [*CACHE_BASE, "--config", str(cache_config_path), "--cache"],
            hook,
        )
        self.assertEqual(cli_cache.returncode, 0, stderr_text(cli_cache))
        self.assertEqual(stdout_text(cli_cache), "CACHED-FRESH\n")
        self.assertEqual(path.read_text(encoding="utf-8"), before)

        reset_cache(fixture)
        write_cache(fixture, lastOutput="CACHED-FRESH")
        before = path.read_text(encoding="utf-8")
        cache_config_path.write_text(
            json.dumps({"commands": {"statusline": {"cache": True}}}),
            encoding="utf-8",
        )
        cli_no_cache = run_hook(
            fixture,
            [*CACHE_BASE, "--config", str(cache_config_path), "--no-cache"],
            hook,
        )
        self.assertEqual(cli_no_cache.returncode, 0, stderr_text(cli_no_cache))
        self.assertEqual(stdout_text(cli_no_cache), CACHE_RENDERED + "\n")
        self.assertEqual(path.read_text(encoding="utf-8"), before)

        for flag_order, expected in [
            (["--cache", "--no-cache"], CACHE_RENDERED + "\n"),
            (["--no-cache", "--cache"], "CACHED-FRESH\n"),
        ]:
            with self.subTest(flag_order=flag_order):
                reset_cache(fixture)
                write_cache(fixture, lastOutput="CACHED-FRESH")
                result = run_hook(
                    fixture,
                    [*CACHE_BASE, *flag_order],
                    hook,
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stdout_text(result), expected)

        reset_cache(fixture)
        write_cache(fixture, lastOutput="CACHED-FRESH")
        cache_config_path.write_text(
            json.dumps({"commands": {"statusline": {"refreshInterval": 60}}}),
            encoding="utf-8",
        )
        config_fresh = run_hook(
            fixture,
            [*CACHE_BASE, "--config", str(cache_config_path)],
            hook,
        )
        self.assertEqual(config_fresh.returncode, 0, stderr_text(config_fresh))
        self.assertEqual(stdout_text(config_fresh), "CACHED-FRESH\n")
        config_overridden = run_hook(
            fixture,
            [
                *CACHE_BASE,
                "--config",
                str(cache_config_path),
                "--refresh-interval",
                "0",
            ],
            hook,
        )
        self.assertEqual(config_overridden.returncode, 0, stderr_text(config_overridden))
        self.assertEqual(stdout_text(config_overridden), CACHE_RENDERED + "\n")
        reset_cache(fixture)
        write_cache(fixture, lastOutput="CACHED-FRESH")
        cache_config_path.write_text(
            json.dumps({"commands": {"statusline": {"refreshInterval": 0}}}),
            encoding="utf-8",
        )
        config_zero = run_hook(
            fixture,
            [*CACHE_BASE, "--config", str(cache_config_path)],
            hook,
        )
        self.assertEqual(config_zero.returncode, 0, stderr_text(config_zero))
        self.assertEqual(stdout_text(config_zero), CACHE_RENDERED + "\n")

    def test_malformed_hook_fails_before_fresh_cache_is_read(self):
        fixture = self.fixture()
        transcript = seed_usage(fixture)
        set_modified_ms(transcript)
        path, _ = write_cache(fixture, lastOutput="CACHED-FRESH", lastUpdateTime=now_ms())
        before = path.read_text(encoding="utf-8")
        for stdin in ("{bad", json.dumps({"session_id": DEFAULT_SESSION})):
            with self.subTest(stdin=stdin):
                result = run_command(fixture, CACHE_BASE, stdin=stdin)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                self.assertIn("Invalid input format", stderr_text(result))
                self.assertEqual(path.read_text(encoding="utf-8"), before)


if __name__ == "__main__":
    unittest.main()
