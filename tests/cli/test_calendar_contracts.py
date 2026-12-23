"""Calendar contract tests for calendar grouping, windows, --last, DST and timezones."""

import datetime
import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from claude_cases.support import Fixture, run_command  # noqa: E402

TEST_NOW = "2026-03-29T12:00:00Z"
HELP_HINT = "\nRun 'ccusage --help' for usage.\n"


def stdout_text(result):
    return result.stdout.decode("utf-8")


def stderr_text(result):
    return result.stderr.decode("utf-8", errors="replace")


def run_cli(fixture, args, *, env=None, clock=None, check=True):
    merged_env = {
        "CCUSAGE_TEST_NOW": clock or TEST_NOW,
        "CODEX_HOME": str(fixture.path("codex")),
        "COLUMNS": "200",
        "LOG_LEVEL": "0",
    }
    if env:
        merged_env.update(env)
    return run_command(fixture, ["--offline", *args], env=merged_env, check=check)


def run_json(fixture, args, *, env=None, clock=None):
    return json.loads(stdout_text(run_cli(fixture, args, env=env, clock=clock)))


def period_tokens(report, section, focused_field=None):
    return [
        (row["period"] if "period" in row else row[focused_field], row["inputTokens"])
        for row in report[section]
    ]


def period_agent_tokens(report, section, focused_field=None):
    return [
        (
            row["period"] if "period" in row else row[focused_field],
            row["inputTokens"],
            row.get("metadata", {}).get("agents"),
        )
        for row in report[section]
    ]


