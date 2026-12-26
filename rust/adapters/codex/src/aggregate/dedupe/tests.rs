use super::*;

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
