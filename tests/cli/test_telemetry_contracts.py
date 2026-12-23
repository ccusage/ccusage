"""Black-box telemetry and no-network configuration contract tests."""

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

HERMETIC_DIRS = (
    "cwd",
    "home",
    "xdg-config",
    "xdg-data",
    "xdg-cache",
    "tmp",
    "claude",
    "codex",
    "opencode",
)
DOCS_URL = "https://ccusage.com/guide/telemetry"
HELP_HINT = "\nRun 'ccusage --help' for usage.\n"
STATE_RELATIVE = "xdg-config/ccusage/telemetry.json"
LOCK_RELATIVE = "xdg-config/ccusage/telemetry.lock"
NOT_CONFIGURED = "Status: off (this build has no telemetry endpoint and never sends data)"
TELEMETRY_HELP = "\n".join(
    [
        "Manage usage telemetry preferences.",
        "",
        "USAGE:",
        "  ccusage telemetry <ACTION>",
        "",
        "COMMANDS:",
        "  status      Show the current telemetry status",
        "  enable      Enable usage telemetry",
        "  disable     Disable usage telemetry",
        "",
        "For more info, run any command with the `--help` flag:",
        "  ccusage telemetry <ACTION> status --help",
        "  ccusage telemetry <ACTION> enable --help",
        "  ccusage telemetry <ACTION> disable --help",
    ]
) + "\n"
EMPTY_TOTALS = {
    "cacheCreationTokens": 0,
    "cacheReadTokens": 0,
    "inputTokens": 0,
    "outputTokens": 0,
    "totalCost": 0,
    "totalTokens": 0,
}
EMPTY_DAILY_JSON = json.dumps({"daily": [], "totals": EMPTY_TOTALS}, indent=2) + "\n"


class Fixture:
    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(prefix="ccusage-telemetry-contracts-")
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


