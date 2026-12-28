use std::sync::Arc;

use ccusage_core::{TimestampMs, TokenUsageRaw};

use super::{DedupEntry, DedupeIndexes, Request, merge_slots, push_deduped_entry};

#[derive(Clone)]
struct Entry {
    message: Option<&'static str>,
    timestamp: i64,
    session: Arc<str>,
    sidechain: bool,
    priced: bool,
    request: Request,
    usage: TokenUsageRaw,
    hook: bool,
}

impl DedupEntry for Entry {
    fn timestamp(&self) -> TimestampMs {
        TimestampMs::from_millis(self.timestamp)
    }

    fn session_id(&self) -> &str {
        &self.session
    }

    fn owned_session_id(&self) -> Arc<str> {
        Arc::clone(&self.session)
    }

    fn message_id(&self) -> Option<&str> {
        self.message
    }

    fn request(&self) -> &Request {
        &self.request
    }

    fn is_sidechain(&self) -> bool {
        self.sidechain
    }

    fn usage(&self) -> &TokenUsageRaw {
        &self.usage
    }

    fn model(&self) -> Option<&str> {
        Some("sonnet")
    }

    fn records_cost(&self) -> bool {
        self.priced
    }

    fn in_hook_session(&self) -> bool {
        self.hook
    }

    fn include_hook_session(&mut self) {
        self.hook = true;
    }
}

fn entry(session: &str, sidechain: bool, input_tokens: u64) -> Entry {
    Entry {
        message: Some("msg"),
        timestamp: 0,
        session: Arc::from(session),
        sidechain,
        priced: false,
        request: Request::Missing(None),
        usage: TokenUsageRaw {
            input_tokens,
            ..TokenUsageRaw::default()
        },
        hook: false,
    }
}

#[test]
fn dedupes_records_whose_token_buckets_exceed_a_u64() {
    let mut indexes = DedupeIndexes::default();
    let mut deduped = Vec::new();
    push_deduped_entry(
        Entry {
            usage: TokenUsageRaw {
                input_tokens: u64::MAX,
                output_tokens: 50,
                ..TokenUsageRaw::default()
            },
            ..entry("session-a", false, 0)
        },
        &mut indexes,
        &mut deduped,
    );

    push_deduped_entry(entry("session-a", false, 1), &mut indexes, &mut deduped);

    assert_eq!(deduped.len(), 1);
    assert_eq!(deduped[0].usage.input_tokens, u64::MAX);
}

#[test]
fn merging_slots_keeps_the_session_of_a_forwarded_main_thread_entry() {
    let mut indexes = DedupeIndexes::default();
    let mut deduped = vec![
        entry("session-a", false, 200),
        entry("session-b", false, 100),
    ];

    let kept = merge_slots(&mut indexes, &mut deduped, 0, 1);

    assert_eq!(kept, 0);
    assert_eq!(indexes.copies, [(0, Arc::from("session-b"))]);
}

#[test]
fn merging_slots_leaves_a_forwarded_sidechain_out_of_the_sessions() {
    let mut indexes = DedupeIndexes::default();
    let mut deduped = vec![
        entry("session-a", false, 200),
        entry("session-b", true, 100),
    ];

    merge_slots(&mut indexes, &mut deduped, 0, 1);

    assert!(indexes.copies.is_empty());
}

#[test]
fn bucket_promotion_preserves_distinct_aliases_and_insertion_order() {
    let mut indexes = DedupeIndexes::default();
    for (slot, alias) in [
        (4, None),
        (4, None),
        (4, Some("a")),
        (1, None),
        (4, Some("a")),
        (4, Some("b")),
    ] {
        indexes.insert(17, slot, alias);
    }
    indexes.insert(18, 2, Some("c"));
    indexes.insert(18, 2, None);
    let entries = |key| {
        let mut seen = Vec::new();
        indexes.buckets[&key].find_map(|slot, alias| {
            seen.push((slot, alias.map(str::to_owned)));
            None::<()>
        });
        seen
    };
    assert_eq!(
        entries(17),
        [
            (4, None),
            (4, Some("a".into())),
            (1, None),
            (4, Some("b".into()))
        ]
    );
    assert_eq!(entries(18), [(2, Some("c".into())), (2, None)]);
}

#[test]
fn fresh_slots_preserve_replay_order_across_repeated_keys_and_aliases() {
    let mut indexes = DedupeIndexes::default();
    for index in 0..1024 {
        indexes.insert_new(17, index);
        indexes.insert_new(17, index);
    }
    indexes.insert(17, 42, Some("copy"));
    indexes.insert_new(17, 1024);
    indexes.insert(17, 42, None);
    let mut routes = Vec::new();
    indexes.buckets[&17].find_map(|index, alias| {
        routes.push((index, alias.map(str::to_owned)));
        None::<()>
    });
    assert_eq!(routes.len(), 1026);
    for (i, route) in routes.iter().take(1024).enumerate() {
        assert_eq!(route, &(i, None));
    }
    assert_eq!(routes[1024], (42, Some("copy".into())));
    assert_eq!(routes[1025], (1024, None));
}

fn block(session: &str, request: &str, input_tokens: u64, sidechain: bool) -> Entry {
    Entry {
        request: Request::Id(request.into()),
        ..entry(session, sidechain, input_tokens)
    }
}

fn streamed(request: &str, output_tokens: u64, sidechain: bool) -> Entry {
    let mut row = block("a", request, 100, sidechain);
    row.usage.output_tokens = output_tokens;
    row
}

fn requestless(output: u64, side: bool) -> Entry {
    Entry {
        request: Request::Missing(None),
        ..streamed("unused", output, side)
    }
}

