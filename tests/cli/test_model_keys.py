'''Offline black-box tests for provider-qualified, labelled and fuzzy model keys.

Synthetic fixtures live only in temporary directories. Expected costs and
diagnostics follow the frozen catalogue embedded in the Rust oracle.
'''

import datetime
import json
import math
import os
import sqlite3
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

from test_price_contracts import (
    Fixture,
    opencode_tokens,
    pricing_config,
    run_json,
    seed_claude,
    seed_opencode,
    seed_pi,
)

ANTIGRAVITY_TIMESTAMP = int(
    datetime.datetime(2026, 11, 17, 10, 0, tzinfo=datetime.timezone.utc).timestamp()
)


def _varint(value):
    output = bytearray()
    while value >= 0x80:
        output.append((value & 0x7F) | 0x80)
        value >>= 7
    output.append(value)
    return bytes(output)


def _field_varint(number, value):
    return _varint(number << 3) + _varint(value)


def _field_bytes(number, value):
    return _varint((number << 3) | 2) + _varint(len(value)) + value


def _antigravity_metadata(model, input_tokens, output_tokens):
    usage = _field_varint(2, input_tokens) + _field_varint(3, output_tokens)
    timestamp = _field_varint(1, ANTIGRAVITY_TIMESTAMP) + _field_varint(2, 0)
    generation = _field_bytes(4, timestamp)
    chat_model = (
        _field_bytes(4, usage)
        + _field_bytes(9, generation)
        + _field_bytes(19, model.encode('utf-8'))
    )
    return _field_bytes(1, chat_model)


def seed_antigravity(fixture, model, input_tokens=1000, output_tokens=1000):
    path = fixture.path('antigravity/conversations/conversation.db')
    path.parent.mkdir(parents=True, exist_ok=True)
    database = sqlite3.connect(path)
    try:
        database.execute('CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB NOT NULL)')
        database.execute('CREATE TABLE steps (idx INTEGER PRIMARY KEY, metadata BLOB)')
        database.execute('CREATE TABLE trajectory_metadata_blob (data BLOB)')
        database.execute(
            'INSERT INTO gen_metadata (idx, data) VALUES (0, ?)',
            (_antigravity_metadata(model, input_tokens, output_tokens),),
        )
        database.commit()
    finally:
        database.close()
    return {'ANTIGRAVITY_DATA_DIR': str(fixture.path('antigravity'))}


