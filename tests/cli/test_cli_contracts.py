"""Black-box CLI flag, configuration and date error contract tests."""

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

HERMETIC_DIRS = ("cwd", "home", "xdg-config", "xdg-data", "xdg-cache", "tmp", "claude", "codex", "opencode")
TEST_NOW = "2099-02-15T12:00:00Z"
HELP_HINT = "\nRun 'ccusage --help' for usage.\n"


class Fixture:
    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(prefix="ccusage-cli-contracts-")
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


def run_command(fixture, args, *, env=None, remove_env=(), stdin=None):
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
        "LOG_LEVEL": "0",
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
    for key in remove_env:
        environment.pop(key, None)
    data = None if stdin is None else stdin.encode("utf-8")
    return subprocess.run(
        [str(BINARY), *[str(arg) for arg in args]],
        cwd=root / "cwd",
        env=environment,
        input=data,
        capture_output=True,
        timeout=60,
    )


def stdout_text(result):
    return result.stdout.decode("utf-8")


def stderr_text(result):
    return result.stderr.decode("utf-8", errors="replace")


def usage_record(
    timestamp,
    *,
    session_id="session-a",
    message_id="message-a",
    input_tokens=10,
    output_tokens=5,
    cost=1.0,
):
    return {
        "timestamp": timestamp,
        "sessionId": session_id,
        "requestId": f"request-{message_id}",
        "message": {
            "id": message_id,
            "model": "gpt-5",
            "usage": {"input_tokens": input_tokens, "output_tokens": output_tokens},
        },
        "costUSD": cost,
    }


def write_claude_records(fixture, records, *, project="project-a", session="session-a"):
    rendered = "\n".join(json.dumps(record, separators=(",", ":")) for record in records)
    return fixture.write_file(f"claude/projects/{project}/{session}.jsonl", rendered)


