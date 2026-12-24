"""Offline synthetic regressions for partial pricing overrides."""

import json
import math
import unittest

from test_reporting_contracts import ReportingFixture, run_command, stderr_text


def usage(input_tokens=0, output_tokens=0, cache_read=0, cache_write_5m=0, cache_write_1h=0):
    result = {
        "input_tokens": input_tokens,
        "output_tokens": output_tokens,
        "cache_read_input_tokens": cache_read,
        "cache_creation_input_tokens": cache_write_5m + cache_write_1h,
    }
    if cache_write_5m or cache_write_1h:
        result["cache_creation"] = {
            "ephemeral_5m_input_tokens": cache_write_5m,
            "ephemeral_1h_input_tokens": cache_write_1h,
        }
    return result


class PartialPriceOverridesTest(unittest.TestCase):
    maxDiff = None

    def assert_money(self, actual, expected, message=None):
        if isinstance(actual, (int, float)) and math.isclose(float(actual), expected, rel_tol=1e-12, abs_tol=1e-12):
            return
        detail = f"expected {expected!r}, got {actual!r}"
        self.fail(f"{message}: {detail}" if message else detail)

    def daily_cost(self, model, usage_record, overrides=None):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        fixture.write_records("claude/projects/project/session.jsonl", [json.dumps({
            "timestamp": "2026-11-17T10:00:00Z",
            "sessionId": "session-1",
            "requestId": "request-1",
            "message": {"id": "message-1", "model": model, "usage": usage_record},
        })])
        args = ["claude", "daily", "--mode", "calculate", "--timezone", "UTC", "--offline", "--json"]
        if overrides is not None:
            config = fixture.path("config.json")
            config.write_text(json.dumps({"defaults": {"pricingOverrides": {model: overrides}}}), encoding="utf-8")
            args.extend(["--config", str(config)])
        result = run_command(fixture, args, env={"CCUSAGE_TEST_NOW": "2027-02-01T12:00:00Z"})
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(result.stdout)
        self.assertEqual(len(report["daily"]), 1, report)
        breakdowns = report["daily"][0]["modelBreakdowns"]
        self.assertEqual(len(breakdowns), 1, report)
        self.assertEqual(breakdowns[0]["modelName"], model)
        return report["totals"]["totalCost"], breakdowns[0]["cost"]

    def assert_case_costs(self, model, override, cases):
        for label, usage_record, expected in cases:
            with self.subTest(model=model, case=label, expected=expected):
                total, breakdown = self.daily_cost(model, usage_record, override)
                self.assert_money(total, expected, f"{model} {label} total")
                self.assert_money(breakdown, expected, f"{model} {label} breakdown")

    def test_input_override_recomputes_gpt_codex_fallback_write_and_hour_rates(self):
        override = {"inputCostPerToken": 5e-6}
        cases = [
            ("five-minute write", usage(cache_write_5m=1_000_000), 5.0),
            ("one-hour write", usage(cache_write_1h=1_000_000), 5.0),
        ]
        self.assert_case_costs("gpt-5.3-codex", override, cases)

    def test_input_override_retains_explicit_gpt_codex_rates(self):
        override = {"inputCostPerToken": 5e-6}
        cases = [
            ("output", usage(output_tokens=1_000_000), 14.0),
            ("cache read", usage(cache_read=1_000_000), 0.175),
        ]
        self.assert_case_costs("gpt-5.3-codex", override, cases)

    def test_input_override_recomputes_all_missing_cache_rates_without_catalogue_cache_prices(self):
        override = {"inputCostPerToken": 5e-6}
        cases = [
            ("cache read", usage(cache_read=1_000_000), 0.5),
            ("five-minute write", usage(cache_write_5m=1_000_000), 5.0),
            ("one-hour write", usage(cache_write_1h=1_000_000), 5.0),
        ]
        self.assert_case_costs("gpt-5-pro", override, cases)

    def test_input_override_retains_explicit_catalogue_read_write_and_hour_rates(self):
        override = {"inputCostPerToken": 5e-6}
        cases = [
            ("output", usage(output_tokens=1_000_000), 15.0),
            ("cache read", usage(cache_read=1_000_000), 0.3),
            ("five-minute write", usage(cache_write_5m=1_000_000), 3.75),
            ("one-hour write", usage(cache_write_1h=1_000_000), 6.0),
        ]
        self.assert_case_costs("claude-sonnet-4-5-20250929", override, cases)

    def test_published_one_hour_rate_bills_whole_request_tier_above_threshold(self):
        cases = [
            ("at threshold", usage(cache_write_1h=200_000), 1.2),
            ("above threshold", usage(cache_write_1h=200_001), 2.400012),
        ]
        self.assert_case_costs("claude-sonnet-4-5-20250929", None, cases)

    def test_one_hour_override_replaces_rate_and_clears_published_tier_at_and_above_threshold(self):
        override = {"cacheCreationInputTokenCostAbove1hr": 7e-6}
        cases = [
            ("at threshold", usage(cache_write_1h=200_000), 1.4),
            ("above threshold", usage(cache_write_1h=200_001), 1.400007),
        ]
        self.assert_case_costs("claude-sonnet-4-5-20250929", override, cases)


if __name__ == "__main__":
    unittest.main()
