"""End-to-end Claude CLI tests ported from the reference Rust suite."""

import json
import os
import unittest

from claude_cases.support import (
    Fixture,
    assert_snapshot,
    instant,
    json_dumps,
    json_pointer,
    run_command,
    run_output,
    run_stdout,
    set_modified,
)

HOUR = 60 * 60
NOW = "2026-09-12T12:00:00Z"
SUMMARY_REPORTS = ["daily", "weekly", "monthly", "session"]
STATUSLINE_ARGS = [
    "statusline",
    "--offline",
    "--no-cache",
    "--cost-source",
    "cc",
    "--timezone",
    "UTC",
]

COMPACTED_ORIGINAL = r'''{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_compacted","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"usage":{"input_tokens":2,"cache_creation_input_tokens":7765,"cache_read_input_tokens":239131,"output_tokens":1637,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":7765,"ephemeral_5m_input_tokens":0},"iterations":[{"input_tokens":2,"output_tokens":1637,"cache_read_input_tokens":239131,"cache_creation_input_tokens":7765,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":7765},"type":"message"}],"speed":"standard"}},"requestId":"req_compacted","type":"assistant","uuid":"00000000-0000-4000-8000-000000000003","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-original","version":"2.1.321"}'''

COMPACTION_COPY = r'''{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_compacted","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"usage":{"input_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":0,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":7765,"ephemeral_5m_input_tokens":0},"iterations":[{"input_tokens":2,"output_tokens":1637,"cache_read_input_tokens":239131,"cache_creation_input_tokens":7765,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":7765},"type":"message"}],"speed":"standard"}},"requestId":"req_compacted","type":"assistant","uuid":"00000000-0000-4000-8000-000000000003","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-continued","version":"2.1.321"}'''

ADVISOR_COMPACTED_ORIGINAL = r'''{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_advisor_compacted","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"usage":{"input_tokens":4,"cache_creation_input_tokens":1000,"cache_read_input_tokens":100,"output_tokens":50,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":1000},"iterations":[{"input_tokens":4,"output_tokens":50,"cache_read_input_tokens":100,"cache_creation_input_tokens":1000,"cache_creation":{"ephemeral_5m_input_tokens":1000,"ephemeral_1h_input_tokens":0},"type":"message"},{"input_tokens":500,"output_tokens":200,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0},"type":"advisor_message","model":"claude-opus-5"}],"speed":"standard"}},"requestId":"req_advisor_compacted","type":"assistant","uuid":"00000000-0000-4000-8000-000000000004","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-original","version":"2.1.321"}'''

ADVISOR_COMPACTION_COPY = r'''{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_advisor_compacted","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"usage":{"input_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":0,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":1000},"iterations":[{"input_tokens":4,"output_tokens":50,"cache_read_input_tokens":100,"cache_creation_input_tokens":1000,"cache_creation":{"ephemeral_5m_input_tokens":1000,"ephemeral_1h_input_tokens":0},"type":"message"},{"input_tokens":500,"output_tokens":200,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0},"type":"advisor_message","model":"claude-opus-5"}],"speed":"standard"}},"requestId":"req_advisor_compacted","type":"assistant","uuid":"00000000-0000-4000-8000-000000000004","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-continued","version":"2.1.321"}'''

AGENT_SDK_PARENT_LINE = r'''{"type":"assistant","timestamp":"2026-01-01T00:00:00.000Z","sessionId":"session-parent","message":{"id":"msg_parent","model":"claude-sonnet-4-20250514","usage":{"input_tokens":100,"output_tokens":10}}}'''
AGENT_SDK_FORK_COPY_LINE = r'''{"type":"assistant","timestamp":"2026-01-01T00:00:00.000Z","sessionId":"session-fork","forkedFrom":{"sessionId":"session-parent","messageUuid":"uuid-parent"},"message":{"id":"msg_parent","model":"claude-sonnet-4-20250514","usage":{"input_tokens":100,"output_tokens":10}}}'''
AGENT_SDK_FORK_NEW_LINE = r'''{"type":"assistant","timestamp":"2026-01-01T00:00:01.000Z","sessionId":"session-fork","message":{"id":"msg_fork","model":"claude-sonnet-4-20250514","usage":{"input_tokens":20,"output_tokens":4}}}'''

COUNTED_BESIDE_OVERFLOW = r'''{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"req-counted","message":{"id":"msg-counted","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":40,"cache_creation":{"ephemeral_5m_input_tokens":40,"ephemeral_1h_input_tokens":0}}}}'''
ITERATIONS_OVERFLOW_WITHOUT_TOTAL = r'''{"timestamp":"2026-09-15T12:01:00.000Z","sessionId":"session-a","requestId":"req-overflow","message":{"id":"msg-overflow","model":"claude-sonnet-4-20250514","usage":{"input_tokens":0,"output_tokens":0,"iterations":[{"type":"message","cache_creation":{"ephemeral_5m_input_tokens":18446744073709551615,"ephemeral_1h_input_tokens":0}},{"type":"message","cache_creation":{"ephemeral_5m_input_tokens":1,"ephemeral_1h_input_tokens":0}}]}}}'''
ITERATIONS_OVERFLOW_BELOW_TOTAL = r'''{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"req-total","message":{"id":"msg-total","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":100,"iterations":[{"type":"message","cache_creation":{"ephemeral_5m_input_tokens":18446744073709551615,"ephemeral_1h_input_tokens":30}},{"type":"message","cache_creation":{"ephemeral_5m_input_tokens":1,"ephemeral_1h_input_tokens":0}}]}}}'''

JSON_USER_CONFIG = r'''{ "defaults": { "json": true } }'''


def usage_line(timestamp, session, message, request, cost):
    return (
        '{"timestamp":"%s","sessionId":"%s","requestId":"%s","costUSD":%s,'
        '"message":{"id":"%s","model":"claude-sonnet-4-20250514",'
        '"usage":{"input_tokens":10,"output_tokens":2}}}'
    ) % (timestamp, session, request, cost, message)


def sidechain_line(timestamp, session, message, request, cost):
    return usage_line(timestamp, session, message, request, cost).replace(
        "{", '{"isSidechain":true,', 1
    )


def requestless_line(timestamp, session, message, input_tokens, cache_read_tokens, is_sidechain):
    return (
        '{"timestamp":"%s","sessionId":"%s","isSidechain":%s,'
        '"message":{"id":"%s","model":"claude-sonnet-4-20250514",'
        '"usage":{"input_tokens":%d,"output_tokens":2,"cache_read_input_tokens":%d}}}'
    ) % (
        timestamp,
        session,
        "true" if is_sidechain else "false",
        message,
        input_tokens,
        cache_read_tokens,
    )


def chained_requestless_line(uuid, parent, timestamp, message, input_tokens, tool_use):
    rendered_parent = "null" if parent is None else f'"{parent}"'
    if tool_use is None:
        content = '[{"type":"text","text":"ok"}]'
    else:
        content = f'[{{"type":"tool_use","id":"{tool_use}","name":"Read","input":{{}}}}]'
    return (
        '{"parentUuid":%s,"type":"assistant","uuid":"%s","timestamp":"%s",'
        '"sessionId":"session-a","message":{"id":"%s",'
        '"model":"claude-sonnet-4-20250514","role":"assistant","content":%s,'
        '"usage":{"input_tokens":%d,"output_tokens":2,"cache_read_input_tokens":0}}}'
    ) % (rendered_parent, uuid, timestamp, message, content, input_tokens)


def tool_result_line(uuid, parent, tool_use_id):
    return (
        '{"parentUuid":"%s","type":"user","uuid":"%s",'
        '"timestamp":"2026-09-11T12:00:00.250Z","sessionId":"session-a",'
        '"message":{"role":"user","content":[{"type":"tool_result",'
        '"tool_use_id":"%s","content":"ok"}]}}'
    ) % (parent, uuid, tool_use_id)


def prompt_line(uuid, parent):
    return (
        '{"parentUuid":"%s","type":"user","uuid":"%s",'
        '"timestamp":"2026-09-11T12:00:00.250Z","sessionId":"session-a",'
        '"message":{"role":"user","content":"next question"}}'
    ) % (parent, uuid)


def two_block_response(message):
    return [
        chained_requestless_line(
            uuid="a1",
            parent=None,
            timestamp="2026-09-11T12:00:00.000Z",
            message=message,
            input_tokens=100,
            tool_use=None,
        ),
        chained_requestless_line(
            uuid="a2",
            parent="a1",
            timestamp="2026-09-11T12:00:00.500Z",
            message=message,
            input_tokens=100,
            tool_use=None,
        ),
    ]


def write_two_model_session(fixture):
    messages = [
        r'''{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","costUSD":0.25,"message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2}}}''',
        r'''{"timestamp":"2026-09-15T12:01:00.000Z","sessionId":"session-a","requestId":"request-b","costUSD":1.5,"message":{"id":"message-b","model":"claude-opus-4-20250514","usage":{"input_tokens":30,"output_tokens":4,"cache_read_input_tokens":100}}}''',
    ]
    fixture.write_file("projects/project-a/session-a/chat.jsonl", "\n".join(messages))
    fixture.write_file(
        "projects/project-b/session-b/chat.jsonl",
        r'''{"timestamp":"2026-09-15T13:00:00.000Z","sessionId":"session-b","requestId":"request-c","costUSD":9.0,"message":{"id":"message-c","model":"claude-sonnet-4-20250514","usage":{"input_tokens":999,"output_tokens":999}}}''',
    )


