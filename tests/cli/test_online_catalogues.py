"""Drive the release transport against isolated, deterministic HTTP responses."""

import json
import sys
import unittest

from test_reporting_contracts import ReportingFixture, claude_record, run_command, stderr_text

LITE = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json"
MODELS = "https://models.dev/api.json"
TRANSPORT = r'''
import json
import os
import sys
from pathlib import Path

root = Path(__file__).parent
args = sys.argv[1:]
with (root / "requests").open("a") as requests:
    print(json.dumps(args), file=requests)
kind = "models" if args[-1] == "https://models.dev/api.json" else "lite"
if os.environ.get("HTTPS_PROXY") == "http://proxy.invalid":
    if "--suppress-connect-headers" not in args:
        sys.stdout.buffer.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
    if "CURL_CA_BUNDLE" in os.environ or "SSL_CERT_DIR" in os.environ:
        sys.exit(60)
sys.stdout.buffer.write((root / kind).read_bytes())
'''


class OnlineCatalogueTests(unittest.TestCase):
    def setUp(self):
        self.fixture = ReportingFixture()
        self.addCleanup(self.fixture.cleanup)
        self.bin = self.fixture.directory("bin")
        curl = self.bin / "curl"
        curl.write_text(f"#!{sys.executable}\n{TRANSPORT}", encoding="utf-8")
        curl.chmod(0o700)
        self.respond("lite", {"direct-test": {"input_cost_per_token": 1e-6, "output_cost_per_token": 4e-6}})
        self.respond("models", {"extra-test": {"cost": {"input": 5, "output": 10}}})

    def respond(self, name, body, status=200):
        message = f'HTTP/1.1 {status} Response\r\nETag: "{name}-1"\r\n\r\n'
        if body is not None:
            message += json.dumps(body)
        (self.bin / name).write_bytes(message.encode())

    def requests(self):
        path = self.bin / "requests"
        if not path.exists():
            return []
        return [json.loads(line) for line in path.read_text().splitlines()]

    def report(self, models, *flags, table=False, extra=None):
        self.fixture.write_records("claude/projects/example/session-a.jsonl", [
            claude_record("2026-01-02T10:00:00Z", model=model, message=f"event-{i}",
                          input_tokens=1000, output_tokens=100, cache_creation=0, cache_read=0)
            for i, model in enumerate(models)
        ])
        args = ["claude", "daily", "--mode", "calculate", *flags]
        if not table:
            args.append("--json")
        env = {"HTTPS_PROXY": "http://127.0.0.1:1", "LOG_LEVEL": "4", **(extra or {})}
        result = run_command(self.fixture, args, path=str(self.bin), env=env)
        self.assertEqual(result.returncode, 0, stderr_text(result))
        if table:
            return stderr_text(result)
        return json.loads(result.stdout)["totals"].get("totalCost")

    def test_offline_and_no_cost_never_launch_the_transport(self):
        self.assertEqual(self.report(["direct-test"], "--offline"), 0)
        self.assertIsNone(self.report(["extra-test"], "--no-cost"))
        self.assertEqual(self.requests(), [])

    def test_primary_hit_avoids_fallback_and_revalidates_cache(self):
        self.assertAlmostEqual(self.report(["direct-test"]), 0.0014)
        self.respond("lite", None, status=304)
        self.assertAlmostEqual(self.report(["direct-test"]), 0.0014)
        first, again = self.requests()
        self.assertEqual([first[-1], again[-1]], [LITE, LITE])
        self.assertEqual(first[0], "--disable")
        self.assertIn("=https", first)
        self.assertNotIn("--header", first)
        self.assertIn('If-None-Match: "lite-1"', again)

    def test_secondary_loaded_once_and_does_not_replace_primary_prices(self):
        self.respond("models", {
            "extra-test": {"cost": {"input": 5, "output": 10}},
            "direct-test": {"cost": {"input": 100, "output": 100}},
        })
        amount = self.report(["extra-test", "direct-test", "extra-test"])
        self.assertAlmostEqual(amount, 0.0134)
        self.assertEqual([r[-1] for r in self.requests()], [LITE, MODELS])
        self.respond("models", None, status=304)
        self.assertAlmostEqual(self.report(["extra-test"]), 0.006)
        self.assertIn('If-None-Match: "models-1"', self.requests()[-1])

    def test_primary_download_can_use_vendor_qualified_native_price(self):
        self.respond("lite", {
            "openai/vendor-test": {
                "litellm_provider": "openai",
                "input_cost_per_token": 9e-6,
                "output_cost_per_token": 3e-6,
            }
        })
        self.assertAlmostEqual(self.report(["vendor-test"]), 0.0093)
        self.assertEqual([r[-1] for r in self.requests()], [LITE])

    def test_successful_refresh_replaces_each_pinned_layer(self):
        self.assertEqual(self.report(["gpt-4o"]), 0)
        self.assertEqual([r[-1] for r in self.requests()], [LITE, MODELS])

    def test_successful_refresh_retains_builtin_quotes_before_secondary_lookup(self):
        self.assertAlmostEqual(self.report(["gpt-5.3-codex"]), 0.00315)
        self.assertEqual([r[-1] for r in self.requests()], [LITE])

    def test_curated_prices_override_conflicting_live_list_prices(self):
        self.respond("lite", {
            "gemini-2.0-flash": {
                "input_cost_per_token": 0.5, "output_cost_per_token": 0.75,
                "litellm_provider": "gemini",
            }
        })
        self.assertAlmostEqual(self.report(["gemini-2.0-flash"]), 0.00014)
        self.assertEqual([r[-1] for r in self.requests()], [LITE])

    def test_failed_secondary_retains_only_the_pinned_secondary_layer(self):
        self.respond("models", {}, status=503)
        self.assertAlmostEqual(self.report(["gpt-4o"]), 0.0035)
        self.assertEqual([r[-1] for r in self.requests()], [LITE, MODELS])

    def test_failures_preserve_embedded_rates_and_explain_missing_cost(self):
        self.respond("lite", None, status=503)
        self.respond("models", {})
        self.assertAlmostEqual(self.report(["gpt-5.3-codex"]), 0.00315)
        self.assertEqual([r[-1] for r in self.requests()], [LITE])
        stderr = self.report(["unknown-test"], table=True)
        self.assertIn("Failed to fetch LiteLLM pricing (HTTP 503)", stderr)
        self.assertIn("Failed to parse models.dev pricing", stderr)
        self.assertIn("LiteLLM: HTTP 503; models.dev: response listed no usable pricing", stderr)
        self.assertIn("using embedded pricing. Check your network or TLS proxy settings.", stderr)

    def test_invalid_response_never_receives_cache_validators(self):
        self.respond("lite", {"fake": "broken"})
        self.assertAlmostEqual(self.report(["extra-test"]), 0.006)
        self.assertAlmostEqual(self.report(["extra-test"]), 0.006)
        self.assertNotIn("--header", self.requests()[2])

    def test_proxy_tunnel_headers_do_not_replace_the_catalogue_or_etag(self):
        proxy = {"HTTPS_PROXY": "http://proxy.invalid"}
        self.assertAlmostEqual(self.report(["direct-test"], extra=proxy), 0.0014)
        self.respond("lite", None, status=304)
        self.assertAlmostEqual(self.report(["direct-test"], extra=proxy), 0.0014)
        self.assertIn('If-None-Match: "lite-1"', self.requests()[-1])

    def test_online_prices_do_not_inherit_curl_certificate_overrides(self):
        env = {"HTTPS_PROXY": "http://proxy.invalid", "SSL_CERT_DIR": "/missing", "CURL_CA_BUNDLE": "/missing"}
        self.assertAlmostEqual(self.report(["direct-test"], extra=env), 0.0014)

    def test_live_catalogue_keeps_new_anthropic_base_rates(self):
        self.respond("lite", {
            "claude-sonnet-4-5": {
                "input_cost_per_token": 4e-6, "output_cost_per_token": 20e-6,
                "litellm_provider": "anthropic",
            }
        })
        self.assertAlmostEqual(self.report(["claude-sonnet-4-5"]), 0.006)

    def test_invalid_ca_prevents_process_launch(self):
        stderr = self.report(["unknown-test"], table=True, extra={"SSL_CERT_FILE": ""})
        self.assertIn("SSL_CERT_FILE is empty", stderr)
        self.assertEqual(self.requests(), [])