fn in_every_order(rows: &mut [Entry], check: impl Fn(&[&Entry])) {
    fn permute(rows: &mut [Entry], next: usize, check: &impl Fn(&[&Entry])) {
        if next == rows.len() {
            let (owned, _) = super::dedupe_ordered([rows.to_vec()], rows.len());
            let (borrowed, _) = super::dedupe_borrowed(std::iter::once(&*rows), rows.len());
            check(&owned.iter().collect::<Vec<_>>());
            check(&borrowed);
            return;
        }
        for index in next..rows.len() {
            rows.swap(next, index);
            permute(rows, next + 1, check);
            rows.swap(next, index);
        }
    }
    permute(rows, 0, &check);
}

#[test]
fn a_parent_absorbs_every_replay_of_its_own_message_once() {
    let parent = Entry {
        timestamp: 2,
        ..streamed("first", 41, false)
    };
    let replay = [
        Entry {
            timestamp: 2,
            ..streamed("first", 41, true)
        },
        Entry {
            timestamp: 2,
            session: Arc::from("b"),
            priced: true,
            ..streamed("second", 1, true)
        },
        Entry {
            timestamp: 4,
            priced: true,
            ..streamed("second", 0, true)
        },
    ];
    for count in [1, 2] {
        let mut rows = replay.to_vec();
        rows.extend(std::iter::repeat_n(parent.clone(), count));
        in_every_order(&mut rows, |kept| {
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].usage, parent.usage);
            assert!(!kept[0].is_sidechain());
        });
    }
}

#[test]
fn a_requestless_survivor_cannot_join_two_explicit_requests() {
    let mut batch = [
        streamed("r2", 1, false),
        requestless(1, true),
        requestless(2, false),
        streamed("r1", 1, false),
        streamed("r1", 41, true),
    ];
    let (original_order, _) = super::dedupe_ordered([batch.clone()], batch.len());
    assert_eq!(
        original_order
            .iter()
            .map(|r| r.usage.output_tokens)
            .collect::<Vec<_>>(),
        [1, 41]
    );
    in_every_order(&mut batch, |rows| {
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.usage.input_tokens == 100));
        assert!(
            rows.iter()
                .any(|row| row.request_id() == Some("r1") && row.usage.output_tokens == 41)
        );
        assert!(
            rows.iter()
                .any(|row| matches!(row.usage.output_tokens, 1 | 2))
        );
    });
}

#[test]
fn a_completion_finds_its_parent_after_a_rewrite_wins_the_slot() {
    for replay in [requestless(1, true), streamed("r", 1, true)] {
        let mut batch = [
            replay,
            requestless(2, false),
            streamed("r", 1, false),
            streamed("r", 41, true),
        ];
        in_every_order(&mut batch, |rows| {
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].request_id(), Some("r"));
            assert_eq!(rows[0].usage.output_tokens, 41);
        });
    }
}

#[test]
fn a_completion_matches_rewrites_at_each_parent_time_and_its_own() {
    let parent = streamed("r", 1, false);
    let finished = Entry {
        timestamp: 5,
        ..streamed("r", 41, true)
    };
    let copy = Entry {
        timestamp: 2,
        session: Arc::from("b"),
        ..parent.clone()
    };
    let rewrite = requestless(1, false);
    let other = Entry {
        timestamp: 2,
        session: Arc::from("b"),
        ..rewrite.clone()
    };
    let last = Entry {
        timestamp: 5,
        ..rewrite.clone()
    };
    in_every_order(
        &mut [parent, copy, rewrite, other, last, finished],
        |rows| {
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].request_id(), Some("r"));
            assert_eq!(rows[0].usage.output_tokens, 41);
        },
    );
}

#[test]
fn a_priced_rewrite_cannot_join_two_completed_requests() {
    let mut rows = [
        streamed("a", 1, false),
        streamed("b", 1, false),
        Entry {
            priced: true,
            ..requestless(1, false)
        },
        streamed("a", 41, true),
        streamed("b", 51, true),
    ];
    in_every_order(&mut rows, |rows| {
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.iter().filter(|r| r.priced).count(), 1);
        assert!(
            rows.iter()
                .any(|r| matches!(r.usage.output_tokens, 41 | 51))
        );
    });
}

#[test]
fn a_priced_rewrite_stays_priced_across_multiple_parent_timestamps() {
    let first = streamed("r", 2, false);
    let later = Entry {
        timestamp: 1,
        ..first.clone()
    };
    let priced = Entry {
        priced: true,
        ..requestless(1, false)
    };
    let other = Entry {
        timestamp: 1,
        ..requestless(3, false)
    };
    let finished = Entry {
        timestamp: 2,
        ..streamed("r", 41, true)
    };
    in_every_order(&mut [first, later, priced, other, finished], |rows| {
        assert_eq!(rows.len(), 1);
        assert!(rows[0].records_cost());
    });
}

#[test]
fn a_rewrite_connecting_two_responses_cannot_merge_their_explicit_parents() {
    let rewrite = |t, response, side| Entry {
        timestamp: t,
        request: Request::Missing(std::num::NonZeroU64::new(response)),
        ..requestless(2, side)
    };
    let second = Entry {
        timestamp: 1,
        ..streamed("r2", 1, false)
    };
    let (rows, _) = super::dedupe_ordered(
        [[
            rewrite(0, 11, true),
            rewrite(0, 11, false),
            streamed("r1", 1, false),
            second,
            rewrite(1, 12, false),
            rewrite(1, 11, false),
        ]],
        6,
    );
    assert_eq!(rows.len(), 2);
}