def run_ccusage(fixture, args, stdin=None, env=None):
    return run_stdout(fixture, args, stdin=stdin, env=env)


def run_ccusage_output(fixture, args, stdin=None, env=None):
    return run_output(fixture, args, stdin=stdin, env=env)


def statusline_hook(session, transcript):
    return json.dumps(
        {
            "session_id": session,
            "transcript_path": str(transcript),
            "model": {"display_name": "Model"},
            "cost": {"total_cost_usd": 0},
            "context_window": {"total_input_tokens": 1, "context_window_size": 100},
        }
    )


def simple_statusline_hook(session, transcript):
    return json.dumps(
        {
            "session_id": session,
            "transcript_path": str(transcript),
            "model": {"display_name": "Model"},
        }
    )


def assert_output_ignores_mtimes(fixture, files, fresh_mtime, args, stdin=None, env=None):
    stale = run_stdout(fixture, args, stdin=stdin, env=env)
    for file in files:
        set_modified(file, fresh_mtime)
    fresh = run_stdout(fixture, args, stdin=stdin, env=env)
    if stale != fresh:
        raise AssertionError(f"ccusage {args!r} depends on file mtimes")
    return fresh


def write_block_chain(fixture, last_entry, entries):
    timestamps = [last_entry.minus(HOUR * 4 * back) for back in reversed(range(entries))]
    chunks = [timestamps[:1]]
    chunks.extend(timestamps[i:i + 2] for i in range(1, len(timestamps), 2))
    files = []
    for index, chunk in enumerate(chunks):
        lines = []
        for timestamp in chunk:
            millis = timestamp.millis()
            lines.append(
                usage_line(
                    timestamp.rfc3339_millis(),
                    "session-chain",
                    f"msg-{millis}",
                    f"req-{millis}",
                    1.0,
                )
            )
        file = fixture.write_file(f"projects/chain/part-{index:03d}.jsonl", "\n".join(lines))
        set_modified(file, chunk[-1])
        files.append(file)
    return files


def claude_report_totals(fixture):
    totals = []
    for command in ["daily", "weekly", "monthly", "session", "blocks"]:
        output = run_ccusage(
            fixture,
            [
                "claude",
                command,
                "--since",
                "20260901",
                "--until",
                "20260930",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
                "--json",
            ],
        )
        report = json.loads(output)
        if command == "blocks":
            total = sum(block["totalTokens"] for block in report["blocks"])
        else:
            total = report["totals"]["totalTokens"]
        totals.append((command, total))
    return totals


def input_and_output_tokens_per_report(fixture):
    def report_json(report):
        return json.loads(
            run_ccusage(
                fixture,
                [
                    "claude",
                    report,
                    "--json",
                    "--offline",
                    "--mode",
                    "calculate",
                    "--timezone",
                    "UTC",
                ],
            )
        )

    counts = []
    for report in ["daily", "weekly", "monthly", "session"]:
        totals = report_json(report)["totals"]
        counts.append((report, totals["inputTokens"], totals["outputTokens"]))
    blocks = report_json("blocks")["blocks"]
    counts.append((
        "blocks",
        sum(block["tokenCounts"]["inputTokens"] for block in blocks),
        sum(block["tokenCounts"]["outputTokens"] for block in blocks),
    ))
    return counts


def calculated_report(fixture, report):
    output = run_ccusage_output(
        fixture,
        [
            "claude",
            report,
            "--json",
            "--offline",
            "--mode",
            "calculate",
            "--timezone",
            "UTC",
            "--debug",
        ],
    )
    return json.loads(output.stdout.decode("utf-8")), output.stderr.decode("utf-8")


def project_filter_fixture(test):
    fixture = test.fixture()
    for suffix, cost in [("a", 1.25), ("b", 2.5)]:
        fixture.write_file(
            f"projects/project-{suffix}/session.jsonl",
            usage_line(
                "2026-09-15T12:00:00Z",
                "session",
                f"message-{suffix}",
                f"request-{suffix}",
                cost,
            ),
        )
    return fixture


def project_filter_configs(report):
    return [
        {"defaults": {"project": "project-a"}},
        {"claude": {"defaults": {"project": "project-a"}}},
        {"commands": {report: {"project": "project-a"}}},
        {
            "defaults": {"project": "project-b"},
            "commands": {report: {"project": "project-a"}},
        },
        {
            "commands": {
                f"claude {report}": {"project": "project-b"},
                f"claude:{report}": {"project": "project-a"},
            }
        },
        {
            "claude": {
                "defaults": {"project": "project-b"},
                "commands": {report: {"project": "project-a"}},
            }
        },
    ]


def report_with_project_config(test, fixture, command, config):
    path = fixture.write_file("config.json", json_dumps(config))
    args = [
        *command,
        "--offline",
        "--json",
        "--mode",
        "display",
        "--config",
        str(path),
    ]
    output = run_stdout(fixture, args, env={"CCUSAGE_TEST_NOW": "2026-09-15T13:00:00Z"})
    return json.loads(output)


def run_with_user_config(fixture, claude_config_dir):
    output = run_stdout(
        fixture,
        ["claude", "daily", "--offline", "--mode", "display"],
        claude_config_dir=claude_config_dir,
    )
    return json.loads(output)


