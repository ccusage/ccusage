use super::*;

#[test]
fn repeated_copies_at_one_depth_keep_the_first_file_and_all_tiers() {
    let mut ids = StringInterner::default();
    let [root, a, b] = ["root", "a", "b"].map(|s| ids.intern(s, || ()).unwrap());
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
    let mut lineage = CodexLineage::default();
    for (id, name) in [(root, "root"), (a, "a"), (b, "b")] {
        lineage.threads.insert(id, name.into());
    }
    lineage.add_parent("a", "root");
    lineage.add_parent("b", "root");
    let mut shard = CodexDedupeMap::default();
    for (session, file_index, tier) in [
        (root, 4u32, CodexServiceTier::Standard),
        (a, 3, CodexServiceTier::Fast),
        (b, 2, CodexServiceTier::Flex),
        (a, 1, CodexServiceTier::Flex),
    ] {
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
    }
    assert_eq!(shard.other_sessions[&key].attributions.len(), 2);
    let mut requests = shard.into_usage(&lineage);
    let (_, parent) = requests.next().unwrap();
    let (_, child) = requests.next().unwrap();
    assert!(requests.next().is_none());
    assert_eq!(parent.session, root);
    assert_eq!(child.session, a);
    assert_eq!(child.file_index, 1);
    assert_eq!(child.last_activity, "1");
    assert_eq!(child.rollout_count, 3);
    assert_eq!(child.recorded_tier(), Some(CodexServiceTier::Fast));
    assert!(child.configured_tiers.is_mixed());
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
            lineage
                .threads
                .insert(session, CompactString::new(names[node]));
            let next = edges % 5;
            edges /= 5;
            if next < names.len() {
                lineage.add_parent(names[node], names[next]);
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
    lineage.threads.insert(root, "root".into());
    lineage.threads.insert(copy, "root".into());
    lineage.threads.insert(leaf, "leaf".into());
    lineage.add_parent("leaf", "unselected");
    lineage.add_parent("unselected", "root");
    assert_eq!(lineage.fork_depths(&[leaf], &[]), [0]);
    assert_eq!(lineage.fork_depths(&[leaf], &[root, copy]), [1]);
}