#[test]
fn priced_rewrites_only_override_token_rank_for_a_matching_completion() {
    let priced = Entry {
        priced: true,
        ..requestless(1, false)
    };
    let later = requestless(5, false);
    let other = Entry {
        session: Arc::from("b"),
        ..streamed("r", 1, false)
    };
    let completed = Entry {
        session: Arc::from("b"),
        ..streamed("r", 41, true)
    };
    in_every_order(&mut [priced, later, other, completed], |rows| {
        assert_eq!(rows.len(), 2);
        let separate = rows.iter().find(|row| row.session_id() == "a").unwrap();
        assert_eq!(separate.usage.output_tokens, 5);
    });
}

#[test]
fn a_completion_does_not_change_the_price_choice_for_an_unrelated_prompt() {
    let mut priced = Entry {
        priced: true,
        ..requestless(1, false)
    };
    priced.usage.input_tokens = 117;
    let mut larger = requestless(5, false);
    larger.usage.input_tokens = 117;
    in_every_order(
        &mut [
            priced,
            larger,
            streamed("r", 1, false),
            streamed("r", 41, true),
        ],
        |rows| {
            assert_eq!(rows.len(), 2);
            let separate = rows.iter().find(|row| row.request_id().is_none()).unwrap();
            assert_eq!(separate.usage.output_tokens, 5);
        },
    );
}

#[test]
fn two_parents_stay_distinct_when_a_rewrite_wins_before_the_first_parent_arrives() {
    let rows = [
        requestless(1, true),
        requestless(2, false),
        streamed("r2", 1, false),
        streamed("r1", 1, false),
    ];
    let (deduped, _) = super::dedupe_ordered([rows], 4);
    assert_eq!(deduped.len(), 2);
}

#[test]
fn a_completion_links_its_requestless_rewrite_to_its_parent_in_every_order() {
    for time in [0, 5] {
        let complete = Entry {
            timestamp: time,
            ..streamed("r", 41, true)
        };
        in_every_order(
            &mut [complete, requestless(1, false), streamed("r", 1, false)],
            |rows| {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].request_id(), Some("r"));
                assert_eq!(rows[0].usage.input_tokens, 100);
                assert_eq!(rows[0].usage.output_tokens, 41);
            },
        );
    }
}

#[test]
fn a_completion_does_not_join_a_different_requestless_response() {
    let parent = streamed("r", 1, false);
    let complete = streamed("r", 41, true);
    let mut rewrite = streamed("r", 1, false);
    rewrite.request = Request::Missing(None);
    let mut later = rewrite.clone();
    later.timestamp += 1;
    let mut another_session = rewrite.clone();
    another_session.session = Arc::from("b");
    let mut different_input = rewrite;
    different_input.usage.input_tokens += 1;
    for separate in [later, another_session, different_input] {
        let (rows, _) = super::dedupe_ordered([[&complete, &separate, &parent]], 3);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].request_id(), None);
        assert_eq!(rows[1].usage.output_tokens, 41);
    }
}

#[test]
fn a_completion_keeps_the_price_recorded_on_a_requestless_rewrite() {
    for priced in [false, true] {
        let parent = streamed("r", 2, false);
        let rewrite = Entry {
            priced: true,
            ..requestless(1, false)
        };
        let complete = Entry {
            priced,
            ..streamed("r", 41, true)
        };
        let check = |rows: &[&Entry]| {
            assert_eq!(rows.len(), 1);
            assert!(rows[0].records_cost());
            assert_eq!(rows[0].usage.output_tokens, if priced { 41 } else { 1 });
        };
        in_every_order(
            &mut [parent.clone(), rewrite.clone(), complete.clone()],
            check,
        );
        in_every_order(
            &mut [parent, rewrite, complete, requestless(1, true)],
            check,
        );
    }
}

#[test]
fn completions_keep_original_positions_across_batches_and_unrelated_rows() {
    let other = |output, side| Entry {
        message: Some("second"),
        ..streamed("b", output, side)
    };
    let first = [
        Entry {
            message: None,
            ..streamed("unrelated", 5, true)
        },
        streamed("a", 41, true),
        other(1, false),
    ];
    let second = [
        Entry {
            message: Some("third"),
            ..streamed("c", 12, false)
        },
        other(37, true),
        streamed("a", 1, false),
    ];
    let (window, _) = super::dedupe_borrowed([first.as_slice(), second.as_slice()].into_iter(), 6);
    let counts = |row: &Entry| (row.message, row.usage.output_tokens);
    let expected = [
        (None, 5),
        (Some("second"), 37),
        (Some("third"), 12),
        (Some("msg"), 41),
    ];
    assert_eq!(window.into_iter().map(counts).collect::<Vec<_>>(), expected);
    let (rows, _) = super::dedupe_ordered([first, second], 6);
    assert_eq!(rows.iter().map(counts).collect::<Vec<_>>(), expected);
}

#[test]
fn an_explicit_request_survives_a_requestless_parent_and_a_copy() {
    let side = streamed("original", 1, true);
    let parent = entry("a", false, 100);
    let copy = block("b", "original", 100, false);
    let (rows, _) = super::dedupe_ordered([[side, parent, copy]], 3);
    assert_eq!(rows.len(), 1);
}