class ClaudeCliTests(unittest.TestCase):
    def fixture(self):
        fixture = Fixture()
        self.addCleanup(fixture.close)
        return fixture

    def test_calculate_mode_uses_primary_mythos_prices_from_the_embedded_snapshot(self):
        for model, expected in [
            ("claude-mythos-5-1", 0.002175),
            ("claude-mythos-5-2", 0.00174),
            ("claude-mythos-preview", 0.002325),
        ]:
            fixture = self.fixture()
            fixture.write_file(
                "projects/project-a/session-a.jsonl",
                json_dumps(
                    {
                        "timestamp": "2026-09-15T12:00:00Z",
                        "sessionId": "session-a",
                        "message": {
                            "id": "message-a",
                            "model": model,
                            "usage": {
                                "input_tokens": 100,
                                "output_tokens": 20,
                                "cache_creation_input_tokens": 10,
                                "cache_read_input_tokens": 200,
                            },
                        },
                    }
                ),
            )
            output = run_ccusage(
                fixture,
                ["claude", "session", "--json", "--mode", "calculate", "--offline"],
            )
            report = json.loads(output)
            cost = report["sessions"][0]["totalCost"]
            self.assertLess(abs(cost - expected), 1e-12, f"{model}: {cost}")

    def test_session_id_deduplicates_repeated_message_usage(self):
        fixture = self.fixture()
        messages = [
            r'''{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","costUSD":1.25,"message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2}}}''',
            r'''{"timestamp":"2026-09-15T12:00:01.000Z","sessionId":"session-a","requestId":"request-a","costUSD":1.25,"message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2}}}''',
            r'''{"timestamp":"2026-09-15T12:00:02.000Z","sessionId":"session-a","requestId":"request-a","costUSD":1.25,"message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2}}}''',
        ]
        fixture.write_file("projects/project-a/session-a/chat.jsonl", "\n".join(messages))
        output = run_ccusage(
            fixture,
            ["session", "--id", "session-a", "--json", "--mode", "display", "--offline"],
        )
        report = json.loads(output)
        self.assertEqual(report["totalCost"], 1.25)
        self.assertEqual(report["totalTokens"], 12)
        self.assertEqual(len(report["entries"]), 1)

    def test_session_counts_usage_written_with_json_whitespace(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a/chat.jsonl",
            r'''{"type":"assistant","timestamp":"2026-09-11T12:00:00.000Z","sessionId":"session-a","message":{"id":"m1","model":"claude-sonnet-4-20250514","usage": {"input_tokens":100,"output_tokens":2}}}''',
        )
        output = run_ccusage(
            fixture,
            ["claude", "session", "--offline", "--json", "--mode", "display"],
        )
        report = json.loads(output)
        self.assertEqual(report["sessions"][0]["inputTokens"], 100)
        self.assertEqual(report["sessions"][0]["outputTokens"], 2)
        self.assertEqual(report["totals"]["totalTokens"], 102)

    def test_session_id_keeps_tied_timestamps_in_input_order_for_both_orders(self):
        fixture = self.fixture()
        rows = [
            ("2026-09-15T12:01:00.000Z", 1),
            ("2026-09-15T12:00:00.000Z", 2),
            ("2026-09-15T12:01:00.000Z", 3),
            ("2026-09-15T12:00:00.000Z", 4),
            ("2026-09-15T12:02:00.000Z", 5),
            ("2026-09-15T12:01:00.000Z", 6),
        ]
        lines = [
            (
                '{"timestamp":"%s","sessionId":"session-a","requestId":"request-%d",'
                '"costUSD":0.5,"message":{"id":"message-%d",'
                '"model":"claude-sonnet-4-20250514",'
                '"usage":{"input_tokens":%d,"output_tokens":1}}}'
            ) % (timestamp, input_tokens, input_tokens, input_tokens)
            for timestamp, input_tokens in rows
        ]
        fixture.write_file("projects/project-a/session-a/chat.jsonl", "\n".join(lines))

        def entry_inputs(order):
            report = json.loads(
                run_ccusage(
                    fixture,
                    [
                        "claude",
                        "session",
                        "--id",
                        "session-a",
                        "--json",
                        "--offline",
                        "--order",
                        order,
                    ],
                )
            )
            return [entry["inputTokens"] for entry in report["entries"]]

        self.assertEqual(entry_inputs("asc"), [2, 4, 1, 3, 6, 5])
        self.assertEqual(entry_inputs("desc"), [5, 1, 3, 6, 2, 4])

    def test_session_id_json_includes_model_breakdowns(self):
        fixture = self.fixture()
        write_two_model_session(fixture)
        report = json.loads(
            run_ccusage(
                fixture,
                [
                    "claude",
                    "session",
                    "--id",
                    "session-a",
                    "--json",
                    "--mode",
                    "display",
                    "--offline",
                ],
            )
        )
        self.assertEqual(
            report["modelsUsed"],
            ["claude-sonnet-4-20250514", "claude-opus-4-20250514"],
        )
        breakdowns = report["modelBreakdowns"]
        self.assertEqual(len(breakdowns), 2, report)
        self.assertEqual(breakdowns[0]["modelName"], "claude-opus-4-20250514")
        self.assertEqual(breakdowns[0]["inputTokens"], 30)
        self.assertEqual(breakdowns[0]["outputTokens"], 4)
        self.assertEqual(breakdowns[0]["cacheReadTokens"], 100)
        self.assertEqual(breakdowns[0]["cost"], 1.5)
        self.assertEqual(breakdowns[1]["modelName"], "claude-sonnet-4-20250514")
        self.assertEqual(breakdowns[1]["inputTokens"], 10)
        self.assertEqual(breakdowns[1]["cost"], 0.25)

    def test_session_id_table_honors_breakdown(self):
        fixture = self.fixture()
        write_two_model_session(fixture)
        output = run_stdout(
            fixture,
            [
                "claude",
                "session",
                "--id",
                "session-a",
                "--breakdown",
                "--mode",
                "display",
                "--offline",
                "--timezone",
                "UTC",
            ],
            env={"COLUMNS": "200"},
        )
        assert_snapshot(self, "session_id_table_honors_breakdown", output)

    def run_bounded_daily(self, fixture, extra_args):
        return run_output(
            fixture,
            [
                "claude",
                "daily",
                "--since",
                "20260910",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
                *extra_args,
            ],
        )

    def test_daily_since_totals_match_after_pruning_stale_files(self):
        fixture = self.fixture()

        def entry(timestamp, identifier, cost):
            return (
                '{"timestamp":"%s","sessionId":"%s","requestId":"request-%s",'
                '"costUSD":%s,"message":{"id":"message-%s",'
                '"model":"claude-sonnet-4-20250514",'
                '"usage":{"input_tokens":10,"output_tokens":2}}}'
            ) % (timestamp, identifier, identifier, cost, identifier)

        stale = fixture.write_file(
            "projects/project-a/stale.jsonl",
            entry("2026-09-01T12:00:00.000Z", "stale", 4.0),
        )
        margin = fixture.write_file(
            "projects/project-a/margin.jsonl",
            entry("2026-09-10T08:00:00.000Z", "margin", 2.0),
        )
        fresh = fixture.write_file(
            "projects/project-a/fresh.jsonl",
            "\n".join(
                [
                    entry("2026-09-09T23:00:00.000Z", "fresh-before", 8.0),
                    entry("2026-09-11T12:00:00.000Z", "fresh", 1.0),
                ]
            ),
        )
        set_modified(stale, instant("2026-09-01T12:00:00Z"))
        set_modified(margin, instant("2026-09-09T06:00:00Z"))
        set_modified(fresh, instant("2026-09-11T12:00:00Z"))

        json_output = self.run_bounded_daily(fixture, ["--json"])
        report = json.loads(json_output.stdout.decode("utf-8"))
        days = [(day["date"], day["totalCost"]) for day in report["daily"]]
        self.assertEqual(days, [("2026-09-10", 2.0), ("2026-09-11", 1.0)])
        self.assertEqual(report["totals"]["totalCost"], 3.0)
        self.assertEqual(report["totals"]["totalTokens"], 24)

        table_output = self.run_bounded_daily(fixture, [])
        table = table_output.stdout.decode("utf-8", errors="replace")
        self.assertIn("2026-09-10", table)
        self.assertIn("2026-09-11", table)
        self.assertNotIn("2026-09-01", table)
        self.assertNotIn("2026-09-09", table)
        self.assertIn("$3.00", table)

    def test_daily_uses_the_process_timezone_for_default_and_local_buckets(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            r'''{"timestamp":"2026-09-11T23:30:00Z","sessionId":"session-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":1,"output_tokens":2}}}''',
        )
        for timezone_flags, expected_date in [
            ([], "2026-09-12"),
            (["--timezone", "local"], "2026-09-12"),
            (["--timezone", "UTC"], "2026-09-11"),
        ]:
            output = run_ccusage(
                fixture,
                ["claude", "daily", "--offline", "--json", *timezone_flags],
                env={"TZ": "Asia/Tokyo"},
            )
            report = json.loads(output)
            days = report["daily"]
            self.assertEqual(len(days), 1)
            self.assertEqual(days[0]["date"], expected_date, timezone_flags)

    def test_daily_reads_a_mixed_shape_line_as_its_direct_entry_and_unwraps_agent_progress(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a/chat.jsonl",
            "\n".join(
                [
                    r'''{"timestamp":"2026-09-11T12:00:00.000Z","sessionId":"session-a","requestId":"request-direct","costUSD":1.0,"message":{"id":"message-direct","model":"claude-sonnet-4-20250514","usage":{"input_tokens":1,"output_tokens":2}},"data":{"message":{"timestamp":"2026-09-12T12:00:00.000Z","requestId":"request-shadow","costUSD":5.0,"message":{"id":"message-shadow","model":"claude-sonnet-4-20250514","usage":{"input_tokens":100,"output_tokens":200}}}}}''',
                    r'''{"type":"progress","sessionId":"session-a","data":{"message":{"timestamp":"2026-09-12T12:00:00.000Z","requestId":"request-wrapped","costUSD":2.0,"message":{"id":"message-wrapped","model":"claude-sonnet-4-20250514","usage":{"input_tokens":3,"output_tokens":4}}}}}''',
                ]
            ),
        )
        json_output = self.run_bounded_daily(fixture, ["--json"])
        report = json.loads(json_output.stdout.decode("utf-8"))
        days = [
            (day["date"], day["totalTokens"], day["totalCost"])
            for day in report["daily"]
        ]
        self.assertEqual(
            days,
            [("2026-09-11", 3, 1.0), ("2026-09-12", 7, 2.0)],
        )
        self.assertEqual(report["totals"]["totalTokens"], 10)
        self.assertEqual(report["totals"]["totalCost"], 3.0)

    @unittest.skipUnless(os.name == "posix", "requires Unix symlinks")
    def test_claude_daily_counts_a_symlinked_project_directory(self):
        fixture = self.fixture()
        fixture.write_file(
            "transcripts/session-a.jsonl",
            usage_line(
                "2026-09-11T12:00:00Z",
                "session-a",
                "message-a",
                "request-a",
                1.0,
            ),
        )
        fixture.create_dir_all("projects")
        os.symlink(
            str(fixture.path("transcripts")),
            str(fixture.path("projects/project-a")),
        )
        report = json.loads(
            run_ccusage(fixture, ["claude", "daily", "--offline", "--json"])
        )
        self.assertEqual(report["totals"]["totalTokens"], 12)

    def test_statusline_emits_one_warning_across_repeated_usage_loads(self):
        fixture = self.fixture()
        transcript = fixture.write_file(
            "projects/project-a/session-now.jsonl",
            '{"message":{"usage":{"SECRET_CANARY":\n',
        )
        hook = simple_statusline_hook("session-now", transcript)
        for cost_source in ["ccusage", "cc"]:
            output = run_ccusage_output(
                fixture,
                [
                    "claude",
                    "statusline",
                    "--offline",
                    "--no-cache",
                    "--cost-source",
                    cost_source,
                    "--timezone",
                    "UTC",
                ],
                stdin=hook,
            )
            stderr = output.stderr.decode("utf-8")
            self.assertEqual(
                sum(1 for line in stderr.splitlines() if "invalid data" in line),
                1,
                stderr,
            )
            self.assertIn("skipped 1 record in 1 input", stderr)
            self.assertNotIn("SECRET_CANARY", stderr)
            self.assertIn("session", output.stdout.decode("utf-8"))

    def test_a_transcript_line_left_cut_short_is_warned_about_however_recently_it_was_written(self):
        fixture = self.fixture()
        transcript = fixture.write_file(
            "projects/project-a/session-now.jsonl",
            usage_line(
                "2026-01-02T00:00:00.000Z",
                "session-now",
                "msg-a",
                "req-a",
                0.5,
            )
            + "\n"
            + r'''{"timestamp":"2026-01-02T00:00:01.000Z","message":{"usage":{"input_tok''',
        )
        hook = simple_statusline_hook("session-now", transcript)
        daily = run_ccusage_output(
            fixture,
            ["claude", "daily", "--offline", "--json", "--timezone", "UTC"],
        )
        statusline = run_ccusage_output(
            fixture,
            [
                "claude",
                "statusline",
                "--offline",
                "--no-cache",
                "--cost-source",
                "ccusage",
                "--timezone",
                "UTC",
            ],
            stdin=hook,
        )
        report = json.loads(daily.stdout.decode("utf-8"))
        self.assertEqual(report["totals"]["totalCost"], 0.5)
        for output in (daily, statusline):
            stderr = output.stderr.decode("utf-8")
            self.assertIn(
                "WARN  claude: skipped 1 record in 1 input (invalid data)",
                stderr,
            )

    def test_statusline_debug_includes_sanitized_skip_samples(self):
        fixture = self.fixture()
        transcript = fixture.write_file(
            "projects/project-a/session-now.jsonl",
            '{"message":{"usage":{"SECRET_CANARY":\n',
        )
        hook = simple_statusline_hook("session-now", transcript)
        output = run_ccusage_output(
            fixture,
            [
                "claude",
                "statusline",
                "--offline",
                "--no-cache",
                "--cost-source",
                "cc",
                "--debug",
                "--timezone",
                "UTC",
            ],
            stdin=hook,
        )
        stderr = output.stderr.decode("utf-8")
        self.assertIn("session-now.jsonl:1", stderr)
        self.assertIn("skipped 1 record in 1 input", stderr)
        self.assertNotIn("SECRET_CANARY", stderr)

    def test_bounded_reports_dedupe_sidechain_replays_of_parents_in_stale_files(self):
        fixture = self.fixture()
        parent = fixture.write_file(
            "projects/project-a/session-a.jsonl",
            usage_line(
                "2026-09-01T12:00:00.000Z",
                "session-a",
                "msg-parent",
                "req-parent",
                1.0,
            ),
        )
        sidechain = fixture.write_file(
            "projects/project-a/session-a/subagents/agent-a.jsonl",
            "\n".join(
                [
                    sidechain_line(
                        "2026-09-11T12:00:00.000Z",
                        "session-a",
                        "msg-parent",
                        "req-replay",
                        2.0,
                    ),
                    sidechain_line(
                        "2026-09-11T12:05:00.000Z",
                        "session-a",
                        "msg-answer",
                        "req-answer",
                        1.0,
                    ),
                ]
            ),
        )
        files = [parent, sidechain]
        for command in ["daily", "weekly", "monthly", "session"]:
            set_modified(parent, instant("2026-09-01T12:00:00Z"))
            set_modified(sidechain, instant("2026-09-11T12:05:00Z"))
            output = assert_output_ignores_mtimes(
                fixture,
                files,
                instant(NOW),
                [
                    "claude",
                    command,
                    "--since",
                    "20260910",
                    "--timezone",
                    "UTC",
                    "--mode",
                    "display",
                    "--offline",
                    "--json",
                ],
            )
            if command == "daily":
                report = json.loads(output)
                self.assertEqual(report["totals"]["totalCost"], 1.0, output)

    def test_bounded_unified_sessions_count_only_in_window_usage_of_old_subagent_files(self):
        fixture = self.fixture()
        parent = fixture.write_file(
            "projects/project-a/session-b.jsonl",
            usage_line(
                "2026-09-11T12:00:00.000Z",
                "session-b",
                "msg-recent",
                "req-recent",
                1.0,
            ),
        )
        subagent = fixture.write_file(
            "projects/project-a/session-b/subagents/agent-b.jsonl",
            sidechain_line(
                "2026-09-01T12:00:00.000Z",
                "session-b",
                "msg-old",
                "req-old",
                2.0,
            ),
        )
        set_modified(parent, instant("2026-09-11T12:00:00Z"))
        set_modified(subagent, instant("2026-09-01T12:00:00Z"))
        output = assert_output_ignores_mtimes(
            fixture,
            [parent, subagent],
            instant(NOW),
            [
                "session",
                "--since",
                "20260910",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
                "--json",
            ],
        )
        report = json.loads(output)
        self.assertEqual(report["totals"]["totalCost"], 1.0, output)

    def test_unified_sessions_count_the_in_window_usage_of_a_session_active_past_until(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-e.jsonl",
            "\n".join(
                [
                    usage_line(
                        "2026-09-11T23:30:00.000Z",
                        "session-e",
                        "msg-in-window",
                        "req-in-window",
                        1.0,
                    ),
                    usage_line(
                        "2026-09-12T00:30:00.000Z",
                        "session-e",
                        "msg-after-until",
                        "req-after-until",
                        2.0,
                    ),
                ]
            ),
        )

        def report(command):
            args = [
                *command,
                "--since",
                "20260911",
                "--until",
                "20260911",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
                "--json",
            ]
            return json.loads(run_ccusage(fixture, args))["totals"]["totalCost"]

        self.assertEqual(report(["session"]), 1.0)
        self.assertEqual(report(["claude", "session"]), 1.0)

    def test_claude_sessions_fold_workflow_runs_into_their_parent_session(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            usage_line(
                "2026-09-11T10:00:00.000Z",
                "session-a",
                "msg-main",
                "req-main",
                1.0,
            ),
        )
        fixture.write_file(
            "projects/project-a/session-a/subagents/agent-b.jsonl",
            sidechain_line(
                "2026-09-11T10:03:00.000Z",
                "session-a",
                "msg-subagent",
                "req-subagent",
                2.0,
            ),
        )
        fixture.write_file(
            "projects/project-a/session-a/subagents/workflows/wf_1/agent-c.jsonl",
            sidechain_line(
                "2026-09-11T10:05:00.000Z",
                "session-a",
                "msg-workflow",
                "req-workflow",
                4.0,
            ),
        )
        output = run_ccusage(
            fixture,
            [
                "claude",
                "session",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
                "--json",
            ],
        )
        report = json.loads(output)
        sessions = report["sessions"]
        self.assertEqual(len(sessions), 1, output)
        self.assertEqual(sessions[0]["sessionId"], "session-a", output)
        self.assertEqual(sessions[0]["projectPath"], "project-a", output)
        self.assertEqual(sessions[0]["totalCost"], 7.0, output)

    def test_reads_transcripts_below_a_config_directory_named_under_projects(self):
        fixture = self.fixture()
        config_dir = fixture.path("projects/cfg")
        fixture.write_file(
            "projects/cfg/projects/myproj/session-1.jsonl",
            usage_line(
                "2026-09-11T10:00:00.000Z",
                "session-1",
                "msg-main",
                "req-main",
                1.0,
            ),
        )
        session = json.loads(
            run_stdout(
                fixture,
                [
                    "claude",
                    "session",
                    "--timezone",
                    "UTC",
                    "--mode",
                    "display",
                    "--offline",
                    "--json",
                ],
                claude_config_dir=config_dir,
            )
        )
        sessions = session["sessions"]
        self.assertEqual(len(sessions), 1, session)
        self.assertEqual(sessions[0]["sessionId"], "session-1", session)
        self.assertEqual(sessions[0]["projectPath"], "myproj", session)
        daily = json.loads(
            run_stdout(
                fixture,
                [
                    "claude",
                    "daily",
                    "--timezone",
                    "UTC",
                    "--mode",
                    "display",
                    "--offline",
                    "--json",
                    "--instances",
                    "--project",
                    "myproj",
                ],
                claude_config_dir=config_dir,
            )
        )
        projects = daily["projects"]
        self.assertIn("myproj", projects, daily)
        self.assertNotIn("cfg", projects, daily)

    def test_unified_sessions_keep_a_session_last_active_on_the_until_day(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-c.jsonl",
            usage_line(
                "2026-09-11T23:30:00.000Z",
                "session-c",
                "msg-until",
                "req-until",
                1.0,
            ),
        )
        fixture.write_file(
            "projects/project-a/session-d.jsonl",
            usage_line(
                "2026-09-12T00:30:00.000Z",
                "session-d",
                "msg-after",
                "req-after",
                2.0,
            ),
        )
        output = run_ccusage(
            fixture,
            [
                "session",
                "--until",
                "20260911",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
                "--json",
            ],
        )
        report = json.loads(output)
        self.assertEqual(report["totals"]["totalCost"], 1.0, output)

    def test_bounded_blocks_keep_anchors_from_older_files(self):
        fixture = self.fixture()
        files = write_block_chain(fixture, instant("2026-09-11T21:00:00Z"), 71)
        assert_output_ignores_mtimes(
            fixture,
            files,
            instant(NOW),
            [
                "claude",
                "blocks",
                "--since",
                "20260911",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
                "--json",
            ],
        )

    def test_statusline_active_block_keeps_anchors_from_older_files(self):
        fixture = self.fixture()
        files = write_block_chain(fixture, instant(NOW).minus(HOUR), 71)
        hook = statusline_hook("session-chain", files[-1])
        output = assert_output_ignores_mtimes(
            fixture,
            files,
            instant(NOW),
            STATUSLINE_ARGS,
            stdin=hook,
            env={"CCUSAGE_TEST_NOW": NOW},
        )
        self.assertEqual(
            output,
            "🤖 Model | 💰 $0.00 session / $3.00 today / $1.00 block (4h 0m left) | 🧠 1 (1%)\n",
        )

    def test_bounded_unified_reports_still_detect_claude_with_only_stale_files(self):
        fixture = self.fixture()
        old = fixture.write_file(
            "projects/project-a/old.jsonl",
            usage_line(
                "2026-09-01T12:00:00.000Z",
                "session-old",
                "msg-old",
                "req-old",
                1.0,
            ),
        )
        set_modified(old, instant("2026-09-01T12:00:00Z"))
        output = assert_output_ignores_mtimes(
            fixture,
            [old],
            instant(NOW),
            [
                "daily",
                "--since",
                "20260910",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
            ],
        )
        self.assertIn("Detected: Claude", output)

    def test_statusline_keeps_the_current_block_before_future_dated_entries(self):
        fixture = self.fixture()
        now = instant(NOW)
        transcript = fixture.write_file(
            "projects/project-a/session-now.jsonl",
            "\n".join(
                [
                    usage_line(
                        now.minus(HOUR).rfc3339_millis(),
                        "session-now",
                        "msg-now",
                        "req-now",
                        1.0,
                    ),
                    usage_line(
                        now.plus(HOUR * 8).rfc3339_millis(),
                        "session-now",
                        "msg-future",
                        "req-future",
                        9.0,
                    ),
                ]
            ),
        )
        hook = statusline_hook("session-now", transcript)
        output = run_stdout(
            fixture,
            STATUSLINE_ARGS,
            stdin=hook,
            env={"CCUSAGE_TEST_NOW": NOW},
        )
        self.assertEqual(
            output,
            "🤖 Model | 💰 $0.00 session / $10.00 today / $1.00 block (4h 0m left) | 🧠 1 (1%)\n",
        )

    def test_bounded_reports_dedupe_replays_filed_under_another_session_directory(self):
        fixture = self.fixture()
        parent = fixture.write_file(
            "projects/project-a/session-a.jsonl",
            usage_line(
                "2026-09-01T12:00:00.000Z",
                "session-a",
                "msg-parent",
                "req-parent",
                1.0,
            ),
        )
        workflow = fixture.write_file(
            "projects/project-a/session-b/subagents/workflows/wf_1/agent-a.jsonl",
            "\n".join(
                [
                    sidechain_line(
                        "2026-09-11T12:00:00.000Z",
                        "session-a",
                        "msg-parent",
                        "req-replay",
                        2.0,
                    ),
                    sidechain_line(
                        "2026-09-11T12:05:00.000Z",
                        "session-a",
                        "msg-answer",
                        "req-answer",
                        1.0,
                    ),
                ]
            ),
        )
        set_modified(parent, instant("2026-09-01T12:00:00Z"))
        set_modified(workflow, instant("2026-09-11T12:05:00Z"))
        output = assert_output_ignores_mtimes(
            fixture,
            [parent, workflow],
            instant(NOW),
            [
                "claude",
                "daily",
                "--since",
                "20260910",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
                "--json",
            ],
        )
        report = json.loads(output)
        self.assertEqual(report["totals"]["totalCost"], 1.0, output)

    def test_requestless_sidechain_replays_are_counted_once_in_every_report(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            requestless_line(
                "2026-09-11T12:00:00.000Z",
                "session-a",
                "msg-parent",
                10,
                20,
                False,
            ),
        )
        fixture.write_file(
            "projects/project-a/session-a/subagents/agent-a.jsonl",
            requestless_line(
                "2026-09-11T12:05:00.000Z",
                "session-a",
                "msg-parent",
                10,
                50_000,
                True,
            ),
        )
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 32, f"claude {command}")

    def test_gateway_responses_reusing_one_message_id_are_counted_in_every_report(self):
        fixture = self.fixture()
        lines = [
            requestless_line(
                f"2026-09-1{minute + 1}T12:0{minute}:00.000Z",
                "session-a",
                "ocgo",
                100,
                0,
                False,
            )
            for minute in range(3)
        ]
        fixture.write_file("projects/project-a/session-a.jsonl", "\n".join(lines))
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 306, f"claude {command}")

    def test_requestless_anthropic_message_id_content_blocks_are_counted_once_in_every_report(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            "\n".join(two_block_response("msg_01AbC2DeF3")),
        )
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 102, f"claude {command}")

    def test_requestless_response_message_id_content_blocks_are_counted_once_in_every_report(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            "\n".join(two_block_response("resp_0123456789abcdef")),
        )
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 102, f"claude {command}")

    def test_requestless_proxy_message_id_content_blocks_are_counted_once_in_every_report(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            "\n".join(two_block_response("gateway-7f3a")),
        )
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 102, f"claude {command}")

    def test_requestless_content_blocks_around_their_own_tool_results_are_counted_once_in_every_report(self):
        fixture = self.fixture()
        lines = [
            chained_requestless_line(
                uuid="a1",
                parent=None,
                timestamp="2026-09-11T12:00:00.000Z",
                message="gateway-7f3a",
                input_tokens=100,
                tool_use="toolu_1",
            ),
            tool_result_line("u1", "a1", "toolu_1"),
            chained_requestless_line(
                uuid="a2",
                parent="u1",
                timestamp="2026-09-11T12:00:00.500Z",
                message="gateway-7f3a",
                input_tokens=100,
                tool_use="toolu_2",
            ),
        ]
        fixture.write_file("projects/project-a/session-a.jsonl", "\n".join(lines))
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 102, f"claude {command}")

    def test_requestless_message_id_reused_after_a_tool_result_with_new_input_is_counted_twice_in_every_report(self):
        fixture = self.fixture()
        lines = [
            chained_requestless_line(
                uuid="a1",
                parent=None,
                timestamp="2026-09-11T12:00:00.000Z",
                message="msg_01AbC2DeF3",
                input_tokens=100,
                tool_use="toolu_1",
            ),
            tool_result_line("u1", "a1", "toolu_1"),
            chained_requestless_line(
                uuid="a2",
                parent="u1",
                timestamp="2026-09-11T12:00:01.000Z",
                message="msg_01AbC2DeF3",
                input_tokens=150,
                tool_use=None,
            ),
        ]
        fixture.write_file("projects/project-a/session-a.jsonl", "\n".join(lines))
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 254, f"claude {command}")

    def test_requestless_content_blocks_whose_tool_input_holds_a_uuid_are_counted_once_in_every_report(self):
        fixture = self.fixture()
        first, second = two_block_response("msg_01AbC2DeF3")
        first = first.replace(
            '"content":[{"type":"text","text":"ok"}]',
            '"content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{"path":"a","uuid":"x"}}]',
        )
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            "\n".join([first, second]),
        )
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 102, f"claude {command}")

    def test_requestless_message_id_reused_after_a_user_prompt_is_counted_twice_in_every_report(self):
        fixture = self.fixture()
        lines = [
            chained_requestless_line(
                uuid="a1",
                parent=None,
                timestamp="2026-09-11T12:00:00.000Z",
                message="msg_01AbC2DeF3",
                input_tokens=100,
                tool_use=None,
            ),
            prompt_line("u1", "a1"),
            chained_requestless_line(
                uuid="a2",
                parent="u1",
                timestamp="2026-09-11T12:00:01.000Z",
                message="msg_01AbC2DeF3",
                input_tokens=100,
                tool_use=None,
            ),
        ]
        fixture.write_file("projects/project-a/session-a.jsonl", "\n".join(lines))
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 204, f"claude {command}")

    def test_requestless_anthropic_message_id_keeps_largest_usage_across_days_and_sessions(self):
        fixture = self.fixture()

        def line(uuid, parent, timestamp, session, output_tokens):
            return (
                '{"uuid":"%s","parentUuid":%s,"timestamp":"%s","sessionId":"%s",'
                '"message":{"id":"msg_01AbC2DeF3","model":"claude-sonnet-4-20250514",'
                '"usage":{"input_tokens":100,"output_tokens":%d}}}'
            ) % (uuid, parent, timestamp, session, output_tokens)

        session_a = [
            line("a1", "null", "2026-09-11T23:59:59.900Z", "session-a", 5),
            line("a2", '"a1"', "2026-09-12T00:00:00.100Z", "session-a", 50),
        ]
        fixture.write_file("projects/project-a/session-a.jsonl", "\n".join(session_a))
        fixture.write_file(
            "projects/project-a/session-b.jsonl",
            line("b1", "null", "2026-09-12T01:00:00.000Z", "session-b", 5),
        )
        for command, total in claude_report_totals(fixture):
            self.assertEqual(total, 150 + 105, f"claude {command}")

    def test_auto_mode_breakdowns_report_the_stored_part_of_cost(self):
        fixture = self.fixture()
        lines = [
            r'''{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":1000,"output_tokens":100}}}''',
            r'''{"timestamp":"2026-09-15T12:01:00.000Z","sessionId":"session-a","requestId":"request-b","costUSD":0.5,"message":{"id":"message-b","model":"claude-sonnet-4-20250514","usage":{"input_tokens":500,"output_tokens":10}}}''',
        ]
        fixture.write_file("projects/project-a/session-a/chat.jsonl", "\n".join(lines))

        def breakdown(args, pointer):
            full = [*args, "--json", "--offline", "--timezone", "UTC"]
            report = json.loads(run_ccusage(fixture, full))
            return json_pointer(report, pointer)

        reports = [
            (["claude", "daily"], "/daily/0/modelBreakdowns/0"),
            (["claude", "session"], "/sessions/0/modelBreakdowns/0"),
            (
                ["claude", "session", "--id", "session-a"],
                "/modelBreakdowns/0",
            ),
            (["claude", "monthly"], "/monthly/0/modelBreakdowns/0"),
            (["daily", "--by-agent"], "/daily/0/agents/0/modelBreakdowns/0"),
        ]
        for args, pointer in reports:
            auto = breakdown(args, pointer)
            self.assertEqual(auto["storedCost"], 0.5, f"{args}: {auto}")
            self.assertGreater(auto["cost"], 0.5, f"{args}: {auto}")
            for mode in ["calculate", "display"]:
                other = breakdown([*args, "--mode", mode], pointer)
                self.assertNotIn("storedCost", other, f"{args} {mode}: {other}")
            stripped = breakdown([*args, "--no-cost"], pointer)
            self.assertNotIn("storedCost", stripped, f"{args} no-cost: {stripped}")

    def test_breakdowns_report_one_hour_cache_creation_tokens_only_for_models_with_a_split(self):
        fixture = self.fixture()
        lines = [
            r'''{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":400,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":300}}}}''',
            r'''{"timestamp":"2026-09-15T12:01:00.000Z","sessionId":"session-a","requestId":"request-b","message":{"id":"message-b","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":50}}}''',
            r'''{"timestamp":"2026-09-15T12:02:00.000Z","sessionId":"session-a","requestId":"request-c","message":{"id":"message-c","model":"claude-haiku-4-5-20251001","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":70}}}''',
            r'''{"timestamp":"2026-09-16T12:00:00.000Z","sessionId":"session-a","requestId":"request-d","message":{"id":"message-d","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":100,"cache_creation":{"ephemeral_5m_input_tokens":20,"ephemeral_1h_input_tokens":80}}}}''',
            r'''{"timestamp":"2026-09-16T12:01:00.000Z","sessionId":"session-a","requestId":"request-e","message":{"id":"message-e","model":"claude-haiku-4-5-20251001","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":30}}}''',
        ]
        fixture.write_file("projects/project-a/session-a/chat.jsonl", "\n".join(lines))
        first_day = (450, 300, 70)
        both_days = (550, 380, 100)
        reports = [
            (["claude", "daily"], "/daily/0/modelBreakdowns", first_day),
            (["claude", "weekly"], "/weekly/0/modelBreakdowns", both_days),
            (["claude", "monthly"], "/monthly/0/modelBreakdowns", both_days),
            (["claude", "session"], "/sessions/0/modelBreakdowns", both_days),
            (["daily"], "/daily/0/modelBreakdowns", first_day),
            (["weekly"], "/weekly/0/modelBreakdowns", both_days),
            (["monthly"], "/monthly/0/modelBreakdowns", both_days),
            (["session"], "/session/0/modelBreakdowns", both_days),
            (
                ["daily", "--by-agent"],
                "/daily/0/agents/0/modelBreakdowns",
                first_day,
            ),
        ]
        for args, pointer, values in reports:
            sonnet_cache, sonnet_1h, haiku_cache = values
            until = ["--until", "2026-09-15"] if pointer.startswith("/daily") else []
            full = [*args, "--json", "--offline", "--timezone", "UTC", *until]
            report = json.loads(run_ccusage(fixture, full))
            breakdowns = json_pointer(report, pointer)
            models = {item["modelName"]: item for item in breakdowns}
            sonnet = models["claude-sonnet-4-20250514"]
            self.assertEqual(
                sonnet["cacheCreationTokens"],
                sonnet_cache,
                f"{full}: {sonnet}",
            )
            self.assertEqual(
                sonnet["cacheCreation1hTokens"],
                sonnet_1h,
                f"{full}: {sonnet}",
            )
            haiku = models["claude-haiku-4-5-20251001"]
            self.assertEqual(
                haiku["cacheCreationTokens"],
                haiku_cache,
                f"{full}: {haiku}",
            )
            self.assertNotIn("cacheCreation1hTokens", haiku, f"{full}: {haiku}")

    def test_breakdowns_keep_the_one_hour_split_from_an_otherwise_equal_duplicate(self):
        unsplit = r'''{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":400}}}'''
        split = r'''{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":400,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":300}}}}'''
        for lines in [[unsplit, split], [split, unsplit]]:
            fixture = self.fixture()
            fixture.write_file(
                "projects/project-a/session-a/chat.jsonl",
                "\n".join(lines),
            )
            costs = []
            for report, pointer in [
                ("daily", "/daily/0"),
                ("session", "/sessions/0"),
            ]:
                args = [
                    "claude",
                    report,
                    "--json",
                    "--offline",
                    "--mode",
                    "calculate",
                    "--timezone",
                    "UTC",
                ]
                parsed = json.loads(run_ccusage(fixture, args))
                row = json_pointer(parsed, pointer)
                breakdown = row["modelBreakdowns"][0]
                self.assertEqual(breakdown["cacheCreationTokens"], 400, f"{args}: {row}")
                self.assertEqual(breakdown["cacheCreation1hTokens"], 300, f"{args}: {row}")
                costs.append(row["totalCost"])
            self.assertEqual(costs[0], costs[1], f"daily and session cost: {costs}")

    def test_advisor_turns_count_the_cache_writes_of_every_message_iteration_in_every_report(self):
        fixture = self.fixture()
        line = r'''{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_advisor","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"stop_reason":"tool_use","stop_sequence":null,"usage":{"input_tokens":4,"cache_creation_input_tokens":12323,"cache_read_input_tokens":140030,"output_tokens":244,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":11142,"ephemeral_5m_input_tokens":0},"iterations":[{"input_tokens":2,"output_tokens":58,"cache_read_input_tokens":64444,"cache_creation_input_tokens":11142,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":11142},"type":"message"},{"input_tokens":77025,"output_tokens":3427,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0},"type":"advisor_message","model":"claude-opus-5"},{"input_tokens":2,"output_tokens":186,"cache_read_input_tokens":75586,"cache_creation_input_tokens":1181,"cache_creation":{"ephemeral_5m_input_tokens":1181,"ephemeral_1h_input_tokens":0},"type":"message"}],"speed":"standard"}},"requestId":"req_advisor","type":"assistant","uuid":"00000000-0000-4000-8000-000000000002","timestamp":"2026-09-15T12:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-a","version":"2.1.323"}'''
        fixture.write_file("projects/project-a/session-a.jsonl", line)
        costs = []
        for report, pointer in [
            ("daily", "/daily/0"),
            ("weekly", "/weekly/0"),
            ("monthly", "/monthly/0"),
            ("session", "/sessions/0"),
        ]:
            args = [
                "claude",
                report,
                "--json",
                "--offline",
                "--mode",
                "calculate",
                "--timezone",
                "UTC",
            ]
            parsed = json.loads(run_ccusage(fixture, args))
            row = json_pointer(parsed, pointer)
            breakdowns = row["modelBreakdowns"]
            sonnet = next(
                (b for b in breakdowns if b["modelName"] == "claude-sonnet-4-20250514"),
                None,
            )
            self.assertIsNotNone(sonnet, f"{args}: no main model in {row}")
            self.assertEqual(sonnet["cacheCreationTokens"], 12323, f"{args}: {row}")
            self.assertEqual(sonnet["cacheCreation1hTokens"], 11142, f"{args}: {row}")
            self.assertEqual(row["cacheCreationTokens"], 12323, f"{args}: {row}")
            costs.append(row["totalCost"])
        blocks = json.loads(
            run_ccusage(
                fixture,
                [
                    "claude",
                    "blocks",
                    "--json",
                    "--offline",
                    "--mode",
                    "calculate",
                    "--timezone",
                    "UTC",
                ],
            )
        )
        block = json_pointer(blocks, "/blocks/0")
        self.assertEqual(block["tokenCounts"]["cacheCreationInputTokens"], 12323, block)
        costs.append(block["costUSD"])
        self.assertTrue(
            all(abs(a - b) < 1e-9 for a, b in zip(costs, costs[1:])),
            f"report costs differ: {costs}",
        )

    def test_a_compaction_copy_beside_its_original_counts_the_cache_writes_once(self):
        fixture = self.fixture()
        fixture.write_file("projects/p/a-continued.jsonl", COMPACTION_COPY)
        fixture.write_file("projects/p/b-original.jsonl", COMPACTED_ORIGINAL)
        report = json.loads(
            run_ccusage(
                fixture,
                [
                    "claude",
                    "daily",
                    "--json",
                    "--offline",
                    "--mode",
                    "calculate",
                    "--timezone",
                    "UTC",
                ],
            )
        )
        self.assertEqual(report["totals"]["cacheCreationTokens"], 7765, report)
        self.assertEqual(report["totals"]["outputTokens"], 1637, report)

    def test_a_compaction_copy_with_zeroed_counters_counts_no_cache_writes_without_its_original(self):
        fixture = self.fixture()
        fixture.write_file("projects/p/session-continued.jsonl", COMPACTION_COPY)
        for report, pointer in [
            ("daily", "/totals"),
            ("weekly", "/totals"),
            ("monthly", "/totals"),
            ("session", "/totals"),
        ]:
            args = [
                "claude",
                report,
                "--json",
                "--offline",
                "--mode",
                "calculate",
                "--timezone",
                "UTC",
            ]
            parsed = json.loads(run_ccusage(fixture, args))
            totals = json_pointer(parsed, pointer)
            self.assertEqual(totals["cacheCreationTokens"], 0, f"{args}: {parsed}")
            self.assertEqual(totals["totalCost"], 0.0, f"{args}: {parsed}")
        blocks = json.loads(
            run_ccusage(
                fixture,
                [
                    "claude",
                    "blocks",
                    "--json",
                    "--offline",
                    "--mode",
                    "calculate",
                    "--timezone",
                    "UTC",
                ],
            )
        )
        block_list = blocks["blocks"]
        self.assertEqual(len(block_list), 1, block_list)
        for block in block_list:
            self.assertEqual(block["entries"], 1, block)
            self.assertEqual(
                block["tokenCounts"]["cacheCreationInputTokens"], 0, block
            )
            self.assertEqual(block["costUSD"], 0.0, block)

    def test_agent_sdk_fork_copies_count_only_the_fork_own_usage_in_every_report(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/p/session-fork.jsonl",
            "\n".join([AGENT_SDK_FORK_COPY_LINE, AGENT_SDK_FORK_NEW_LINE]),
        )
        fixture.write_file("projects/p/session-parent.jsonl", AGENT_SDK_PARENT_LINE)
        for report, input_tokens, output_tokens in input_and_output_tokens_per_report(fixture):
            self.assertEqual((input_tokens, output_tokens), (100 + 20, 10 + 4), report)

    def test_agent_sdk_fork_copies_render_every_report_table(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/p/session-fork.jsonl",
            "\n".join([AGENT_SDK_FORK_COPY_LINE, AGENT_SDK_FORK_NEW_LINE]),
        )
        fixture.write_file("projects/p/session-parent.jsonl", AGENT_SDK_PARENT_LINE)
        for report in ["daily", "weekly", "monthly", "session", "blocks"]:
            table = run_stdout(
                fixture,
                [
                    "claude",
                    report,
                    "--offline",
                    "--mode",
                    "calculate",
                    "--timezone",
                    "UTC",
                ],
                env={"COLUMNS": "200"},
            )
            assert_snapshot(self, f"agent_sdk_fork_copies_{report}_table", table)

    def test_a_compaction_copy_with_zeroed_counters_counts_no_advisor_usage_without_its_original(self):
        fixture = self.fixture()
        fixture.write_file("projects/p/session-continued.jsonl", ADVISOR_COMPACTION_COPY)
        for report, input_tokens, output_tokens in input_and_output_tokens_per_report(fixture):
            self.assertEqual((input_tokens, output_tokens), (0, 0), report)

    def test_a_compaction_copy_beside_its_original_counts_the_advisor_usage_once(self):
        fixture = self.fixture()
        fixture.write_file("projects/p/a-continued.jsonl", ADVISOR_COMPACTION_COPY)
        fixture.write_file("projects/p/b-original.jsonl", ADVISOR_COMPACTED_ORIGINAL)
        for report, input_tokens, output_tokens in input_and_output_tokens_per_report(fixture):
            self.assertEqual((input_tokens, output_tokens), (4 + 500, 50 + 200), report)

    def test_compaction_copies_render_every_report_table(self):
        cases = [
            (
                "alone",
                [
                    ("projects/p/a-continued.jsonl", COMPACTION_COPY),
                    ("projects/p/b-continued.jsonl", ADVISOR_COMPACTION_COPY),
                ],
            ),
            (
                "beside_originals",
                [
                    ("projects/p/a-continued.jsonl", COMPACTION_COPY),
                    ("projects/p/b-original.jsonl", COMPACTED_ORIGINAL),
                    ("projects/p/c-continued.jsonl", ADVISOR_COMPACTION_COPY),
                    ("projects/p/d-original.jsonl", ADVISOR_COMPACTED_ORIGINAL),
                ],
            ),
        ]
        for case, files in cases:
            fixture = self.fixture()
            for relative, contents in files:
                fixture.write_file(relative, contents)
            for report in ["daily", "weekly", "monthly", "session", "blocks"]:
                table = run_stdout(
                    fixture,
                    [
                        "claude",
                        report,
                        "--offline",
                        "--mode",
                        "calculate",
                        "--timezone",
                        "UTC",
                    ],
                    env={"COLUMNS": "200"},
                )
                assert_snapshot(self, f"compaction_copies_{case}_{report}_table", table)

    def test_message_iterations_overflowing_without_a_total_are_refused_in_every_report(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            "\n".join([COUNTED_BESIDE_OVERFLOW, ITERATIONS_OVERFLOW_WITHOUT_TOTAL]),
        )

        def refused(report, stderr):
            self.assertIn(
                "skipped 1 record in 1 input (invalid data)",
                stderr,
                f"{report}: {stderr}",
            )
            self.assertIn(
                "Claude token counts exceed the u64 range",
                stderr,
                f"{report}: {stderr}",
            )

        for report in SUMMARY_REPORTS:
            parsed, stderr = calculated_report(fixture, report)
            refused(report, stderr)
            totals = parsed["totals"]
            self.assertEqual(totals["inputTokens"], 10, f"{report}: {parsed}")
            self.assertEqual(totals["outputTokens"], 2, f"{report}: {parsed}")
            self.assertEqual(totals["cacheCreationTokens"], 40, f"{report}: {parsed}")
            self.assertEqual(totals["totalTokens"], 52, f"{report}: {parsed}")
        parsed, stderr = calculated_report(fixture, "blocks")
        refused("blocks", stderr)
        blocks = parsed["blocks"]
        self.assertEqual(len(blocks), 1, parsed)
        block = blocks[0]
        self.assertEqual(block["entries"], 1, block)
        self.assertEqual(block["tokenCounts"]["inputTokens"], 10, block)
        self.assertEqual(block["tokenCounts"]["outputTokens"], 2, block)
        self.assertEqual(block["tokenCounts"]["cacheCreationInputTokens"], 40, block)

    def test_message_iterations_overflowing_below_a_total_keep_the_total_and_its_one_hour_share(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            ITERATIONS_OVERFLOW_BELOW_TOTAL,
        )
        costs = []
        pointers = ["/daily/0", "/weekly/0", "/monthly/0", "/sessions/0"]
        for report, pointer in zip(SUMMARY_REPORTS, pointers):
            parsed, stderr = calculated_report(fixture, report)
            self.assertNotIn("skipped", stderr, f"{report}: {stderr}")
            row = json_pointer(parsed, pointer)
            breakdown = row["modelBreakdowns"][0]
            self.assertEqual(row["cacheCreationTokens"], 100, f"{report}: {row}")
            self.assertEqual(
                breakdown["cacheCreationTokens"], 100, f"{report}: {row}"
            )
            self.assertEqual(
                breakdown["cacheCreation1hTokens"], 30, f"{report}: {row}"
            )
            costs.append(row["totalCost"])
        parsed, stderr = calculated_report(fixture, "blocks")
        self.assertNotIn("skipped", stderr, f"blocks: {stderr}")
        block = json_pointer(parsed, "/blocks/0")
        self.assertEqual(
            block["tokenCounts"]["cacheCreationInputTokens"], 100, block
        )
        costs.append(block["costUSD"])
        self.assertTrue(
            all(abs(a - b) < 1e-9 for a, b in zip(costs, costs[1:])),
            f"report costs differ: {costs}",
        )

    def test_message_iteration_overflows_render_every_report_table(self):
        cases = [
            (
                "refused_without_total",
                "\n".join([COUNTED_BESIDE_OVERFLOW, ITERATIONS_OVERFLOW_WITHOUT_TOTAL]),
            ),
            ("kept_below_total", ITERATIONS_OVERFLOW_BELOW_TOTAL),
        ]
        for case, contents in cases:
            fixture = self.fixture()
            fixture.write_file("projects/project-a/session-a.jsonl", contents)
            for report in ["daily", "weekly", "monthly", "session", "blocks"]:
                table = run_stdout(
                    fixture,
                    [
                        "claude",
                        report,
                        "--offline",
                        "--mode",
                        "calculate",
                        "--timezone",
                        "UTC",
                    ],
                    env={"COLUMNS": "200"},
                )
                assert_snapshot(
                    self,
                    f"message_iteration_overflow_{case}_{report}_table",
                    table,
                )

    def test_block_table_and_active_detail_follow_the_report_timezone(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/p/session-a.jsonl",
            usage_line(
                "2026-01-02T23:00:00Z",
                "session-a",
                "message-a",
                "request-a",
                1.0,
            ),
        )
        for flags, expected in [
            ([], "1/3/2026, 8:00:00 AM"),
            (["--active"], "2026-01-03 08:00:00"),
        ]:
            output = run_stdout(
                fixture,
                ["claude", "blocks", "--offline", "--timezone", "Asia/Tokyo", *flags],
                env={"COLUMNS": "200", "CCUSAGE_TEST_NOW": "2026-01-03T00:00:00Z"},
            )
            self.assertIn(expected, output, output)

    def test_colored_blocks_right_align_assumptions_like_plain_blocks(self):
        fixture = self.fixture()
        fixture.write_file(
            "projects/p/session-a.jsonl",
            "\n".join(
                [
                    usage_line(
                        "2026-01-02T23:00:00Z",
                        "session-a",
                        "message-a",
                        "request-a",
                        1.0,
                    ),
                    usage_line(
                        "2026-01-02T23:30:00Z",
                        "session-a",
                        "message-b",
                        "request-b",
                        1.0,
                    ),
                ]
            ),
        )

        def assumptions(flag):
            output = run_stdout(
                fixture,
                [
                    "claude",
                    "blocks",
                    "--offline",
                    "--timezone",
                    "UTC",
                    "--token-limit",
                    "100",
                    flag,
                ],
                env={"COLUMNS": "200", "CCUSAGE_TEST_NOW": "2026-01-03T00:00:00Z"},
                remove_env=("NO_COLOR",),
            )
            return [
                line.split("│")[1]
                for line in output.splitlines()
                if "(assuming " in line
            ]

        plain = assumptions("--no-color")
        colored = assumptions("--color")
        self.assertEqual(len(plain), 2)
        self.assertTrue(plain[0].startswith("  "), plain)
        self.assertTrue(all("\x1b[90m" in cell for cell in colored), colored)
        self.assertEqual(
            [cell.replace("\x1b[90m", "").replace("\x1b[0m", "") for cell in colored],
            plain,
        )

    def test_blocks_reject_unrepresentable_session_lengths(self):
        fixture = self.fixture()
        write_two_model_session(fixture)
        for value in ["NaN", "inf", "1e300"]:
            output = run_command(
                fixture,
                [
                    "claude",
                    "blocks",
                    "--offline",
                    "--json",
                    "--session-length",
                    value,
                ],
                check=False,
            )
            self.assertNotEqual(output.returncode, 0, f"accepted {value}")
            self.assertIn(
                "Session length",
                output.stderr.decode("utf-8", errors="replace"),
            )

    def test_config_warnings_follow_log_level(self):
        fixture = self.fixture()
        write_two_model_session(fixture)
        fixture.write_file(
            "ccusage.json",
            r'''{"defaults":{"json":true,"jsoon":true}}''',
        )
        for level, expected in [("0", False), ("1", True)]:
            output = run_output(
                fixture,
                ["claude", "daily", "--offline"],
                env={"LOG_LEVEL": level},
            )
            stderr = output.stderr.decode("utf-8", errors="replace")
            self.assertEqual("defaults.jsoon" in stderr, expected, stderr)
            json.loads(output.stdout.decode("utf-8"))

    def test_configured_project_filters_focused_and_unified_claude_reports(self):
        fixture = project_filter_fixture(self)
        for report_name in ["daily", "weekly", "monthly", "session"]:
            for config in project_filter_configs(report_name):
                for command in [[report_name], ["claude", report_name]]:
                    parsed = report_with_project_config(self, fixture, command, config)
                    self.assertEqual(
                        parsed["totals"]["totalCost"],
                        1.25,
                        f"{command}: {config}",
                    )

    def test_configured_project_filters_claude_blocks(self):
        fixture = project_filter_fixture(self)
        for config in project_filter_configs("blocks"):
            for command in [["blocks"], ["claude", "blocks"]]:
                report = report_with_project_config(self, fixture, command, config)
                costs = [block["costUSD"] for block in report["blocks"]]
                self.assertEqual(costs, [1.25], f"{command}: {config}")

    def test_legacy_blocks_use_claude_config_for_project_and_token_limit(self):
        fixture = self.fixture()
        for project, cost in [("a", 1.25), ("b", 2.5)]:
            fixture.write_file(
                f"projects/{project}/session.jsonl",
                "\n".join(
                    [
                        usage_line(
                            "2026-09-15T12:00:00Z",
                            project,
                            project,
                            "first",
                            cost,
                        ),
                        usage_line(
                            "2026-09-15T12:30:00Z",
                            project,
                            project,
                            "second",
                            0.0,
                        ),
                    ]
                ),
            )
        config = json.loads(
            r'''{"claude":{"commands":{"blocks":{"project":"a","tokenLimit":1000}}}}'''
        )
        report = report_with_project_config(self, fixture, ["blocks"], config)
        blocks = report["blocks"]
        self.assertEqual(len(blocks), 1)
        self.assertEqual(blocks[0]["costUSD"], 1.25)
        self.assertEqual(blocks[0]["tokenLimitStatus"]["limit"], 1000)

    def test_explicit_claude_session_id_ignores_configured_project(self):
        fixture = project_filter_fixture(self)
        fixture.write_file(
            "projects/project-b/target.jsonl",
            usage_line(
                "2026-09-15T12:00:00Z",
                "target",
                "target",
                "target",
                4.0,
            ),
        )
        config = {"claude": {"defaults": {"project": "project-a"}}}
        for command in [
            ["session", "--id=target"],
            ["claude", "session", "-i", "target"],
            ["session", "--project=project-a", "--id=target"],
            ["claude", "session", "--id", "target", "-p", "project-a"],
        ]:
            report = report_with_project_config(self, fixture, command, config)
            self.assertEqual(report["totalCost"], 4.0, command)

    def test_legacy_session_id_uses_claude_report_config(self):
        fixture = project_filter_fixture(self)
        config = {"claude": {"commands": {"session": {"since": "20260916"}}}}
        report = report_with_project_config(
            self, fixture, ["session", "-i", "session"], config
        )
        self.assertIsNone(report, report)

    def test_unified_project_filter_preserves_other_agents_and_explains_its_scope(self):
        fixture = project_filter_fixture(self)
        fixture.write_file(
            "grok/sessions/other-project/grok-session/updates.jsonl",
            r'''{"timestamp":1789473600,"params":{"sessionId":"grok-session","update":{"sessionUpdate":"turn_completed","usage":{"inputTokens":20,"outputTokens":10,"modelUsage":{"grok-4.5-build":{"inputTokens":20,"outputTokens":10}}}},"_meta":{"eventId":"grok-event"}}}''',
        )
        path = fixture.write_file(
            "config.json",
            r'''{"defaults":{"project":"project-a"}}''',
        )
        note = "The project filter applies only to Claude Code usage."
        for report_name in ["daily", "weekly", "monthly", "session"]:
            output = run_stdout(
                fixture,
                [
                    report_name,
                    "--offline",
                    "--json",
                    "--config",
                    str(path),
                ],
                env={"GROK_HOME": str(fixture.path("grok"))},
            )
            report = json.loads(output)
            self.assertEqual(report["totals"]["totalTokens"], 42, f"{report_name}: {report}")
            self.assertEqual(report["notes"], [note], f"{report_name}: {report}")
        args = [
            "weekly",
            "--sections",
            "monthly,session",
            "--offline",
            "--config",
            str(path),
        ]
        table = run_ccusage_output(fixture, args)
        stderr = table.stderr.decode("utf-8", errors="replace")
        self.assertEqual(stderr.count(note), 1, stderr)
        report = json.loads(run_ccusage(fixture, [*args, "--json"]))
        self.assertEqual(report["notes"], [note])

    def test_project_flag_overrides_configured_project_in_usage_reports(self):
        fixture = project_filter_fixture(self)
        config = {"claude": {"defaults": {"project": "project-a"}}}
        for command in [
            ["claude", "daily", "--project", "project-b"],
            ["claude", "weekly", "-p", "project-b"],
            ["claude", "monthly", "--project=project-b"],
            ["claude", "session", "--project", "project-b"],
            ["session", "--project", "project-b"],
        ]:
            report = report_with_project_config(self, fixture, command, config)
            self.assertEqual(
                report["totals"]["totalCost"],
                2.5,
                f"{command}: {report}",
            )

    def test_project_flag_overrides_configured_project_in_blocks(self):
        fixture = project_filter_fixture(self)
        config = {"claude": {"commands": {"blocks": {"project": "project-a"}}}}
        for command in [
            ["claude", "blocks", "--project=project-b"],
            ["blocks", "-p", "project-b"],
        ]:
            report = report_with_project_config(self, fixture, command, config)
            blocks = report["blocks"]
            self.assertEqual(len(blocks), 1, f"{command}: {report}")
            self.assertEqual(blocks[0]["costUSD"], 2.5, f"{command}: {report}")

    def test_user_config_beside_the_logs_in_xdg_config_home_is_loaded(self):
        fixture = self.fixture()
        fixture.write_file(
            "xdg-config/claude/projects/project-a/session-a.jsonl",
            usage_line(
                "2026-09-15T12:00:00.000Z",
                "session-a",
                "message-a",
                "request-a",
                1.0,
            ),
        )
        fixture.write_file("xdg-config/claude/ccusage.json", JSON_USER_CONFIG)
        report = run_with_user_config(fixture, None)
        self.assertEqual(report["totals"]["totalCost"], 1.0)

    def test_user_config_in_a_tilde_claude_config_dir_entry_is_loaded(self):
        fixture = self.fixture()
        fixture.write_file(
            "home/claude-a/projects/project-a/session-a.jsonl",
            usage_line(
                "2026-09-15T12:00:00.000Z",
                "session-a",
                "message-a",
                "request-a",
                1.0,
            ),
        )
        fixture.write_file("home/claude-b/ccusage.json", JSON_USER_CONFIG)
        report = run_with_user_config(fixture, "~/claude-a,~/claude-b")
        self.assertEqual(report["totals"]["totalCost"], 1.0)


if __name__ == "__main__":
    unittest.main()