class CliContractTests(unittest.TestCase):
    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.cleanup)
        return fixture

    def assert_usage_error(self, fixture, args, message, *, env=None, remove_env=()):
        result = run_command(fixture, args, env=env, remove_env=remove_env)
        self.assertEqual(result.returncode, 2, (args, stderr_text(result)))
        self.assertEqual(result.stdout, b"", args)
        self.assertEqual(stderr_text(result), message + HELP_HINT, args)

    def assert_config_error(self, fixture, path, detail):
        result = run_command(fixture, ["daily", "--offline", "--config", str(path)])
        self.assertEqual(result.returncode, 2, (path, stderr_text(result)))
        self.assertEqual(result.stdout, b"")
        self.assertEqual(
            stderr_text(result),
            f"Invalid ccusage config: {path}: {detail}" + HELP_HINT,
        )

    def test_invalid_date_bounds_and_valid_formats(self):
        fixture = self.fixture()
        invalid_dates = ["2026-02-29", "20260229", "2026-13-01", "2026-00-01", "2026-04-31", "2026/07/10", "2026-07-10T00:00:00Z", "2026-2-3", "abc"]
        for flag in ("--since", "--until"):
            for value in invalid_dates:
                with self.subTest(flag=flag, value=value):
                    self.assert_usage_error(
                        fixture,
                        ["daily", "--offline", "--json", flag, value],
                        f"Invalid value for {flag} '{value}'. Expected YYYY-MM-DD or YYYYMMDD.",
                    )
        write_claude_records(fixture, [usage_record("2099-02-15T12:00:00Z")])
        for since, until in [
            ("2099-02-15", "2099-02-15"),
            ("20990215", "2099-02-15"),
            ("2099-02-15", "20990215"),
            ("20990215", "20990215"),
        ]:
            with self.subTest(since=since, until=until):
                result = run_command(
                    fixture,
                    ["claude", "daily", "--offline", "--json", "--since", since, "--until", until],
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                report = json.loads(stdout_text(result))
                self.assertEqual([row["date"] for row in report["daily"]], ["2099-02-15"])
                self.assertEqual(report["totals"]["totalTokens"], 15)

    def test_reversed_windows_fail_across_reports_and_are_repairable(self):
        fixture = self.fixture()
        for args in [
            ["--since", "2099-02-16", "--until", "2099-02-14", "--offline"],
            ["daily", "--offline", "--since", "2099-02-16", "--until", "2099-02-14"],
            ["session", "--offline", "--since", "2099-02-16", "--until", "2099-02-14"],
            ["blocks", "--offline", "--since", "2099-02-16", "--until", "2099-02-14"],
            ["claude", "session", "--offline", "--since", "2099-02-16", "--until", "2099-02-14"],
            ["codex", "monthly", "--offline", "--since", "2099-02-16", "--until", "2099-02-14"],
        ]:
            with self.subTest(args=args):
                self.assert_usage_error(
                    fixture,
                    args,
                    "The --since date '20990216' is later than the --until date '20990214'.",
                )
        write_claude_records(fixture, [usage_record("2099-02-15T12:00:00Z")])
        config_path = fixture.write_json(
            "reversed.json",
            {"defaults": {"since": "2099-02-15", "until": "2099-02-13"}},
        )
        base_args = ["claude", "daily", "--offline", "--json", "--config", str(config_path)]
        self.assert_usage_error(
            fixture,
            base_args,
            "The --since date '20990215' is later than the --until date '20990213'.",
        )
        repaired = run_command(fixture, [*base_args, "--until", "2099-02-15"])
        self.assertEqual(repaired.returncode, 0, stderr_text(repaired))
        report = json.loads(stdout_text(repaired))
        self.assertEqual([row["date"] for row in report["daily"]], ["2099-02-15"])

    def test_last_option_conflicts_validation_and_configured_window(self):
        fixture = self.fixture()
        for value in ["0", "week", "1.5"]:
            with self.subTest(last=value):
                self.assert_usage_error(
                    fixture,
                    ["daily", "--offline", "--last", value],
                    f"Invalid value for --last '{value}'. Expected a whole number of periods, 1 or greater.",
                )
        self.assert_usage_error(
            fixture,
            ["daily", "--offline", "--last=-1"],
            "Invalid value for --last '-1'. Expected a whole number of periods, 1 or greater.",
        )
        self.assert_usage_error(fixture, ["daily", "--offline", "--last", "-1"], "Missing value for --last")
        for args in [
            ["daily", "--offline", "--last", "1", "--since", "20260101"],
            ["daily", "--offline", "--last", "1", "-s", "20260101"],
            ["daily", "--offline", "--last", "1", "--until=20260101"],
            ["daily", "--offline", "--last", "1", "-u", "20260101"],
            ["--since", "20260101", "--offline", "daily", "--last", "1"],
        ]:
            with self.subTest(args=args):
                self.assert_usage_error(
                    fixture,
                    args,
                    "The --last option cannot be combined with --since or --until.",
                )
        for args in [
            ["session", "--offline", "--last", "1"],
            ["blocks", "--offline", "--last", "1"],
            ["codex", "session", "--offline", "--last=1"],
        ]:
            with self.subTest(args=args):
                self.assert_usage_error(
                    fixture,
                    args,
                    "The --last option is only available for the daily, weekly, and monthly reports.",
                )
        write_claude_records(fixture, [usage_record("2099-02-15T12:00:00Z")])
        config_path = fixture.write_json(
            "reversed.json",
            {"defaults": {"since": "2099-02-15", "until": "2099-02-13"}},
        )
        result = run_command(
            fixture,
            ["claude", "daily", "--offline", "--json", "--last", "1", "--config", str(config_path)],
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        report = json.loads(stdout_text(result))
        self.assertEqual([row["date"] for row in report["daily"]], ["2099-02-15"])
        self.assertEqual(report["totals"]["totalTokens"], 15)

    def test_missing_values_and_inline_switch_values(self):
        fixture = self.fixture()
        missing_cases = [
            (["daily", "--offline", "--since"], "Missing value for --since"),
            (["daily", "--offline", "--since="], "Missing value for --since"),
            (["daily", "--offline", "-s"], "Missing value for --since"),
            (["daily", "--offline", "--since", "--json"], "Missing value for --since"),
            (["daily", "--offline", "--until", "--json"], "Missing value for --until"),
            (["daily", "--offline", "-u="], "Missing value for --until"),
            (["daily", "--offline", "--last"], "Missing value for --last"),
            (["daily", "--offline", "--timezone"], "Missing value for --timezone"),
            (["session", "--offline", "-i"], "Missing value for --id"),
            (["session", "--offline", "--id="], "Missing value for --id"),
            (["daily", "--offline", "--config"], "Missing value for --config"),
            (["daily", "--offline", "--config="], "Missing value for --config"),
        ]
        for args, message in missing_cases:
            with self.subTest(args=args):
                self.assert_usage_error(fixture, args, message)
        switch_cases = [
            (["daily", "--offline=false"], "--offline does not take a value"),
            (["daily", "--offline", "--json=false"], "--json does not take a value"),
            (["--offline", "--by-agent=no", "daily"], "--by-agent does not take a value"),
            (["daily", "--offline", "--all=yes"], "--all does not take a value"),
            (["claude", "blocks", "--offline", "--active=yes"], "--active does not take a value"),
            (["claude", "blocks", "--offline", "--recent=yes"], "--recent does not take a value"),
            (["statusline", "--offline", "--cache=false"], "--cache does not take a value"),
            (["opencode", "--offline", "--include-claude-agent=1"], "--include-claude-agent does not take a value"),
            (["daily", "--offline", "extra"], "Expected option, got 'extra'"),
            (["daily", "--offline", "daily=bad"], "Expected option, got 'daily=bad'"),
            (["daily", "--offline", "--"], "Unknown option '--'"),
            (["daily", "--offline", "-"], "Unknown option '-'"),
        ]
        for args, message in switch_cases:
            with self.subTest(args=args):
                self.assert_usage_error(fixture, args, message)

    def test_invalid_option_values_report_expected_labels(self):
        fixture = self.fixture()
        cases = [
            (["daily", "--offline", "--mode", "bogus"], "Invalid cost mode 'bogus'"),
            (["daily", "--offline", "--mode=Display"], "Invalid cost mode 'Display'"),
            (["daily", "--offline", "--order", "bogus"], "Invalid sort order 'bogus'"),
            (["daily", "--offline", "--sections", ""], "Invalid --sections value ''. Expected one or more of: daily, weekly, monthly, session."),
            (["daily", "--offline", "--sections", ",,"], "Invalid --sections value ',,'. Expected one or more of: daily, weekly, monthly, session."),
            (["daily", "--offline", "--sections", "Daily"], "Invalid --sections value 'Daily'. Expected one or more of: daily, weekly, monthly, session."),
            (["weekly", "--offline", "--start-of-week", "Monday"], "Invalid week day 'Monday'"),
            (["codex", "daily", "--offline", "--speed", "bogus"], "Invalid speed option 'bogus'"),
            (["statusline", "--offline", "--cost-source", "bogus"], "Invalid cost source 'bogus'"),
            (["statusline", "--offline", "--visual-burn-rate", "emoji_text"], "Invalid visual burn rate 'emoji_text'"),
            (["statusline", "--offline", "--context-low-threshold", "80"], "Context low threshold (80) must be less than medium threshold (80)"),
            (["statusline", "--offline", "--context-low-threshold", "96", "--context-medium-threshold", "95"], "Context low threshold (96) must be less than medium threshold (95)"),
            (["statusline", "--offline", "--refresh-interval", "nope"], "Invalid value for --refresh-interval"),
            (["daily", "--offline", "--debug-samples", "1.5"], "Invalid value for --debug-samples"),
            (["blocks", "--offline", "--token-limit", "abc"], "Invalid value for --token-limit: Expected max or a positive whole number"),
            (["blocks", "--offline", "--token-limit", "0"], "Invalid value for --token-limit: Expected max or a positive whole number"),
            (["daily", "--offline", "--timezone", "Not/AZone"], "Invalid value for --timezone 'Not/AZone'. Expected an IANA timezone name such as UTC or America/New_York, or 'local' for the system timezone."),
        ]
        for args, message in cases:
            with self.subTest(args=args):
                self.assert_usage_error(fixture, args, message)

    def test_unknown_and_removed_options_report_scope(self):
        fixture = self.fixture()
        cases = [
            (["--offline", "--locale", "en-CA"], "Unknown option '--locale'"),
            (["daily", "--offline", "-l", "1"], "Unknown option '-l'"),
            (["daily", "--offline", "--by-source"], "Unknown option '--by-source'"),
            (["codex", "daily", "--offline", "--by-source"], "Unknown codex option '--by-source'"),
            (["grok", "daily", "--offline", "--grok-path", "/tmp/grok"], "Unknown option '--grok-path'"),
            (["claude", "daily", "--offline", "--wat"], "Unknown daily option '--wat'"),
            (["codex", "daily", "--offline", "--wat"], "Unknown codex option '--wat'"),
            (["claude", "session", "--offline", "--wat"], "Unknown session option '--wat'"),
            (["session", "--offline", "--wat"], "Unknown session option '--wat'"),
            (["blocks", "--offline", "--wat"], "Unknown blocks option '--wat'"),
            (["statusline", "--offline", "--wat"], "Unknown statusline option '--wat'"),
            (["statusline", "--offline", "--json"], "Unknown statusline option '--json'"),
            (["claude", "statusline", "--offline", "--json"], "Unknown statusline option '--json'"),
            (["statusline", "--offline", "--mcp"], "Unknown statusline option '--mcp'"),
            (["codex", "daily", "--offline", "--id", "abc"], "Unknown codex option '--id'"),
            (["codex", "daily", "--offline", "-i"], "Unknown codex option '-i'"),
            (["codex", "daily", "--offline", "--mcp"], "Unknown codex option '--mcp'"),
            (["--offline", "nope"], "Unknown command 'nope'"),
            (["claude", "--offline", "nope"], "The \"nope\" report is not available for Claude Code usage.\nUse \"ccusage claude daily\" for Claude Code usage reports."),
            (["codex", "--offline", "nope"], "The \"nope\" report is not available for Codex usage.\nUse \"ccusage codex daily\" for Codex usage reports."),
            (["codex", "blocks", "--offline"], "The \"blocks\" report is only available for Claude Code usage.\nUse \"ccusage codex daily\" for Codex usage reports."),
            (["--offline", "--sections", "daily", "codex", "daily"], "Unknown option '--sections'"),
            (["--offline", "--by-agent", "claude", "daily"], "Unknown option '--by-agent'"),
            (["codex", "daily", "--offline", "--sections", "daily"], "Unknown codex option '--sections'"),
            (["daily", "--offline", "--JSON"], "Unknown option '--JSON'"),
            (["DAILY", "--offline"], "Unknown command 'DAILY'"),
        ]
        for args, message in cases:
            with self.subTest(args=args):
                self.assert_usage_error(fixture, args, message)

    def test_report_flags_agent_filters_context_aliases_and_legacy_commands(self):
        fixture = self.fixture()
        for flag in ("--daily", "--weekly", "--monthly", "--session", "--blocks", "--statusline"):
            with self.subTest(flag=flag):
                self.assert_usage_error(
                    fixture,
                    [flag, "--offline"],
                    f'Report flags like {flag} are not supported. Use "ccusage {flag[2:]}" instead.',
                )
        for args, flag in [
            (["daily", "--offline", "--agent", "codex"], "--agent"),
            (["daily", "--offline", "--agent=codex"], "--agent"),
            (["daily", "--offline", "-a", "codex"], "-a"),
            (["daily", "--offline", "-a=codex"], "-a"),
        ]:
            with self.subTest(args=args):
                self.assert_usage_error(
                    fixture,
                    args,
                    f'Agent filters like {flag} are not supported. Use "ccusage <agent> <report>", for example "ccusage codex daily".',
                )
        write_claude_records(fixture, [usage_record("2099-02-15T12:00:00Z")])
        blocks = run_command(
            fixture,
            ["blocks", "-a", "--offline", "--json", "--since", "20990215", "--until", "20990215"],
        )
        self.assertEqual(blocks.returncode, 0, stderr_text(blocks))
        self.assertTrue(json.loads(stdout_text(blocks))["blocks"])
        self.assert_usage_error(fixture, ["-a", "--offline", "blocks"], "Unknown option '-a'")
        session = run_command(
            fixture,
            ["session", "--offline", "--json", "-i=session-a", "--since", "20990215", "--until", "20990215"],
        )
        self.assertEqual(session.returncode, 0, stderr_text(session))
        self.assertTrue(json.loads(stdout_text(session))["entries"])
        colon = run_command(
            fixture,
            ["claude:daily", "--offline", "--json", "--since", "20990215", "--until", "20990215"],
        )
        spaced = run_command(
            fixture,
            ["claude", "daily", "--offline", "--json", "--since", "20990215", "--until", "20990215"],
        )
        self.assertEqual(colon.returncode, 0, stderr_text(colon))
        self.assertEqual(json.loads(stdout_text(colon)), json.loads(stdout_text(spaced)))
        monthly = run_command(fixture, ["codex:monthly", "--offline", "--json"])
        self.assertEqual(monthly.returncode, 0, stderr_text(monthly))
        self.assertIn("monthly", json.loads(stdout_text(monthly)))
        self.assert_usage_error(fixture, ["codex:blocks", "--offline"], "Unknown command 'codex:blocks'")

    def test_inherited_flags_short_aliases_and_repeated_values(self):
        fixture = self.fixture()
        write_claude_records(fixture, [usage_record("2099-02-15T12:00:00Z")], session="session-a")
        write_claude_records(
            fixture,
            [usage_record("2099-02-14T12:00:00Z", session_id="session-b", message_id="message-b", input_tokens=30, cost=2.0)],
            session="session-b",
        )
        after = run_command(
            fixture,
            ["claude", "daily", "--offline", "--json", "--since", "20990215", "--until", "20990215"],
        )
        before = run_command(
            fixture,
            ["--json", "--offline", "--since", "20990215", "--until", "20990215", "claude", "daily"],
        )
        self.assertEqual(before.returncode, 0, stderr_text(before))
        self.assertEqual(json.loads(stdout_text(before)), json.loads(stdout_text(after)))
        unified = run_command(
            fixture,
            ["--json", "--offline", "--since", "20990215", "--until", "20990215", "daily"],
        )
        self.assertEqual(unified.returncode, 0, stderr_text(unified))
        unified_report = json.loads(stdout_text(unified))
        self.assertEqual(unified_report["totals"]["totalTokens"], 15)
        self.assertEqual(len(unified_report["daily"]), 1)
        short = run_command(
            fixture,
            ["claude", "daily", "--offline", "--json", "-s=20990215", "-u=20990215", "-p=project-a"],
        )
        long = run_command(
            fixture,
            ["claude", "daily", "--offline", "--json", "--since", "2099-02-15", "--until", "20990215", "--project", "project-a"],
        )
        self.assertEqual(short.returncode, 0, stderr_text(short))
        self.assertEqual(json.loads(stdout_text(short)), json.loads(stdout_text(long)))
        self.assert_usage_error(
            fixture,
            ["claude", "daily", "--offline", "--json", "-s=2026-02-30"],
            "Invalid value for --since '2026-02-30'. Expected YYYY-MM-DD or YYYYMMDD.",
        )
        repeated_since = run_command(
            fixture,
            ["claude", "daily", "--offline", "--json", "--since", "20990215", "--until", "20990215", "--since", "20990214"],
        )
        repeated_since_report = json.loads(stdout_text(repeated_since))
        self.assertEqual([row["date"] for row in repeated_since_report["daily"]], ["2099-02-14", "2099-02-15"])
        self.assertEqual(repeated_since_report["totals"]["totalTokens"], 50)
        repeated_until = run_command(
            fixture,
            ["claude", "daily", "--offline", "--json", "--since", "20990214", "--until", "20990214", "--until", "20990215"],
        )
        repeated_until_report = json.loads(stdout_text(repeated_until))
        self.assertEqual([row["date"] for row in repeated_until_report["daily"]], ["2099-02-14", "2099-02-15"])
        self.assertEqual(repeated_until_report["totals"]["totalTokens"], 50)

    def test_control_flags_bypass_config_and_argument_errors(self):
        fixture = self.fixture()
        missing = fixture.path("missing.json")
        help_reference = run_command(fixture, ["--help", "--offline"])
        daily_help_reference = run_command(fixture, ["daily", "--help", "--offline"])
        version_reference = run_command(fixture, ["--version", "--offline"])
        self.assertEqual(help_reference.returncode, 0)
        self.assertEqual(version_reference.returncode, 0)
        self.assertTrue(help_reference.stdout.strip())
        self.assertTrue(version_reference.stdout.strip())
        help_cases = [
            ["--help", "--offline", "--config", str(missing), "--wat"],
            ["-h", "--offline", "--config", str(missing)],
            ["--offline", "--wat", "--help"],
        ]
        for args in help_cases:
            with self.subTest(args=args):
                result = run_command(fixture, args)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(result.stdout, help_reference.stdout)
                self.assertEqual(result.stderr, b"")
        result = run_command(fixture, ["daily", "--offline", "--since", "bad", "--help"])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(result.stdout, daily_help_reference.stdout)
        self.assertEqual(result.stderr, b"")
        version_cases = [
            ["--version", "--offline", "--config", str(missing), "--since", "bad"],
            ["-v", "--offline", "--since", "bad"],
            ["-V", "--offline", "--wat"],
            ["--help", "--version", "--offline"],
        ]
        for args in version_cases:
            with self.subTest(args=args):
                result = run_command(fixture, args)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(result.stdout, version_reference.stdout)
                self.assertEqual(result.stderr, b"")

    def test_explicit_config_errors_are_fatal(self):
        fixture = self.fixture()
        write_claude_records(fixture, [usage_record("2099-02-15T12:00:00Z")])
        fixture.write_json("claude/ccusage.json", {"defaults": {"json": True}})
        for relative in ("missing.json", "config-dir"):
            path = fixture.directory("config-dir") if relative == "config-dir" else fixture.path(relative)
            result = run_command(fixture, ["daily", "--offline", "--config", str(path)])
            stderr = stderr_text(result)
            self.assertEqual(result.returncode, 2, (path, stderr))
            self.assertEqual(result.stdout, b"")
            self.assertTrue(stderr.startswith(f"Invalid ccusage config: {path}: "), stderr)
            self.assertTrue(stderr.endswith(HELP_HINT), stderr)
            self.assertEqual(len(stderr.splitlines()), 2, stderr)
        invalid_json = fixture.write_file("invalid.json", "not json")
        self.assert_config_error(
            fixture,
            invalid_json,
            "expected ident at line 1 column 2",
        )
        empty_json = fixture.write_file("empty.json", "")
        self.assert_config_error(
            fixture,
            empty_json,
            "EOF while parsing a value at line 1 column 0",
        )
        trailing = fixture.write_file("trailing.json", "{} {}")
        self.assert_config_error(fixture, trailing, "trailing characters at line 1 column 4")
        for relative, contents, detail in [
            ("array.json", "[]", "$: expected an object"),
            ("null.json", "null", "$: expected an object"),
            ("defaults-array.json", json.dumps({"defaults": []}), "defaults: expected an object"),
            (
                "bad-mode.json",
                json.dumps({"defaults": {"mode": "bogus"}}),
                "defaults.mode: unknown variant `bogus`, expected one of `auto`, `calculate`, `display`",
            ),
            (
                "bad-order.json",
                json.dumps({"defaults": {"order": "bogus"}}),
                "defaults.order: unknown variant `bogus`, expected `desc` or `asc`",
            ),
            (
                "bad-date.json",
                json.dumps({"defaults": {"since": "2026-02-30"}}),
                "defaults.since: not a valid date. Expected YYYY-MM-DD or YYYYMMDD",
            ),
        ]:
            with self.subTest(relative=relative):
                path = fixture.write_file(relative, contents)
                self.assert_config_error(fixture, path, detail)
        bad_timezone = fixture.write_json(
            "bad-timezone.json",
            {"commands": {"daily": {"timezone": "Not/AZone"}}},
        )
        self.assert_usage_error(
            fixture,
            ["daily", "--offline", "--config", str(bad_timezone)],
            f"Invalid value for ccusage config field {bad_timezone}: commands.daily.timezone 'Not/AZone'. Expected an IANA timezone name such as UTC or America/New_York, or 'local' for the system timezone.",
        )
        repaired = run_command(
            fixture,
            ["daily", "--offline", "--json", "--timezone", "UTC", "--config", str(bad_timezone)],
        )
        self.assertEqual(repaired.returncode, 0, stderr_text(repaired))
        self.assertIn("daily", json.loads(stdout_text(repaired)))

    def test_discovered_config_recovers_or_fails_by_field(self):
        fixture = self.fixture()
        write_claude_records(fixture, [usage_record("2099-02-15T12:00:00Z")])
        local = fixture.write_file("cwd/.ccusage/ccusage.json", "not json")
        fixture.write_json("claude/ccusage.json", {"defaults": {"json": True}})
        result = run_command(
            fixture,
            ["daily", "--offline", "--since", "20990215", "--until", "20990215"],
            env={"LOG_LEVEL": "1"},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(
            stderr_text(result),
            f"WARN Invalid ccusage config: {local}: expected ident at line 1 column 2\n",
        )
        self.assertEqual(len(json.loads(stdout_text(result))["daily"]), 1)
        fixture.write_file("cwd/.ccusage/ccusage.json", "[]")
        result = run_command(
            fixture,
            ["daily", "--offline", "--since", "20990215", "--until", "20990215"],
            env={"LOG_LEVEL": "1"},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(
            stderr_text(result),
            f"WARN Invalid ccusage config: {local}: $: expected an object\n",
        )
        self.assertEqual(len(json.loads(stdout_text(result))["daily"]), 1)
        local = fixture.write_json(
            "cwd/.ccusage/ccusage.json",
            {"defaults": {"mode": "bogus", "json": True}},
        )
        result = run_command(fixture, ["daily", "--offline"], env={"LOG_LEVEL": "1"})
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(
            stderr_text(result),
            f"WARN {local}: Invalid ccusage config field: defaults.mode: unknown variant `bogus`, expected one of `auto`, `calculate`, `display`\n",
        )
        self.assertEqual(len(json.loads(stdout_text(result))["daily"]), 1)
        local = fixture.write_file(
            "cwd/.ccusage/ccusage.json",
            json.dumps({"defaults": [], "commands": {"daily": {"json": True}}}),
        )
        result = run_command(fixture, ["daily", "--offline"], env={"LOG_LEVEL": "1"})
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(
            stderr_text(result),
            f"WARN {local}: Invalid ccusage config field: defaults: expected an object\n",
        )
        self.assertEqual(len(json.loads(stdout_text(result))["daily"]), 1)
        local = fixture.write_json(
            "cwd/.ccusage/ccusage.json",
            {"defaults": {"since": "2026-02-30"}},
        )
        result = run_command(fixture, ["daily", "--offline"])
        self.assertEqual(result.returncode, 2, stderr_text(result))
        self.assertEqual(result.stdout, b"")
        self.assertEqual(
            stderr_text(result),
            f"Invalid ccusage config: {local}: defaults.since: not a valid date. Expected YYYY-MM-DD or YYYYMMDD" + HELP_HINT,
        )
        local = fixture.write_json(
            "cwd/.ccusage/ccusage.json",
            {"commands": {"daily": {"timezone": "Not/AZone", "json": True}}},
        )
        self.assert_usage_error(
            fixture,
            ["daily", "--offline"],
            f"Invalid value for ccusage config field {local}: commands.daily.timezone 'Not/AZone'. Expected an IANA timezone name such as UTC or America/New_York, or 'local' for the system timezone.",
        )

    def test_config_layer_precedence_colours_json_and_duplicate_config(self):
        fixture = self.fixture()
        write_claude_records(fixture, [usage_record("2099-02-15T12:00:00Z")])
        def run_with(config, *extra, remove_env=()):
            path = fixture.write_json("active-config.json", config)
            return run_command(
                fixture,
                ["claude", "daily", "--offline", "--since", "20990215", "--until", "20990215", "--config", str(path), *extra],
                remove_env=remove_env,
            )
        result = run_with({"defaults": {"json": True}, "commands": {"daily": {"json": False}}})
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertFalse(stdout_text(result).lstrip().startswith("{"))
        result = run_with({"defaults": {"json": False}, "commands": {"daily": {"json": True}}})
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(json.loads(stdout_text(result))["daily"][0]["date"], "2099-02-15")
        result = run_with({"defaults": {"json": False}}, "--json")
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(json.loads(stdout_text(result))["daily"][0]["date"], "2099-02-15")
        colour_cases = [
            ({"defaults": {"color": True}}, (), True),
            ({"defaults": {"color": True}}, ("--no-color",), False),
            ({"defaults": {"noColor": True}}, (), False),
            ({"defaults": {"noColor": True}}, ("--color",), True),
            ({"defaults": {"noColor": True}, "commands": {"daily": {"color": False}}}, (), False),
            ({"defaults": {"noColor": True}, "commands": {"daily": {"color": True}}}, (), True),
        ]
        for config, extra, coloured in colour_cases:
            with self.subTest(config=config, extra=extra):
                result = run_with(config, *extra, remove_env=("NO_COLOR",))
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual("\x1b[" in stdout_text(result), coloured)
        first = fixture.write_json("first.json", {"defaults": {"json": True}})
        second = fixture.write_json("second.json", {"defaults": {"json": False}})
        base_args = ["claude", "daily", "--offline", "--since", "20990215", "--until", "20990215"]
        result = run_command(fixture, [*base_args, "--config", str(first), "--config", str(second)])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertTrue(stdout_text(result).lstrip().startswith("{"))
        result = run_command(fixture, [*base_args, "--config", str(second), "--config", str(first)])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertFalse(stdout_text(result).lstrip().startswith("{"))

    def test_config_and_statusline_error_precedence(self):
        fixture = self.fixture()
        missing = fixture.path("missing.json")
        guidance_cases = [
            (
                ["--daily", "--offline", "--config", str(missing)],
                'Report flags like --daily are not supported. Use "ccusage daily" instead.',
            ),
            (
                ["daily", "--offline", "--agent", "codex", "--config", str(missing)],
                'Agent filters like --agent are not supported. Use "ccusage <agent> <report>", for example "ccusage codex daily".',
            ),
            (
                ["codex", "blocks", "--offline", "--config", str(missing)],
                'The "blocks" report is only available for Claude Code usage.\nUse "ccusage codex daily" for Codex usage reports.',
            ),
        ]
        for args, message in guidance_cases:
            with self.subTest(args=args):
                self.assert_usage_error(fixture, args, message)
        for args in [
            ["nope", "--offline", "--config", str(missing)],
            ["daily", "--offline", "--wat", "--config", str(missing)],
        ]:
            with self.subTest(args=args):
                result = run_command(fixture, args)
                stderr = stderr_text(result)
                self.assertEqual(result.returncode, 2, (args, stderr))
                self.assertEqual(result.stdout, b"")
                self.assertTrue(stderr.startswith(f"Invalid ccusage config: {missing}: "), stderr)
                self.assertTrue(stderr.endswith(HELP_HINT), stderr)
        config = fixture.write_json(
            "statusline-timezone.json",
            {"defaults": {"mode": "display", "timezone": "UTC"}, "commands": {"statusline": {"timezone": "Invalid/Zone"}}},
        )
        self.assert_usage_error(
            fixture,
            ["statusline", "--offline", "--no-cache", "--config", str(config)],
            f"Invalid value for ccusage config field {config}: commands.statusline.timezone 'Invalid/Zone'. Expected an IANA timezone name such as UTC or America/New_York, or 'local' for the system timezone.",
        )
        self.assert_usage_error(
            fixture,
            ["statusline", "--offline", "--json", "--config", str(config)],
            "Unknown statusline option '--json'",
        )


if __name__ == "__main__":
    unittest.main()
