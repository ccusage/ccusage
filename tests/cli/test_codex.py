"""End-to-end Codex CLI tests ported from codex_cli.rs."""

import json
import os
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from codex_cases.support import (  # noqa: E402
    Fixture,
    assert_cost_close,
    assert_json_snapshot,
    assert_snapshot_equal,
    compact_json,
    fixture_bytes,
    fixture_text,
    run_cli,
    run_cli_output,
    run_hermetic,
)

SESSION_UUID = "01a0bb8c-c7c0-7630-9d82-860b875930f0"
SESSION_ID = "2026/09/19/rollout-2026-09-19T23-22-40-01a0bb8c-c7c0-7630-9d82-860b875930f0"
SESSION_FILE = "rollout-2026-09-19T23-22-40-01a0bb8c-c7c0-7630-9d82-860b875930f0"
OTHER_UUID = "01a0cc9d-d8d1-8741-ae93-971c986041a1"


def usage(timestamp, input_tokens, output_tokens):
    return compact_json({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "model": "gpt-5",
                "last_token_usage": {
                    "input_tokens": input_tokens,
                    "cached_input_tokens": 10,
                    "output_tokens": output_tokens,
                    "reasoning_output_tokens": 0,
                    "total_tokens": input_tokens + output_tokens,
                },
            },
        },
    })


def compaction(timestamp):
    return "\n".join([
        compact_json({"type": "turn_context", "payload": {"model": "gpt-5"}}),
        compact_json({
            "timestamp": timestamp,
            "type": "token_usage_record",
            "payload": {
                "response_id": "compaction-response",
                "usage": {"input_tokens": 40, "output_tokens": 0},
            },
        }),
        compact_json({
            "type": "compacted",
            "payload": {"compaction_response_id": "compaction-response"},
        }),
    ])


def recorded_request(timestamp):
    return "\n".join([
        compact_json({
            "timestamp": timestamp,
            "type": "token_usage_record",
            "payload": {
                "response_id": "resp_parent",
                "usage": {
                    "input_tokens": 1000,
                    "cached_input_tokens": 10,
                    "output_tokens": 10,
                    "total_tokens": 1010,
                },
            },
        }),
        usage(timestamp, 1000, 10),
    ])


def seed_codex_fixture(fixture):
    fixture.write_file(
        f"codex/sessions/2026/09/19/{SESSION_FILE}.jsonl",
        usage("2026-09-19T23:22:40.000Z", 100, 50),
    )
    fixture.write_file(
        "codex/sessions/2026/09/20/rollout-2026-09-20T10-00-00-01a0cc9d-d8d1-8741-ae93-971c986041a1.jsonl",
        usage("2026-09-20T10:00:00.000Z", 900, 100),
    )


def seed_issue_1970_fixture(fixture):
    fixture.write_file(
        "codex/sessions/2026/01/05/child.jsonl",
        fixture_text("issue_1970.jsonl"),
    )


def tier_settings(timestamp, tier):
    return compact_json({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "thread_settings_applied",
            "thread_settings": {"service_tier": tier},
        },
    })


def tier_request(timestamp, model, input_tokens, cached_input_tokens, output_tokens):
    return compact_json({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "model": model,
                "last_token_usage": {
                    "input_tokens": input_tokens,
                    "cached_input_tokens": cached_input_tokens,
                    "output_tokens": output_tokens,
                    "total_tokens": input_tokens + output_tokens,
                },
            },
        },
    })