def run_command(fixture, args, *, env=None, remove_env=()):
    root = fixture.root
    environment = {
        "PATH": "/usr/bin:/bin",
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
    return subprocess.run(
        [str(BINARY), *[str(arg) for arg in args]],
        cwd=root / "cwd",
        env=environment,
        capture_output=True,
        timeout=30,
    )


def status_only_environment(**overrides):
    environment = {"DO_NOT_TRACK": None, "CCUSAGE_TELEMETRY_DISABLED": None, "CI": None}
    environment.update(overrides)
    return environment


def stdout_text(result):
    return result.stdout.decode("utf-8")


def stderr_text(result):
    return result.stderr.decode("utf-8", errors="replace")


def directory_entries(path):
    return sorted(entry.name for entry in path.iterdir())


def expected_status(fixture, status_line, *, anonymous_id=None, settings_path=None):
    path = settings_path if settings_path is not None else fixture.path(STATE_RELATIVE)
    lines = [status_line]
    if anonymous_id is not None:
        lines.append(f"Anonymous ID: {anonymous_id}")
    lines.append(f"Settings file: {path}")
    lines.append(f"Learn more: {DOCS_URL}")
    return "\n".join(lines) + "\n"


def pretty_json(value):
    return json.dumps(value, indent=2)


class TelemetryContractTests(unittest.TestCase):
    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.cleanup)
        return fixture

    def assert_status(self, result, fixture, status_line, *, anonymous_id=None, settings_path=None):
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(result.stderr, b"")
        self.assertEqual(
            stdout_text(result),
            expected_status(
                fixture,
                status_line,
                anonymous_id=anonymous_id,
                settings_path=settings_path,
            ),
        )

    def test_status_defaults_and_alias_report_build_without_telemetry_endpoint(self):
        for args in (["telemetry"], ["telemetry", "status"]):
            with self.subTest(args=args):
                fixture = self.fixture()
                result = run_command(
                    fixture, args, env=status_only_environment()
                )
                self.assert_status(result, fixture, NOT_CONFIGURED)
                ccusage_dir = fixture.path("xdg-config/ccusage")
                self.assertEqual(directory_entries(ccusage_dir), ["telemetry.lock"])
                self.assertEqual(fixture.path(LOCK_RELATIVE).read_bytes(), b"")
                self.assertFalse(fixture.path(STATE_RELATIVE).exists())
                self.assertEqual(list(fixture.path("home").iterdir()), [])
                self.assertEqual(list(fixture.path("cwd").iterdir()), [])

    def test_status_environment_opt_out_precedence_and_truthiness(self):
        cases = [
            (
                "telemetry-disabled wins",
                {"CCUSAGE_TELEMETRY_DISABLED": "yes", "DO_NOT_TRACK": "1", "CI": "true"},
                "Status: disabled by CCUSAGE_TELEMETRY_DISABLED",
            ),
            (
                "do-not-track wins over ci",
                {"CCUSAGE_TELEMETRY_DISABLED": "false", "DO_NOT_TRACK": "1", "CI": "true"},
                "Status: disabled by DO_NOT_TRACK",
            ),
            (
                "ci fallback",
                {"CCUSAGE_TELEMETRY_DISABLED": "0", "DO_NOT_TRACK": " ", "CI": "true"},
                "Status: disabled in CI",
            ),
            (
                "trimmed truthy values",
                {"CCUSAGE_TELEMETRY_DISABLED": " false ", "DO_NOT_TRACK": " no ", "CI": "0"},
                "Status: disabled by DO_NOT_TRACK",
            ),
            (
                "false-like values",
                {"CCUSAGE_TELEMETRY_DISABLED": "FALSE", "DO_NOT_TRACK": "false", "CI": "False"},
                NOT_CONFIGURED,
            ),
            (
                "empty and zero",
                {"CCUSAGE_TELEMETRY_DISABLED": "", "DO_NOT_TRACK": "0", "CI": " "},
                NOT_CONFIGURED,
            ),
        ]
        for label, overrides, status_line in cases:
            with self.subTest(label=label):
                fixture = self.fixture()
                result = run_command(
                    fixture,
                    ["telemetry", "status"],
                    env=status_only_environment(**overrides),
                )
                self.assert_status(result, fixture, status_line)
                self.assertFalse(fixture.path(STATE_RELATIVE).exists())

    def test_disable_persists_preference_removes_identity_and_keeps_notified_time(self):
        fixture = self.fixture()
        fixture.write_json(
            STATE_RELATIVE,
            {
                "enabled": True,
                "anonymousId": "4fd4c40cb4140e0e8952ceb2b3502e07",
                "notifiedAt": 5,
                "lastSentDay": 7,
            },
        )
        result = run_command(fixture, ["telemetry", "disable"])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(result.stderr, b"")
        self.assertEqual(
            stdout_text(result),
            "Telemetry disabled.\n"
            + expected_status(
                fixture, "Status: disabled by CCUSAGE_TELEMETRY_DISABLED"
            ),
        )
        self.assertEqual(
            fixture.path(STATE_RELATIVE).read_text(encoding="utf-8"),
            pretty_json({"enabled": False, "notifiedAt": 5}),
        )
        self.assertEqual(
            directory_entries(fixture.path("xdg-config/ccusage")),
            ["telemetry.json", "telemetry.lock"],
        )
        self.assertEqual(fixture.path(LOCK_RELATIVE).read_bytes(), b"")
        status = run_command(
            fixture,
            ["telemetry", "status"],
            env=status_only_environment(),
        )
        self.assert_status(
            status,
            fixture,
            "Status: disabled by `ccusage telemetry disable`",
        )
        again = run_command(fixture, ["telemetry", "disable"])
        self.assertEqual(again.returncode, 0, stderr_text(again))
        self.assertEqual(stdout_text(again), stdout_text(result))
        self.assertEqual(
            fixture.path(STATE_RELATIVE).read_text(encoding="utf-8"),
            pretty_json({"enabled": False, "notifiedAt": 5}),
        )

    def test_enable_writes_preference_and_preserves_existing_identity(self):
        fixture = self.fixture()
        before = int(time.time())
        result = run_command(fixture, ["telemetry", "enable"])
        after = int(time.time())
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(result.stderr, b"")
        self.assertEqual(
            stdout_text(result),
            "Telemetry enabled.\n"
            + expected_status(
                fixture, "Status: disabled by CCUSAGE_TELEMETRY_DISABLED"
            ),
        )
        state_text = fixture.path(STATE_RELATIVE).read_text(encoding="utf-8")
        state = json.loads(state_text)
        self.assertEqual(list(state), ["enabled", "notifiedAt"])
        self.assertIs(state["enabled"], True)
        self.assertIsInstance(state["notifiedAt"], int)
        self.assertGreaterEqual(state["notifiedAt"], before - 1)
        self.assertLessEqual(state["notifiedAt"], after + 1)
        self.assertEqual(state_text, pretty_json(state))
        self.assertEqual(
            directory_entries(fixture.path("xdg-config/ccusage")),
            ["telemetry.json", "telemetry.lock"],
        )
        status = run_command(
            fixture,
            ["telemetry", "status"],
            env=status_only_environment(),
        )
        self.assert_status(status, fixture, NOT_CONFIGURED)

        seeded = self.fixture()
        seeded.write_file(
            STATE_RELATIVE,
            '{"enabled":false,"anonymousId":"abc","notifiedAt":5}',
        )
        enabled = run_command(seeded, ["telemetry", "enable"])
        self.assertEqual(enabled.returncode, 0, stderr_text(enabled))
        self.assertEqual(enabled.stderr, b"")
        self.assertEqual(
            stdout_text(enabled),
            "Telemetry enabled.\n"
            + expected_status(
                seeded,
                "Status: disabled by CCUSAGE_TELEMETRY_DISABLED",
                anonymous_id="abc",
            ),
        )
        self.assertEqual(
            seeded.path(STATE_RELATIVE).read_text(encoding="utf-8"),
            pretty_json({"enabled": True, "anonymousId": "abc", "notifiedAt": 5}),
        )

    def test_status_shows_anonymous_id_and_rejects_corrupt_state(self):
        fixture = self.fixture()
        fixture.write_json(
            STATE_RELATIVE,
            {"enabled": True, "anonymousId": "4fd4c40cb4140e0e8952ceb2b3502e07"},
        )
        result = run_command(
            fixture,
            ["telemetry", "status"],
            env=status_only_environment(),
        )
        self.assert_status(
            result,
            fixture,
            NOT_CONFIGURED,
            anonymous_id="4fd4c40cb4140e0e8952ceb2b3502e07",
        )

        for action in ("status", "enable", "disable"):
            with self.subTest(action=action):
                corrupt = self.fixture()
                corrupt.write_file(STATE_RELATIVE, "{not json")
                failed = run_command(corrupt, ["telemetry", action])
                self.assertEqual(failed.returncode, 1)
                self.assertEqual(failed.stdout, b"")
                self.assertEqual(
                    stderr_text(failed),
                    'Error: CliError("key must be a string at line 1 column 2")\n',
                )
                self.assertEqual(
                    corrupt.path(STATE_RELATIVE).read_text(encoding="utf-8"),
                    "{not json",
                )
                self.assertEqual(
                    directory_entries(corrupt.path("xdg-config/ccusage")),
                    ["telemetry.json", "telemetry.lock"],
                )

        directory_state = self.fixture()
        directory_state.path(STATE_RELATIVE).mkdir(parents=True)
        failed_directory = run_command(
            directory_state, ["telemetry", "status"]
        )
        self.assertEqual(failed_directory.returncode, 1)
        self.assertEqual(failed_directory.stdout, b"")
        self.assertEqual(
            stderr_text(failed_directory),
            'Error: CliError("Is a directory (os error 21)")\n',
        )
        self.assertTrue(directory_state.path(STATE_RELATIVE).is_dir())
        self.assertEqual(
            directory_entries(directory_state.path("xdg-config/ccusage")),
            ["telemetry.json", "telemetry.lock"],
        )

    def test_telemetry_preferences_bypass_unusable_config_files_but_reports_reject_them(self):
        cases = [
            ("missing", "missing.json", None),
            ("invalid", "invalid.json", b"not json"),
            ("array", "array.json", b"[]"),
            ("date", "date.json", b'{"defaults":{"since":"2026-02-30"}}'),
            ("directory", "directory.json", None),
        ]
        for label, name, contents in cases:
            with self.subTest(label=label):
                fixture = self.fixture()
                config_path = fixture.path(f"cwd/{name}")
                if label == "directory":
                    config_path.mkdir(parents=True)
                elif contents is not None:
                    config_path.write_bytes(contents)
                original = config_path.read_bytes() if config_path.is_file() else None

                status = run_command(
                    fixture,
                    ["--config", name, "telemetry", "status"],
                )
                self.assert_status(
                    status,
                    fixture,
                    "Status: disabled by CCUSAGE_TELEMETRY_DISABLED",
                )
                self.assertEqual(
                    directory_entries(fixture.path("xdg-config/ccusage")),
                    ["telemetry.lock"],
                )

                disabled = run_command(
                    fixture,
                    ["--config", name, "telemetry", "disable"],
                )
                self.assertEqual(disabled.returncode, 0, stderr_text(disabled))
                self.assertEqual(disabled.stderr, b"")
                self.assertEqual(
                    stdout_text(disabled),
                    "Telemetry disabled.\n"
                    + expected_status(
                        fixture,
                        "Status: disabled by CCUSAGE_TELEMETRY_DISABLED",
                    ),
                )
                self.assertEqual(
                    fixture.path(STATE_RELATIVE).read_text(encoding="utf-8"),
                    pretty_json({"enabled": False}),
                )

                before = int(time.time())
                enabled = run_command(
                    fixture,
                    ["--config", name, "telemetry", "enable"],
                )
                after = int(time.time())
                self.assertEqual(enabled.returncode, 0, stderr_text(enabled))
                self.assertEqual(enabled.stderr, b"")
                self.assertEqual(
                    stdout_text(enabled),
                    "Telemetry enabled.\n"
                    + expected_status(
                        fixture,
                        "Status: disabled by CCUSAGE_TELEMETRY_DISABLED",
                    ),
                )
                state = json.loads(
                    fixture.path(STATE_RELATIVE).read_text(encoding="utf-8")
                )
                self.assertIs(state["enabled"], True)
                self.assertGreaterEqual(state["notifiedAt"], before - 1)
                self.assertLessEqual(state["notifiedAt"], after + 1)

                report = run_command(
                    fixture,
                    ["--config", name, "daily", "--offline", "--json"],
                )
                self.assertEqual(report.returncode, 2)
                self.assertEqual(report.stdout, b"")
                report_error = stderr_text(report)
                self.assertTrue(
                    report_error.startswith(f"Invalid ccusage config: {name}: "),
                    report_error,
                )
                self.assertTrue(report_error.endswith(HELP_HINT), report_error)
                if original is not None:
                    self.assertEqual(config_path.read_bytes(), original)
                elif config_path.is_dir():
                    self.assertTrue(config_path.is_dir())
                else:
                    self.assertFalse(config_path.exists())

    def test_telemetry_state_path_prefers_absolute_xdg_then_home_and_avoids_other_writes(self):
        home_state = "home/.config/ccusage/telemetry.json"
        success_cases = [
            ("absolute xdg", {}, STATE_RELATIVE, "xdg-config/ccusage"),
            ("xdg unset", {"XDG_CONFIG_HOME": None}, home_state, "home/.config/ccusage"),
            (
                "relative xdg",
                {"XDG_CONFIG_HOME": "relative-xdg"},
                home_state,
                "home/.config/ccusage",
            ),
            (
                "empty xdg",
                {"XDG_CONFIG_HOME": ""},
                home_state,
                "home/.config/ccusage",
            ),
            (
                "absolute xdg ignores relative home",
                {"HOME": "relative-home", "USERPROFILE": "relative-profile"},
                STATE_RELATIVE,
                "xdg-config/ccusage",
            ),
            (
                "absolute xdg without home",
                {"HOME": None, "USERPROFILE": None, "HOMEDRIVE": None, "HOMEPATH": None},
                STATE_RELATIVE,
                "xdg-config/ccusage",
            ),
        ]
        for label, overrides, expected_relative, expected_directory in success_cases:
            with self.subTest(label=label):
                fixture = self.fixture()
                result = run_command(
                    fixture,
                    ["telemetry", "disable"],
                    env=overrides,
                )
                settings_path = fixture.path(expected_relative)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(result.stderr, b"")
                self.assertEqual(
                    stdout_text(result),
                    "Telemetry disabled.\n"
                    + expected_status(
                        fixture,
                        "Status: disabled by CCUSAGE_TELEMETRY_DISABLED",
                        settings_path=settings_path,
                    ),
                )
                self.assertEqual(
                    settings_path.read_text(encoding="utf-8"),
                    pretty_json({"enabled": False}),
                )
                self.assertEqual(
                    directory_entries(fixture.path(expected_directory)),
                    ["telemetry.json", "telemetry.lock"],
                )
                self.assertEqual(
                    fixture.path(expected_directory + "/telemetry.lock").read_bytes(),
                    b"",
                )
                for untouched in ("xdg-data", "xdg-cache", "cwd", "tmp"):
                    self.assertEqual(list(fixture.path(untouched).iterdir()), [], untouched)
                if expected_directory.startswith("xdg-config"):
                    self.assertEqual(list(fixture.path("home").iterdir()), [])
                else:
                    self.assertEqual(list(fixture.path("xdg-config").iterdir()), [])

        error_cases = [
            (
                "no home and no xdg",
                {
                    "HOME": None,
                    "USERPROFILE": None,
                    "HOMEDRIVE": None,
                    "HOMEPATH": None,
                    "XDG_CONFIG_HOME": None,
                },
            ),
            (
                "relative xdg without home",
                {
                    "HOME": None,
                    "USERPROFILE": None,
                    "HOMEDRIVE": None,
                    "HOMEPATH": None,
                    "XDG_CONFIG_HOME": "relative-xdg",
                },
            ),
            (
                "empty home without xdg",
                {
                    "HOME": "",
                    "USERPROFILE": None,
                    "HOMEDRIVE": None,
                    "HOMEPATH": None,
                    "XDG_CONFIG_HOME": None,
                },
            ),
        ]
        for label, overrides in error_cases:
            with self.subTest(label=label):
                fixture = self.fixture()
                result = run_command(
                    fixture,
                    ["telemetry", "status"],
                    env=status_only_environment(**overrides),
                )
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                self.assertEqual(
                    stderr_text(result),
                    'Error: CliError("Cannot locate a config directory for the telemetry setting")\n',
                )
                for untouched in (
                    "cwd",
                    "home",
                    "xdg-config",
                    "xdg-data",
                    "xdg-cache",
                    "tmp",
                ):
                    self.assertEqual(
                        list(fixture.path(untouched).iterdir()), [], untouched
                    )

        blocked = self.fixture()
        blocked.path("xdg-config/ccusage").write_text("blocking file", encoding="utf-8")
        failed = run_command(blocked, ["telemetry", "status"])
        self.assertEqual(failed.returncode, 1)
        self.assertEqual(failed.stdout, b"")
        self.assertEqual(
            stderr_text(failed),
            'Error: CliError("File exists (os error 17)")\n',
        )
        self.assertEqual(
            blocked.path("xdg-config/ccusage").read_text(encoding="utf-8"),
            "blocking file",
        )

    def test_telemetry_command_validation_and_help(self):
        cases = [
            (
                ["telemetry", "off"],
                "Unknown telemetry action 'off'. Expected status, enable, or disable."
                + HELP_HINT,
            ),
            (["telemetry", "enable", "now"], "Unexpected argument 'now'" + HELP_HINT),
            (["telemetry", "status", "extra"], "Unexpected argument 'extra'" + HELP_HINT),
            (["telemetry", "enable", "--json"], "Unexpected argument '--json'" + HELP_HINT),
            (
                ["telemetry", "disable", "--config", "x.json"],
                "Unexpected argument '--config'" + HELP_HINT,
            ),
        ]
        for args, error in cases:
            with self.subTest(args=args):
                fixture = self.fixture()
                result = run_command(fixture, args)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertEqual(stderr_text(result), error)
                self.assertFalse(fixture.path("xdg-config/ccusage").exists())

        fixture = self.fixture()
        result = run_command(fixture, ["telemetry", "--help"])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(result.stderr, b"")
        self.assertEqual(stdout_text(result), TELEMETRY_HELP)
        self.assertFalse(fixture.path("xdg-config/ccusage").exists())

    def test_offline_flags_and_config_avoid_network_and_telemetry_state(self):
        variants = [
            ("long flag after command", ["daily", "--offline", "--json"], None),
            ("short flag after command", ["daily", "-O", "--json"], None),
            ("long flag before command", ["--offline", "daily", "--json"], None),
            (
                "config defaults offline",
                ["--config", "offline.json", "daily"],
                {"defaults": {"offline": True, "json": True}},
            ),
        ]
        for label, args, config in variants:
            with self.subTest(label=label):
                fixture = self.fixture()
                if config is not None:
                    fixture.write_json("cwd/offline.json", config)
                result = run_command(fixture, args)
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(result.stderr, b"", label)
                self.assertEqual(stdout_text(result), EMPTY_DAILY_JSON)
                self.assertFalse(fixture.path("xdg-config/ccusage").exists())
                self.assertEqual(list(fixture.path("home").iterdir()), [])
                self.assertEqual(list(fixture.path("xdg-data").iterdir()), [])
                self.assertEqual(list(fixture.path("xdg-cache").iterdir()), [])
                self.assertEqual(list(fixture.path("tmp").iterdir()), [])

        invalid_flag = self.fixture()
        result = run_command(invalid_flag, ["daily", "--offline=false", "--json"])
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(
            stderr_text(result),
            "--offline does not take a value" + HELP_HINT,
        )
        self.assertFalse(invalid_flag.path("xdg-config/ccusage").exists())

        invalid_config = self.fixture()
        invalid_config.write_file(
            "cwd/bad-offline.json",
            '{"defaults":{"offline":"yes"}}',
        )
        result = run_command(
            invalid_config,
            ["--config", "bad-offline.json", "daily", "--offline"],
        )
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(
            stderr_text(result),
            "Invalid ccusage config: bad-offline.json: defaults.offline: "
            'invalid type: string "yes", expected a boolean'
            + HELP_HINT,
        )
        self.assertFalse(invalid_config.path("xdg-config/ccusage").exists())

        telemetry_flag = self.fixture()
        result = run_command(telemetry_flag, ["--offline", "telemetry", "status"])
        self.assert_status(
            result,
            telemetry_flag,
            "Status: disabled by CCUSAGE_TELEMETRY_DISABLED",
        )
        self.assertEqual(
            directory_entries(telemetry_flag.path("xdg-config/ccusage")),
            ["telemetry.lock"],
        )


if __name__ == "__main__":
    unittest.main()