def claude_line(timestamp, input_tokens, message_id, *, output_tokens=0, cost=1.0):
    return json.dumps(
        {
            "timestamp": timestamp,
            "sessionId": "session-a",
            "requestId": f"request-{message_id}",
            "message": {
                "id": message_id,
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


def seed_claude(
    fixture,
    rows,
    *,
    relative="projects/project-a/session-a.jsonl",
    output_tokens=0,
    cost=1.0,
):
    lines = [
        claude_line(
            timestamp,
            input_tokens,
            f"message-{index}",
            output_tokens=output_tokens,
            cost=cost,
        )
        for index, (timestamp, input_tokens) in enumerate(rows)
    ]
    fixture.write_file(relative, "\n".join(lines))


def codex_lines(timestamp, input_tokens, session_id):
    usage = {
        "input_tokens": input_tokens,
        "cached_input_tokens": 0,
        "output_tokens": 0,
        "reasoning_output_tokens": 0,
        "total_tokens": input_tokens,
    }
    records = [
        {
            "timestamp": timestamp,
            "type": "session_meta",
            "payload": {"id": session_id, "cli_version": "0.144.0"},
        },
        {
            "timestamp": timestamp,
            "type": "turn_context",
            "payload": {"model": "gpt-5"},
        },
        {
            "timestamp": timestamp,
            "type": "event_msg",
            "payload": {
                "type": "thread_settings_applied",
                "thread_settings": {"service_tier": "default"},
            },
        },
        {
            "timestamp": timestamp,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": dict(usage),
                    "last_token_usage": dict(usage),
                },
            },
        },
    ]
    return "\n".join(json.dumps(record, separators=(",", ":")) for record in records)


def seed_codex(fixture, rows):
    fixture.create_dir_all("projects")
    fixture.create_dir_all("codex/sessions")
    for index, (timestamp, input_tokens) in enumerate(rows):
        session_id = f"00000000-0000-4000-8000-{index:012d}"
        fixture.write_file(
            f"codex/sessions/entry-{index}.jsonl",
            codex_lines(timestamp, input_tokens, session_id),
        )


def seed_both(fixture, rows):
    seed_claude(fixture, rows)
    seed_codex(fixture, rows)


def write_config(fixture, config, relative="ccusage.json"):
    return fixture.write_file(
        relative, json.dumps(config, separators=(",", ":"))
    )


class CalendarGroupingTests(unittest.TestCase):
    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.close)
        return fixture

    def test_agent_and_unified_daily_weekly_monthly_group_across_year_and_month(self):
        fixture = self.fixture()
        seed_claude(
            fixture,
            [
                ("2025-12-31T23:30:00Z", 10),
                ("2026-01-04T12:00:00Z", 30),
                ("2026-02-28T23:30:00Z", 50),
            ],
        )
        seed_codex(
            fixture,
            [
                ("2026-01-01T00:30:00Z", 20),
                ("2026-01-05T12:00:00Z", 40),
                ("2026-03-01T00:30:00Z", 60),
            ],
        )

        daily_claude = run_json(
            fixture, ["claude", "daily", "--json", "--timezone", "UTC"]
        )
        self.assertEqual(
            period_tokens(daily_claude, "daily", "date"),
            [("2025-12-31", 10), ("2026-01-04", 30), ("2026-02-28", 50)],
        )
        self.assertEqual(daily_claude["totals"]["inputTokens"], 90)

        daily_codex = run_json(
            fixture, ["codex", "daily", "--json", "--timezone", "UTC"]
        )
        self.assertEqual(
            period_tokens(daily_codex, "daily", "date"),
            [("2026-01-01", 20), ("2026-01-05", 40), ("2026-03-01", 60)],
        )
        self.assertEqual(daily_codex["totals"]["inputTokens"], 120)

        daily_all = run_json(fixture, ["daily", "--json", "--timezone", "UTC"])
        self.assertEqual(
            period_agent_tokens(daily_all, "daily"),
            [
                ("2025-12-31", 10, ["claude"]),
                ("2026-01-01", 20, ["codex"]),
                ("2026-01-04", 30, ["claude"]),
                ("2026-01-05", 40, ["codex"]),
                ("2026-02-28", 50, ["claude"]),
                ("2026-03-01", 60, ["codex"]),
            ],
        )
        self.assertEqual(daily_all["totals"]["inputTokens"], 210)

        weekly_claude = run_json(
            fixture, ["claude", "weekly", "--json", "--timezone", "UTC"]
        )
        self.assertEqual(
            period_tokens(weekly_claude, "weekly", "week"),
            [("2025-12-28", 10), ("2026-01-04", 30), ("2026-02-22", 50)],
        )

        weekly_codex = run_json(
            fixture, ["codex", "weekly", "--json", "--timezone", "UTC"]
        )
        self.assertEqual(
            period_tokens(weekly_codex, "weekly", "week"),
            [("2025-12-29", 20), ("2026-01-05", 40), ("2026-02-23", 60)],
        )

        weekly_all = run_json(fixture, ["weekly", "--json", "--timezone", "UTC"])
        self.assertEqual(
            period_agent_tokens(weekly_all, "weekly"),
            [
                ("2025-12-29", 60, ["claude", "codex"]),
                ("2026-01-05", 40, ["codex"]),
                ("2026-02-23", 110, ["claude", "codex"]),
            ],
        )
        self.assertEqual(weekly_all["totals"]["inputTokens"], 210)

        monthly_claude = run_json(
            fixture, ["claude", "monthly", "--json", "--timezone", "UTC"]
        )
        self.assertEqual(
            period_tokens(monthly_claude, "monthly", "month"),
            [("2025-12", 10), ("2026-01", 30), ("2026-02", 50)],
        )

        monthly_codex = run_json(
            fixture, ["codex", "monthly", "--json", "--timezone", "UTC"]
        )
        self.assertEqual(
            period_tokens(monthly_codex, "monthly", "month"),
            [("2026-01", 60), ("2026-03", 60)],
        )

        monthly_all = run_json(fixture, ["monthly", "--json", "--timezone", "UTC"])
        self.assertEqual(
            period_agent_tokens(monthly_all, "monthly"),
            [
                ("2025-12", 10, ["claude"]),
                ("2026-01", 90, ["claude", "codex"]),
                ("2026-02", 50, ["claude"]),
                ("2026-03", 60, ["codex"]),
            ],
        )
        self.assertEqual(monthly_all["totals"]["inputTokens"], 210)

    def test_timestamp_offsets_use_report_timezone_for_agents_and_unified(self):
        fixture = self.fixture()
        rows = [
            ("2026-03-29T00:30:00+09:00", 1),
            ("2026-03-29T23:30:00-07:00", 2),
            ("2026-03-29T00:30:00+05:30", 4),
            ("2026-03-28T23:30:00-11:00", 8),
            ("2026-03-29T00:00:00Z", 16),
            ("2026-03-29T00:00:00.250+02:00", 32),
        ]
        seed_claude(fixture, rows)
        seed_codex(fixture, [(timestamp, tokens * 10) for timestamp, tokens in rows])

        cases = [
            (
                "UTC",
                [("2026-03-28", 37), ("2026-03-29", 24), ("2026-03-30", 2)],
                [("2026-03-28", 370), ("2026-03-29", 240), ("2026-03-30", 20)],
                [("2026-03-28", 407), ("2026-03-29", 264), ("2026-03-30", 22)],
            ),
            (
                "Asia/Tokyo",
                [("2026-03-29", 61), ("2026-03-30", 2)],
                [("2026-03-29", 610), ("2026-03-30", 20)],
                [("2026-03-29", 671), ("2026-03-30", 22)],
            ),
            (
                "America/Los_Angeles",
                [("2026-03-28", 53), ("2026-03-29", 10)],
                [("2026-03-28", 530), ("2026-03-29", 100)],
                [("2026-03-28", 583), ("2026-03-29", 110)],
            ),
            (
                "Asia/Kolkata",
                [("2026-03-28", 1), ("2026-03-29", 60), ("2026-03-30", 2)],
                [("2026-03-28", 10), ("2026-03-29", 600), ("2026-03-30", 20)],
                [("2026-03-28", 11), ("2026-03-29", 660), ("2026-03-30", 22)],
            ),
            (
                "Etc/GMT+5",
                [("2026-03-28", 53), ("2026-03-29", 8), ("2026-03-30", 2)],
                [("2026-03-28", 530), ("2026-03-29", 80), ("2026-03-30", 20)],
                [("2026-03-28", 583), ("2026-03-29", 88), ("2026-03-30", 22)],
            ),
        ]
        for timezone, expected_claude, expected_codex, expected_all in cases:
            with self.subTest(timezone=timezone):
                claude = run_json(
                    fixture,
                    ["claude", "daily", "--json", "--timezone", timezone],
                )
                self.assertEqual(
                    period_tokens(claude, "daily", "date"),
                    expected_claude,
                )
                self.assertEqual(claude["totals"]["inputTokens"], 63)

                codex = run_json(
                    fixture,
                    ["codex", "daily", "--json", "--timezone", timezone],
                )
                self.assertEqual(
                    period_tokens(codex, "daily", "date"),
                    expected_codex,
                )
                self.assertEqual(codex["totals"]["inputTokens"], 630)

                unified = run_json(
                    fixture,
                    ["daily", "--json", "--timezone", timezone],
                )
                self.assertEqual(
                    period_tokens(unified, "daily"),
                    expected_all,
                )
                self.assertTrue(
                    all(
                        row["metadata"]["agents"] == ["claude", "codex"]
                        for row in unified["daily"]
                    )
                )
                self.assertEqual(unified["totals"]["inputTokens"], 693)

        window_cases = [
            ("UTC", 24),
            ("Asia/Tokyo", 61),
            ("America/Los_Angeles", 10),
            ("Asia/Kolkata", 60),
        ]
        for timezone, expected_tokens in window_cases:
            with self.subTest(window_timezone=timezone):
                report = run_json(
                    fixture,
                    [
                        "claude",
                        "daily",
                        "--json",
                        "--timezone",
                        timezone,
                        "--since",
                        "2026-03-29",
                        "--until",
                        "2026-03-29",
                    ],
                )
                self.assertEqual(
                    period_tokens(report, "daily", "date"),
                    [("2026-03-29", expected_tokens)],
                )
                self.assertEqual(report["totals"]["inputTokens"], expected_tokens)

        unified_window = run_json(
            fixture,
            [
                "daily",
                "--json",
                "--timezone",
                "Asia/Kolkata",
                "--since",
                "2026-03-29",
                "--until",
                "2026-03-29",
            ],
        )
        self.assertEqual(
            period_tokens(unified_window, "daily"),
            [("2026-03-29", 660)],
        )

    def test_local_timezone_alias_and_override_across_agents_and_unified(self):
        fixture = self.fixture()
        rows = [
            ("2026-03-08T04:30:00Z", 1),
            ("2026-03-08T07:30:00Z", 2),
        ]
        seed_both(fixture, rows)

        cases = [
            (
                "America/New_York",
                [],
                [("2026-03-07", 1), ("2026-03-08", 2)],
                [("2026-03-07", 2), ("2026-03-08", 4)],
            ),
            (
                "America/New_York",
                ["--timezone", "local"],
                [("2026-03-07", 1), ("2026-03-08", 2)],
                [("2026-03-07", 2), ("2026-03-08", 4)],
            ),
            (
                "America/New_York",
                ["--timezone", "UTC"],
                [("2026-03-08", 3)],
                [("2026-03-08", 6)],
            ),
            (
                "Asia/Tokyo",
                [],
                [("2026-03-08", 3)],
                [("2026-03-08", 6)],
            ),
            (
                "Asia/Tokyo",
                ["--timezone", "local"],
                [("2026-03-08", 3)],
                [("2026-03-08", 6)],
            ),
            (
                "Asia/Tokyo",
                ["--timezone", "UTC"],
                [("2026-03-08", 3)],
                [("2026-03-08", 6)],
            ),
        ]
        for timezone, flags, expected_agent, expected_all in cases:
            with self.subTest(timezone=timezone, flags=flags):
                for command, field, expected in (
                    (["claude", "daily"], "date", expected_agent),
                    (["codex", "daily"], "date", expected_agent),
                    (["daily"], None, expected_all),
                ):
                    report = run_json(
                        fixture,
                        [*command, "--json", *flags],
                        env={"TZ": timezone},
                    )
                    self.assertEqual(
                        period_tokens(report, "daily", field),
                        expected,
                    )
                    total = sum(tokens for _period, tokens in expected)
                    self.assertEqual(report["totals"]["inputTokens"], total)

    def test_spring_and_autumn_dst_boundaries_london(self):
        fixture = self.fixture()
        rows = [
            ("2026-03-28T23:30:00Z", 10),
            ("2026-03-29T00:30:00Z", 20),
            ("2026-03-29T22:30:00Z", 30),
            ("2026-03-29T23:30:00Z", 40),
            ("2026-10-24T23:30:00Z", 50),
            ("2026-10-25T00:30:00Z", 60),
            ("2026-10-25T23:30:00Z", 70),
            ("2026-10-26T00:30:00Z", 80),
        ]
        seed_both(fixture, rows)
        expected_daily = [
            ("2026-03-28", 10),
            ("2026-03-29", 50),
            ("2026-03-30", 40),
            ("2026-10-25", 180),
            ("2026-10-26", 80),
        ]

        for command in (["claude", "daily"], ["codex", "daily"]):
            with self.subTest(command=command):
                report = run_json(
                    fixture,
                    [*command, "--json", "--timezone", "Europe/London"],
                )
                self.assertEqual(
                    period_tokens(report, "daily", "date"),
                    expected_daily,
                )
                self.assertEqual(report["totals"]["inputTokens"], 360)

        unified = run_json(
            fixture,
            ["daily", "--json", "--timezone", "Europe/London"],
        )
        self.assertEqual(
            period_tokens(unified, "daily"),
            [
                ("2026-03-28", 20),
                ("2026-03-29", 100),
                ("2026-03-30", 80),
                ("2026-10-25", 360),
                ("2026-10-26", 160),
            ],
        )
        self.assertEqual(unified["totals"]["inputTokens"], 720)

        spring = run_json(
            fixture,
            [
                "claude",
                "daily",
                "--json",
                "--timezone",
                "Europe/London",
                "--since",
                "2026-03-29",
                "--until",
                "2026-03-29",
            ],
        )
        self.assertEqual(
            period_tokens(spring, "daily", "date"),
            [("2026-03-29", 50)],
        )
        autumn = run_json(
            fixture,
            [
                "claude",
                "daily",
                "--json",
                "--timezone",
                "Europe/London",
                "--since",
                "2026-10-25",
                "--until",
                "2026-10-25",
            ],
        )
        self.assertEqual(
            period_tokens(autumn, "daily", "date"),
            [("2026-10-25", 180)],
        )
        unified_spring = run_json(
            fixture,
            [
                "daily",
                "--json",
                "--timezone",
                "Europe/London",
                "--since",
                "2026-03-29",
                "--until",
                "2026-03-29",
            ],
        )
        self.assertEqual(
            period_tokens(unified_spring, "daily"),
            [("2026-03-29", 100)],
        )

        weekly_claude = run_json(
            fixture,
            ["claude", "weekly", "--json", "--timezone", "Europe/London"],
        )
        self.assertEqual(
            period_tokens(weekly_claude, "weekly", "week"),
            [
                ("2026-03-22", 10),
                ("2026-03-29", 90),
                ("2026-10-25", 260),
            ],
        )
        weekly_unified = run_json(
            fixture,
            ["weekly", "--json", "--timezone", "Europe/London"],
        )
        self.assertEqual(
            period_tokens(weekly_unified, "weekly"),
            [
                ("2026-03-23", 120),
                ("2026-03-30", 80),
                ("2026-10-19", 360),
                ("2026-10-26", 160),
            ],
        )
        monthly_claude = run_json(
            fixture,
            ["claude", "monthly", "--json", "--timezone", "Europe/London"],
        )
        self.assertEqual(
            period_tokens(monthly_claude, "monthly", "month"),
            [("2026-03", 100), ("2026-10", 260)],
        )
        monthly_unified = run_json(
            fixture,
            ["monthly", "--json", "--timezone", "Europe/London"],
        )
        self.assertEqual(
            period_tokens(monthly_unified, "monthly"),
            [("2026-03", 200), ("2026-10", 520)],
        )

    def test_spring_and_autumn_dst_boundaries_new_york_codex(self):
        fixture = self.fixture()
        rows = [
            ("2026-03-07T23:30:00Z", 1),
            ("2026-03-08T04:59:59Z", 2),
            ("2026-03-08T05:00:00Z", 4),
            ("2026-03-08T06:59:59Z", 8),
            ("2026-03-08T07:00:00Z", 16),
            ("2026-03-09T03:59:59Z", 32),
            ("2026-03-09T04:00:00Z", 64),
            ("2026-11-01T03:59:59Z", 128),
            ("2026-11-01T04:00:00Z", 256),
            ("2026-11-01T01:30:00-04:00", 512),
            ("2026-11-01T01:30:00-05:00", 1024),
            ("2026-11-01T07:00:00Z", 2048),
            ("2026-11-02T04:59:59Z", 4096),
            ("2026-11-02T05:00:00Z", 8192),
        ]
        seed_codex(fixture, rows)
        expected_daily = [
            ("2026-03-07", 3),
            ("2026-03-08", 60),
            ("2026-03-09", 64),
            ("2026-10-31", 128),
            ("2026-11-01", 7936),
            ("2026-11-02", 8192),
        ]

        codex = run_json(
            fixture,
            ["codex", "daily", "--json", "--timezone", "America/New_York"],
        )
        self.assertEqual(
            period_tokens(codex, "daily", "date"),
            expected_daily,
        )
        self.assertEqual(codex["totals"]["inputTokens"], 16383)

        unified = run_json(
            fixture,
            ["daily", "--json", "--timezone", "America/New_York"],
        )
        self.assertEqual(
            period_agent_tokens(unified, "daily"),
            [
                (period, tokens, ["codex"])
                for period, tokens in expected_daily
            ],
        )
        self.assertEqual(unified["totals"]["inputTokens"], 16383)

        for date, expected_tokens in (
            ("2026-03-08", 60),
            ("2026-11-01", 7936),
        ):
            with self.subTest(date=date):
                report = run_json(
                    fixture,
                    [
                        "codex",
                        "daily",
                        "--json",
                        "--timezone",
                        "America/New_York",
                        "--since",
                        date,
                        "--until",
                        date,
                    ],
                )
                self.assertEqual(
                    period_tokens(report, "daily", "date"),
                    [(date, expected_tokens)],
                )

    def test_historical_years_pre_epoch_and_local_mean_time(self):
        fixture = self.fixture()
        rows = [
            ("1880-01-01T04:55:59Z", 64),
            ("1880-01-01T04:56:02Z", 128),
            ("1969-12-31T23:30:00Z", 1024),
            ("1970-01-01T00:30:00Z", 2048),
        ]
        seed_both(fixture, rows)
        new_york = [
            ("1879-12-31", 64),
            ("1880-01-01", 128),
            ("1969-12-31", 3072),
        ]
        utc = [
            ("1880-01-01", 192),
            ("1969-12-31", 1024),
            ("1970-01-01", 2048),
        ]
        tokyo = [("1880-01-01", 192), ("1970-01-01", 3072)]

        cases = [
            (["claude", "daily"], "America/New_York", new_york),
            (["claude", "daily"], "UTC", utc),
            (["claude", "daily"], "Asia/Tokyo", tokyo),
            (["codex", "daily"], "America/New_York", new_york),
            (["codex", "daily"], "UTC", utc),
        ]
        for command, timezone, expected in cases:
            with self.subTest(command=command, timezone=timezone):
                report = run_json(
                    fixture,
                    [*command, "--json", "--timezone", timezone],
                )
                self.assertEqual(
                    period_tokens(report, "daily", "date"),
                    expected,
                )
                self.assertEqual(report["totals"]["inputTokens"], 3264)

        unified = run_json(
            fixture,
            ["daily", "--json", "--timezone", "America/New_York"],
        )
        self.assertEqual(
            period_agent_tokens(unified, "daily"),
            [
                (period, tokens * 2, ["claude", "codex"])
                for period, tokens in new_york
            ],
        )
        self.assertEqual(unified["totals"]["inputTokens"], 6528)

        windows = [
            (
                [
                    "claude",
                    "daily",
                    "--json",
                    "--timezone",
                    "America/New_York",
                    "--since",
                    "1880-01-01",
                    "--until",
                    "1880-01-01",
                ],
                [("1880-01-01", 128)],
            ),
            (
                [
                    "claude",
                    "daily",
                    "--json",
                    "--timezone",
                    "America/New_York",
                    "--since",
                    "1879-12-31",
                    "--until",
                    "1879-12-31",
                ],
                [("1879-12-31", 64)],
            ),
            (
                [
                    "claude",
                    "daily",
                    "--json",
                    "--timezone",
                    "UTC",
                    "--since",
                    "1969-12-31",
                    "--until",
                    "1969-12-31",
                ],
                [("1969-12-31", 1024)],
            ),
            (
                [
                    "claude",
                    "weekly",
                    "--json",
                    "--timezone",
                    "UTC",
                    "--start-of-week",
                    "sunday",
                    "--since",
                    "1969-12-29",
                    "--until",
                    "1970-01-04",
                ],
                [("1969-12-28", 3072)],
            ),
            (
                [
                    "claude",
                    "monthly",
                    "--json",
                    "--timezone",
                    "UTC",
                    "--since",
                    "1969-12-01",
                    "--until",
                    "1970-01-31",
                ],
                [("1969-12", 1024), ("1970-01", 2048)],
            ),
        ]
        for args, expected in windows:
            with self.subTest(args=args):
                report = run_json(fixture, args)
                section = args[1]
                field = {"daily": "date", "weekly": "week", "monthly": "month"}[
                    section
                ]
                self.assertEqual(
                    period_tokens(report, section, field),
                    expected,
                )

        for timezone in ("+05:30", "UTC+5"):
            with self.subTest(timezone=timezone):
                result = run_cli(
                    fixture,
                    ["daily", "--json", "--timezone", timezone],
                    check=False,
                )
                self.assertEqual(result.returncode, 2, stderr_text(result))
                self.assertEqual(result.stdout, b"")
                self.assertEqual(
                    stderr_text(result),
                    f"Invalid value for --timezone '{timezone}'. Expected an IANA "
                    "timezone name such as UTC or America/New_York, or 'local' "
                    "for the system timezone." + HELP_HINT,
                )

    def test_window_bounds_date_formats_and_leap_day(self):
        fixture = self.fixture()
        rows = [
            ("2024-02-28T23:30:00Z", 1),
            ("2024-02-29T12:00:00Z", 2),
            ("2024-03-01T00:30:00Z", 4),
        ]
        seed_both(fixture, rows)
        cases = [
            (
                ["claude", "daily"],
                "daily",
                "date",
                [("2024-02-29", 2), ("2024-03-01", 4)],
                6,
            ),
            (
                ["claude", "weekly"],
                "weekly",
                "week",
                [("2024-02-25", 6)],
                6,
            ),
            (
                ["claude", "monthly"],
                "monthly",
                "month",
                [("2024-02", 2), ("2024-03", 4)],
                6,
            ),
            (
                ["codex", "daily"],
                "daily",
                "date",
                [("2024-02-29", 2), ("2024-03-01", 4)],
                6,
            ),
            (
                ["daily"],
                "daily",
                None,
                [("2024-02-29", 4), ("2024-03-01", 8)],
                12,
            ),
        ]
        for command, section, field, expected, total in cases:
            with self.subTest(command=command):
                dashed = run_json(
                    fixture,
                    [
                        *command,
                        "--json",
                        "--timezone",
                        "UTC",
                        "--since",
                        "2024-02-29",
                        "--until",
                        "2024-03-01",
                    ],
                )
                compact = run_json(
                    fixture,
                    [
                        *command,
                        "--json",
                        "--timezone",
                        "UTC",
                        "--since",
                        "20240229",
                        "--until",
                        "20240301",
                    ],
                )
                self.assertEqual(compact, dashed)
                self.assertEqual(
                    period_tokens(dashed, section, field),
                    expected,
                )
                self.assertEqual(dashed["totals"]["inputTokens"], total)

        since_only = run_json(
            fixture,
            [
                "claude",
                "daily",
                "--json",
                "--timezone",
                "UTC",
                "--since",
                "2024-02-29",
            ],
        )
        self.assertEqual(
            period_tokens(since_only, "daily", "date"),
            [("2024-02-29", 2), ("2024-03-01", 4)],
        )
        until_only = run_json(
            fixture,
            [
                "claude",
                "daily",
                "--json",
                "--timezone",
                "UTC",
                "--until",
                "2024-02-29",
            ],
        )
        self.assertEqual(
            period_tokens(until_only, "daily", "date"),
            [("2024-02-28", 1), ("2024-02-29", 2)],
        )

    def test_table_date_labels_and_locale_environment_are_fixed_english(self):
        fixture = self.fixture()
        seed_claude(
            fixture,
            [("2026-03-29T12:00:00Z", 1234)],
            output_tokens=56,
            cost=12.34,
        )
        commands = [
            (["daily", "--timezone", "UTC"], "Date", "2026-03-29"),
            (["weekly", "--timezone", "UTC"], "Week", "2026-03-23"),
            (["monthly", "--timezone", "UTC"], "Month", "2026-03"),
            (
                ["claude", "monthly", "--timezone", "UTC"],
                "Month",
                "2026-03",
            ),
        ]
        for args, header, label in commands:
            with self.subTest(args=args):
                c_environment = {
                    "COLUMNS": "240",
                    "LANG": "C",
                    "LC_ALL": "C",
                }
                french_environment = {
                    "COLUMNS": "240",
                    "LANG": "fr_FR.UTF-8",
                    "LC_ALL": "fr_FR.UTF-8",
                    "LC_NUMERIC": "de_DE.UTF-8",
                }
                c_output = stdout_text(
                    run_cli(fixture, args, env=c_environment)
                )
                french_output = stdout_text(
                    run_cli(fixture, args, env=french_environment)
                )
                self.assertEqual(french_output, c_output)
                self.assertIn(header, c_output)
                self.assertIn(label, c_output)
                self.assertIn("1,234", c_output)
                self.assertIn("1,290", c_output)
                self.assertIn("$12.34", c_output)
                self.assertNotIn("1.234", c_output)
                self.assertNotIn("12,34", c_output)


