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
            .unwrap()
            .rows;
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
fn changing_model_aliases_invalidates_the_stored_breakdowns() {
    setup(|fixture, shared, cache| {
        Environment::with_vars([
            (
                "CLAUDE_CONFIG_DIR",
                Some(fixture.root().as_os_str().to_owned()),
            ),
            ("CCUSAGE_MODEL_ALIASES", Some("small=renamed".into())),
        ])
        .run(|| assert!(replay(shared, cache).is_none()));
    });
}

#[test]
fn a_new_price_override_invalidates_calculated_costs_in_both_modes() {
    ccusage_test_support::install_pricing_snapshots();
    for mode in [CostMode::Auto, CostMode::Calculate] {
        setup(|fixture, shared, _| {
            fixture.write_file(
                "projects/secret-project/old.jsonl",
                CLOSED.replace("\"costUSD\":1.25,", ""),
            );
            let mut shared = SharedArgs {
                mode,
                ..shared.clone()
            };
            let price = |rate| PricingOverride {
                input_cost_per_token: Some(rate),
                output_cost_per_token: Some(0.5),
                ..PricingOverride::default()
            };
            shared.pricing_overrides.insert("small".into(), price(1.0));
            let context = UsageLoadContext::new(&shared);
            let cache = Cache::new(&shared, &context, fixture.path("rates.bin")).unwrap();
            let builder = Builder::at(cache.day, shared.clock.now().into(), i64::MAX).unwrap();
            let diagnostics = Diagnostics::new("claude");
            cache
                .capture(&shared, &context, &diagnostics, builder)
                .unwrap();
            assert_eq!(replay(&shared, &cache).unwrap()[0].total_cost, 15.5);
            drop(context);
            shared.pricing_overrides.insert("small".into(), price(2.0));
            assert!(replay(&shared, &cache).is_none());
            let fresh = super::super::load_daily_entries(&shared, None, &diagnostics).unwrap();
            assert_eq!(fresh.summaries(false, None)[0].total_cost, 28.5);
        });
    }
}

#[test]
fn reordering_roots_invalidates_the_saved_days() {
    setup(|fixture, shared, cache| {
        let other = fixture.create_dir_all("other");
        let keys = [
            [other.as_path(), fixture.root()],
            [fixture.root(), other.as_path()],
        ]
        .map(|pair| {
            let names = format!("{},{}", pair[0].display(), pair[1].display());
            Environment::with_var("CLAUDE_CONFIG_DIR", names).run(|| {
                let context = UsageLoadContext::new(shared);
                Cache::new(shared, &context, cache.path.clone())
                    .unwrap()
                    .key
            })
        });
        assert_ne!(keys[0], keys[1]);
        assert!(!keys.contains(&cache.key));
    });
}

#[test]
fn reads_do_not_extend_the_five_minute_lifetime() {
    setup(|_, _, cache| {
        let bytes = fs::read(&cache.path).unwrap();
        let observed = u64::from_le_bytes(bytes[40..48].try_into().unwrap());
        for at in [observed - 1, observed + 300_000] {
            assert!(index::read(&cache.path, cache.day, at).is_none());
        }
        assert_eq!(
            index::read(&cache.path, cache.day, observed + 299_999).unwrap(),
            bytes
        );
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

#[test]
fn a_late_mirror_request_recovers_sessions_and_costs_from_one_current_scan() {
    setup(|fixture, shared, cache| {
        let rows = replay(shared, cache).unwrap();
        let report = ReportDays { rows, source: None };
        let diagnostics = Diagnostics::new("claude");
        let plain = report.resolve(shared, &diagnostics, false).unwrap();
        assert!(plain.detected);
        assert!(plain.sessions.is_empty());
        assert_eq!(plain.summaries[0].total_cost, 1.25);

        let report = ReportDays {
            rows: replay(shared, cache).unwrap(),
            source: None,
        };
        fixture.write_file(
            "projects/secret-project/old.jsonl",
            CLOSED.replace("1.25", "4.00"),
        );
        let claimed = report.resolve(shared, &diagnostics, true).unwrap();
        assert!(claimed.detected);
        assert!(claimed.sessions.contains("secret-session"));
        assert!(claimed.sessions.contains("live"));
        assert_eq!(claimed.summaries[0].total_cost, 4.0);
    });
}

#[test]
fn a_live_transcript_keeps_every_overlapping_day_live_but_not_the_entire_history() {
    setup(|fixture, shared, _| {
        let at = |day: u8, id: &str| {
            ACTIVE
                .replace("03-29", &format!("03-{day}"))
                .replace("today", id)
                .replace("\"new\"", &format!("\"req-{id}\""))
        };
        fixture.write_file("projects/secret-project/earliest.jsonl", at(25, "early"));
        fixture.write_file("projects/secret-project/thursday.jsonl", at(26, "thursday"));
        fixture.write_file(
            "projects/secret-project/first.jsonl",
            format!("{}\n{}", at(27, "end"), at(26, "start")),
        );
        fixture.write_file(
            "projects/secret-project/bridge.jsonl",
            format!("{}\n{}", at(27, "late"), at(28, "mid")),
        );
        fixture.write_file(
            "projects/secret-project/live.jsonl",
            format!("{ACTIVE}\n{}", at(28, "yesterday")),
        );

        let context = UsageLoadContext::new(shared);
        let cache = Cache::new(shared, &context, fixture.path("overlap.bin")).unwrap();
        let builder = Builder::at(cache.day, shared.clock.now().into(), i64::MAX).unwrap();
        let rows = cache
            .capture(shared, &context, &Diagnostics::new("claude"), builder)
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 5);
        let bytes = fs::read(&cache.path).unwrap();
        let (archive, closed) = wire::decode(&cache.key, &bytes).unwrap();
        assert_eq!(archive.file_count(), 1);
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].date.as_deref(), Some("2026-03-25"));

        fixture.write_file(
            "projects/secret-project/thursday.jsonl",
            at(26, "thursday").replace("0.5", "1.5"),
        );
        let fresh =
            super::super::load_daily_entries(shared, None, &Diagnostics::new("claude")).unwrap();
        let hit = replay(shared, &cache).unwrap();
        assert_eq!(hit[1].total_cost, 2.0);
        assert_eq!(
            serde_json::to_vec(&hit).unwrap(),
            serde_json::to_vec(&fresh.summaries(false, None)).unwrap()
        );

        fixture.write_file("projects/secret-project/thursday.jsonl", at(26, "early"));
        assert!(replay(shared, &cache).is_none());
    });
}

