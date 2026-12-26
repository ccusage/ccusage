use std::{fs, os::unix::fs::PermissionsExt};

use ccusage_core::cli::{PricingOverride, ReportClock};
use ccusage_test_support::{Environment, Fixture, fs_fixture};

use super::*;

const CLOSED: &str = r#"{"timestamp":"2026-03-28T12:00:00Z","sessionId":"secret-session","requestId":"secret-request","costUSD":1.25,"message":{"id":"private-message","model":"small","usage":{"input_tokens":13,"output_tokens":5}}}"#;
const ACTIVE: &str = r#"{"timestamp":"2026-03-29T12:00:00Z","sessionId":"live","requestId":"new","costUSD":0.5,"message":{"id":"today","model":"large","usage":{"input_tokens":3,"output_tokens":1}}}"#;

fn setup(run: impl FnOnce(&Fixture, &SharedArgs, &Cache)) {
    let fixture = fs_fixture!({
        "projects/secret-project/old.jsonl": CLOSED,
        "projects/secret-project/live.jsonl": ACTIVE,
    });
    Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root()).run(|| {
        let shared = SharedArgs {
            clock: ReportClock::Fixed("2026-03-29T16:00:00Z".parse().unwrap()),
            timezone: Some("Europe/London".parse().unwrap()),
            mode: CostMode::Display,
            offline: true,
            ..SharedArgs::default()
        };
        let context = UsageLoadContext::new(&shared);
        let cache = Cache::new(&shared, &context, fixture.path("days.bin")).unwrap();
        let builder = Builder::at(cache.day, shared.clock.now().into(), i64::MAX).unwrap();
        let rows = cache
            .capture(&shared, &context, &Diagnostics::new("claude"), builder)
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].total_cost, 1.25);
        assert_eq!(rows[1].total_cost, 0.5);
        run(&fixture, &shared, &cache);
    });
}

fn replay(shared: &SharedArgs, cache: &Cache) -> Option<Vec<UsageSummary>> {
    let context = UsageLoadContext::new(shared);
    Cache::new(shared, &context, cache.path.clone())?.replay(shared, &context)
}

#[test]
fn only_closed_day_totals_survive_and_live_changes_are_repriced() {
    setup(|fixture, shared, cache| {
        let before = fs::read(&cache.path).unwrap();
        for private in ["secret-", "private-message", "large", "live.jsonl"] {
            assert!(!String::from_utf8_lossy(&before).contains(private));
        }
        assert_eq!(
            cache.path.metadata().unwrap().permissions().mode() & 0o077,
            0
        );
        fixture.write_file(
            "projects/secret-project/live.jsonl",
            ACTIVE.replace("0.5", "3.75"),
        );
        let rows = replay(shared, cache).unwrap();
        assert_eq!(rows[0].total_tokens(), 18);
        assert_eq!(rows[0].total_cost, 1.25);
        assert_eq!(rows[1].total_cost, 3.75);
        assert_eq!(fs::read(&cache.path).unwrap(), before);
        assert_eq!(
            serde_json::to_vec(&rows).unwrap(),
            serde_json::to_vec(
                &crate::daily::load_daily_entries(shared, None, &Diagnostics::new("claude"))
                    .unwrap()
                    .summaries(false, None)
            )
            .unwrap()
        );
    });
}

#[test]
fn rejects_renamed_missing_or_edited_history_even_when_lengths_match() {
    setup(|fixture, shared, cache| {
        let path = fixture.path("projects/secret-project/old.jsonl");
        let moved = path.with_extension("bak");
        fs::rename(&path, &moved).unwrap();
        assert!(replay(shared, cache).is_none());
        fixture.write_file("projects/secret-project/renamed.jsonl", CLOSED);
        assert!(replay(shared, cache).is_none());
    });
    setup(|fixture, shared, cache| {
        fixture.write_file(
            "projects/secret-project/old.jsonl",
            CLOSED.replace("1.25", "3.25"),
        );
        assert!(replay(shared, cache).is_none());
    });
}

#[test]
fn backfill_and_cross_day_message_collisions_force_a_full_scan() {
    for line in [
        ACTIVE.replace("03-29", "03-28"),
        ACTIVE.replace("today", "private-message"),
    ] {
        setup(|fixture, shared, cache| {
            fixture.write_file("projects/secret-project/other.jsonl", line);
            assert!(replay(shared, cache).is_none());
        });
    }
}

#[test]
fn same_midnight_with_different_zone_rules_and_either_clock_direction_miss() {
    setup(|_, shared, cache| {
        for date in ["2026-03-28T23:59:00Z", "2026-03-29T23:00:00Z"] {
            let other = SharedArgs {
                clock: ReportClock::Fixed(date.parse().unwrap()),
                ..shared.clone()
            };
            assert!(replay(&other, cache).is_none());
        }
        let utc = SharedArgs {
            timezone: Some("UTC".parse().unwrap()),
            ..shared.clone()
        };
        assert!(replay(&utc, cache).is_none());
        let mut rates = shared.clone();
        rates.pricing_overrides.insert(
            "small".to_owned(),
            PricingOverride {
                input_cost_per_token: Some(1.0),
                ..PricingOverride::default()
            },
        );
        assert!(replay(&rates, cache).is_none());
        rates.pricing_overrides.clear();
        rates.mode = CostMode::Calculate;
        assert!(replay(&rates, cache).is_none());
    });
}

#[test]
fn damaged_daily_totals_are_never_used() {
    setup(|_, shared, cache| {
        let mut bytes = fs::read(&cache.path).unwrap();
        let pos = bytes.windows(5).position(|x| x == b"small").unwrap();
        bytes[pos] = b'b';
        fs::write(&cache.path, &bytes).unwrap();
        assert!(replay(shared, cache).is_none());
        fs::write(&cache.path, &bytes[..11]).unwrap();
        assert!(replay(shared, cache).is_none());
    });
}

#[test]
fn a_future_day_or_malformed_live_record_cannot_be_replayed() {
    for entry in [
        ACTIVE.replace("03-29", "03-30"),
        ACTIVE.replace(r#""input_tokens":3"#, r#""input_tokens":"broken""#),
    ] {
        setup(|fixture, shared, cache| {
            fixture.write_file("projects/secret-project/new.jsonl", entry);
            assert!(replay(shared, cache).is_none());
        });
    }
}
