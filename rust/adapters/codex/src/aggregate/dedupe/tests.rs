use std::hash::BuildHasher;

use super::LineageOrder::Discovery;
use super::*;

#[test]
fn copies_of_one_session_keep_the_last_discovered_thread() {
    let mut ids = StringInterner::default();
    let root = ids.intern("root", || ()).unwrap();
    let copy = ids.intern("copy", || ()).unwrap();
    for order in [[0, 1], [1, 0]] {
        let mut lineage = CodexLineage::default();
        lineage.add_thread(Discovery(0), root, "root");
        lineage.add_parent(Discovery(1), "child", "root");
        for index in order {
            lineage.add_thread(
                Discovery(index),
                copy,
                if index == 0 { "other" } else { "child" },
            );
        }
        assert_eq!(lineage.fork_depths(&[root, copy], &[]), [0, 1]);
    }
}

#[test]
fn conflicting_parent_metadata_uses_the_first_rollout_in_discovery_order() {
    let event = |session: &str| CodexTokenUsageEvent {
        session_id: session.into(),
        response_id: None,
        record_response_id: None,
        timestamp: crate::TimestampMs::UNIX_EPOCH,
        last_activity: "1970-01-01T00:00:00Z".into(),
        model: "model".into(),
        input_tokens: 23,
        cached_input_tokens: 0,
        cache_creation_tokens: 0,
        output_tokens: 7,
        reasoning_output_tokens: 0,
        total_tokens: 30,
        is_fallback_model: false,
        service_tier: None,
    };
    for order in [[0, 1, 2], [2, 1, 0]] {
        let seen = CodexDedupe::with_shards(1, None);
        for index in order {
            let (session, thread, parent) = [
                ("first", "root", None),
                ("second", "child", Some("root")),
                ("third", "child", Some("unrelated")),
            ][index];
            let mut provenance = CodexEventProvenance::new(index, None);
            seen.record(&event(session), &mut provenance).unwrap();
            seen.record_lineage(
                &provenance,
                &CodexSessionMetadata {
                    session_id: Some(thread.into()),
                    lineage_parent_id: parent.map(str::to_string),
                    ..Default::default()
                },
                false,
            )
            .unwrap();
        }
        seen.record_lineage_edges(&[("child".into(), "excluded".into())])
            .unwrap();
        let groups = seen
            .fold(
                &SharedArgs::default(),
                AgentReportKind::Session,
                WeekDay::Monday,
            )
            .unwrap();
        assert_eq!(
            groups.values().map(|group| group.total_tokens).sum::<u64>(),
            60,
            "{order:?}"
        );
    }
}

#[test]
fn repeated_copies_at_one_depth_keep_the_first_file_and_all_tiers() {
    let mut ids = StringInterner::default();
    let root = ids.intern("root", || ()).unwrap();
    let key = CodexUsageKey {
        timestamp: crate::TimestampMs::UNIX_EPOCH,
        model: ids.intern("model", || ()).unwrap(),
        usage: crate::CodexRawUsage {
            input_tokens: 100,
            total_tokens: 100,
            ..Default::default()
        },
        occurrence: 0,
    };
    for linked in [false, true] {
        for width in [2, 8, 9, 512] {
            let mut lineage = CodexLineage::default();
            lineage.add_thread(Discovery(0), root, "root");
            let mut shard = CodexDedupeMap::default();
            let mut add = |session, file_index: u32, tier| {
                shard.record_legacy(
                    key,
                    CodexAttribution {
                        session,
                        file_index,
                        service_tier: Some(tier),
                        reported_tier: Some(tier),
                        rollout_count: file_index,
                        configured_tiers: Some(tier).into(),
                        is_fallback: false,
                        last_activity: file_index.to_string().into(),
                    },
                );
            };
            add(root, width + 2, CodexServiceTier::Standard);
            for i in 0..width {
                let name = format!("child-{i}");
                let id = ids.intern(&name, || ()).unwrap();
                lineage.add_thread(Discovery(0), id, &name);
                if linked {
                    lineage.add_parent(Discovery(0), &name, "root");
                }
                add(id, i + 2, CodexServiceTier::Fast);
            }
            let first = ids.intern("child-0", || ()).unwrap();
            add(first, 1, CodexServiceTier::Flex);
            assert_eq!(
                shard.other_sessions[&key].len(),
                usize::try_from(width).unwrap()
            );
            let mut requests = shard.into_usage(&lineage);
            if linked {
                assert_eq!(requests.next().unwrap().1.session, root);
            }
            let (_, merged) = requests.next().unwrap();
            assert!(requests.next().is_none());
            assert_eq!(merged.session, first);
            assert_eq!(merged.file_index, 1);
            assert_eq!(merged.last_activity, "1");
            assert_eq!(
                merged.rollout_count,
                if linked { width + 1 } else { width + 2 }
            );
            let tier = if linked {
                CodexServiceTier::Fast
            } else {
                CodexServiceTier::Standard
            };
            assert_eq!(merged.recorded_tier(), Some(tier));
            assert!(merged.configured_tiers.is_mixed());
        }
    }
}