#[test]
fn a_stable_file_without_usage_is_skipped_only_while_unchanged() {
    setup(|fixture, shared, _| {
        let empty = "projects/secret-project/empty.jsonl";
        fixture.write_file(
            empty,
            r#"{"type":"user","message":{"content":"irrelevant"}}"#,
        );
        let context = UsageLoadContext::new(shared);
        let cache = Cache::new(shared, &context, fixture.path("empty.bin")).unwrap();
        let builder = Builder::at(cache.day, shared.clock.now().into(), i64::MAX).unwrap();
        cache
            .capture(shared, &context, &Diagnostics::new("claude"), builder)
            .unwrap();
        let bytes = fs::read(&cache.path).unwrap();
        let (archive, closed) = wire::decode(&cache.key, &bytes).unwrap();
        assert_eq!(archive.file_count(), 2);
        assert_eq!(closed.len(), 1);
        assert_eq!(replay(shared, &cache).unwrap().len(), 2);
        fixture.write_file(
            empty,
            ACTIVE
                .replace("today", "extra")
                .replace("\"new\"", "\"more\""),
        );
        assert!(replay(shared, &cache).is_none());
        let fresh =
            super::super::load_daily_entries(shared, None, &Diagnostics::new("claude")).unwrap();
        assert_eq!(fresh.summaries(false, None)[1].total_cost, 1.0);
    });
}

#[test]
fn a_message_shared_across_the_boundary_prevents_publication() {
    setup(|fixture, shared, cache| {
        fs::remove_file(&cache.path).unwrap();
        fixture.write_file(
            "projects/secret-project/live.jsonl",
            ACTIVE.replace("today", "private-message"),
        );
        let context = UsageLoadContext::new(shared);
        let builder = Builder::at(cache.day, shared.clock.now().into(), i64::MAX).unwrap();
        let diagnostics = Diagnostics::new("claude");
        let report = cache
            .capture(shared, &context, &diagnostics, builder)
            .unwrap();
        assert!(!cache.path.exists());
        let full = super::super::load_daily_entries(shared, None, &diagnostics).unwrap();
        assert_eq!(
            serde_json::to_vec(&report.rows).unwrap(),
            serde_json::to_vec(&full.summaries(false, None)).unwrap(),
        );
    });
}

#[test]
fn a_live_file_covering_the_first_day_leaves_no_prefix_to_publish() {
    setup(|fixture, shared, _| {
        let previous = ACTIVE
            .replace("03-29", "03-28")
            .replace("today", "crossing")
            .replace("\"new\"", "\"earlier\"");
        fixture.write_file(
            "projects/secret-project/live.jsonl",
            format!("{ACTIVE}\n{previous}"),
        );
        let context = UsageLoadContext::new(shared);
        let cache = Cache::new(shared, &context, fixture.path("all-live.bin")).unwrap();
        let builder = Builder::at(cache.day, shared.clock.now().into(), i64::MAX).unwrap();
        let report = cache
            .capture(shared, &context, &Diagnostics::new("claude"), builder)
            .unwrap();
        assert_eq!(report.rows.len(), 2);
        assert_eq!(report.rows[0].total_cost, 1.75);
        assert_eq!(report.rows[1].total_cost, 0.5);
        assert!(!cache.path.exists());
    });
}
