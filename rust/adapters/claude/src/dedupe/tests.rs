use std::sync::Arc;

use ccusage_core::{TimestampMs, TokenUsageRaw};

use super::{DedupEntry, DedupeIndexes, Request, merge_slots, push_deduped_entry};

struct Entry {
    session: Arc<str>,
    sidechain: bool,
    request: Request,
    usage: TokenUsageRaw,
}

impl DedupEntry for Entry {
    fn timestamp(&self) -> TimestampMs {
        TimestampMs::from_millis(0)
    }

    fn session_id(&self) -> &str {
        &self.session
    }

    fn owned_session_id(&self) -> Arc<str> {
        Arc::clone(&self.session)
    }

    fn message_id(&self) -> Option<&str> {
        Some("msg")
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