#[test]
fn completing_an_equal_parent_copy_does_not_depend_on_session_order() {
    let parent = streamed("original", 1, false);
    let mut copy = streamed("original", 1, false);
    copy.session = Arc::from("b");
    let complete = streamed("original", 41, true);
    for order in [
        [&copy, &parent, &complete],
        [&copy, &complete, &parent],
        [&parent, &copy, &complete],
        [&parent, &complete, &copy],
        [&complete, &copy, &parent],
        [&complete, &parent, &copy],
    ] {
        let (rows, copies) = super::dedupe_ordered([order], 3);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].usage.output_tokens, 41);
        let sessions = crate::load::main_thread_sessions(&rows, &copies);
        assert!(sessions.contains("a") && sessions.contains("b"));
    }
}

#[test]
fn two_sessions_with_matching_parents_keep_the_fullest_confirmed_copy() {
    let parent = streamed("original", 1, false);
    let short = streamed("original", 10, true);
    let mut copy = streamed("original", 1, false);
    copy.session = Arc::from("b");
    let mut final_copy = streamed("original", 41, true);
    final_copy.session = Arc::from("b");
    for order in [
        [&parent, &short, &copy, &final_copy],
        [&final_copy, &copy, &short, &parent],
        [&short, &final_copy, &copy, &parent],
    ] {
        let (rows, copies) = super::dedupe_ordered([order], 4);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].usage.output_tokens, 41);
        let sessions = crate::load::main_thread_sessions(&rows, &copies);
        assert!(sessions.contains("a") && sessions.contains("b"));
    }
}

#[test]
fn a_later_parent_copy_rules_out_a_stale_completion_in_another_session() {
    let mut parent = streamed("original", 1, false);
    parent.timestamp = 10;
    let mut valid = streamed("original", 41, true);
    valid.timestamp = 11;
    let mut copy = streamed("original", 1, false);
    copy.session = Arc::from("b");
    copy.timestamp = 4;
    let mut stale = streamed("original", 50, true);
    stale.session = Arc::from("b");
    stale.timestamp = 5;

    for [a, b] in [[&parent, &copy], [&copy, &parent]] {
        for order in [[a, b, &stale], [&stale, b, a]] {
            let (rows, _) = super::dedupe_ordered([order], 3);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].usage.output_tokens, 1);
        }
        for order in [[a, b, &stale, &valid], [&valid, &stale, b, a]] {
            let (rows, copies) = super::dedupe_ordered([order], 4);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].timestamp, 11);
            assert_eq!(rows[0].usage.output_tokens, 41);
            let sessions = crate::load::main_thread_sessions(&rows, &copies);
            assert!(sessions.contains("a") && sessions.contains("b"));
        }
    }
}

#[test]
fn a_completed_request_competes_as_a_whole_when_another_parent_has_different_input() {
    let parent = streamed("original", 1, false);
    let complete = streamed("original", 41, true);
    for (input, expected) in [(105, (100, 41)), (200, (200, 1))] {
        let mut copy = streamed("original", 1, false);
        copy.session = Arc::from("b");
        copy.usage.input_tokens = input;
        for order in [
            [&copy, &parent, &complete],
            [&copy, &complete, &parent],
            [&parent, &copy, &complete],
            [&parent, &complete, &copy],
            [&complete, &copy, &parent],
            [&complete, &parent, &copy],
        ] {
            let (rows, copies) = super::dedupe_ordered([order], 3);
            assert_eq!(rows.len(), 1);
            let usage = rows[0].usage();
            assert_eq!((usage.input_tokens, usage.output_tokens), expected);
            let (window, _) = super::dedupe_borrowed(std::iter::once(order.as_slice()), 3);
            assert_eq!(window.len(), 1);
            assert!(std::ptr::eq(*window[0], rows[0]));
            let sessions = crate::load::main_thread_sessions(&rows, &copies);
            assert!(sessions.contains("a") && sessions.contains("b"));
        }
    }
}

#[test]
fn a_competing_parent_keeps_its_recorded_price_and_rules_out_older_updates() {
    let parent = streamed("original", 1, false);
    let mut copy = streamed("original", 1, false);
    copy.session = Arc::from("b");
    copy.usage.input_tokens = 105;
    copy.timestamp = 4;
    copy.priced = true;
    for (time, priced, expected) in [(3, true, 1), (5, false, 1), (5, true, 41)] {
        let mut update = streamed("original", 41, true);
        update.timestamp = time;
        update.priced = priced;
        for order in [[&parent, &copy, &update], [&update, &copy, &parent]] {
            let (rows, _) = super::dedupe_ordered([order], 3);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].usage.output_tokens, expected);
            assert!(rows[0].records_cost());
        }
    }
}

#[test]
fn an_unrelated_prompt_cannot_mask_the_completion() {
    let parent = streamed("original", 1, false);
    let complete = streamed("original", 41, true);
    let mut unrelated = streamed("original", 500, true);
    unrelated.usage.input_tokens = 200;
    for order in [
        [&unrelated, &complete, &parent],
        [&complete, &unrelated, &parent],
        [&parent, &unrelated, &complete],
        [&parent, &complete, &unrelated],
    ] {
        let (rows, _) = super::dedupe_ordered([order], 3);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].usage.output_tokens, 41);
    }
}

#[test]
fn an_older_larger_snapshot_cannot_hide_a_later_completion() {
    let mut parent = streamed("original", 1, false);
    parent.timestamp = 4;
    let mut final_row = streamed("original", 41, true);
    final_row.timestamp = 5;
    let stale = streamed("original", 888, true);
    for order in [[&parent, &final_row, &stale], [&stale, &final_row, &parent]] {
        let (rows, _) = super::dedupe_ordered([order], 3);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].usage.output_tokens, 41);
    }
}

