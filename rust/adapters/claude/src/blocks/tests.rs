use super::time::{format_block_end, format_block_start, format_block_started};
use super::*;
use ccusage_core::cli::SharedArgs;
use ccusage_test_support::{Environment, fs_fixture};

#[test]
fn statusline_and_complete_reports_select_the_same_active_entries() {
    let lines = ["20:00", "08:55", "08:59", "13:00", "13:01", "14:30", "18:02"]
        .into_iter()
        .map(|time| format!(r#"{{"timestamp":"2026-01-02T{time}:00Z","message":{{"usage":{{"input_tokens":1,"output_tokens":0}}}}}}"#))
        .collect::<Vec<_>>();
    let fixture = fs_fixture!({ "projects/p/s.jsonl": lines.join("\n") });
    Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root()).run(|| {
        let entries = crate::load::load_block_entries(
            &SharedArgs {
                mode: ccusage_core::cli::CostMode::Display,
                ..SharedArgs::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(entries.len(), lines.len());
        for time in [
            "08:54", "08:55", "12:59", "13:00", "13:01", "14:00", "18:00", "18:01", "20:00",
        ] {
            let now = crate::parse_ts_timestamp(&format!("2026-01-02T{time}:00Z")).unwrap();
            let all = identify_session_blocks(&entries, SessionLength::DEFAULT, now).unwrap();
            let current = active_session_block(&chronological(&entries), now);
            let expected = all.iter().find(|block| block.is_active && !block.is_gap);
            let render = |block: &SessionBlock| block_json(block, None, now);
            assert_eq!(current.as_ref().map(render), expected.map(render), "{time}");
        }
    })
}

#[test]
fn fractional_session_hours_keep_exact_millisecond_boundaries() {
    let fixture = fs_fixture!({
        "projects/p/s.jsonl": [
            r#"{"timestamp":"2026-01-02T10:00:00Z","message":{"usage":{"input_tokens":10,"output_tokens":1}}}"#,
            r#"{"timestamp":"2026-01-02T15:00:00Z","message":{"usage":{"input_tokens":20,"output_tokens":1}}}"#,
        ].join("\n"),
    });
    Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root()).run(|| {
        let entries = crate::load::load_block_entries(
            &SharedArgs {
                mode: ccusage_core::cli::CostMode::Display,
                ..SharedArgs::default()
            },
            None,
        )
        .unwrap();
        let now = crate::parse_ts_timestamp("2026-01-03T00:00:00Z").unwrap();
        let blocks = identify_session_blocks(&entries, "4.35".parse().unwrap(), now).unwrap();
        assert_eq!(blocks.len(), 3);
        assert_eq!(
            block_json(&blocks[0], None, now)["endTime"],
            "2026-01-02T14:21:00.000Z"
        );
        assert!(blocks[1].is_gap);
        assert_eq!(
            block_json(&blocks[1], None, now)["startTime"],
            "2026-01-02T14:21:00.000Z"
        );
    })
}

#[test]
fn rounding_never_reopens_the_previous_usage_window() {
    for (last, expect_gap) in [("10:01", true), ("10:10", false)] {
        let lines = ["10:00", last, "14:30", "18:51", "18:52"]
            .into_iter()
            .map(|time| format!(r#"{{"timestamp":"2026-01-02T{time}:00Z","message":{{"usage":{{"input_tokens":1,"output_tokens":0}}}}}}"#))
            .collect::<Vec<_>>();
        let fixture = fs_fixture!({ "projects/p/s.jsonl": lines.join("\n") });
        Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root()).run(|| {
            let entries = crate::load::load_block_entries(
                &SharedArgs {
                    mode: ccusage_core::cli::CostMode::Display,
                    ..SharedArgs::default()
                },
                None,
            )
            .unwrap();
            let now = crate::parse_ts_timestamp("2026-01-02T18:50:00Z").unwrap();
            let blocks = identify_session_blocks(&entries, "4.35".parse().unwrap(), now).unwrap();
            let gaps = blocks.iter().filter(|block| block.is_gap).count();
            assert_eq!(gaps, usize::from(expect_gap));
            if expect_gap {
                assert!(blocks[1].is_gap);
                assert_eq!(
                    format_rfc3339_millis(blocks[1].start_time),
                    "2026-01-02T14:22:00.000Z"
                );
                assert_eq!(
                    format_rfc3339_millis(blocks[1].end_time),
                    "2026-01-02T14:30:00.000Z"
                );
            }
            let usage: Vec<_> = blocks.iter().filter(|block| !block.is_gap).collect();
            assert_eq!(usage.len(), 3);
            assert!(
                usage
                    .windows(2)
                    .all(|pair| pair[0].end_time <= pair[1].start_time)
            );
            assert_eq!(
                format_rfc3339_millis(usage[1].start_time),
                "2026-01-02T14:30:00.000Z"
            );
            assert_eq!(
                format_rfc3339_millis(usage[1].end_time),
                "2026-01-02T18:51:00.000Z"
            );
            assert_eq!(usage[1].entry_count, 2);
            assert!(usage[1].is_active);
            assert!(!usage[2].is_active);
        });
    }
}

#[test]
fn projection_rounds_a_half_token_up_before_comparing_with_the_limit() {
    let fixture = fs_fixture!({
        "projects/p/s.jsonl": [
            r#"{"timestamp":"2026-01-02T10:00:00Z","message":{"usage":{"input_tokens":1,"output_tokens":0}}}"#,
            r#"{"timestamp":"2026-01-02T10:01:44Z","message":{"usage":{"input_tokens":2,"output_tokens":0}}}"#,
        ].join("\n"),
    });
    Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root()).run(|| {
        let entries = crate::load::load_block_entries(
            &SharedArgs {
                mode: ccusage_core::cli::CostMode::Display,
                ..SharedArgs::default()
            },
            None,
        )
        .unwrap();
        let now = crate::parse_ts_timestamp("2026-01-02T14:47:00Z").unwrap();
        let blocks = identify_session_blocks(&entries, SessionLength::DEFAULT, now).unwrap();
        let json = block_json(&blocks[0], NonZeroU64::new(25), now);
        assert_eq!(json["totalTokens"], 3);
        assert_eq!(json["projection"]["remainingMinutes"], 13);
        assert_eq!(json["projection"]["totalTokens"], 26);
        assert_eq!(json["tokenLimitStatus"]["projectedUsage"], 26);
        assert_eq!(json["tokenLimitStatus"]["status"], "exceeds");
    })
}

#[test]
fn projection_warnings_use_exact_fifths_even_for_large_limits() {
    use projection::LimitStatus;
    for (projected, limit, expected) in [
        (4, 5, LimitStatus::Ok),
        (5, 5, LimitStatus::Warning),
        (6, 5, LimitStatus::Exceeds),
        (7_205_759_403_792_793, 1 << 53, LimitStatus::Ok),
        (7_205_759_403_792_794, 1 << 53, LimitStatus::Warning),
        (u64::MAX, u64::MAX, LimitStatus::Warning),
    ] {
        assert_eq!(
            limit_status(projected, NonZeroU64::new(limit).unwrap()),
            expected,
            "{projected} of {limit}"
        );
    }
}

#[test]
fn saturated_block_buckets_do_not_overflow_the_burn_rate() {
    let fixture = fs_fixture!({
        "projects/p/s.jsonl": [
            r#"{"timestamp":"2026-01-02T10:00:00Z","message":{"usage":{"input_tokens":18446744073709551615,"output_tokens":0}}}"#,
            r#"{"timestamp":"2026-01-02T10:05:00Z","message":{"usage":{"input_tokens":0,"output_tokens":18446744073709551615}}}"#,
        ]
        .join("\n"),
    });
    Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root()).run(|| {
        let entries = crate::load::load_block_entries(
            &SharedArgs {
                mode: ccusage_core::cli::CostMode::Display,
                ..SharedArgs::default()
            },
            None,
        )
        .unwrap();
        let now = crate::parse_ts_timestamp("2026-01-02T10:06:00Z").unwrap();
        let blocks = identify_session_blocks(&entries, "4.35".parse().unwrap(), now).unwrap();

        let json = block_json(&blocks[0], None, now);

        assert_eq!(
            json["burnRate"]["tokensPerMinuteForIndicator"].as_f64(),
            Some(u64::MAX as f64 / 5.0)
        );
    })
}

#[test]
fn block_times_follow_the_report_timezone_across_midnight() {
    let timestamp = crate::parse_ts_timestamp("2026-01-02T23:30:45Z").unwrap();
    let zone = jiff::tz::TimeZone::get("Asia/Tokyo").unwrap();
    assert_eq!(
        format_block_start(timestamp, false, &zone).unwrap(),
        "1/3/2026, 8:30:45 AM"
    );
    assert_eq!(
        format_block_start(timestamp, true, &zone).unwrap(),
        "01/03, 08:30 AM"
    );
    assert_eq!(
        format_block_end(timestamp, false, &zone).unwrap(),
        "1/3/2026, 8:30:45 AM"
    );
    assert_eq!(
        format_block_end(timestamp, true, &zone).unwrap(),
        "08:30 AM"
    );
    assert_eq!(
        format_block_started(timestamp, &zone).unwrap(),
        "2026-01-03 08:30:45"
    );
}

#[test]
fn block_times_follow_the_report_timezone_dst_transition() {
    let zone = jiff::tz::TimeZone::get("Europe/London").unwrap();
    let before = crate::parse_ts_timestamp("2026-03-29T00:30:00Z").unwrap();
    let after = crate::parse_ts_timestamp("2026-03-29T01:30:00Z").unwrap();
    assert_eq!(
        format_block_started(before, &zone).unwrap(),
        "2026-03-29 00:30:00"
    );
    assert_eq!(
        format_block_started(after, &zone).unwrap(),
        "2026-03-29 02:30:00"
    );
}

#[test]
fn only_a_pause_longer_than_the_session_creates_a_gap() {
    for (next, expected_blocks) in [
        ("2026-01-02T15:00:00.000Z", 1),
        ("2026-01-02T15:00:00.001Z", 3),
    ] {
        let fixture = fs_fixture!({
            "projects/p/s.jsonl": format!(r#"{{"timestamp":"2026-01-02T10:00:00Z","message":{{"usage":{{"input_tokens":10,"output_tokens":1}}}}}}
            {{"timestamp":"{next}","message":{{"usage":{{"input_tokens":20,"output_tokens":1}}}}}}"#),
        });
        Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root()).run(|| {
            let entries = crate::load::load_block_entries(
                &SharedArgs {
                    mode: ccusage_core::cli::CostMode::Display,
                    ..SharedArgs::default()
                },
                None,
            )
            .unwrap();
            let blocks = identify_session_blocks(
                &entries,
                SessionLength::DEFAULT,
                crate::parse_ts_timestamp("2026-01-02T16:00:00Z").unwrap(),
            )
            .unwrap();
            assert_eq!(blocks.len(), expected_blocks, "{next}");
            assert_eq!(
                blocks.iter().filter(|block| block.is_gap).count(),
                expected_blocks / 3
            );
            assert_eq!(
                blocks
                    .iter()
                    .map(|block| block.token_counts.input_tokens)
                    .sum::<u64>(),
                30
            );
        })
    }
}

#[test]
fn block_summaries_preserve_ties_elapsed_time_and_deduplication() {
    let fixture = fs_fixture!({
        "projects/p/s.jsonl": [
            r#"{"timestamp":"2026-01-02T10:22:00Z","costUSD":0.75,"message":{"id":"third","model":"model-b","usage":{"input_tokens":3,"output_tokens":1}}}"#,
            r#"{"timestamp":"2026-01-02T10:20:00Z","requestId":"r","costUSD":0.25,"message":{"id":"first","model":"model-z","usage":{"input_tokens":1,"output_tokens":1}}}"#,
            r#"{"timestamp":"2026-01-02T10:20:00Z","costUSD":0.5,"message":{"id":"second","model":"model-a","usage":{"input_tokens":2,"output_tokens":2}}}"#,
            r#"{"timestamp":"2026-01-02T10:20:00Z","requestId":"r","costUSD":0.25,"message":{"id":"first","model":"model-z","usage":{"input_tokens":1,"output_tokens":1}}}"#,
        ].join("\n"),
    });
    Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root()).run(|| {
        let entries = crate::load::load_block_entries(
            &SharedArgs {
                mode: ccusage_core::cli::CostMode::Display,
                ..SharedArgs::default()
            },
            None,
        )
        .unwrap();
        let now = crate::parse_ts_timestamp("2026-01-02T11:00:00Z").unwrap();
        let blocks = identify_session_blocks(&entries, SessionLength::DEFAULT, now).unwrap();
        assert_eq!(blocks.len(), 1);
        let json = block_json(&blocks[0], None, now);
        assert_eq!(json["entries"], 3);
        assert_eq!(json["models"], json!(["model-z", "model-a", "model-b"]));
        assert_eq!(json["actualEndTime"], "2026-01-02T10:22:00.000Z");
        assert_eq!(json["totalTokens"], 10);
        assert_eq!(json["costUSD"], 1.5);
        assert_eq!(json["burnRate"]["costPerHour"], 45.0);
        assert_eq!(json["burnRate"]["tokensPerMinute"], 5.0);
    });
}
