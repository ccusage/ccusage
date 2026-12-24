"""Validate Claude record fields, duplicate members and quiet null contracts."""

import json
import unittest

from test_reporting_contracts import ReportingFixture, run_command, stderr_text

USAGE_DAILY = ["claude", "daily", "--offline", "--json"]
INVALID_DATA = "WARN  claude: skipped 1 record in 1 input (invalid data)\n"
TOTAL_TOKENS = 5500


def compact(value):
    return json.dumps(value, separators=(",", ":"))


def record():
    return {
        "type": "assistant",
        "timestamp": "2026-01-02T10:00:00.000Z",
        "sessionId": "session-a",
        "requestId": "request-a",
        "version": "2.0.14",
        "message": {
            "role": "assistant",
            "id": "message-a",
            "model": "claude-sonnet-4-20250514",
            "usage": {
                "input_tokens": 1000,
                "output_tokens": 200,
                "cache_creation_input_tokens": 300,
                "cache_read_input_tokens": 4000,
            },
        },
        "costUSD": 1.25,
    }


def append_member(line, anchor, member):
    if anchor not in line:
        raise ValueError(f"missing anchor {anchor!r}")
    return line.replace(anchor, anchor + member, 1)


class ClaudeRecordValidationTests(unittest.TestCase):
    def fixture(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        return fixture

    def load(self, *lines, log_level="3"):
        fixture = self.fixture()
        fixture.write_records("claude/projects/project/session-a.jsonl", lines)
        result = run_command(fixture, USAGE_DAILY, env={"LOG_LEVEL": log_level})
        self.assertEqual(result.returncode, 0, stderr_text(result))
        return json.loads(result.stdout), stderr_text(result)

    def assert_rejected_quietly(self, line):
        report, stderr = self.load(line)
        self.assertEqual(report["totals"]["totalTokens"], 0)
        self.assertEqual(stderr, "")

    def assert_rejected_as_invalid_data(self, line):
        report, stderr = self.load(line)
        self.assertEqual(report["totals"]["totalTokens"], 0)
        self.assertEqual(stderr, INVALID_DATA)

    def assert_accepted(self, line, total=TOTAL_TOKENS):
        report, stderr = self.load(line)
        self.assertEqual(report["totals"]["totalTokens"], total)
        self.assertEqual(stderr, "")

    def test_advisors_validate_their_own_usage_without_losing_siblings(self):
        advisor = {
            "type": "advisor_message",
            "model": "claude-sonnet-4-6",
            "input_tokens": 3,
            "output_tokens": 4,
        }
        for change, warning in (
            ({"speed": None}, ""),
            ({"cache_read_input_tokens": None}, ""),
            ({"cache_creation_input_tokens": None}, ""),
            ({"model": ""}, ""),
            ({"speed": "unknown"}, INVALID_DATA),
            ({"cache_creation": "bad"}, INVALID_DATA),
            ({"input_tokens": "3"}, INVALID_DATA),
            ({"cache_read_input_tokens": 2**64 - 1}, INVALID_DATA),
        ):
            with self.subTest(change=change):
                row = record()
                row["message"]["usage"]["iterations"] = [
                    {**advisor, **change},
                    {**advisor, "speed": "fast"},
                ]
                report, stderr = self.load(compact(row))
                self.assertEqual(report["totals"]["totalTokens"], TOTAL_TOKENS + 7)
                models = report["daily"][0]["modelBreakdowns"]
                self.assertEqual(models[-1]["modelName"], "claude-sonnet-4-6-fast")
                self.assertEqual(stderr, warning)

    def test_ambiguous_messages_cannot_suppress_valid_advisors(self):
        for fields in (
            r'"type":"message","input_tokens":4,"input\u005ftokens":0',
            r'"type":"message","model":"x","model":"y","output_tokens":3',
            r'"type":"other","type":"message","input_tokens":3',
            r'"type":"message","type":"other","input_tokens":3',
            r'"type":"message","cache_creation":null,"cache_creation":{"ephemeral_1h_input_tokens":3}',
        ):
            with self.subTest(fields=fields):
                row = record()
                row["message"]["usage"] = {
                    "input_tokens": 0,
                    "output_tokens": 0,
                    "iterations": [
                        "ambiguous",
                        {"type": "advisor_message", "model": "claude-sonnet-4-6", "input_tokens": 8, "output_tokens": 9},
                    ],
                }
                self.assert_accepted(compact(row).replace('"ambiguous"', "{" + fields + "}"), 17)

    def test_repeated_advisor_identity_rejects_only_that_advisor(self):
        for fields in (
            r'"type":"other","type":"advisor_message","model":"x"',
            r'"type":"advisor_message","type":"other","model":"x"',
            r'"type":"advisor_message","model":null,"mod\u0065l":"y"',
            r'"type":"advisor_message","model":"x","model":null',
        ):
            with self.subTest(fields=fields):
                row = record()
                row["message"]["usage"]["iterations"] = [
                    "ambiguous",
                    {"type": "advisor_message", "model": "claude-sonnet-4-6", "input_tokens": 3, "output_tokens": 4},
                ]
                bad = "{" + fields + ',"input_tokens":8,"output_tokens":9}'
                report, stderr = self.load(compact(row).replace('"ambiguous"', bad))
                self.assertEqual(report["totals"]["totalTokens"], TOTAL_TOKENS + 7)
                self.assertEqual(stderr, INVALID_DATA)

    def test_message_splits_ignore_unrelated_invalid_fields(self):
        row = record()
        row["message"]["usage"] = {
            "input_tokens": 1,
            "output_tokens": 2,
            "iterations": [
                {
                    "type": "message",
                    "output_tokens": "bad",
                    "cache_creation": {"ephemeral_1h_input_tokens": 5},
                }
            ],
        }
        self.assert_accepted(compact(row), total=8)

    def test_compacted_copy_still_detects_usage_beside_an_invalid_split(self):
        row = record()
        row["message"]["usage"] = {
            "input_tokens": 0,
            "output_tokens": 0,
            "cache_creation_input_tokens": 0,
            "iterations": [
                {
                    "type": "message",
                    "input_tokens": 2,
                    "cache_creation": {"ephemeral_5m_input_tokens": "bad"},
                },
                {
                    "type": "advisor_message",
                    "model": "advisor",
                    "input_tokens": 6,
                    "output_tokens": 1,
                },
            ],
        }
        self.assert_rejected_quietly(compact(row))

    def test_counter_overflow_is_rejected_per_record_before_aggregation(self):
        row = record()
        usage = row["message"]["usage"]
        usage["input_tokens"] = 2**64 - 1 - (TOTAL_TOKENS - 1000)
        self.assert_accepted(compact(row), total=2**64 - 1)
        usage["input_tokens"] += 1
        self.assert_rejected_as_invalid_data(compact(row))

    def test_explicit_nulls_reject_quietly(self):
        changes = (
            ("usage speed", lambda row: row["message"]["usage"].update(speed=None)),
            (
                "usage cache_creation_input_tokens",
                lambda row: row["message"]["usage"].update(
                    cache_creation_input_tokens=None
                ),
            ),
            (
                "usage cache_read_input_tokens",
                lambda row: row["message"]["usage"].update(
                    cache_read_input_tokens=None
                ),
            ),
            ("version", lambda row: row.update(version=None)),
            ("sessionId", lambda row: row.update(sessionId=None)),
            ("requestId", lambda row: row.update(requestId=None)),
            ("isApiErrorMessage", lambda row: row.update(isApiErrorMessage=None)),
            ("costUSD", lambda row: row.update(costUSD=None)),
            ("message id", lambda row: row["message"].update(id=None)),
            ("message model", lambda row: row["message"].update(model=None)),
        )
        for name, change in changes:
            with self.subTest(member=name):
                row = record()
                change(row)
                self.assert_rejected_quietly(compact(row))

    def test_empty_identity_strings_reject_with_invalid_data_warning(self):
        changes = (
            ("sessionId", lambda row: row.update(sessionId="")),
            ("requestId", lambda row: row.update(requestId="")),
            ("message id", lambda row: row["message"].update(id="")),
            ("message model", lambda row: row["message"].update(model="")),
        )
        for name, change in changes:
            with self.subTest(field=name):
                row = record()
                change(row)
                self.assert_rejected_as_invalid_data(compact(row))

    def test_malformed_versions_reject_with_invalid_data_warning(self):
        for version in ("", "v2.0.14", "2.0", "2.x.0", "２.0.14"):
            with self.subTest(version=version):
                row = record()
                row["version"] = version
                self.assert_rejected_as_invalid_data(compact(row))

    def test_valid_versions_and_missing_version_are_accepted(self):
        for version in (None, "2.0.14", "2.1.321", "10.2.333-beta.1+build", "1.2.3extra"):
            with self.subTest(version=version):
                row = record()
                if version is None:
                    del row["version"]
                else:
                    row["version"] = version
                self.assert_accepted(compact(row))

    def test_optional_null_and_unrelated_members_keep_valid_usage(self):
        row = record()
        row.update(isSidechain=None, forkedFrom=None)
        row["message"]["usage"].update(cache_creation=None, iterations=None)
        self.assert_accepted(compact(row))

    def test_progress_uses_outer_session_and_inner_message_contract(self):
        inner = record()
        inner.update(sessionId="", version=None)
        outer = {"sessionId": "session-a", "version": "ignored", "data": {"message": inner}}
        self.assert_accepted(compact(outer))
        self.assert_rejected_as_invalid_data(compact({**outer, "sessionId": ""}))
        self.assert_rejected_quietly(compact({**outer, "sessionId": None}))
        self.assert_rejected_as_invalid_data(compact({"data": {"message": {**inner, "requestId": ""}}}))
        self.assert_rejected_as_invalid_data('{"data":{"message":' + compact(inner) + ',"message":' + compact(inner) + '}}')
        inner["message"]["usage"]["speed"] = None
        self.assert_rejected_quietly(compact(outer))

    def test_minimal_and_unknown_members_are_accepted(self):
        minimal = {
            "timestamp": "2026-01-02T10:00:00.000Z",
            "message": {
                "model": "claude-sonnet-4-20250514",
                "usage": {"input_tokens": 1000, "output_tokens": 200},
            },
        }
        self.assert_accepted(compact(minimal), total=1200)

        row = record()
        row["cwd"] = "/tmp/demo"
        row["extra"] = {"nested": None, "unknown": [1, 2]}
        row["message"].update(
            service_tier="standard",
            content=[{"type": "text", "text": "hi"}],
        )
        row["message"]["usage"].update(
            service_tier="standard",
            unknown_usage_key={"x": None},
            cache_creation={
                "ephemeral_5m_input_tokens": 100,
                "ephemeral_1h_input_tokens": 200,
                "unknown_split": 7,
            },
        )
        line = compact(row)
        line = append_member(line, '"costUSD":1.25', ',"unknown":1,"unknown":2')
        line = append_member(
            line, '"cache_read_input_tokens":4000', ',"unknown":1,"unknown":2'
        )
        self.assert_accepted(line)

    def test_escaped_known_and_unknown_keys_are_accepted_without_duplicates(self):
        line = compact(record())
        line = append_member(
            line, '"cache_read_input_tokens":4000', r',"spe\u0065d":"fast"'
        )
        line = append_member(line, '"costUSD":1.25', r',"unkn\u006fwn":1')
        self.assert_accepted(line)

    def test_duplicate_known_members_reject_with_invalid_data_warning(self):
        raw = compact(record())
        cases = (
            (
                "record sessionId",
                append_member(
                    raw, '"sessionId":"session-a"', ',"sessionId":"session-b"'
                ),
            ),
            (
                "message id",
                append_member(raw, '"id":"message-a"', ',"id":"message-b"'),
            ),
            (
                "usage cache_creation_input_tokens",
                append_member(
                    raw,
                    '"cache_creation_input_tokens":300',
                    ',"cache_creation_input_tokens":400',
                ),
            ),
            (
                "usage speed",
                append_member(
                    raw,
                    '"cache_read_input_tokens":4000',
                    ',"speed":"standard","speed":"fast"',
                ),
            ),
            (
                "cache_creation split",
                append_member(
                    raw,
                    '"cache_read_input_tokens":4000',
                    ',"cache_creation":{"ephemeral_5m_input_tokens":100,'
                    '"ephemeral_1h_input_tokens":200,"ephemeral_5m_input_tokens":300}',
                ),
            ),
            (
                "escaped record sessionId",
                append_member(
                    raw, '"sessionId":"session-a"', r',"session\u0049d":"session-b"'
                ),
            ),
            (
                "escaped message id",
                append_member(raw, '"id":"message-a"', r',"\u0069d":"message-b"'),
            ),
            (
                "escaped usage speed",
                append_member(
                    raw,
                    '"cache_read_input_tokens":4000',
                    r',"speed":"standard","spe\u0065d":"fast"',
                ),
            ),
        )
        for name, line in cases:
            with self.subTest(case=name):
                self.assert_rejected_as_invalid_data(line)