#[test]
fn omitted_and_standard_speed_have_the_same_price() {
    let parent = streamed("original", 1, false);
    let mut final_row = streamed("original", 41, true);
    final_row.usage.speed = Some(ccusage_core::Speed::Standard);
    for order in [[&parent, &final_row], [&final_row, &parent]] {
        let (rows, _) = super::dedupe_ordered([order], 2);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].usage.output_tokens, 41);
    }
}

#[test]
fn stale_or_differently_priced_copies_cannot_displace_the_parent() {
    let mut parent = streamed("original", 1, false);
    parent.timestamp = 4;
    let mut update = streamed("original", 41, true);
    for case in 0..3 {
        match case {
            0 => update.timestamp = 3,
            1 => {
                update.timestamp = 5;
                parent.usage.speed = Some(ccusage_core::Speed::Fast);
            }
            _ => {
                parent.usage.speed = None;
                update.usage.speed = Some(ccusage_core::Speed::Fast);
            }
        }
        for order in [[&parent, &update], [&update, &parent]] {
            let (rows, _) = super::dedupe_ordered([order], 2);
            assert_eq!(rows[0].usage.output_tokens, 1);
        }
    }
}

#[test]
fn a_different_request_cannot_hide_or_inflate_a_completed_response() {
    let partial = streamed("original", 1, false);
    let complete = streamed("original", 41, true);
    let replay = streamed("replay", 500, true);
    for order in [
        [&partial, &complete, &replay],
        [&partial, &replay, &complete],
        [&replay, &partial, &complete],
        [&replay, &complete, &partial],
        [&complete, &replay, &partial],
        [&complete, &partial, &replay],
    ] {
        let (rows, copies) = super::dedupe_ordered([order], 3);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].usage.output_tokens, 41);
        assert_eq!(copies, [(0, Arc::from("a"))]);
    }
}

#[test]
fn a_replayed_request_still_counts_when_its_own_parent_arrives() {
    let partial = streamed("original", 1, false);
    let complete = streamed("original", 41, true);
    let other = streamed("other", 20, false);
    for order in [
        [&partial, &complete, &other],
        [&partial, &other, &complete],
        [&other, &partial, &complete],
        [&other, &complete, &partial],
        [&complete, &other, &partial],
        [&complete, &partial, &other],
    ] {
        let (rows, _) = super::dedupe_ordered([order], 3);
        let mut output = rows
            .iter()
            .map(|row| row.usage.output_tokens)
            .collect::<Vec<_>>();
        output.sort_unstable();
        assert_eq!(output, [20, 41]);
    }
}

#[test]
fn only_the_same_prompt_can_extend_main_thread_usage() {
    let mut parent = streamed("original", 1, false);
    parent.usage.cache_creation_input_tokens = 20;
    let update = || {
        let mut row = streamed("original", 41, true);
        row.usage.cache_creation_input_tokens = 20;
        row
    };
    let mut read = update();
    read.usage.cache_read_input_tokens = 1;
    let mut write = update();
    write.usage.cache_creation_input_tokens = 10;
    let mut long = update();
    long.usage.cache_creation = Some(ccusage_core::CacheCreationRaw::from_splits(0, 20));
    let mut input = update();
    input.usage.input_tokens = 99;
    let mut session = update();
    session.session = Arc::from("b");
    for other in [read, write, long, input, session] {
        for order in [[&parent, &other], [&other, &parent]] {
            let (rows, copies) = super::dedupe_ordered([order], 2);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].usage.output_tokens, 1);
            assert!(!rows[0].sidechain);
            assert!(copies.is_empty());
        }
    }
}

#[test]
fn repeated_blocks_keep_the_winner_and_its_later_copies() {
    let batches = [
        vec![
            block("a", "first", 1, false),
            block("a", "first", 50, false),
            block("a", "first", 20, false),
        ],
        vec![
            block("b", "first", 40, false),
            block("b", "child", 40, true),
            block("a", "second", 10, false),
        ],
    ];
    let (rows, copies) = super::dedupe_ordered(batches, 6);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].usage.input_tokens, 50);
    assert_eq!(rows[1].usage.input_tokens, 10);
    assert_eq!(copies, [(0, Arc::from("b"))]);
}

#[test]
fn a_parent_reclaims_a_folded_sidechain_before_a_copy_in_another_session() {
    let sidechain = [block("a", "child", 10, true), block("a", "child", 50, true)];
    let main = [
        block("a", "parent", 20, false),
        block("b", "parent", 15, false),
    ];

    let (rows, copies) = super::dedupe_ordered([sidechain, main], 4);

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].request_id(), Some("parent"));
    assert_eq!(rows[0].usage.input_tokens, 20);
    assert_eq!(copies, [(0, Arc::from("b"))]);
}

#[test]
fn identical_requestless_blocks_keep_their_response_and_timestamp_routes() {
    let block = |time, response, tokens| Entry {
        timestamp: time,
        request: Request::Missing(std::num::NonZeroU64::new(response)),
        ..entry("a", false, tokens)
    };
    let batch = [
        block(1, 11, 1),
        block(1, 11, 2),
        block(2, 12, 30),
        block(2, 11, 4),
        block(3, 12, 5),
        block(1, 0, 6),
        block(4, 0, 7),
    ];
    let (rows, copies) = super::dedupe_ordered([batch], 7);
    assert!(copies.is_empty());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].usage.input_tokens, 30);
    assert_eq!(rows[1].usage.input_tokens, 7);
}