class ModelKeysTest(unittest.TestCase):
    maxDiff = None

    def assert_money(self, actual, expected, message=None):
        if isinstance(actual, (int, float)) and math.isclose(float(actual), expected, rel_tol=1e-12, abs_tol=1e-12):
            return
        detail = f'expected {expected!r}, got {actual!r}'
        self.fail(f'{message}: {detail}' if message else detail)

    def breakdown_by_model(self, report):
        self.assertEqual(len(report['daily']), 1, report)
        return {item['modelName']: item for item in report['daily'][0]['modelBreakdowns']}

    def test_provider_qualified_aliases_match_logged_qualification(self):
        cases = [
            (
                'unqualified alias on bare model',
                'alias-source-model',
                'openai',
                {'alias-source-model': 'gpt-5.5'},
                '2026-11-17T10:00:00Z',
                0.035,
                ['gpt-5.5'],
                None,
            ),
            (
                'qualified alias key matches qualified logged id',
                'openai/alias-source-model',
                'openai',
                {'openai/alias-source-model': 'gpt-5.5'},
                '2026-11-17T10:00:00Z',
                0.035,
                ['gpt-5.5'],
                None,
            ),
            (
                'unqualified alias key does not strip provider qualification',
                'openai/alias-source-model',
                'openai',
                {'alias-source-model': 'gpt-5.5'},
                '2026-11-17T10:00:00Z',
                0.0,
                ['openai/alias-source-model'],
                ['openai/alias-source-model'],
            ),
            (
                'vendor-qualified logged model under openrouter',
                'anthropic/claude-sonnet-4.5',
                'openrouter',
                {'anthropic/claude-sonnet-4.5': 'gpt-5.5'},
                '2026-11-17T10:00:00Z',
                0.035,
                ['gpt-5.5'],
                None,
            ),
            (
                'provider-qualified alias target',
                'alias-source-model',
                'openrouter',
                {'alias-source-model': 'openai/gpt-5.5'},
                '2026-11-17T10:00:00Z',
                0.035,
                ['openai/gpt-5.5'],
                None,
            ),
            (
                'alias target follows the Vertex host schedule',
                'alias-source-model',
                'google-vertex',
                {'alias-source-model': 'google/gemini-4-argon'},
                '2026-12-02T00:00:00Z',
                0.024,
                ['google/gemini-4-argon'],
                None,
            ),
        ]
        for label, model, provider, aliases, timestamp, expected, names, unpriced in cases:
            with self.subTest(label=label), Fixture() as fixture:
                env = seed_opencode(fixture, [(model, provider, timestamp, opencode_tokens(1000, 1000))])
                env['CCUSAGE_MODEL_ALIASES'] = json.dumps(aliases)
                report, stderr = run_json(fixture, ['opencode', 'daily', '--mode', 'calculate', '--timezone', 'UTC'], env=env)
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), names)
                for name in names:
                    self.assert_money(breakdowns[name]['cost'], expected, name)
                if unpriced is None:
                    self.assertNotIn('unpricedModels', report['totals'])
                    self.assertNotIn('estimatedModels', report['totals'])
                    self.assertNotIn('missingPricing', breakdowns[names[0]])
                else:
                    self.assertEqual(report['totals']['unpricedModels'], unpriced)
                    self.assertTrue(breakdowns[names[0]]['missingPricing'])
                    self.assertNotIn('estimatedPricing', breakdowns[names[0]])

    def test_labelled_models_resolve_aliases_and_overrides(self):
        rate_01 = {'inputCostPerToken': 0.00001, 'outputCostPerToken': 0.00002}
        rate_03 = {'inputCostPerToken': 0.00003, 'outputCostPerToken': 0.00004}
        cases = [
            ('unqualified alias behind Pi label', 'private-sol', {'private-sol': 'gpt-5.5'}, None, 0.035, '[pi] private-sol'),
            ('label-keyed alias behind Pi label', 'private-sol', {'[pi] private-sol': 'gpt-5.5'}, None, 0.035, 'gpt-5.5'),
            ('labelled override folds case', 'GLM-Custom', None, {'[pi] glm-custom': rate_01}, 0.03, '[pi] GLM-Custom'),
            ('exact labelled override beats bare exact', 'GLM-Custom', None, {'[pi] GLM-Custom': rate_03, 'glm-custom': rate_01}, 0.07, '[pi] GLM-Custom'),
            ('exact bare override beats folded label', 'GLM-Custom', None, {'GLM-Custom': rate_01, '[pi] glm-custom': rate_03}, 0.03, '[pi] GLM-Custom'),
        ]
        for label, model, aliases, overrides, expected, display in cases:
            with self.subTest(label=label), Fixture() as fixture:
                env = seed_pi(fixture, [(model, '2026-11-17T10:00:00Z', {'input': 1000, 'output': 1000})])
                if aliases is not None:
                    env['CCUSAGE_MODEL_ALIASES'] = json.dumps(aliases)
                config = pricing_config(overrides) if overrides is not None else None
                report, stderr = run_json(
                    fixture,
                    ['pi', 'daily', '--mode', 'calculate', '--timezone', 'UTC'],
                    env=env,
                    config=config,
                )
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [display])
                self.assert_money(breakdowns[display]['cost'], expected)
                self.assertNotIn('unpricedModels', report['totals'])
                self.assertNotIn('estimatedModels', report['totals'])
                self.assertNotIn('missingPricing', breakdowns[display])
                self.assertNotIn('estimatedPricing', breakdowns[display])

    def test_fuzzy_suffix_and_thinking_variants_keep_listed_rates(self):
        cases = [
            ('claude-opus-4-8-20261101-v1:0', '2026-11-17T10:00:00Z', 0.03),
            ('gpt-5.5-2026-11-01', '2026-11-17T10:00:00Z', 0.035),
            ('o4-mini-high', '2026-11-17T10:00:00Z', 0.0055),
            ('gemini-3.5-flash-extra-low', '2026-11-17T10:00:00Z', 0.0105),
            ('grok-4.5-latest', '2026-11-17T10:00:00Z', 0.008),
            ('claude-sonnet-5-5-thinking', '2026-11-17T10:00:00Z', 0.012),
            ('zai/glm-5.3:thinking', '2026-11-17T10:00:00Z', 0.0058),
            ('qwen3.5-plus-thinking', '2026-11-17T10:00:00Z', 0.0028),
            ('deepseek-v4-flash-20260812', '2026-11-17T10:00:00Z', 0.0015),
            ('deepseek-v4-flash-20260812', '2026-11-17T03:00:00Z', 0.0015),
        ]
        for model, timestamp, expected in cases:
            with self.subTest(model=model, timestamp=timestamp), Fixture() as fixture:
                env = seed_pi(fixture, [(model, timestamp, {'input': 1000, 'output': 1000})])
                report, stderr = run_json(fixture, ['pi', 'daily', '--mode', 'calculate', '--timezone', 'UTC'], env=env)
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                display = f'[pi] {model}'
                self.assertEqual(list(breakdowns), [display])
                self.assert_money(breakdowns[display]['cost'], expected, model)
                self.assertNotIn('unpricedModels', report['totals'])
                self.assertNotIn('estimatedModels', report['totals'])

    def test_unlisted_model_extensions_stay_unpriced(self):
        models = (
            'gpt-5.4-codex',
            'claude-sonnet-5-5-fast',
            'deepseek-v4-flash-0812',
            'chat-gpt-5.4',
            'gemini-3.5-flash-extra',
            'claude-opus-4-70',
            'gpt-6',
        )
        for model in models:
            with self.subTest(model=model), Fixture() as fixture:
                env = seed_pi(fixture, [(model, '2026-11-17T10:00:00Z', {'input': 1000, 'output': 1000})])
                report, stderr = run_json(fixture, ['pi', 'daily', '--mode', 'calculate', '--timezone', 'UTC'], env=env)
                self.assertEqual(stderr, '')
                display = f'[pi] {model}'
                self.assert_money(report['totals']['totalCost'], 0.0)
                self.assertEqual(report['totals']['unpricedModels'], [display])
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [display])
                self.assertTrue(breakdowns[display]['missingPricing'])
                self.assertNotIn('estimatedPricing', breakdowns[display])
                self.assertNotIn('estimatedModels', report['totals'])

    def test_longest_fuzzy_match_wins_between_overrides(self):
        overrides = {
            'claude-opus-4-8': {'inputCostPerToken': 0.00005, 'outputCostPerToken': 0.00005},
            'claude-opus-4-8-20261101': {'inputCostPerToken': 0.00007, 'outputCostPerToken': 0.00007},
        }
        cases = [
            ('claude-opus-4-8-20261101-v1:0', 0.14),
            ('claude-opus-4-8-v1:0', 0.10),
        ]
        for model, expected in cases:
            with self.subTest(model=model), Fixture() as fixture:
                env = seed_pi(fixture, [(model, '2026-11-17T10:00:00Z', {'input': 1000, 'output': 1000})])
                report, stderr = run_json(
                    fixture,
                    ['pi', 'daily', '--mode', 'calculate', '--timezone', 'UTC'],
                    env=env,
                    config=pricing_config(overrides),
                )
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                display = f'[pi] {model}'
                self.assertEqual(list(breakdowns), [display])
                self.assert_money(breakdowns[display]['cost'], expected, model)
                self.assertNotIn('unpricedModels', report['totals'])
                self.assertNotIn('estimatedModels', report['totals'])

    def test_vertex_host_spellings_follow_google_schedule_across_cutoff(self):
        cases = [
            ('google-vertex', 'gemini-4-argon', '2026-11-30T23:59:59Z', 0.012),
            ('google-vertex', 'gemini-4-argon', '2026-12-01T00:00:00Z', 0.024),
            ('vertex-ai', 'gemini-4-argon', '2026-12-01T00:00:00Z', 0.024),
            ('vertex_ai', 'gemini-4-argon', '2026-12-01T00:00:00Z', 0.024),
            ('Vertex-AI', 'gemini-4-argon', '2026-12-01T00:00:00Z', 0.024),
            ('google-vertex', 'google/gemini-4-argon', '2026-12-01T00:00:00Z', 0.024),
            ('google-vertex', 'vertex_ai/gemini-4-argon', '2026-12-01T00:00:00Z', 0.024),
        ]
        for provider, model, timestamp, expected in cases:
            with self.subTest(provider=provider, model=model, timestamp=timestamp), Fixture() as fixture:
                env = seed_opencode(fixture, [(model, provider, timestamp, opencode_tokens(1000, 1000))])
                report, stderr = run_json(fixture, ['opencode', 'daily', '--mode', 'calculate', '--timezone', 'UTC'], env=env)
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [model])
                self.assert_money(breakdowns[model]['cost'], expected, provider)
                self.assertNotIn('unpricedModels', report['totals'])
                self.assertNotIn('estimatedModels', report['totals'])

    def test_provider_qualified_models_on_openrouter_and_direct_routes(self):
        cases = [
            ('openrouter', 'google/gemini-4-argon', '2026-12-01T00:00:00Z', 1000, 1000, 0.012),
            ('openrouter', 'anthropic/claude-sonnet-4.6', '2026-03-12T23:59:59Z', 300000, 1000, 0.915),
            ('anthropic', 'anthropic/claude-sonnet-4.6', '2026-03-12T23:59:59Z', 300000, 1000, 1.8225),
            ('openrouter', 'deepseek/deepseek-v4-flash', '2026-08-17T01:00:00Z', 1000, 1000, 0.0015),
            ('openrouter', 'deepseek/deepseek-v4-flash', '2026-08-17T04:00:00Z', 1000, 1000, 0.0015),
            ('deepseek', 'deepseek/deepseek-v4-flash', '2026-08-17T04:00:00Z', 1000, 1000, 0.00088),
        ]
        for provider, model, timestamp, input_tokens, output_tokens, expected in cases:
            with self.subTest(provider=provider, model=model, timestamp=timestamp), Fixture() as fixture:
                env = seed_opencode(
                    fixture,
                    [(model, provider, timestamp, opencode_tokens(input_tokens, output_tokens))],
                )
                report, stderr = run_json(fixture, ['opencode', 'daily', '--mode', 'calculate', '--timezone', 'UTC'], env=env)
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [model])
                self.assert_money(breakdowns[model]['cost'], expected, provider)
                self.assertNotIn('unpricedModels', report['totals'])
                self.assertNotIn('estimatedModels', report['totals'])

    def test_bedrock_host_listings_and_region_fallbacks_precede_vendor_rows(self):
        opencode_cases = [
            ('bedrock', 'deepseek.v3.2', 0.00247),
            ('bedrock', 'us-east-1/deepseek.v3.2', 0.00247),
            ('deepseek', 'deepseek.v3.2', 0.0007),
            ('deepseek', 'deepseek.v4.flash', 0.00075),
            ('bedrock', 'deepseek.v4.flash', 0.0015),
        ]
        for provider, model, expected in opencode_cases:
            with self.subTest(provider=provider, model=model), Fixture() as fixture:
                env = seed_opencode(
                    fixture,
                    [(model, provider, '2026-11-17T10:00:00Z', opencode_tokens(1000, 1000))],
                )
                report, stderr = run_json(fixture, ['opencode', 'daily', '--mode', 'calculate', '--timezone', 'UTC'], env=env)
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [model])
                self.assert_money(breakdowns[model]['cost'], expected, provider)
                self.assertNotIn('unpricedModels', report['totals'])
                self.assertNotIn('estimatedModels', report['totals'])
        claude_cases = [
            ('moonshotai.kimi-k2-thinking', 0.0031),
            ('bedrock/us-east-1/deepseek.v3.2', 0.00247),
        ]
        for model, expected in claude_cases:
            with self.subTest(adapter='claude', model=model), Fixture() as fixture:
                env = seed_claude(
                    fixture,
                    [(model, '2026-11-17T10:00:00Z', {'input_tokens': 1000, 'output_tokens': 1000})],
                )
                report, stderr = run_json(fixture, ['claude', 'daily', '--mode', 'calculate', '--timezone', 'UTC'], env=env)
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [model])
                self.assert_money(breakdowns[model]['cost'], expected, model)
                self.assertNotIn('unpricedModels', report['totals'])
                self.assertNotIn('estimatedModels', report['totals'])

    def test_paid_host_estimates_and_local_provider_free_rows(self):
        cases = [
            ('novita-ai', 'glm-4.7-flash', 0.000558, True, ['glm-4.7-flash']),
            ('openrouter', 'zai/glm-4.7-flash', 0.00047, True, ['zai/glm-4.7-flash']),
            ('ollama', 'glm-4.7-flash', 0.0, False, None),
        ]
        for provider, model, expected, estimated, estimated_models in cases:
            with self.subTest(provider=provider, model=model), Fixture() as fixture:
                env = seed_opencode(
                    fixture,
                    [(model, provider, '2026-11-17T10:00:00Z', opencode_tokens(1000, 1000))],
                )
                report, stderr = run_json(fixture, ['opencode', 'daily', '--mode', 'calculate', '--timezone', 'UTC'], env=env)
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [model])
                self.assert_money(breakdowns[model]['cost'], expected, provider)
                self.assertNotIn('unpricedModels', report['totals'])
                if estimated:
                    self.assertEqual(report['totals']['estimatedModels'], estimated_models)
                    self.assertTrue(breakdowns[model]['estimatedPricing'])
                    self.assertNotIn('missingPricing', breakdowns[model])
                else:
                    self.assertNotIn('estimatedModels', report['totals'])
                    self.assertNotIn('estimatedPricing', breakdowns[model])
                    self.assertNotIn('missingPricing', breakdowns[model])

    def test_antigravity_flash_efforts_prefer_variant_then_base_rates(self):
        config = pricing_config({
            'gemini-3.5-flash': {'outputCostPerToken': 7.5e-6},
            'gemini-3.5-flash-medium': {'outputCostPerToken': 10.5e-6},
        })
        for logged, label, output_rate in [
            ('gemini-3-flash-agent', 'gemini-3.5-flash-high', 7.5),
            ('gemini-3.5-flash-extra-low', 'gemini-3.5-flash-extra-low', 7.5),
            ('gemini-3.5-flash-low', 'gemini-3.5-flash-medium', 10.5),
            ('Gemini 3.5 Flash (Low)', 'gemini-3.5-flash-medium', 10.5),
            ('Gemini 3.5 Flash (Extra Low)', 'gemini-3.5-flash-extra-low', 7.5),
        ]:
            with self.subTest(logged=logged), Fixture() as fixture:
                env = seed_antigravity(fixture, logged, 0, 1_000_000)
                report, _ = run_json(fixture, ['antigravity', 'daily', '--mode', 'calculate', '--timezone', 'UTC'],
                                     env=env, config=config)
                self.assertEqual(report['daily'][0]['modelsUsed'], [label])
                self.assert_money(report['totals']['totalCost'], output_rate)
                self.assertNotIn('estimatedModels', report['totals'])

    def test_antigravity_fallback_candidates_are_marked_estimates(self):
        cases = [
            ('gemini-4-hydrogen-tiered-high', 0.009, True),
            ('gemini-4-hydrogen-tiered-xhigh', 0.009, True),
            ('gpt-5.5-thinking', 0.035, True),
            ('gemini-4-hydrogen-tiered-low', 0.0, False),
        ]
        for model, expected, priced in cases:
            with self.subTest(model=model), Fixture() as fixture:
                env = seed_antigravity(fixture, model)
                report, stderr = run_json(fixture, ['antigravity', 'daily', '--mode', 'calculate', '--timezone', 'UTC'], env=env)
                self.assertEqual(stderr, '')
                self.assert_money(report['totals']['totalCost'], expected)
                breakdowns = self.breakdown_by_model(report)
                self.assertEqual(list(breakdowns), [model])
                self.assert_money(breakdowns[model]['cost'], expected, model)
                if priced:
                    self.assertEqual(report['totals']['estimatedModels'], [model])
                    self.assertTrue(breakdowns[model]['estimatedPricing'])
                    self.assertNotIn('missingPricing', breakdowns[model])
                    self.assertNotIn('unpricedModels', report['totals'])
                else:
                    self.assertEqual(report['totals']['unpricedModels'], [model])
                    self.assertTrue(breakdowns[model]['missingPricing'])
                    self.assertNotIn('estimatedPricing', breakdowns[model])
                    self.assertNotIn('estimatedModels', report['totals'])


if __name__ == '__main__':
    unittest.main()