class CodexCliTests(unittest.TestCase):
    def test_recorded_total_survives_grouping_without_changing_cost(self):
        with Fixture() as fixture:
            records = []
            for second, total in enumerate([999, 7, 0, None]):
                entry = json.loads(usage(f"2026-01-02T00:00:0{second}Z", 10, 5))
                counts = entry["payload"]["info"]["last_token_usage"]
                del counts["cached_input_tokens"]
                if total is None:
                    del counts["total_tokens"]
                else:
                    counts["total_tokens"] = total
                records.append(compact_json(entry))
            fixture.write_file("codex/sessions/a.jsonl", "\n".join(records))
            for command in [["codex", "daily"], ["codex", "session"], ["daily"]]:
                result = json.loads(run_cli(fixture, [*command, "--json", "--mode", "calculate"]))
                self.assertEqual(result["totals"]["totalTokens"], 1036)
                if command[0] == "codex":
                    row, = result.get("daily", result.get("sessions"))
                    self.assertEqual(row["models"]["gpt-5"]["totalTokens"], 1036)
                    self.assertAlmostEqual(row["costUSD"], 0.00025)

    def test_last_activity_compares_preserved_timestamp_strings(self):
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/a.jsonl", "\n".join([
                usage("2026-01-02T02:00:00+01:00", 10, 1),
                usage("2026-01-02T01:30:00Z", 20, 1),
            ]))
            report = json.loads(run_cli(fixture, ["codex", "session", "--json"]))
            self.assertEqual(report["sessions"][0]["lastActivity"], "2026-01-02T02:00:00+01:00")

    def test_paired_copy_reports_fast_and_keeps_flex_pricing(self):
        with Fixture() as fixture:
            start = "2026-01-02T00:00:00Z"
            stamp = "2026-01-02T00:00:01Z"
            context = compact_json({"timestamp": start, "type": "turn_context", "payload": {"model": "gpt-5"}})
            counts = {"input_tokens": 100, "output_tokens": 10}
            named = compact_json({"timestamp": stamp, "type": "token_usage_record",
                                  "payload": {"response_id": "resp_a", "usage": counts}})
            info = {"last_token_usage": counts}
            def event(values):
                return compact_json({"timestamp": stamp, "type": "event_msg",
                                     "payload": {"type": "token_count", "info": values}})
            fixture.write_file("codex/sessions/a.jsonl", "\n".join([
                context, tier_settings(start, "flex"), named, event({**info, "total_token_usage": counts}),
            ]))
            fixture.write_file("codex/sessions/b.jsonl", "\n".join([
                context, tier_settings(start, "fast"), event(info),
            ]))
            report = json.loads(run_cli(fixture, ["codex", "daily", "--json", "--mode", "calculate"]))
            row, = report["daily"]
            self.assertAlmostEqual(row["costUSD"], 0.0001125)
            self.assertEqual(row["totalTokens"], 110)
            tiers = row["models"]["gpt-5"]["tierBreakdowns"]
            self.assertEqual([t["tier"] for t in tiers], ["fast"])

    def test_bounded_fork_can_reuse_the_parent_id(self):
        with Fixture() as fixture:
            def meta(stamp, **extra):
                return compact_json({"type": "session_meta", "timestamp": stamp, "payload": {"id": "shared-id", **extra}})

            def event(stamp, n, cumulative=None):
                info = {"model": "gpt-5", "last_token_usage": {"input_tokens": n, "output_tokens": 1}}
                if cumulative:
                    info["total_token_usage"] = {"input_tokens": cumulative, "output_tokens": 1 if n == cumulative else 2}
                return compact_json({"type": "event_msg", "timestamp": stamp, "payload": {"type": "token_count", "info": info}})

            parent = fixture.write_file("codex/sessions/2025/01/02/zzz-parent.jsonl", "\n".join([
                meta("2025-01-01T08:00:00Z"), event("2025-01-01T08:01:00Z", 100),
            ]))
            child = fixture.write_file("codex/sessions/2025/01/01/aaa-child.jsonl", "\n".join([
                meta("2026-03-15T08:00:00Z", forked_from_id="shared-id"),
                event("2026-03-15T08:00:01Z", 100, 100), event("2026-03-15T08:01:00Z", 50, 150),
            ]))
            os.utime(parent, (1735718400, 1735718400))
            os.utime(child, (1773561600, 1773561600))
            report = json.loads(run_cli(fixture, [
                "codex", "session", "--json", "--since", "20260315", "--until", "20260315",
            ]))
            self.assertEqual(report["totals"]["totalTokens"], 51)

    def test_codex_statusline_keeps_valid_usage_when_a_replacement_rollout_is_corrupt(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            fixture.write_file(
                f"codex/sessions/rollout-2026-09-20T12-00-00-{SESSION_UUID}_{OTHER_UUID}.jsonl.zst",
                "corrupt-rollout-canary",
            )
            output = run_cli_output(
                fixture,
                ["codex", "statusline", "--id", SESSION_UUID, "--json", "--debug"],
            )
            stderr = output.stderr.decode("utf-8")
            self.assertTrue(output.returncode == 0, stderr)
            summary = json.loads(output.stdout.decode("utf-8"))
            self.assertEqual(summary["totalTokens"], 150)
            self.assertIn("codex: read interrupted:", stderr)
            self.assertNotIn("corrupt-rollout-canary", stderr)

    def test_codex_statusline_reports_today_without_reading_stdin(self):
        with Fixture() as fixture:
            fixture.write_file(
                "codex/sessions/today.jsonl",
                usage("2026-11-19T12:00:00Z", 1000, 50),
            )
            fixture.write_file(
                "codex/sessions/old.jsonl",
                usage("2026-01-01T12:00:00Z", 9000, 500),
            )
            output = run_cli_output(
                fixture,
                ["codex", "statusline"],
                env_extra={"CCUSAGE_TEST_NOW": "2026-11-19T12:30:00Z"},
            )
            self.assertTrue(
                output.returncode == 0,
                output.stderr.decode("utf-8", errors="replace"),
            )
            self.assertEqual(output.stdout, b"Codex | Today: 1,050 tokens | Est. $0.00\n")

    def test_codex_statusline_filters_sessions_and_uses_shared_pricing(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            config = fixture.write_file(
                "ccusage.json",
                """{
            "codex": { "commands": { "statusline": {
                "pricingOverrides": { "gpt-5": {
                    "inputCostPerToken": 0.01,
                    "outputCostPerToken": 0.02,
                    "cacheReadInputTokenCost": 0.005
                } }
            } } }
        }""",
            )
            output = run_cli(
                fixture,
                [
                    "codex",
                    "statusline",
                    "--id",
                    SESSION_UUID,
                    "--config",
                    str(config),
                ],
            )
            self.assertEqual(output, "Codex | Session: 150 tokens | Est. $1.95\n")
            summary = json.loads(
                run_cli(
                    fixture,
                    [
                        "codex",
                        "statusline",
                        "--id",
                        SESSION_UUID,
                        "--json",
                        "--config",
                        str(config),
                    ],
                )
            )
            self.assertEqual(summary["scope"], "session")
            self.assertEqual(summary["sessionId"], SESSION_ID)
            self.assertEqual(summary["totalTokens"], 150)
            assert_cost_close(self, summary["costUSD"], 1.95)

    def test_codex_statusline_thread_uuid_includes_replacement_rollout_spend(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            fixture.write_file(
                f"codex/sessions/{SESSION_ID}.jsonl",
                "\n".join([
                    usage("2026-09-19T23:22:40Z", 100, 50),
                    compaction("2026-09-19T23:23:00Z"),
                ]),
            )
            fixture.write_file(
                f"codex/sessions/{SESSION_UUID}.jsonl",
                "\n".join([
                    compact_json({
                        "type": "session_meta",
                        "payload": {"id": "01a0cc9d-d8d1-8741-ae93-971c986041a1"},
                    }),
                    usage("2026-09-20T13:00:00Z", 50, 0),
                    compaction("2026-09-19T23:23:00Z"),
                ]),
            )
            fixture.write_file(
                "codex/sessions/2026/09/20/rollout-2026-09-20T12-00-00-01a0bb8c-c7c0-7630-9d82-860b875930f0_01a0ddae-e9e2-7852-bfa4-a82da97152b2.jsonl",
                "\n".join([
                    compact_json({
                        "timestamp": "2026-09-20T12:00:00Z",
                        "type": "session_meta",
                        "payload": {"id": SESSION_UUID},
                    }),
                    usage("2026-09-20T12:00:01Z", 200, 50),
                ]),
            )
            summary = json.loads(
                run_cli(fixture, ["codex", "statusline", "--id", SESSION_UUID, "--json"])
            )
            self.assertEqual(summary["scope"], "session")
            self.assertEqual(summary["totalTokens"], 440)
            self.assertEqual(summary["sessionId"], SESSION_UUID)
            physical = json.loads(
                run_cli(fixture, ["codex", "statusline", "--id", SESSION_ID, "--json"])
            )
            self.assertEqual(physical["totalTokens"], 190)

    def test_codex_statusline_session_includes_usage_outside_date_filters(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            fixture.write_file(
                f"codex/sessions/{SESSION_ID}.jsonl",
                "\n".join([
                    usage("2026-09-19T23:22:40Z", 100, 50),
                    usage("2026-09-20T00:10:00Z", 200, 50),
                ]),
            )
            summary = json.loads(
                run_cli(
                    fixture,
                    [
                        "codex",
                        "statusline",
                        "--id",
                        SESSION_UUID,
                        "--since",
                        "20260920",
                        "--until",
                        "20260920",
                        "--json",
                    ],
                )
            )
            self.assertEqual(summary["scope"], "session")
            self.assertEqual(summary["totalTokens"], 400)

    def test_codex_statusline_keeps_directory_dates_from_ahead_timezones(self):
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/.keep", "")
            fixture.write_file(
                f"codex/sessions/2026/09/20/rollout-2026-09-20T00-00-00-{SESSION_UUID}.jsonl",
                "\n".join([
                    usage("2026-09-19T18:00:00Z", 100, 50),
                    usage("2026-09-19T21:00:00Z", 200, 50),
                ]),
            )
            summary = json.loads(
                run_cli(
                    fixture,
                    [
                        "codex",
                        "statusline",
                        "--since",
                        "20260919",
                        "--until",
                        "20260919",
                        "--timezone",
                        "Asia/Dubai",
                        "--json",
                    ],
                )
            )
            self.assertEqual(summary["totalTokens"], 150)

    def test_codex_statusline_skips_directories_after_the_last_possible_local_date(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            fixture.write_file(
                "codex/sessions/2026/09/21/future.jsonl",
                usage("invalid", 100, 50),
            )
            summary = json.loads(
                run_cli(
                    fixture,
                    [
                        "codex",
                        "statusline",
                        "--since",
                        "20260919",
                        "--until",
                        "20260919",
                        "--json",
                    ],
                )
            )
            self.assertEqual(summary["totalTokens"], 150)

    def test_codex_reports_keep_the_original_of_a_known_fork_compaction(self):
        with Fixture() as fixture:
            fixture.write_file(
                "codex/sessions/2026/09/20/active.jsonl",
                "\n".join([
                    compact_json({
                        "timestamp": "2026-09-19T21:00:00Z",
                        "type": "session_meta",
                        "payload": {"id": "child", "forked_from_id": "parent"},
                    }),
                    compaction("2026-09-19T21:00:00Z"),
                ]),
            )
            fixture.write_file(
                "codex/archived_sessions/2026/09/19/original.jsonl",
                "\n".join([
                    compact_json({
                        "timestamp": "2026-09-19T18:00:00Z",
                        "type": "session_meta",
                        "payload": {"id": "parent"},
                    }),
                    compaction("2026-09-19T18:00:00Z"),
                ]),
            )
            for command in ["statusline", "daily", "session"]:
                for extra in [[], ["--single-thread"]]:
                    args = [
                        "codex",
                        command,
                        "--since",
                        "20260919",
                        "--until",
                        "20260919",
                        "--timezone",
                        "Asia/Dubai",
                        "--json",
                        *extra,
                    ]
                    summary = json.loads(run_cli(fixture, args))
                    totals = summary["totals"] if "totals" in summary else summary
                    self.assertEqual(
                        totals["totalTokens"],
                        40,
                        f"{command}: {args!r}",
                    )

    def test_codex_reports_keep_compaction_attribution_consistent_across_date_bounds(self):
        with Fixture() as fixture:
            fixture.write_file(
                "codex/sessions/2026/09/20/active.jsonl",
                compaction("2026-09-19T21:00:00Z"),
            )
            fixture.write_file(
                "codex/archived_sessions/2026/09/19/copy.jsonl",
                compaction("2026-09-19T18:00:00Z"),
            )
            for command in ["statusline", "daily", "session"]:
                for extra in [[], ["--single-thread"]]:
                    def tokens(since, until):
                        args = [
                            "codex",
                            command,
                            "--since",
                            since,
                            "--until",
                            until,
                            "--timezone",
                            "Asia/Dubai",
                            "--json",
                            *extra,
                        ]
                        summary = json.loads(run_cli(fixture, args))
                        totals = summary["totals"] if "totals" in summary else summary
                        value = totals["totalTokens"]
                        if (
                            not isinstance(value, int)
                            or isinstance(value, bool)
                            or value < 0
                        ):
                            raise AssertionError(f"expected unsigned token total, got {value!r}")
                        return value

                    full = tokens("20260919", "20260920")
                    days = [
                        tokens("20260919", "20260919"),
                        tokens("20260920", "20260920"),
                    ]
                    self.assertEqual(full, 40, f"{command}: {extra!r}")
                    self.assertEqual(days, [0, 40], f"{command}: {extra!r}")
                    self.assertEqual(sum(days), full)

    def test_codex_statusline_display_mode_matches_json_pricing_completeness(self):
        with Fixture() as fixture:
            fixture.write_file(
                "codex/sessions/unknown.jsonl",
                usage("2026-09-19T12:00:00Z", 100, 50).replace(
                    "gpt-5", "unknown-statusline-model"
                ),
            )
            args = [
                "codex",
                "statusline",
                "--since",
                "20260919",
                "--mode",
                "display",
            ]
            self.assertNotIn("incomplete pricing", run_cli(fixture, args))
            summary = json.loads(run_cli(fixture, [*args, "--json"]))
            self.assertNotIn("unpricedModels", summary)

    def test_codex_statusline_date_range_matches_daily_totals(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            filters = ["--since", "2026-09-19", "--until", "20260919"]
            summary = json.loads(
                run_cli(fixture, ["codex", "statusline", "--json", *filters])
            )
            daily = json.loads(
                run_cli(fixture, ["codex", "daily", "--json", *filters])
            )
            self.assertEqual(summary["scope"], "range")
            for field, value in daily["totals"].items():
                self.assertEqual(summary[field], value, field)
            self.assertEqual(summary["totalTokens"], 150)
            self.assertEqual(
                run_cli(
                    fixture,
                    ["codex", "statusline", "--id", SESSION_UUID, "--no-cost"],
                ),
                "Codex | Session: 150 tokens\n",
            )

    def test_codex_statusline_recovers_discovered_config_and_keeps_valid_settings(self):
        with Fixture() as fixture:
            fixture.write_file(
                "cwd/.ccusage/ccusage.json",
                """{
            "defaults":{"since":"20261119","until":"20261119","timezone":"Pacific/Kiritimati"},
            "codex":{"commands":{"statusline":{
                "json":true, "timezone":"Invalid/Zone",
                "since":"20990101", "until":"20261119"
            }}}
        }""",
            )
            fixture.write_file(
                "codex/sessions/previous-utc-day.jsonl",
                usage("2026-11-18T12:00:00Z", 100, 50),
            )
            fixture.write_file(
                "codex/sessions/outside-range.jsonl",
                usage("2026-11-17T12:00:00Z", 9000, 500),
            )
            output = run_hermetic(
                fixture,
                ["--offline", "codex", "statusline"],
                env_extra={
                    "CODEX_HOME": str(fixture.path("codex")),
                    "CCUSAGE_TEST_NOW": "2026-11-19T12:30:00Z",
                },
            )
            stderr = output.stderr.decode("utf-8", errors="replace")
            self.assertTrue(output.returncode == 0, stderr)
            self.assertIn("Invalid ccusage config field:", stderr)
            self.assertIn("ccusage.json: codex.commands.statusline.timezone:", stderr)
            self.assertIn("ccusage.json: codex.commands.statusline.since:", stderr)
            self.assertIn("Invalid/Zone", stderr)
            self.assertIn("later than", stderr)
            summary = json.loads(output.stdout.decode("utf-8"))
            self.assertEqual(summary["scope"], "range")
            self.assertEqual(summary["totalTokens"], 150)

    def test_codex_statusline_recovers_reversed_discovered_windows_as_a_pair(self):
        cases = [
            (
                """{
                "codex":{"commands":{"statusline":{"since":"20261118","until":"20000101"}}},
                "defaults":{"since":"19990101","until":"20261118"}
            }""",
                "codex.commands.statusline.until",
                "range",
                300,
            ),
            (
                """{"codex":{"defaults":{"until":"20000101"},"commands":{"statusline":{"since":"20261118"}}}}""",
                "codex.defaults.until",
                "today",
                150,
            ),
        ]
        for config, until_path, expected_scope, expected_tokens in cases:
            with Fixture() as fixture:
                fixture.write_file("cwd/.ccusage/ccusage.json", config)
                fixture.write_file(
                    "codex/sessions/today.jsonl",
                    usage("2026-11-18T12:00:00Z", 100, 50),
                )
                fixture.write_file(
                    "codex/sessions/previous-day.jsonl",
                    usage("2026-11-17T12:00:00Z", 100, 50),
                )
                output = run_hermetic(
                    fixture,
                    ["codex", "statusline", "--json", "--timezone", "UTC"],
                    env_extra={
                        "CODEX_HOME": str(fixture.path("codex")),
                        "CCUSAGE_TEST_NOW": "2026-11-18T13:00:00Z",
                    },
                )
                stderr = output.stderr.decode("utf-8", errors="replace")
                self.assertTrue(output.returncode == 0, stderr)
                self.assertTrue(
                    any(
                        "codex.commands.statusline.since" in line
                        and until_path in line
                        and "later than" in line
                        for line in stderr.splitlines()
                    ),
                    stderr,
                )
                summary = json.loads(output.stdout.decode("utf-8"))
                self.assertEqual(summary["scope"], expected_scope)
                self.assertEqual(summary["totalTokens"], expected_tokens)

    def test_codex_statusline_names_the_config_field_before_the_paired_flag(self):
        cases = [
            ("until", "20000101", "--since"),
            ("since", "20990101", "--until"),
        ]
        for field, config_bound, flag in cases:
            with Fixture() as fixture:
                fixture.write_file(
                    "codex/sessions/today.jsonl",
                    usage("2026-11-18T12:00:00Z", 100, 50),
                )
                path = fixture.write_file(
                    "cwd/.ccusage/ccusage.json",
                    compact_json({
                        "codex": {
                            "commands": {"statusline": {field: config_bound}}
                        }
                    }),
                )
                path = path.resolve()
                output = run_hermetic(
                    fixture,
                    ["codex", "statusline", flag, "20261118", "--no-cost"],
                    env_extra={"CODEX_HOME": str(fixture.path("codex"))},
                )
                stderr = output.stderr.decode("utf-8", errors="replace")
                self.assertTrue(output.returncode == 0, stderr)
                prefix = (
                    f"WARN Invalid ccusage config field: {path}: "
                    f"codex.commands.statusline.{field}: "
                )
                self.assertTrue(
                    any(
                        line.startswith(prefix)
                        and line.endswith(f" (paired with {flag})")
                        for line in stderr.splitlines()
                    ),
                    stderr,
                )
                self.assertEqual(output.stdout, b"Codex | Usage: 150 tokens\n")

    def test_invalid_discovered_statusline_bounds_warn_in_every_mode(self):
        cases = [
            (
                compact_json({"defaults": {"since": "invalid-date"}}),
                "defaults.since",
                2,
            ),
            (
                compact_json(
                    {"codex": {"commands": {"statusline": {"until": "invalid-date"}}}}
                ),
                "codex.commands.statusline.until",
                0,
            ),
        ]
        for config, field, daily_exit in cases:
            with Fixture() as fixture:
                seed_codex_fixture(fixture)
                path = fixture.write_file("cwd/.ccusage/ccusage.json", config)

                def run(args):
                    return run_hermetic(
                        fixture,
                        args,
                        env_extra={
                            "CODEX_HOME": str(fixture.path("codex")),
                            "CCUSAGE_TEST_NOW": "2026-09-19T23:30:00Z",
                        },
                    )

                warning = (
                    f"{path}: Invalid ccusage config field: {field}: not a valid date"
                )
                modes = [
                    (
                        ["codex", "statusline", "--no-cost"],
                        "Codex | Today: 150 tokens\n",
                    ),
                    (
                        ["codex", "statusline", "--id", SESSION_UUID, "--no-cost"],
                        "Codex | Session: 150 tokens\n",
                    ),
                    (["codex", "statusline", "--mcp"], ""),
                ]
                for args, expected in modes:
                    output = run(args)
                    stderr = output.stderr.decode("utf-8", errors="replace")
                    self.assertTrue(output.returncode == 0, stderr)
                    self.assertIn(warning, stderr)
                    self.assertEqual(output.stdout, expected.encode())
                output = run(["codex", "daily", "--offline", "--json"])
                self.assertEqual(output.returncode, daily_exit)

    def test_invalid_explicit_statusline_bounds_are_errors_in_every_mode(self):
        with Fixture() as fixture:
            fixture.write_file(
                "bad-config.json",
                """{"defaults":{"since":"invalid-date"}}""",
            )
            path = fixture.path("bad-config.json")
            config_error = f"{path}: defaults.since: not a valid date"
            modes = [[], ["--id", SESSION_UUID], ["--mcp"]]
            bounds = [
                (
                    ["--since", "invalid-date"],
                    "Invalid value for --since 'invalid-date'",
                ),
                (
                    ["--until", "invalid-date"],
                    "Invalid value for --until 'invalid-date'",
                ),
                (["--config", str(path)], config_error),
            ]
            for mode in modes:
                for bound_args, expected_error in bounds:
                    args = ["codex", "statusline", *mode, *bound_args]
                    output = run_cli_output(fixture, args)
                    stderr = output.stderr.decode("utf-8", errors="replace")
                    self.assertEqual(output.returncode, 2, stderr)
                    self.assertIn(expected_error, stderr)
                    self.assertEqual(output.stdout, b"")

    def test_codex_statusline_uses_the_selected_timezone_for_today(self):
        with Fixture() as fixture:
            fixture.write_file(
                "codex/sessions/today.jsonl",
                usage("2026-11-19T00:30:00Z", 100, 50),
            )
            fixture.write_file(
                "codex/sessions/tomorrow.jsonl",
                usage("2026-11-19T23:30:00Z", 9000, 500),
            )
            output = run_hermetic(
                fixture,
                [
                    "codex",
                    "statusline",
                    "--timezone",
                    "Asia/Tokyo",
                    "--no-cost",
                ],
                env_extra={
                    "CODEX_HOME": str(fixture.path("codex")),
                    "CCUSAGE_TEST_NOW": "2026-11-19T12:00:00Z",
                },
            )
            self.assertTrue(
                output.returncode == 0,
                output.stderr.decode("utf-8", errors="replace"),
            )
            self.assertEqual(
                output.stderr,
                b"",
                output.stderr.decode("utf-8", errors="replace"),
            )
            self.assertEqual(
                output.stdout.decode("utf-8", errors="replace"),
                "Codex | Today: 150 tokens\n",
            )

    def test_codex_statusline_handles_missing_usage_and_unknown_sessions(self):
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/.keep", "")
            self.assertEqual(
                run_cli(fixture, ["codex", "statusline"]),
                "Codex | Today: 0 tokens | Est. $0.00\n",
            )
            output = run_cli_output(
                fixture, ["codex", "statusline", "--id", "missing"]
            )
            self.assertNotEqual(output.returncode, 0)
            self.assertIn(
                "No Codex session found",
                output.stderr.decode("utf-8"),
            )

    def test_codex_statusline_marks_incomplete_pricing_and_can_hide_costs(self):
        with Fixture() as fixture:
            fixture.write_file(
                "codex/sessions/unknown.jsonl",
                usage("2026-09-19T12:00:00.000Z", 100, 50).replace(
                    "gpt-5", "unknown-statusline-model"
                ),
            )
            args = [
                "codex",
                "statusline",
                "--since",
                "20260919",
                "--until",
                "20260919",
            ]
            self.assertIn("(incomplete pricing)", run_cli(fixture, args))
            summary = json.loads(run_cli(fixture, [*args, "--json"]))
            self.assertEqual(summary["unpricedModels"], ["unknown-statusline-model"])
            summary = json.loads(
                run_cli(fixture, [*args, "--json", "--no-cost"])
            )
            self.assertEqual(summary["totalTokens"], 150)
            self.assertNotIn("costUSD", summary)
            self.assertEqual(summary["unpricedModels"], ["unknown-statusline-model"])
            output = run_cli_output(
                fixture, [*args, "--jq", ".totalTokens"], tools=["jq"]
            )
            self.assertTrue(
                output.returncode == 0,
                output.stderr.decode("utf-8", errors="replace"),
            )
            self.assertEqual(output.stdout, b"150\n")

    def test_selects_codex_session_by_supported_id_forms(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            requested_ids = [
                SESSION_ID,
                SESSION_FILE,
                f"{SESSION_FILE}.jsonl",
                SESSION_UUID,
                f"codex://threads/{SESSION_UUID}",
            ]
            for requested_id in requested_ids:
                output = run_cli(
                    fixture,
                    ["codex", "session", "--id", requested_id, "--json"],
                )
                report = json.loads(output)
                self.assertEqual(report["sessionId"], SESSION_ID)
                self.assertEqual(report["totalTokens"], 150)
                self.assertIn("totalCost", report)
                self.assertNotIn("costUSD", report)
                self.assertNotIn("sessions", report)
                self.assertNotIn("totals", report)

    def test_filters_codex_session_table_by_full_id(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            output = run_cli(
                fixture,
                ["codex", "session", "--id", SESSION_ID, "--no-cost"],
            )
            self.assertIn(SESSION_UUID, output)
            self.assertNotIn(OTHER_UUID, output)
            selected_row = next(
                (
                    line
                    for line in output.splitlines()
                    if SESSION_UUID in line
                ),
                None,
            )
            self.assertIsNotNone(selected_row, "selected session row should render")
            self.assertIn("150", selected_row)

    def test_reports_unknown_codex_session_id(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            output = run_cli_output(
                fixture, ["codex", "session", "--id", "missing"]
            )
            self.assertNotEqual(output.returncode, 0)
            self.assertIn(
                "No Codex session found with ID: missing",
                output.stderr.decode("utf-8"),
            )

    def test_reports_ambiguous_codex_session_uuid(self):
        with Fixture() as fixture:
            fixture.write_file(
                f"codex/sessions/2026/09/19/rollout-2026-09-19T23-22-40-{SESSION_UUID}.jsonl",
                usage("2026-09-19T23:22:40.000Z", 100, 50),
            )
            fixture.write_file(
                f"codex/sessions/2026/09/20/rollout-2026-09-20T10-00-00-{SESSION_UUID}.jsonl",
                usage("2026-09-20T10:00:00.000Z", 200, 75),
            )
            output = run_cli_output(
                fixture, ["codex", "session", "--id", SESSION_UUID]
            )
            self.assertNotEqual(output.returncode, 0)
            self.assertIn(
                f"Codex session ID '{SESSION_UUID}' is ambiguous and matches 2 sessions.",
                output.stderr.decode("utf-8"),
            )

    def test_torn_zstd_rollouts_preserve_only_complete_lines(self):
        record = (
            b'{"timestamp":"2026-09-01T00:00:01Z","type":"event_msg",'
            b'"payload":{"type":"token_count","info":{"total_token_usage":'
            b'{"input_tokens":100,"output_tokens":20}}}}\n'
        )
        block = ((len(record) << 3) | 1).to_bytes(3, "little")
        frame = b"\x28\xb5\x2f\xfd\x20" + bytes([len(record)]) + block + record
        torn = frame[:len(frame) // 2]
        cases = [
            (torn, 0, "invalid data", "zstd stream ends inside its first frame"),
            (frame + torn, 120, "invalid data", "zstd stream ends inside a frame; earlier records were kept"),
            (frame + b"not a frame", 120, "read interrupted", "rollout read failed"),
        ]
        for data, tokens, kind, detail in cases:
            with self.subTest(detail=detail), Fixture() as fixture:
                relative = f"codex/sessions/{SESSION_FILE}.jsonl.zst"
                fixture.write_file(relative, data)
                result = run_cli_output(fixture, ["codex", "daily", "--json", "--debug"], {"LOG_LEVEL": "4"})
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout)["totals"]["totalTokens"], tokens)
                self.assertEqual(
                    result.stderr.decode().splitlines(),
                    [f"WARN  codex: skipped 1 input ({kind})", f"codex: {kind}: {fixture.root / relative}: {detail}"],
                )

    def test_reports_compressed_codex_rollouts_alongside_plain_ones(self):
        with Fixture() as fixture:
            seed_codex_fixture(fixture)
            fixture.write_file(
                f"codex/archived_sessions/2026/09/21/{SESSION_FILE}-zst.jsonl.zst",
                fixture_bytes("usage_2026_09_21.jsonl.zst"),
            )
            daily = json.loads(run_cli(fixture, ["codex", "daily", "--json"]))
            session = json.loads(
                run_cli(
                    fixture,
                    [
                        "codex",
                        "session",
                        "--id",
                        f"{SESSION_FILE}-zst.jsonl.zst",
                        "--json",
                    ],
                )
            )
            self.assertEqual(len(daily["daily"]), 3)
            self.assertEqual(daily["totals"]["totalTokens"], 150 + 1000 + 325)
            self.assertEqual(session["sessionId"], f"2026/09/21/{SESSION_FILE}-zst")
            self.assertEqual(session["totalTokens"], 325)

    def test_reports_issue_1970_subagent_usage_in_daily_and_session_commands(self):
        with Fixture() as fixture:
            seed_issue_1970_fixture(fixture)
            daily = json.loads(
                run_cli(
                    fixture,
                    [
                        "codex",
                        "daily",
                        "--since",
                        "20260101",
                        "--until",
                        "20260131",
                        "--json",
                    ],
                )
            )
            self.assertEqual(daily["totals"]["totalTokens"], 1010)
            daily_row = next(
                (row for row in daily["daily"] if row["date"] == "2026-01-05"),
                None,
            )
            self.assertIsNotNone(daily_row, "issue 1970 daily row should exist")
            self.assertEqual(daily_row["totalTokens"], 1010)
            session = json.loads(
                run_cli(
                    fixture,
                    [
                        "codex",
                        "session",
                        "--since",
                        "20260101",
                        "--until",
                        "20260131",
                        "--json",
                    ],
                )
            )
            self.assertEqual(session["totals"]["totalTokens"], 1010)
            session_row = next(
                (
                    row
                    for row in session["sessions"]
                    if row["sessionFile"] == "child"
                ),
                None,
            )
            self.assertIsNotNone(session_row, "issue 1970 session row should exist")
            self.assertEqual(session_row["totalTokens"], 1010)
            assert_snapshot_equal(
                self,
                "issue_1970_daily_table",
                "Daily\n"
                + run_cli(
                    fixture,
                    [
                        "codex",
                        "daily",
                        "--since",
                        "20260101",
                        "--until",
                        "20260131",
                    ],
                ),
            )
            assert_snapshot_equal(
                self,
                "issue_1970_session_table",
                "Session\n"
                + run_cli(
                    fixture,
                    [
                        "codex",
                        "session",
                        "--since",
                        "20260101",
                        "--until",
                        "20260131",
                    ],
                ),
            )

    def test_prices_recorded_and_configured_ultrafast_usage(self):
        def settings(timestamp, tier):
            return compact_json({
                "timestamp": timestamp,
                "type": "event_msg",
                "payload": {
                    "type": "thread_settings_applied",
                    "thread_settings": {"service_tier": tier},
                },
            })

        def request(timestamp):
            return compact_json({
                "timestamp": timestamp,
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "model": "gpt-6.1-sol",
                        "last_token_usage": {
                            "input_tokens": 1200,
                            "cached_input_tokens": 200,
                            "output_tokens": 50,
                            "total_tokens": 1250,
                        },
                    },
                },
            })

        ultrafast_only = "\n".join([
            settings("2026-10-27T10:00:00Z", "ultrafast"),
            request("2026-10-27T10:00:01Z"),
        ])
        switched_back = "\n".join([
            settings("2026-10-27T10:00:00Z", "ultrafast"),
            request("2026-10-27T10:00:01Z"),
            settings("2026-10-27T10:00:02Z", "default"),
            request("2026-10-27T10:00:03Z"),
        ])
        configured_ultrafast = "\n".join([
            request("2026-10-27T10:00:01Z"),
            settings("2026-10-27T10:00:02Z", "default"),
            request("2026-10-27T10:00:03Z"),
        ])
        cases = [
            ("default", ultrafast_only, 1250, 0.01512),
            ("default", switched_back, 2500, 0.01512 + 0.00252),
            ("ultrafast", configured_ultrafast, 2500, 0.01512 + 0.00252),
        ]
        for configured_tier, rollout, total_tokens, expected_cost in cases:
            with Fixture() as fixture:
                fixture.write_file(
                    "codex/config.toml",
                    f'service_tier = "{configured_tier}"',
                )
                fixture.write_file(
                    "codex/sessions/2026/10/27/rollout.jsonl",
                    rollout,
                )
                daily = json.loads(
                    run_cli(
                        fixture,
                        ["codex", "daily", "--speed", "auto", "--json"],
                    )
                )
                self.assertEqual(daily["totals"]["totalTokens"], total_tokens)
                cost = daily["totals"]["costUSD"]
                self.assertLess(
                    abs(cost - expected_cost),
                    1e-12,
                    f"config tier {configured_tier}: expected {expected_cost}, got {cost}",
                )
                summary = json.loads(
                    run_cli(
                        fixture,
                        [
                            "codex",
                            "statusline",
                            "--since",
                            "20261027",
                            "--until",
                            "20261027",
                            "--json",
                        ],
                    )
                )
                self.assertEqual(summary["costUSD"], daily["totals"]["costUSD"])
                self.assertEqual(summary["totalTokens"], total_tokens)

    def _assert_cross_home_rollout_copy_cost(self, first, second, model, cost):
        rollout = compact_json({
            "timestamp": "2026-10-24T10:00:00Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "model": model,
                    "last_token_usage": {"input_tokens": 1000, "total_tokens": 1000},
                },
            },
        })
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/copied.jsonl", rollout)
            fixture.write_file("other/archived_sessions/copied.jsonl", rollout)
            fixture.write_file(
                "other/config.toml",
                f'service_tier = "{second}"',
            )
            if first is not None:
                fixture.write_file(
                    "codex/config.toml",
                    f'service_tier = "{first}"',
                )
            homes = f"{fixture.path('codex')},{fixture.path('other')}"
            output = run_cli_output(
                fixture,
                ["codex", "daily", "--json"],
                env_extra={"CODEX_HOME": homes},
            )
            self.assertTrue(
                output.returncode == 0,
                output.stderr.decode("utf-8", errors="replace"),
            )
            report = json.loads(output.stdout.decode("utf-8"))
            self.assertEqual(report["totals"]["totalTokens"], 1000)
            first_display = "None" if first is None else f'Some("{first}")'
            assert_cost_close(
                self,
                report["totals"]["costUSD"],
                cost,
                f"{model} with {first_display} and {second}",
            )

    def test_prices_a_cross_home_rollout_copy_at_its_configured_fast_tier(self):
        self._assert_cross_home_rollout_copy_cost(None, "fast", "gpt-5.6-sol", 0.008)

    def test_prices_cross_home_rollout_copies_at_the_highest_model_multiplier(self):
        cases = [
            ("standard", "fast", "gpt-5.6-sol", 0.008),
            ("default", "fast", "gpt-5.6-sol", 0.008),
            ("ultrafast", "fast", "gpt-5.6-sol", 0.008),
            ("ultrafast", "fast", "gpt-6.1-sol", 0.012),
            ("flex", "standard", "gpt-5.6-sol", 0.004),
        ]
        for first, second, model, cost in cases:
            self._assert_cross_home_rollout_copy_cost(first, second, model, cost)
            self._assert_cross_home_rollout_copy_cost(second, first, model, cost)

    def _assert_codex_home_costs(self, tiers, requests):
        with Fixture() as fixture:
            fixture.write_file(
                "codex/config.toml",
                f'service_tier = "{tiers[0]}"',
            )
            fixture.write_file(
                "other/config.toml",
                f'service_tier = "{tiers[1]}"',
            )
            for index, (model, _cost) in enumerate(requests):
                sessions = ["codex/sessions", "other/archived_sessions"][index % 2]
                fixture.write_file(
                    f"{sessions}/request-{index}.jsonl",
                    compact_json({
                        "timestamp": f"2026-10-{24 + index:02d}T10:00:00Z",
                        "type": "event_msg",
                        "payload": {
                            "type": "token_count",
                            "info": {
                                "model": model,
                                "last_token_usage": {
                                    "input_tokens": 1000,
                                    "total_tokens": 1000,
                                },
                            },
                        },
                    }),
                )
            homes = f"{fixture.path('codex')},{fixture.path('other')}"

            def run(args):
                output = run_cli_output(
                    fixture, args, env_extra={"CODEX_HOME": homes}
                )
                self.assertTrue(
                    output.returncode == 0,
                    output.stderr.decode("utf-8", errors="replace"),
                )
                return json.loads(output.stdout.decode("utf-8"))

            report = run(["codex", "daily", "--json"])
            days = report["daily"]
            self.assertEqual(len(days), len(requests))
            for index, (day, (model, cost)) in enumerate(zip(days, requests)):
                self.assertEqual(day["totalTokens"], 1000)
                assert_cost_close(
                    self, day["costUSD"], cost, f"{model} on {day['date']}"
                )
                session = f"request-{index}"
                statusline = run(
                    ["codex", "statusline", "--id", session, "--json"]
                )
                self.assertEqual(statusline["totalTokens"], 1000)
                assert_cost_close(
                    self, statusline["costUSD"], cost, f"{model} in {session}"
                )

    def test_prices_an_unsupported_ultrafast_home_at_standard_even_next_to_flex(self):
        self._assert_codex_home_costs(
            ("ultrafast", "flex"),
            [("gpt-5.6-sol", 0.004), ("gpt-5.6-sol", 0.002)],
        )

    def test_prices_an_unsupported_fast_home_at_standard_even_next_to_flex(self):
        self._assert_codex_home_costs(
            ("fast", "flex"),
            [("gpt-5.5-pro", 0.030), ("gpt-5.5-pro", 0.015)],
        )

    def test_prices_standard_and_fast_homes_independently(self):
        self._assert_codex_home_costs(
            ("standard", "fast"),
            [("gpt-5.6-sol", 0.004), ("gpt-5.6-sol", 0.008)],
        )

    def test_prices_fast_and_ultrafast_homes_independently(self):
        self._assert_codex_home_costs(
            ("fast", "ultrafast"),
            [
                ("gpt-5.6-sol", 0.008),
                ("gpt-6.1-sol", 0.012),
                ("gpt-6.1-sol", 0.004),
                ("gpt-5.6-sol", 0.004),
            ],
        )

    def test_reports_issue_2046_identical_fork_instant_requests_in_every_report_mode(self):
        with Fixture() as fixture:
            fixture.write_file(
                "codex/sessions/2026/11/01/rollout-2026-11-01T09-42-09-01a1967c-0000-7000-8000-00000000000a.jsonl",
                fixture_text("issue_2046.jsonl"),
            )
            cases = [("daily", "daily"), ("monthly", "monthly"), ("session", "sessions")]
            for mode, rows_key in cases:
                report = json.loads(
                    run_cli(fixture, ["codex", mode, "--json"])
                )
                rows = report[rows_key]
                self.assertEqual(len(rows), 1, mode)
                for usage_report in [rows[0], report["totals"]]:
                    self.assertEqual(usage_report["inputTokens"], 16000, mode)
                    self.assertEqual(usage_report["cacheReadTokens"], 4000, mode)
                    self.assertEqual(usage_report["outputTokens"], 200, mode)
                assert_snapshot_equal(
                    self,
                    f"issue_2046_{mode}_table",
                    run_cli(fixture, ["codex", mode]),
                )

    def test_reports_issue_2184_spawned_siblings_with_identical_usage_separately(self):
        spawned = fixture_text("issue_2046.jsonl")
        sibling = (
            spawned.replace("00000000000a", "00000000000b")
            .replace("resp_child_1", "resp_child_3")
            .replace("resp_child_2", "resp_child_4")
        )
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/spawned.jsonl", spawned)
            fixture.write_file("codex/sessions/spawned-second.jsonl", sibling)
            report = json.loads(
                run_cli(
                    fixture,
                    [
                        "codex",
                        "daily",
                        "--json",
                        "--since",
                        "20261101",
                        "--until",
                        "20261101",
                    ],
                )
            )
            totals = report["totals"]
            self.assertEqual(totals["inputTokens"], 32000)
            self.assertEqual(totals["cacheReadTokens"], 8000)
            self.assertEqual(totals["outputTokens"], 400)
            self.assertEqual(totals["totalTokens"], 40400)

    def test_session_reports_credit_a_replaced_stand_in_once(self):
        timestamp = "2026-11-01T09:00:00Z"
        with Fixture() as fixture:
            fixture.write_file(
                "codex/sessions/child.jsonl",
                "\n".join([
                    usage(timestamp, 1000, 10),
                    usage("2026-11-01T09:01:00Z", 300, 3),
                ]),
            )
            fixture.write_file(
                "codex/sessions/parent.jsonl",
                recorded_request(timestamp),
            )
            reports = [
                ("sessions", "sessionId", ["codex", "session"]),
                (
                    "sessions",
                    "sessionId",
                    ["codex", "session", "--since", "20261101", "--until", "20261101"],
                ),
                ("session", "period", ["session"]),
                (
                    "session",
                    "period",
                    ["session", "--since", "20261101", "--until", "20261101"],
                ),
            ]
            actual = []
            for threading in [[], ["--single-thread"]]:
                row = []
                for rows_key, session_id_key, report_args in reports:
                    args = [*report_args, "--json", *threading]
                    output = json.loads(run_cli(fixture, args))
                    session_tokens = sorted(
                        (
                            item[session_id_key],
                            item["totalTokens"],
                        )
                        for item in output[rows_key]
                    )
                    row.append(
                        (
                            output["totals"]["totalTokens"],
                            session_tokens,
                        )
                    )
                actual.append(row)
            expected = (1313, [("child", 303), ("parent", 1010)])
            self.assertEqual(
                actual,
                [[expected] * len(reports) for _ in [[], ["--single-thread"]]],
                f"parallel then serial, for {reports!r}",
            )

    def test_session_and_daily_reports_dedupe_copied_records_across_sessions(self):
        request = recorded_request("2026-11-01T09:00:00Z")
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/original.jsonl", request)
            fixture.write_file("codex/sessions/copy.jsonl", request)
            totals = []
            for threading in [[], ["--single-thread"]]:
                row = []
                for report in ["session", "daily"]:
                    args = ["codex", report, "--json", *threading]
                    output = json.loads(run_cli(fixture, args))
                    row.append(output["totals"]["totalTokens"])
                totals.append(row)
            self.assertEqual(totals, [[1010, 1010], [1010, 1010]], "parallel then serial")

    def test_json_reports_split_model_tokens_by_recorded_service_tier(self):
        def settings(timestamp, tier):
            return tier_settings(timestamp, tier)

        def request(timestamp, input_tokens, cached, output_tokens):
            return tier_request(
                timestamp, "gpt-5.5", input_tokens, cached, output_tokens
            )

        with Fixture() as fixture:
            fixture.write_file("codex/config.toml", 'service_tier = "default"')
            fixture.write_file(
                "codex/sessions/2026/10/27/recorded.jsonl",
                "\n".join([
                    request("2026-10-27T10:00:00Z", 400, 100, 40),
                    settings("2026-10-27T10:00:01Z", "priority"),
                    request("2026-10-27T10:00:02Z", 1200, 200, 50),
                    settings("2026-10-27T10:00:03Z", "default"),
                    request("2026-10-27T10:00:04Z", 300, 0, 30),
                ]),
            )
            fixture.write_file(
                "codex/sessions/2026/10/27/unrecorded.jsonl",
                request("2026-10-27T11:00:00Z", 90, 0, 9),
            )
            cases = [
                ("codex_daily", ["codex", "daily", "--json"]),
                ("codex_session", ["codex", "session", "--json"]),
                ("all_daily_by_agent", ["daily", "--json", "--by-agent"]),
            ]
            for name, args in cases:
                report = json.loads(run_cli(fixture, args))
                serialized = json.dumps(
                    report, ensure_ascii=False, indent=2, sort_keys=True
                )
                assert_json_snapshot(
                    self, f"recorded_tier_breakdowns_{name}", serialized
                )


if __name__ == "__main__":
    unittest.main()
