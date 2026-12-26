use std::sync::Arc;

use ccusage_core::{TimestampMs, TokenUsageRaw};

use super::{DedupEntry, DedupeIndexes, Request, merge_slots, push_deduped_entry};

struct Entry {
    message: Option<&'static str>,
    timestamp: i64,
    session: Arc<str>,
    sidechain: bool,
    request: Request,
    usage: TokenUsageRaw,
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

    fn records_cost(&self) -> bool {
        false
    }
}

fn entry(session: &str, sidechain: bool, input_tokens: u64) -> Entry {
    Entry {
        message: Some("msg"),
        timestamp: 0,
        session: Arc::from(session),
        sidechain,
        request: Request::Missing(None),
        usage: TokenUsageRaw {
            input_tokens,
            ..TokenUsageRaw::default()
        },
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
            block("b", "child", 60, true),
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
    use std::hash::BuildHasher;

    let mut messages = super::FxHashMap::default();
    let mut indexes = DedupeIndexes::default();
    let mut rows = vec![entry("a", false, 12)];
    let hash = messages.hasher().hash_one("another");
    messages.insert(hash, super::Message::Single(0));
    let other = |tokens| Entry {
        message: Some("another"),
        ..entry("a", false, tokens)
    };

    super::push_message(other(24), &mut messages, &mut indexes, &mut rows);
    super::push_message(other(36), &mut messages, &mut indexes, &mut rows);

    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].usage.input_tokens, 12);
    assert_eq!(rows[1].usage.input_tokens, 36);

    push_deduped_entry(entry("a", false, 48), &mut indexes, &mut rows);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].usage.input_tokens, 48);
    assert_eq!(rows[1].usage.input_tokens, 36);
}
