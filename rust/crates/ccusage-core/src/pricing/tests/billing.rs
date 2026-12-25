use super::{MatchKind, PricingMap, timestamp};
use crate::{
    CacheCreationRaw, TimestampMs, TokenUsageRaw,
    cost::{EntryPricing, PriceTable, UsageGranularity, price_entry},
};
use ccusage_cli::PricingOverride;
use serde_json::json;

#[test]
fn a_resolved_charge_can_be_evaluated_at_compile_time() {
    const CHARGE: f64 = crate::cost::calculate_cost_from_pricing(
        TokenUsageRaw {
            input_tokens: 1,
            output_tokens: 2,
            cache_creation_input_tokens: 3,
            cache_read_input_tokens: 4,
            speed: None,
            cache_creation: None,
        },
        &crate::pricing::rates(1.0, 2.0, 4.0, 8.0),
    );
    assert_eq!(CHARGE, 49.0);
}

#[test]
fn fast_and_aggregate_charges_can_be_resolved_without_io() {
    use crate::pricing::{LongContext, LongContextMode, LongContextRates, Pricing, rates};

    const PRICES: Pricing = Pricing {
        long_context: Some(LongContext {
            threshold: 2,
            mode: LongContextMode::Marginal,
            rates: LongContextRates {
                input: Some(5.0),
                ..LongContextRates::EMPTY
            },
        }),
        fast_multiplier: 3.0,
        flat_long_context_in_fast_mode: true,
        ..rates(1.0, 0.0, 0.0, 0.0)
    };
    const USAGE: TokenUsageRaw = TokenUsageRaw {
        input_tokens: 3,
        output_tokens: 0,
        cache_creation_input_tokens: 0,
        cache_read_input_tokens: 0,
        speed: None,
        cache_creation: None,
    };
    const REQUEST: f64 = crate::cost::resolved_charge(USAGE, UsageGranularity::Request, PRICES);
    const AGGREGATE: f64 = crate::cost::resolved_charge(USAGE, UsageGranularity::Aggregate, PRICES);
    const FAST: f64 = crate::cost::resolved_charge(
        TokenUsageRaw {
            speed: Some(crate::Speed::Fast),
            ..USAGE
        },
        UsageGranularity::Request,
        PRICES,
    );
    assert_eq!((REQUEST, AGGREGATE, FAST), (7.0, 3.0, 9.0));
}

#[test]
fn whole_request_pricing_compares_the_saturated_context_with_the_threshold() {
    use crate::pricing::{LongContext, LongContextMode, LongContextRates, rates};

    let usage = TokenUsageRaw {
        input_tokens: u64::MAX - 1,
        cache_read_input_tokens: 2,
        output_tokens: 1,
        ..Default::default()
    };
    for (threshold, expected) in [(u64::MAX - 1, 2.0), (u64::MAX, 1.0)] {
        let mut pricing = rates(0.0, 1.0, 0.0, 0.0);
        pricing.long_context = Some(LongContext {
            threshold,
            mode: LongContextMode::WholeRequest,
            rates: LongContextRates {
                output: Some(2.0),
                ..Default::default()
            },
        });
        assert_eq!(
            crate::cost::calculate_cost_from_pricing(usage, &pricing),
            expected,
            "threshold {threshold}"
        );
    }
}

#[test]
fn stored_costs_skip_the_live_catalogue_unless_recalculated() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    let prices = PricingMap {
        models_dev_source: Some(crate::pricing::fetch::Secondary::Fixture(|| {
            ATTEMPTS.fetch_add(1, Ordering::Relaxed);
            None
        })),
        ..PricingMap::default()
    };
    let entry = || EntryPricing {
        usage: TokenUsageRaw {
            input_tokens: 1,
            ..Default::default()
        },
        granularity: UsageGranularity::Request,
        reasoning_tokens: 0,
        reported_model: Some("unknown"),
        candidates: &[("unknown", MatchKind::Exact)],
        stored_cost: Some(7.0),
        timestamp: None,
    };
    for mode in [PriceTable::Display, PriceTable::Auto(&prices)] {
        assert_eq!(price_entry(entry(), mode).cost, 7.0);
    }
    assert_eq!(ATTEMPTS.load(Ordering::Relaxed), 0);
    assert!(price_entry(entry(), PriceTable::Calculate(&prices)).missing_pricing);
    assert_eq!(ATTEMPTS.load(Ordering::Relaxed), 1);
    assert!(prices.find("another-miss").is_none());
    assert_eq!(ATTEMPTS.load(Ordering::Relaxed), 1);
}