#[test]
fn depths_count_distinct_participating_ancestors_once() {
    let mut ids = StringInterner::default();
    let sessions = ["a", "b", "c", "d"].map(|s| ids.intern(s, || ()).unwrap());
    let names = ["a", "b", "c", "d"];
    let missing = ids.intern("unknown", || ()).unwrap();

    for graph in 0..5usize.pow(4) {
        let mut lineage = CodexLineage::default();
        let mut edges = graph;
        let parents = sessions.map(|session| {
            let node = session.index();
            lineage.add_thread(Discovery(0), session, names[node]);
            let next = edges % 5;
            edges /= 5;
            if next < names.len() {
                lineage.add_parent(Discovery(0), names[node], names[next]);
            }
            next
        });

        for mask in 0..16usize {
            let mut selected = vec![missing];
            let mut related = Vec::new();
            for (index, session) in sessions.into_iter().enumerate() {
                if mask & (1 << index) != 0 {
                    selected.push(session);
                    if index % 2 == 0 {
                        related.push(session);
                    }
                }
            }
            let expected = selected
                .iter()
                .map(|session| {
                    let mut seen = [false; 4];
                    let mut node = session.index();
                    while let Some(&parent) = parents.get(node) {
                        if parent >= 4 || seen[parent] {
                            break;
                        }
                        seen[parent] = true;
                        node = parent;
                    }
                    seen.into_iter()
                        .enumerate()
                        .filter(|(i, ancestor)| *ancestor && mask & (1 << i) != 0)
                        .count()
                })
                .collect::<Vec<_>>();
            assert_eq!(
                lineage.fork_depths(&selected, &related),
                expected,
                "graph {parents:?}, mask {mask}"
            );
        }
    }
}

#[test]
fn a_paired_ancestor_counts_once_even_with_a_second_rollout() {
    let mut ids = StringInterner::default();
    let [root, copy, leaf] = ["a", "copy", "b"].map(|s| ids.intern(s, || ()).unwrap());
    let mut lineage = CodexLineage::default();
    lineage.add_thread(Discovery(0), root, "root");
    lineage.add_thread(Discovery(0), copy, "root");
    lineage.add_thread(Discovery(0), leaf, "leaf");
    lineage.add_parent(Discovery(0), "leaf", "unselected");
    lineage.add_parent(Discovery(0), "unselected", "root");
    assert_eq!(lineage.fork_depths(&[leaf], &[]), [0]);
    assert_eq!(lineage.fork_depths(&[leaf], &[root, copy]), [1]);
}

#[test]
fn recorded_signatures_preserve_every_counter_and_the_original_hash() {
    let model = StringInterner::default().intern("model", || ()).unwrap();
    let max = u64::from(u32::MAX);
    let edge = crate::CodexRawUsage {
        input_tokens: max,
        cached_input_tokens: max,
        cache_creation_tokens: max,
        output_tokens: max,
        reasoning_output_tokens: max,
        total_tokens: max,
    };
    let wide = max + 1;
    let cases = [
        crate::CodexRawUsage::default(),
        crate::CodexRawUsage {
            input_tokens: 23,
            output_tokens: 7,
            total_tokens: 31,
            ..Default::default()
        },
        edge,
        crate::CodexRawUsage {
            input_tokens: wide,
            ..edge
        },
        crate::CodexRawUsage {
            cached_input_tokens: wide,
            ..edge
        },
        crate::CodexRawUsage {
            cache_creation_tokens: wide,
            ..edge
        },
        crate::CodexRawUsage {
            output_tokens: wide,
            ..edge
        },
        crate::CodexRawUsage {
            reasoning_output_tokens: wide,
            ..edge
        },
        crate::CodexRawUsage {
            total_tokens: wide,
            ..edge
        },
        crate::CodexRawUsage {
            input_tokens: u64::MAX,
            output_tokens: 1,
            total_tokens: u64::MAX,
            ..edge
        },
    ];
    let mut stored = FxHashSet::default();
    for (i, usage) in cases.into_iter().enumerate() {
        for occurrence in [0, u32::MAX] {
            let original = CodexUsageKey {
                timestamp: crate::TimestampMs::UNIX_EPOCH,
                model,
                usage,
                occurrence,
            };
            let key = RecordedKey::new(original);
            assert_eq!(key.signature(), original);
            assert_eq!(
                matches!(key, RecordedKey::Inline { .. }),
                i < 3 && occurrence == 0
            );
            assert_eq!(
                stored.hasher().hash_one(original),
                stored.hasher().hash_one(&key)
            );
            assert!(stored.insert(key));
            assert!(stored.contains(&RecordedKey::new(original)));
        }
    }
}

#[test]
fn distinct_recorded_totals_survive_deduplication_and_pair_with_legacy_copies() {
    let seen = CodexDedupe::with_shards(1, None);
    let mut event = CodexTokenUsageEvent {
        session_id: "parent".into(),
        response_id: None,
        record_response_id: None,
        timestamp: crate::TimestampMs::UNIX_EPOCH,
        last_activity: "1970-01-01T00:00:00Z".into(),
        model: "model".into(),
        input_tokens: 23,
        cached_input_tokens: 3,
        cache_creation_tokens: 2,
        output_tokens: 7,
        reasoning_output_tokens: 1,
        total_tokens: 30,
        is_fallback_model: false,
        service_tier: None,
    };
    let totals = [30, 31, u64::from(u32::MAX) + 31];
    for (file, id) in [(0, Some("request")), (1, None), (2, Some("request"))] {
        let mut provenance = CodexEventProvenance::new(file, None);
        event.record_response_id = id.map(Arc::from);
        for total in totals {
            event.total_tokens = total;
            seen.record(&event, &mut provenance).unwrap();
        }
    }
    let shard = seen
        .shards
        .into_iter()
        .next()
        .unwrap()
        .into_inner()
        .unwrap();
    let mut kept = shard
        .into_usage(&CodexLineage::default())
        .map(|(key, _)| key.usage.total_tokens)
        .collect::<Vec<_>>();
    kept.sort_unstable();
    assert_eq!(kept, totals);
}