#[test]
fn a_message_hash_collision_promotes_both_ids_without_combining_them() {
    let mut slot = super::Message::Single(0);
    let mut indexes = DedupeIndexes::default();
    let mut rows = vec![entry("a", false, 12)];
    let other = |tokens| Entry {
        message: Some("another"),
        ..entry("a", false, tokens)
    };

    super::push_message(other(24), &mut slot, &mut indexes, &mut rows);
    super::push_message(other(36), &mut slot, &mut indexes, &mut rows);

    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].usage.input_tokens, 12);
    assert_eq!(rows[1].usage.input_tokens, 36);

    push_deduped_entry(entry("a", false, 48), &mut indexes, &mut rows);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].usage.input_tokens, 48);
    assert_eq!(rows[1].usage.input_tokens, 36);
}

#[test]
fn sidechain_copies_link_sessions_without_joining_parent_requests() {
    let parent = streamed("p", 7, false);
    let side = |session: &str, request: &str| Entry {
        session: Arc::from(session),
        ..streamed(request, 7, true)
    };
    let a = side("a", "s");
    let b = side("b", "s");
    for mut batch in [
        vec![parent.clone(), a.clone(), b.clone(), side("b", "t")],
        vec![parent.clone(), side("b", "p"), b.clone()],
        vec![
            parent.clone(),
            block("a", "s", 200, true),
            block("b", "s", 200, true),
        ],
    ] {
        in_every_order(&mut batch, |rows| {
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].usage, parent.usage);
            assert!(!rows[0].is_sidechain());
        });
    }

    let other = Entry {
        sidechain: false,
        ..b.clone()
    };
    for mut batch in [
        vec![parent.clone(), b.clone()],
        vec![
            parent.clone(),
            a.clone(),
            b.clone(),
            streamed("q", 7, false),
        ],
        vec![parent.clone(), a, b.clone(), other.clone()],
        vec![parent, side("b", "p"), b, other],
    ] {
        let batch_parents = batch.iter().filter(|row| !row.is_sidechain()).count();
        in_every_order(&mut batch, |rows| {
            assert_eq!(rows.len(), 2);
            assert_eq!(
                rows.iter().filter(|r| !r.is_sidechain()).count(),
                batch_parents
            );
        });
    }
}

#[test]
fn a_sidechain_without_a_link_to_the_parent_is_a_separate_charge() {
    let mut rows = [
        block("a", "p", 100, false),
        block("a", "s", 100, true),
        block("b", "s", 100, true),
        block("c", "u", 300, true),
    ];
    in_every_order(&mut rows, |kept| {
        assert_eq!(kept.len(), 2);
        let side = kept.iter().find(|row| row.is_sidechain()).unwrap();
        assert_eq!(side.request_id(), Some("u"));
        assert_eq!(side.usage.input_tokens, 300);
    });
}

#[test]
fn repeated_parents_keep_both_charges_beside_a_parent_without_a_request_id() {
    let row = |session: &str, timestamp, row: Entry| Entry {
        session: Arc::from(session),
        timestamp,
        ..row
    };
    for input_tokens in [100, 107] {
        let mut unnamed = row("a", 4, requestless(43, false));
        unnamed.usage.input_tokens = input_tokens;
        let named = row("b", 0, streamed("1", 5, false));
        let replays = [
            row("a", 2, streamed("2", 0, true)),
            row("b", 0, streamed("2", 5, true)),
        ];
        for last in [
            row("b", 2, streamed("1", 5, true)),
            row("c", 2, streamed("2", 0, true)),
        ] {
            for priced in [false, true] {
                for copies in 1..=2 {
                    let mut rows = replays.to_vec();
                    rows.push(last.clone());
                    for parent in [&unnamed, &named] {
                        rows.extend(std::iter::repeat_n(
                            Entry {
                                priced,
                                ..parent.clone()
                            },
                            copies,
                        ));
                    }
                    in_every_order(&mut rows, |kept| {
                        let mut charges = kept
                            .iter()
                            .map(|row| (row.usage.input_tokens, row.usage.output_tokens))
                            .collect::<Vec<_>>();
                        charges.sort_unstable();
                        let mut expected = [(100, 5), (input_tokens, 43)];
                        expected.sort_unstable();
                        assert_eq!(charges, expected);
                    });
                }
            }
        }
    }
}

fn at(session: &str, request: &str, sidechain: bool, input_tokens: u64, timestamp: i64) -> Entry {
    Entry {
        timestamp,
        request: if request.is_empty() {
            Request::Missing(None)
        } else {
            Request::Id(request.into())
        },
        ..entry(session, sidechain, input_tokens)
    }
}

fn charges(rows: &[Entry]) -> Vec<u64> {
    let (kept, _) = super::dedupe_ordered([rows.to_vec()], rows.len());
    let mut inputs = kept
        .iter()
        .map(|row| row.usage.input_tokens)
        .collect::<Vec<_>>();
    inputs.sort_unstable();
    inputs
}

#[test]
fn records_with_other_prompts_survive_every_parent_line() {
    let earlier = [
        at("a", "r1", true, 10, 10),
        at("a", "", false, 100, 10),
        at("c", "r2", true, 20, 20),
        at("a", "r2", true, 20, 20),
        at("a", "", false, 200, 20),
        at("c", "", false, 7, 99),
    ];
    let here = at("a", "p1", false, 300, 30);
    let copy = at("b", "p1", false, 300, 30);
    for later in [
        vec![&here, &copy],
        vec![&copy, &here],
        vec![&copy, &here, &here],
        vec![&here, &copy, &here],
        vec![&here, &here, &copy, &copy, &here],
    ] {
        let rows = earlier.iter().chain(later).cloned().collect::<Vec<_>>();
        assert_eq!(charges(&rows), [7, 10, 20, 100, 200, 300]);
    }
}