fn combinations<T: Copy, const N: usize, const K: usize>(
    choices: [[T; K]; N],
) -> impl Iterator<Item = [T; N]> {
    (0..K.pow(N as u32)).map(move |mut index| {
        choices.map(|field| {
            let value = field[index % K];
            index /= K;
            value
        })
    })
}

fn charge(
    prices: &PricingMap,
    model: &str,
    [input, output, read, five, hour]: [u64; 5],
    granularity: UsageGranularity,
    timestamp: Option<TimestampMs>,
    reasoning_tokens: u64,
) -> f64 {
    let entry = EntryPricing {
        usage: TokenUsageRaw {
            input_tokens: input,
            output_tokens: output,
            cache_read_input_tokens: read,
            cache_creation_input_tokens: five + hour,
            cache_creation: Some(CacheCreationRaw::from_splits(five, hour)),
            ..Default::default()
        },
        granularity,
        reasoning_tokens,
        reported_model: Some(model),
        candidates: &[(model, MatchKind::Exact)],
        stored_cost: None,
        timestamp,
    };
    let result = price_entry(entry, PriceTable::Calculate(prices));
    assert_eq!(result.matched, Some(model));
    result.cost
}

#[test]
fn verify_cache_price_precedence() {
    crate::test_support::install_pricing_snapshots();
    let model = String::from("openai/cache-example");
    let fields = [
        "cache_read_input_token_cost",
        "cache_creation_input_token_cost",
        "cache_creation_input_token_cost_above_1hr",
    ];
    let rates = |prices: &PricingMap| {
        let cost = |tokens| charge(prices, &model, tokens, UsageGranularity::Request, None, 0);
        [
            cost([1, 0, 0, 0, 0]),
            cost([0, 0, 1, 0, 0]),
            cost([0, 0, 0, 1, 0]),
            cost([0, 0, 0, 0, 1]),
        ]
    };
    let mut checked = 0;
    for listed @ [read, five, hour] in combinations([
        [None, Some(0.0), Some(1.0), Some(7.0)],
        [None, Some(0.0), Some(10.0), Some(8.0)],
        [None, Some(0.0), Some(10.0), Some(9.0)],
    ]) {
        let mut row = json!({
            "litellm_provider": "openai",
            "input_cost_per_token": 10,
            "output_cost_per_token": 30,
        });
        for (key, value) in fields.into_iter().zip(listed) {
            if let Some(rate) = value {
                row[key] = json!(rate);
            }
        }
        let mut base = PricingMap::default();
        assert_eq!(base.load_json(&json!({ (&model): row }).to_string()), 1);
        assert_eq!(
            rates(&base),
            [
                10.0,
                read.unwrap_or(1.0),
                five.unwrap_or(10.0),
                hour.unwrap_or(10.0)
            ],
            "listed {listed:?}"
        );
        for patch @ [r, f, h] in combinations([
            [None, Some(0.0), Some(3.0)],
            [None, Some(0.0), Some(4.0)],
            [None, Some(0.0), Some(5.0)],
        ]) {
            let change = PricingOverride {
                input_cost_per_token: Some(20.0),
                cache_read_input_token_cost: r,
                cache_creation_input_token_cost: f,
                cache_creation_input_token_cost_above_1hr: h,
                ..Default::default()
            };
            let updated = base.with_user_overrides([(&model, &change)]);
            assert_eq!(
                rates(&updated),
                [
                    20.0,
                    r.or(read).unwrap_or(2.0),
                    f.or(five).unwrap_or(20.0),
                    h.or(hour).unwrap_or(20.0)
                ],
                "listed {listed:?}, override {patch:?}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 64 * 27);
}

fn bill(tokens: [u64; 5], rates: [f64; 5]) -> f64 {
    tokens
        .into_iter()
        .zip(rates)
        .map(|(n, price)| n as f64 * price)
        .sum()
}

#[test]
fn verify_long_context_charging() {
    use UsageGranularity::{Aggregate, Request};
    crate::test_support::install_pricing_snapshots();
    let whole = "claude-long-context-probe";
    let marginal = "split-long-context-probe";
    let row = json!({
        "input_cost_per_token": 2,
        "output_cost_per_token": 4,
        "cache_read_input_token_cost": 1,
        "cache_creation_input_token_cost": 8,
        "cache_creation_input_token_cost_above_1hr": 16,
        "input_cost_per_token_above_200k_tokens": 6,
        "output_cost_per_token_above_200k_tokens": 12,
        "cache_read_input_token_cost_above_200k_tokens": 3,
        "cache_creation_input_token_cost_above_200k_tokens": 24,
        "cache_creation_input_token_cost_above_1hr_above_200k_tokens": 48,
    });
    let mut prices = PricingMap::default();
    assert_eq!(
        prices.load_json(&json!({ (whole): row, (marginal): row }).to_string()),
        2
    );
    let base = [2.0, 4.0, 1.0, 8.0, 16.0];
    let sizes = [
        (0, 0),
        (1, 0),
        (100_000, 0),
        (199_999, 0),
        (200_000, 0),
        (200_001, 1),
        (250_000, 50_000),
    ];
    for shape in combinations([sizes; 5]) {
        let tokens @ [input, _, read, five, hour] = shape.map(|(count, _)| count);
        let excess = shape.map(|(_, above)| above);
        let flat = bill(tokens, base);
        let all = if input + read + five + hour > 200_000 {
            3.0 * flat
        } else {
            flat
        };
        let split = flat + 2.0 * bill(excess, base);
        let cost = |model, mode| charge(&prices, model, tokens, mode, None, 0);
        assert_eq!(
            [
                cost(whole, Request),
                cost(marginal, Request),
                cost(whole, Aggregate),
                cost(marginal, Aggregate)
            ],
            [all, split, flat, flat],
            "{tokens:?}"
        );
    }
}

#[test]
fn verify_anthropic_override_masks_across_the_long_context_cutoff() {
    crate::test_support::install_pricing_snapshots();
    let base = PricingMap::load_embedded();
    let models = [
        (
            "claude-sonnet-4-6",
            [3.0, 15.0, 0.3, 3.75, 6.0],
            [6.0, 22.5, 0.6, 7.5, 12.0],
        ),
        (
            "claude-opus-4-6",
            [5.0, 25.0, 0.5, 6.25, 10.0],
            [10.0, 37.5, 1.0, 12.5, 20.0],
        ),
    ];
    let shapes = [
        ([100_000, 1_000, 30_000, 15_000, 5_000], 0, false),
        ([100_000, 5_000, 50_000, 0, 50_000], 0, false),
        ([120_000, 2_000, 60_000, 30_000, 10_000], 0, true),
        ([210_000, 1_000, 5_000, 10_000, 20_000], 1_000, true),
    ];
    let cutoff = timestamp("2026-03-13T00:00:00Z");
    let mut checked = 0;
    for (model, standard, premium) in models {
        let key = model.to_string();
        for patch in combinations([7.0, 17.0, 0.8, 2.5, 3.5].map(|rate| [None, Some(rate)])) {
            let [input, output, read, five, hour] = patch.map(|rate| rate.map(|v| v * 1e-6));
            let change = PricingOverride {
                input_cost_per_token: input,
                output_cost_per_token: output,
                cache_read_input_token_cost: read,
                cache_creation_input_token_cost: five,
                cache_creation_input_token_cost_above_1hr: hour,
                ..Default::default()
            };
            let overridden = patch.iter().any(Option::is_some);
            let map = base.with_user_overrides(overridden.then_some((&key, &change)));
            let amended = std::array::from_fn(|i| patch[i].unwrap_or(standard[i]));
            for instant in [cutoff.checked_sub_millis(1).unwrap(), cutoff] {
                for (tokens, reasoning, long) in shapes {
                    let actual = charge(
                        &map,
                        model,
                        tokens,
                        UsageGranularity::Request,
                        Some(instant),
                        reasoning,
                    );
                    let rates = if long && instant < cutoff && !overridden {
                        premium
                    } else {
                        amended
                    };
                    let mut billed = tokens;
                    billed[1] += reasoning;
                    let expected = bill(billed, rates) * 1e-6;
                    assert!(
                        (actual - expected).abs() < 1e-12,
                        "{model} at {instant:?}, {tokens:?}, override {patch:?}: {actual} != {expected}"
                    );
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 512);
}
