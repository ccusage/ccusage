"""Compare partial and complete Pi replay records in the public reports."""

import json
import unittest

from test_reporting_contracts import ReportingFixture, run_command, stderr_text


def assistant(entry_id, output, total):
    return json.dumps({
        "type": "message", "id": entry_id, "parentId": None, "timestamp": "2026-01-02T10:00:00Z",
        "message": {"role": "assistant", "model": "gpt-5", "usage": {
            "input": 100, "output": output, "cacheRead": 0, "cacheWrite": 0,
            "totalTokens": total, "cost": {"total": 0.5},
        }},
    })


class PiPartialCopyContracts(unittest.TestCase):
    def report(self, mode, name, *extra):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        fixture.write_records("pi/sessions/project-a/agent_s.jsonl", [
            '{"type":"session","id":"s","timestamp":"2026-01-01T00:00:00Z"}',
            assistant("call", 0, 110),
            assistant("call", 10, 110),
            *extra,
        ])
        result = run_command(
            fixture, ["pi", name, "--json", "--mode", mode, "--offline", "--no-color", "--timezone", "UTC"],
            env={"PI_AGENT_DIR": str(fixture.path("pi/sessions"))},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        return json.loads(result.stdout)

    def test_partial_and_complete_copy_count_once(self):
        for mode in ("auto", "display"):
            with self.subTest(mode=mode):
                totals = self.report(mode, "daily")["totals"]
                self.assertEqual(totals["inputTokens"], 100)
                self.assertEqual(totals["outputTokens"], 0)
                self.assertEqual(totals["totalTokens"], 110)
                self.assertAlmostEqual(totals["totalCost"], 0.5)

    def test_replay_order_keeps_distinct_partial_total_amounts(self):
        for mode in ("auto", "display"):
            for name in ("daily", "session"):
                with self.subTest(mode=mode, report=name):
                    report = self.report(mode, name, assistant("extra", 10, 115))
                    totals = report["totals"]
                    self.assertEqual(totals["inputTokens"], 200)
                    self.assertEqual(totals["outputTokens"], 10)
                    self.assertEqual(totals["totalTokens"], 225)
                    self.assertAlmostEqual(totals["totalCost"], 1.0)

    def test_session_keeps_the_two_distinct_totals(self):
        for mode in ("auto", "display"):
            with self.subTest(mode=mode):
                report = self.report(mode, "session", assistant("extra", 10, 115))
                self.assertEqual(len(report["sessions"]), 1)
                self.assertEqual(report["sessions"][0]["totalTokens"], 225)