class CalendarLastTests(unittest.TestCase):
    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.close)
        return fixture

    def test_last_resolves_inclusive_periods_across_day_week_month_and_year(self):
        fixture = self.fixture()
        first = datetime.date(2025, 12, 20)
        last = datetime.date(2026, 3, 31)
        rows = []
        current = first
        index = 0
        while current <= last:
            rows.append((f"{current.isoformat()}T12:00:00Z", 1))
            current += datetime.timedelta(days=1)
            index += 1
        seed_claude(fixture, rows)

        march_cases = [
            (
                ["claude", "daily", "--json", "--timezone", "UTC", "--last", "1"],
                "daily",
                "date",
                [("2026-03-29", 1)],
                1,
            ),
            (
                ["claude", "daily", "--json", "--timezone", "UTC", "--last", "3"],
                "daily",
                "date",
                [("2026-03-27", 1), ("2026-03-28", 1), ("2026-03-29", 1)],
                3,
            ),
            (
                ["claude", "weekly", "--json", "--timezone", "UTC", "--last", "1"],
                "weekly",
                "week",
                [("2026-03-29", 3)],
                3,
            ),
            (
                ["claude", "weekly", "--json", "--timezone", "UTC", "--last", "2"],
                "weekly",
                "week",
                [("2026-03-22", 7), ("2026-03-29", 3)],
                10,
            ),
            (
                [
                    "claude",
                    "weekly",
                    "--json",
                    "--timezone",
                    "UTC",
                    "--last",
                    "1",
                    "-w",
                    "monday",
                ],
                "weekly",
                "week",
                [("2026-03-23", 7)],
                7,
            ),
            (
                [
                    "claude",
                    "weekly",
                    "--json",
                    "--timezone",
                    "UTC",
                    "--last",
                    "2",
                    "-w",
                    "monday",
                ],
                "weekly",
                "week",
                [("2026-03-16", 7), ("2026-03-23", 7)],
                14,
            ),
            (
                ["claude", "monthly", "--json", "--timezone", "UTC", "--last", "1"],
                "monthly",
                "month",
                [("2026-03", 31)],
                31,
            ),
            (
                ["claude", "monthly", "--json", "--timezone", "UTC", "--last", "2"],
                "monthly",
                "month",
                [("2026-02", 28), ("2026-03", 31)],
                59,
            ),
        ]
        for args, section, field, expected, total in march_cases:
            with self.subTest(args=args):
                report = run_json(fixture, args)
                self.assertEqual(
                    period_tokens(report, section, field),
                    expected,
                )
                self.assertEqual(report["totals"]["inputTokens"], total)

        january_cases = [
            (
                ["claude", "daily", "--json", "--timezone", "UTC", "--last", "2"],
                "daily",
                "date",
                [("2025-12-31", 1), ("2026-01-01", 1)],
                2,
            ),
            (
                ["claude", "weekly", "--json", "--timezone", "UTC", "--last", "2"],
                "weekly",
                "week",
                [("2025-12-21", 7), ("2025-12-28", 7)],
                14,
            ),
            (
                [
                    "claude",
                    "weekly",
                    "--json",
                    "--timezone",
                    "UTC",
                    "--last",
                    "2",
                    "-w",
                    "monday",
                ],
                "weekly",
                "week",
                [("2025-12-22", 7), ("2025-12-29", 7)],
                14,
            ),
            (
                ["claude", "monthly", "--json", "--timezone", "UTC", "--last", "2"],
                "monthly",
                "month",
                [("2025-12", 12), ("2026-01", 31)],
                43,
            ),
        ]
        for args, section, field, expected, total in january_cases:
            with self.subTest(args=args, clock="2026-01-01T00:30:00Z"):
                report = run_json(
                    fixture,
                    args,
                    clock="2026-01-01T00:30:00Z",
                )
                self.assertEqual(
                    period_tokens(report, section, field),
                    expected,
                )
                self.assertEqual(report["totals"]["inputTokens"], total)

        bare = run_json(
            fixture,
            ["--json", "--timezone", "UTC", "--last", "1"],
        )
        self.assertEqual(period_tokens(bare, "daily"), [("2026-03-29", 1)])
        global_weekly = run_json(
            fixture,
            ["--last", "2", "weekly", "--json", "--timezone", "UTC"],
            clock="2026-01-01T00:30:00Z",
        )
        self.assertEqual(
            period_tokens(global_weekly, "weekly"),
            [("2025-12-22", 7), ("2025-12-29", 7)],
        )

    def test_last_default_week_start_in_unified_report(self):
        fixture = self.fixture()
        rows = [
            ("2026-03-28T12:00:00Z", 1),
            ("2026-03-29T12:00:00Z", 2),
            ("2026-03-30T12:00:00Z", 4),
        ]
        seed_both(fixture, rows)
        cases = [
            (
                ["weekly", "--json", "--timezone", "UTC", "--last", "1"],
                [("2026-03-23", 6, ["claude", "codex"])],
                6,
            ),
            (
                ["weekly", "--json", "--timezone", "UTC", "--last", "2"],
                [("2026-03-23", 6, ["claude", "codex"])],
                6,
            ),
            (
                ["weekly", "--json", "--timezone", "UTC", "--last", "1", "-w", "monday"],
                [("2026-03-23", 6, ["claude", "codex"])],
                6,
            ),
            (
                ["weekly", "--json", "--timezone", "UTC", "--last", "1", "-w", "sunday"],
                [("2026-03-29", 12, ["claude", "codex"])],
                12,
            ),
        ]
        for args, expected, total in cases:
            with self.subTest(args=args):
                report = run_json(fixture, args)
                self.assertEqual(
                    period_agent_tokens(report, "weekly"),
                    expected,
                )
                self.assertEqual(report["totals"]["inputTokens"], total)

        claude = run_json(
            fixture,
            ["claude", "weekly", "--json", "--timezone", "UTC", "--last", "1"],
        )
        self.assertEqual(
            period_tokens(claude, "weekly", "week"),
            [("2026-03-29", 6)],
        )
        codex = run_json(
            fixture,
            ["codex", "weekly", "--json", "--timezone", "UTC", "--last", "1"],
        )
        self.assertEqual(
            period_tokens(codex, "weekly", "week"),
            [("2026-03-23", 3)],
        )

    def test_last_uses_timezone_clock_offsets_and_leap_day(self):
        fixture = self.fixture()
        rows = [
            ("2025-12-28T12:00:00Z", 5),
            ("2025-12-29T12:00:00Z", 7),
            ("2025-12-31T23:30:00Z", 10),
            ("2026-01-01T00:30:00Z", 20),
            ("2026-03-28T12:00:00Z", 1),
            ("2026-03-29T12:00:00Z", 2),
            ("2024-02-29T12:00:00Z", 1),
            ("2024-03-01T00:30:00Z", 2),
            ("2024-03-01T08:00:00Z", 4),
        ]
        seed_both(fixture, rows)

        unified_daily = run_json(
            fixture,
            ["daily", "--json", "--timezone", "UTC", "--last", "1"],
            clock="2026-01-01T00:30:00Z",
        )
        self.assertEqual(
            period_agent_tokens(unified_daily, "daily"),
            [("2026-01-01", 40, ["claude", "codex"])],
        )
        unified_monthly = run_json(
            fixture,
            ["monthly", "--json", "--timezone", "UTC", "--last", "1"],
            clock="2026-01-01T00:30:00Z",
        )
        self.assertEqual(
            period_agent_tokens(unified_monthly, "monthly"),
            [("2026-01", 40, ["claude", "codex"])],
        )
        claude_la = run_json(
            fixture,
            [
                "claude",
                "daily",
                "--json",
                "--timezone",
                "America/Los_Angeles",
                "--last",
                "1",
            ],
            clock="2026-01-01T00:30:00Z",
        )
        self.assertEqual(
            period_tokens(claude_la, "daily", "date"),
            [("2025-12-31", 30)],
        )
        codex_tokyo = run_json(
            fixture,
            [
                "codex",
                "monthly",
                "--json",
                "--timezone",
                "Asia/Tokyo",
                "--last",
                "1",
            ],
            clock="2026-01-01T00:30:00Z",
        )
        self.assertEqual(
            period_tokens(codex_tokyo, "monthly", "month"),
            [("2026-01", 30)],
        )
        unified_la = run_json(
            fixture,
            [
                "monthly",
                "--json",
                "--timezone",
                "America/Los_Angeles",
                "--last",
                "1",
            ],
            clock="2026-01-01T00:30:00Z",
        )
        self.assertEqual(
            period_agent_tokens(unified_la, "monthly"),
            [("2025-12", 84, ["claude", "codex"])],
        )

        unified_week = run_json(
            fixture,
            ["weekly", "--json", "--timezone", "UTC", "--last", "1"],
            clock="2025-12-29T00:30:00Z",
        )
        self.assertEqual(
            period_tokens(unified_week, "weekly"),
            [("2025-12-29", 74)],
        )
        self.assertEqual(unified_week["totals"]["inputTokens"], 74)

        clock_offset = "2026-03-29T00:00:00+09:00"
        utc_today = run_json(
            fixture,
            ["daily", "--json", "--timezone", "UTC", "--last", "1"],
            clock=clock_offset,
        )
        self.assertEqual(
            period_tokens(utc_today, "daily"),
            [("2026-03-28", 2)],
        )
        tokyo_today = run_json(
            fixture,
            ["daily", "--json", "--timezone", "Asia/Tokyo", "--last", "1"],
            clock=clock_offset,
        )
        self.assertEqual(
            period_tokens(tokyo_today, "daily"),
            [("2026-03-29", 4)],
        )

        leap_cases = [
            (
                [
                    "claude",
                    "monthly",
                    "--json",
                    "--timezone",
                    "America/Los_Angeles",
                    "--last",
                    "1",
                ],
                "monthly",
                "month",
                [("2024-02", 3)],
            ),
            (
                [
                    "monthly",
                    "--json",
                    "--timezone",
                    "America/Los_Angeles",
                    "--last",
                    "1",
                ],
                "monthly",
                "month",
                [("2024-02", 6)],
            ),
            (
                ["monthly", "--json", "--timezone", "UTC", "--last", "1"],
                "monthly",
                "month",
                [("2024-03", 12)],
            ),
        ]
        for args, section, field, expected in leap_cases:
            with self.subTest(args=args):
                report = run_json(
                    fixture,
                    args,
                    clock="2024-03-01T00:30:00Z",
                )
                self.assertEqual(
                    period_tokens(report, section, field),
                    expected,
                )

    def test_last_errors_for_overflow_and_out_of_range_counts(self):
        fixture = self.fixture()
        seed_claude(fixture, [("2026-03-29T12:00:00Z", 1)])

        for command in ("daily", "weekly", "monthly"):
            with self.subTest(command=command, last="4294967295"):
                result = run_cli(
                    fixture,
                    [
                        command,
                        "--json",
                        "--timezone",
                        "UTC",
                        "--last",
                        "4294967295",
                    ],
                    check=False,
                )
                self.assertEqual(result.returncode, 2, stderr_text(result))
                self.assertEqual(result.stdout, b"")
                self.assertEqual(
                    stderr_text(result),
                    "Could not resolve --last 4294967295 from today's date"
                    + HELP_HINT,
                )
            with self.subTest(command=command, last="4294967296"):
                result = run_cli(
                    fixture,
                    [
                        command,
                        "--json",
                        "--timezone",
                        "UTC",
                        "--last",
                        "4294967296",
                    ],
                    check=False,
                )
                self.assertEqual(result.returncode, 2, stderr_text(result))
                self.assertEqual(result.stdout, b"")
                self.assertEqual(
                    stderr_text(result),
                    "Invalid value for --last '4294967296'. Expected a whole "
                    "number of periods, 1 or greater." + HELP_HINT,
                )