#[test]
fn records_with_other_prompts_survive_a_parent_in_any_position() {
    let first = [at("a", "p1", true, 10, 10), at("a", "", false, 100, 10)];
    let here = at("a", "p1", false, 300, 30);
    let rest = [
        at("c", "r2", true, 20, 20),
        at("a", "r2", true, 20, 20),
        at("a", "", false, 200, 20),
        at("c", "", false, 7, 99),
        at("b", "p1", false, 301, 30),
    ];
    for (before, after) in [(1, 0), (1, 1), (0, 1), (0, 2)] {
        let mut rows = first.to_vec();
        rows.extend(std::iter::repeat_n(here.clone(), before));
        rows.extend_from_slice(&rest);
        rows.extend(std::iter::repeat_n(here.clone(), after));
        assert_eq!(
            charges(&rows),
            [7, 20, 100, 200, 301],
            "{before} before, {after} after"
        );
    }
}

#[test]
fn a_parent_leaves_records_without_a_request_id_in_other_sessions() {
    let rows = [
        at("c", "r2", true, 20, 4),
        at("a", "r2", true, 21, 4),
        at("c", "", false, 43, 4),
        at("a", "", false, 44, 4),
        at("a", "p1", false, 50, 30),
    ];
    assert_eq!(charges(&rows), [21, 43, 44, 50]);
}

#[test]
fn one_parent_line_claims_every_replay_in_its_session() {
    let mut indexes = DedupeIndexes::default();
    let mut kept = Vec::new();
    for row in [
        block("a", "first", 10, true),
        block("b", "second", 20, true),
        block("a", "second", 20, true),
        block("a", "parent", 100, false),
    ] {
        push_deduped_entry(row, &mut indexes, &mut kept);
    }
    let survivors = (0..kept.len())
        .map(|slot| indexes.resolve(slot))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(survivors.len(), 1);
}

fn charges_in_every_order(rows: &[Entry]) -> Vec<u64> {
    let expected = std::cell::RefCell::new(None);
    in_every_order(&mut rows.to_vec(), |kept| {
        let mut inputs = kept
            .iter()
            .map(|row| row.usage.input_tokens)
            .collect::<Vec<_>>();
        inputs.sort_unstable();
        assert_eq!(
            *expected.borrow_mut().get_or_insert_with(|| inputs.clone()),
            inputs
        );
    });
    expected.into_inner().unwrap()
}

#[test]
fn a_record_without_a_request_id_joins_only_a_parent_with_the_same_input() {
    let replay = at("a", "r1", true, 100, 10);
    let parent = at("a", "p1", false, 100, 30);
    for (input, expected) in [(100, vec![100]), (107, vec![100, 107])] {
        let record = at("a", "", false, input, 10);
        assert_eq!(
            charges_in_every_order(&[replay.clone(), record, parent.clone()]),
            expected
        );
    }
    let unlinked = at("a", "", false, 100, 11);
    assert_eq!(
        charges_in_every_order(&[replay, unlinked, parent]),
        [100, 100]
    );
}

#[test]
fn a_reused_message_id_only_drops_copies_with_the_same_input() {
    let subagent = at("a", "s", true, 9, 5);
    let replay = at("a", "r", true, 200, 2);
    let counters = |first: &str, second: &str| {
        [
            at("a", first, false, 100, 1),
            at("a", second, false, 200, 2),
            subagent.clone(),
            replay.clone(),
        ]
    };
    for (first, second) in [("p1", "p2"), ("", ""), ("p1", "")] {
        assert_eq!(
            charges_in_every_order(&counters(first, second)),
            [9, 100, 200]
        );
    }
}

#[test]
fn rewritten_parents_keep_every_input_as_evidence_for_copies() {
    let rows = [
        at("a", "p1", false, 100, 1),
        at("a", "p1", false, 150, 2),
        at("a", "p2", false, 999, 3),
        at("a", "", true, 100, 4),
    ];
    assert_eq!(charges_in_every_order(&rows), [150, 999]);
}

#[test]
fn different_outputs_alone_do_not_show_that_a_message_id_is_reused() {
    let row = |request: &str, sidechain, output, timestamp| {
        let mut row = at("a", request, sidechain, 0, timestamp);
        row.usage.output_tokens = output;
        row
    };
    let mut rows = [
        row("", false, 5, 1),
        row("p1", false, 10, 2),
        row("r1", true, 7, 3),
    ];
    in_every_order(&mut rows, |kept| assert_eq!(kept.len(), 2));
}

#[test]
fn an_unfinished_line_does_not_tie_two_responses_of_a_reused_id() {
    let line = |request: &str, sidechain, input, output, timestamp| {
        let mut row = at("a", request, sidechain, input, timestamp);
        row.usage.output_tokens = output;
        row
    };
    let mut rows = [
        line("p1", false, 0, 1, 1),
        line("p1", false, 100, 40, 2),
        line("p2", false, 0, 1, 3),
        line("p2", false, 200, 50, 4),
        line("s1", true, 0, 1, 5),
        line("s1", true, 900, 70, 6),
    ];
    assert_eq!(charges_in_every_order(&rows), [100, 200, 900]);

    for row in &mut rows[..2] {
        row.sidechain = true;
        row.request = Request::Id("copy".into());
    }
    let mut copied = rows.to_vec();
    copied.push(line("p1", false, 0, 1, 1));
    copied.push(line("p1", false, 100, 40, 2));
    let (kept, _) = super::dedupe_ordered([copied.clone()], copied.len());
    assert_eq!(kept.len(), 3);
}

#[test]
fn a_reused_message_id_without_input_counts_compares_the_timestamp() {
    let row = |request: &str, sidechain, output, timestamp| {
        let mut row = at("a", request, sidechain, 0, timestamp);
        row.usage.output_tokens = output;
        row
    };
    let mut rows = [
        row("p1", false, 5, 1),
        row("p2", false, 6, 2),
        row("s", true, 7, 3),
        row("r", true, 1, 2),
    ];
    in_every_order(&mut rows, |kept| {
        let mut outputs = kept
            .iter()
            .map(|row| row.usage.output_tokens)
            .collect::<Vec<_>>();
        outputs.sort_unstable();
        assert_eq!(outputs, [5, 6, 7]);
    });
}

#[test]
fn a_message_id_with_one_request_still_identifies_its_copies() {
    let mut empty = at("a", "", false, 0, 9);
    empty.usage = TokenUsageRaw::default();
    let rows = [
        at("a", "p", false, 100, 1),
        at("a", "p", false, 90, 1),
        empty,
        at("a", "r", true, 50_000, 2),
    ];
    assert_eq!(charges_in_every_order(&rows), [0, 100]);
}

#[test]
fn linked_copies_without_a_parent_count_once() {
    let copies = [
        at("a", "r2", true, 20, 2),
        at("b", "r2", true, 20, 0),
        at("b", "r1", true, 41, 2),
    ];
    assert_eq!(charges_in_every_order(&copies), [41]);

    let mut unlinked = copies.to_vec();
    unlinked.push(at("c", "u", true, 7, 0));
    assert_eq!(charges_in_every_order(&unlinked), [7, 41]);

    let mut counted = copies.to_vec();
    counted.push(at("a", "", false, 30, 9));
    assert_eq!(charges_in_every_order(&counted), [30]);
}

#[test]
fn the_kept_copy_has_the_most_detailed_price_and_the_first_date() {
    let plain = at("a", "r", true, 100, 1);
    let mut fast = at("b", "r", true, 100, 2);
    fast.usage.speed = Some(ccusage_core::Speed::Fast);
    in_every_order(&mut [plain.clone(), fast], |kept| {
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].usage.speed, Some(ccusage_core::Speed::Fast));
    });

    let mut longer = at("a", "r", true, 90, 1);
    longer.usage.output_tokens = 20;
    let mut priced = at("b", "r", true, 100, 2);
    priced.usage.output_tokens = 10;
    priced.priced = true;
    in_every_order(&mut [longer, priced], |kept| {
        assert_eq!(kept.len(), 1);
        assert!(kept[0].priced);
    });

    in_every_order(&mut [plain, at("b", "r", true, 100, 2)], |kept| {
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].timestamp, 1);
    });
}

#[test]
fn the_active_session_survives_dropped_copies_and_joined_records() {
    let hooked = |row: Entry| Entry { hook: true, ..row };
    for rows in [
        vec![
            at("a", "r", true, 100, 1),
            hooked(at("b", "r", true, 90, 1)),
        ],
        vec![
            hooked(at("a", "", false, 100, 10)),
            at("a", "r1", true, 100, 10),
            streamed("p1", 20, false),
        ],
    ] {
        let (kept, _) = super::dedupe_ordered([rows.clone()], rows.len());
        assert_eq!(kept.len(), 1);
        assert!(kept[0].hook);
    }
}

#[test]
fn a_response_tied_to_two_requests_joins_the_one_with_its_input() {
    let response = |input, timestamp| Entry {
        request: Request::Missing(std::num::NonZeroU64::new(1)),
        ..at("a", "", false, input, timestamp)
    };
    let mut rows = [
        response(100, 10),
        response(200, 20),
        at("a", "r1", true, 100, 10),
        at("a", "r2", true, 200, 20),
        at("a", "p1", false, 100, 30),
        at("a", "p2", false, 200, 40),
    ];
    in_every_order(&mut rows, |kept| {
        let mut inputs = kept
            .iter()
            .map(|row| row.usage.input_tokens)
            .collect::<Vec<_>>();
        inputs.sort_unstable();
        assert_eq!(inputs, [100, 200]);
    });
}

#[test]
fn replays_beside_a_record_without_a_request_id_count_with_the_parent() {
    let rows = [
        block("a", "parent", 100, false),
        block("a", "side", 100, true),
        requestless(7, false),
        block("b", "side", 100, true),
        block("b", "other", 100, true),
    ];
    let replays = |rows: &[Entry]| super::MessageIndex::new(rows.iter(), rows.len()).replays;
    assert_eq!(replays(&rows).copies, [1, 3, 4]);

    let mut unnamed = rows.to_vec();
    unnamed.push(block("c", "", 100, true));
    assert!(replays(&unnamed).copies.is_empty());
}

#[test]
fn a_replay_without_a_request_id_follows_the_copies_in_its_session() {
    let rows = [
        streamed("parent", 7, false),
        streamed("side", 7, true),
        block("b", "side", 100, true),
        Entry {
            session: Arc::from("b"),
            ..requestless(7, true)
        },
    ];
    let index = super::MessageIndex::new(rows.iter(), rows.len());
    assert_eq!(index.replays.copies, [1, 2, 3]);
    assert_eq!(charges_in_every_order(&rows), [100]);
}

#[test]
fn a_completed_response_still_wins_over_its_replays() {
    let mut rows = [
        Entry {
            timestamp: 1,
            ..streamed("first", 1, false)
        },
        Entry {
            timestamp: 2,
            ..streamed("first", 41, true)
        },
        block("a", "second", 100, true),
        block("b", "second", 100, true),
    ];
    in_every_order(&mut rows, |kept| {
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].request_id(), Some("first"));
        assert_eq!(kept[0].usage.output_tokens, 41);
    });
}