class CalendarConfigTests(unittest.TestCase):
    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.close)
        return fixture

    def week_rows(self):
        return [
            (f"2026-03-{day:02d}T12:00:00Z", tokens)
            for day, tokens in [
                (22, 1),
                (23, 2),
                (24, 3),
                (25, 4),
                (26, 5),
                (27, 6),
                (28, 7),
                (29, 8),
                (30, 9),
            ]
        ]

    def test_week_start_defaults_all_seven_days_and_agent_overrides(self):
        fixture = self.fixture()
        seed_both(fixture, self.week_rows())
        expected_all = [
            ("sunday", [("2026-03-22", 56), ("2026-03-29", 34)]),
            (
                "monday",
                [
                    ("2026-03-16", 2),
                    ("2026-03-23", 70),
                    ("2026-03-30", 18),
                ],
            ),
            ("tuesday", [("2026-03-17", 6), ("2026-03-24", 84)]),
            ("wednesday", [("2026-03-18", 12), ("2026-03-25", 78)]),
            ("thursday", [("2026-03-19", 20), ("2026-03-26", 70)]),
            ("friday", [("2026-03-20", 30), ("2026-03-27", 60)]),
            ("saturday", [("2026-03-21", 42), ("2026-03-28", 48)]),
        ]
        for week_start, expected in expected_all:
            with self.subTest(week_start=week_start):
                report = run_json(
                    fixture,
                    [
                        "weekly",
                        "--json",
                        "--timezone",
                        "UTC",
                        "--start-of-week",
                        week_start,
                    ],
                )
                self.assertEqual(
                    period_tokens(report, "weekly"),
                    expected,
                )
                self.assertEqual(report["totals"]["inputTokens"], 90)

        default_cases = [
            (
                ["claude", "weekly"],
                [("2026-03-22", 28), ("2026-03-29", 17)],
            ),
            (
                ["codex", "weekly"],
                [("2026-03-16", 1), ("2026-03-23", 35), ("2026-03-30", 9)],
            ),
            (
                ["claude", "weekly", "-w", "wednesday"],
                [("2026-03-18", 6), ("2026-03-25", 39)],
            ),
            (
                ["codex", "weekly", "-w", "friday"],
                [("2026-03-20", 15), ("2026-03-27", 30)],
            ),
        ]
        for command, expected in default_cases:
            with self.subTest(command=command):
                report = run_json(
                    fixture,
                    [*command, "--json", "--timezone", "UTC"],
                )
                self.assertEqual(
                    period_tokens(report, "weekly", "week"),
                    expected,
                )
                self.assertEqual(report["totals"]["inputTokens"], 45)

    def test_week_start_config_layer_precedence_and_cli_override(self):
        fixture = self.fixture()
        seed_both(fixture, self.week_rows())
        base_config = {
            "defaults": {"startOfWeek": "monday"},
            "commands": {
                "weekly": {"startOfWeek": "tuesday"},
                "claude weekly": {"startOfWeek": "wednesday"},
                "claude:weekly": {"startOfWeek": "thursday"},
            },
        }
        config_path = write_config(fixture, base_config)
        claude_base = run_json(
            fixture,
            [
                "claude",
                "weekly",
                "--json",
                "--timezone",
                "UTC",
                "--config",
                str(config_path),
            ],
        )
        self.assertEqual(
            period_tokens(claude_base, "weekly", "week"),
            [("2026-03-19", 10), ("2026-03-26", 35)],
        )
        unified_base = run_json(
            fixture,
            [
                "weekly",
                "--json",
                "--timezone",
                "UTC",
                "--config",
                str(config_path),
            ],
        )
        self.assertEqual(
            period_tokens(unified_base, "weekly"),
            [("2026-03-17", 6), ("2026-03-24", 84)],
        )

        friday_default_config = {
            **base_config,
            "claude": {"defaults": {"startOfWeek": "friday"}},
        }
        write_config(fixture, friday_default_config)
        claude_friday = run_json(
            fixture,
            [
                "claude",
                "weekly",
                "--json",
                "--timezone",
                "UTC",
                "--config",
                str(config_path),
            ],
        )
        self.assertEqual(
            period_tokens(claude_friday, "weekly", "week"),
            [("2026-03-20", 15), ("2026-03-27", 30)],
        )

        full_config = {
            **friday_default_config,
            "commands": {
                **friday_default_config["commands"],
                "codex weekly": {"startOfWeek": "friday"},
                "codex:weekly": {"startOfWeek": "saturday"},
            },
            "claude": {
                "defaults": {"startOfWeek": "friday"},
                "commands": {"weekly": {"startOfWeek": "saturday"}},
            },
            "codex": {
                "defaults": {"startOfWeek": "friday"},
                "commands": {"weekly": {"startOfWeek": "saturday"}},
            },
        }
        write_config(fixture, full_config)
        full_cases = [
            (
                ["claude", "weekly"],
                "week",
                [("2026-03-21", 21), ("2026-03-28", 24)],
            ),
            (
                ["codex", "weekly"],
                "week",
                [("2026-03-21", 21), ("2026-03-28", 24)],
            ),
            (
                ["weekly"],
                None,
                [("2026-03-17", 6), ("2026-03-24", 84)],
            ),
            (
                ["weekly", "--start-of-week=sunday"],
                None,
                [("2026-03-22", 56), ("2026-03-29", 34)],
            ),
            (
                ["claude", "weekly", "--start-of-week", "sunday"],
                "week",
                [("2026-03-22", 28), ("2026-03-29", 17)],
            ),
        ]
        for command, field, expected in full_cases:
            with self.subTest(command=command):
                report = run_json(
                    fixture,
                    [
                        *command,
                        "--json",
                        "--timezone",
                        "UTC",
                        "--config",
                        str(config_path),
                    ],
                )
                self.assertEqual(
                    period_tokens(report, "weekly", field),
                    expected,
                )

    def test_discovered_config_precedence_for_calendar_settings(self):
        fixture = self.fixture()
        seed_both(fixture, self.week_rows())
        root_config = write_config(
            fixture, {"defaults": {"startOfWeek": "saturday"}}
        )
        write_config(
            fixture,
            {"defaults": {"startOfWeek": "friday"}},
            relative="cwd/.ccusage/ccusage.json",
        )
        discovered = run_json(
            fixture,
            ["weekly", "--json", "--timezone", "UTC"],
        )
        self.assertEqual(
            period_tokens(discovered, "weekly"),
            [("2026-03-20", 30), ("2026-03-27", 60)],
        )
        explicit = run_json(
            fixture,
            [
                "weekly",
                "--json",
                "--timezone",
                "UTC",
                "--config",
                str(root_config),
            ],
        )
        self.assertEqual(
            period_tokens(explicit, "weekly"),
            [("2026-03-21", 42), ("2026-03-28", 48)],
        )

    def test_config_calendar_window_and_timezone_precedence(self):
        fixture = self.fixture()
        rows = [
            (f"2026-03-{day:02d}T12:00:00Z", 1)
            for day in range(22, 31)
        ]
        seed_both(fixture, rows)
        config_path = write_config(
            fixture,
            {
                "defaults": {
                    "since": "2026-03-23",
                    "until": "2026-03-24",
                    "timezone": "UTC",
                },
                "commands": {
                    "daily": {
                        "since": "2026-03-24",
                        "until": "2026-03-25",
                    },
                    "claude daily": {"since": "2026-03-25"},
                    "claude:daily": {"until": "2026-03-26"},
                },
                "claude": {
                    "defaults": {"since": "2026-03-27"},
                    "commands": {"daily": {"until": "2026-03-28"}},
                },
                "codex": {
                    "defaults": {"since": "2026-03-26"},
                    "commands": {"daily": {"until": "2026-03-27"}},
                },
            },
        )
        focused_cases = [
            (
                ["claude", "daily"],
                [("2026-03-27", 1), ("2026-03-28", 1)],
                2,
            ),
            (
                ["codex", "daily"],
                [("2026-03-26", 1), ("2026-03-27", 1)],
                2,
            ),
        ]
        for command, expected, total in focused_cases:
            with self.subTest(command=command):
                report = run_json(
                    fixture,
                    [
                        *command,
                        "--json",
                        "--config",
                        str(config_path),
                    ],
                )
                self.assertEqual(
                    period_tokens(report, "daily", "date"),
                    expected,
                )
                self.assertEqual(report["totals"]["inputTokens"], total)
        unified = run_json(
            fixture,
            [
                "daily",
                "--json",
                "--config",
                str(config_path),
            ],
        )
        self.assertEqual(
            period_agent_tokens(unified, "daily"),
            [
                ("2026-03-26", 1, ["codex"]),
                ("2026-03-27", 2, ["claude", "codex"]),
                ("2026-03-28", 1, ["claude"]),
            ],
        )
        self.assertEqual(unified["totals"]["inputTokens"], 4)

        repaired = run_json(
            fixture,
            [
                "claude",
                "daily",
                "--json",
                "--config",
                str(config_path),
                "--since",
                "2026-03-23",
            ],
        )
        self.assertEqual(
            period_tokens(repaired, "daily", "date"),
            [(f"2026-03-{day:02d}", 1) for day in range(23, 29)],
        )
        reversed_result = run_cli(
            fixture,
            [
                "claude",
                "daily",
                "--json",
                "--config",
                str(config_path),
                "--since",
                "2026-03-30",
            ],
            check=False,
        )
        self.assertEqual(reversed_result.returncode, 2)
        self.assertEqual(
            stderr_text(reversed_result),
            "The --since date '20260330' is later than the --until date "
            "'20260328'." + HELP_HINT,
        )
        unified_cli = run_json(
            fixture,
            [
                "daily",
                "--json",
                "--config",
                str(config_path),
                "--since",
                "2026-03-23",
                "--until",
                "2026-03-24",
            ],
        )
        self.assertEqual(
            period_agent_tokens(unified_cli, "daily"),
            [
                ("2026-03-23", 2, ["claude", "codex"]),
                ("2026-03-24", 2, ["claude", "codex"]),
            ],
        )

    def test_config_timezone_week_start_and_last_interactions(self):
        fixture = self.fixture()
        rows = [
            ("2026-03-27T12:00:00Z", 1),
            ("2026-03-28T12:00:00Z", 2),
            ("2026-03-28T16:00:00Z", 4),
            ("2026-03-29T12:00:00Z", 8),
            ("2026-03-30T12:00:00Z", 16),
        ]
        seed_both(fixture, rows)
        config_path = write_config(
            fixture,
            {
                "defaults": {
                    "timezone": "UTC",
                    "since": "2026-03-27",
                    "until": "2026-03-27",
                    "startOfWeek": "sunday",
                },
                "commands": {"weekly": {"startOfWeek": "monday"}},
                "claude": {"defaults": {"timezone": "Asia/Tokyo"}},
                "codex": {"defaults": {"timezone": "America/Los_Angeles"}},
            },
        )
        clock = "2026-03-28T17:00:00Z"
        unified_last_cases = [
            (
                [
                    "daily",
                    "--json",
                    "--by-agent",
                    "--config",
                    str(config_path),
                    "--last",
                    "1",
                ],
                [
                    ("2026-03-28", 6, ["codex"]),
                    ("2026-03-29", 12, ["claude"]),
                ],
                18,
            ),
            (
                [
                    "daily",
                    "--json",
                    "--by-agent",
                    "--config",
                    str(config_path),
                    "--last",
                    "1",
                    "--timezone",
                    "UTC",
                ],
                [("2026-03-28", 12, ["claude", "codex"])],
                12,
            ),
        ]
        for args, expected, total in unified_last_cases:
            with self.subTest(args=args):
                report = run_json(fixture, args, clock=clock)
                self.assertEqual(
                    period_agent_tokens(report, "daily"),
                    expected,
                )
                self.assertEqual(report["totals"]["inputTokens"], total)
        focused_last_cases = [
            (
                [
                    "claude",
                    "daily",
                    "--json",
                    "--config",
                    str(config_path),
                    "--last",
                    "1",
                ],
                [("2026-03-29", 12)],
                12,
            ),
            (
                [
                    "codex",
                    "daily",
                    "--json",
                    "--config",
                    str(config_path),
                    "--last",
                    "1",
                ],
                [("2026-03-28", 6)],
                6,
            ),
        ]
        for args, expected, total in focused_last_cases:
            with self.subTest(args=args):
                report = run_json(fixture, args, clock=clock)
                self.assertEqual(
                    period_tokens(report, "daily", "date"),
                    expected,
                )
                self.assertEqual(report["totals"]["inputTokens"], total)

        week_config_path = write_config(
            fixture,
            {
                "defaults": {
                    "startOfWeek": "sunday",
                    "timezone": "UTC",
                },
                "commands": {
                    "weekly": {"startOfWeek": "monday"},
                },
            },
        )
        week_cases = [
            (
                ["weekly", "--config", str(week_config_path), "--last", "1"],
                [("2026-03-23", 30)],
            ),
            (
                [
                    "weekly",
                    "--config",
                    str(week_config_path),
                    "--last",
                    "1",
                    "-w",
                    "sunday",
                ],
                [("2026-03-29", 48)],
            ),
        ]
        for args, expected in week_cases:
            with self.subTest(args=args):
                report = run_json(
                    fixture,
                    [*args, "--json", "--timezone", "UTC"],
                )
                self.assertEqual(
                    period_tokens(report, "weekly"),
                    expected,
                )

        default_only_path = write_config(
            fixture,
            {"defaults": {"startOfWeek": "sunday", "timezone": "UTC"}},
        )
        default_only = run_json(
            fixture,
            [
                "weekly",
                "--json",
                "--timezone",
                "UTC",
                "--config",
                str(default_only_path),
                "--last",
                "1",
            ],
        )
        self.assertEqual(
            period_tokens(default_only, "weekly"),
            [("2026-03-29", 48)],
        )


if __name__ == "__main__":
    unittest.main()
