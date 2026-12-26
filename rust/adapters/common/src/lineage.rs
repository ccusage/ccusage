use std::hash::Hash;

use ccusage_core::fast::FxHashMap;

/// Resolve each reachable node once. A cycle shares one value. Nodes leading
/// into it inherit that value just as they would a resolved parent's value.
pub fn fold_parents<K: Copy + Eq + Hash, V: Copy>(
    starts: impl IntoIterator<Item = K>,
    mut parent: impl FnMut(K) -> Option<K>,
    inherit: impl Fn(K, Option<V>) -> V,
    cycle: impl Fn(&[K]) -> V,
) -> FxHashMap<K, V> {
    let mut resolved = FxHashMap::default();
    let mut positions = FxHashMap::default();
    let mut path = Vec::new();
    for mut node in starts {
        let mut previous = loop {
            if let Some(&value) = resolved.get(&node) {
                break Some(value);
            }
            if let Some(offset) = positions.insert(node, path.len()) {
                let value = cycle(&path[offset..]);
                for member in path.drain(offset..) {
                    positions.remove(&member);
                    resolved.insert(member, value);
                }
                break Some(value);
            }
            path.push(node);
            let Some(next) = parent(node) else {
                break None;
            };
            node = next;
        };
        for child in path.drain(..).rev() {
            positions.remove(&child);
            let value = inherit(child, previous);
            resolved.insert(child, value);
            previous = Some(value);
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_shared_path_is_read_once_without_recursion() {
        let mut reads = 0;
        let size = 20_000usize;
        let counts = fold_parents(
            (0..size).rev().chain([size, size + 1]),
            |node| {
                reads += 1;
                node.min(size).checked_sub(1)
            },
            |_, previous| previous.unwrap_or(0) + 1,
            |_| unreachable!(),
        );
        assert_eq!(reads, size + 2);
        assert_eq!(counts[&0], 1);
        assert_eq!(counts[&size], size + 1);
        assert_eq!(counts[&(size + 1)], size + 1);
    }

    #[test]
    fn only_the_repeated_suffix_belongs_to_the_cycle() {
        let links = [Some(1), Some(2), Some(3), Some(2), Some(1), Some(5), None];
        let distance = fold_parents(
            [0, 4, 5, 6],
            |node| links[node],
            |_, parent| parent.map(|depth: usize| depth + 1).unwrap_or(10),
            |cycle| {
                assert!(cycle == [2, 3] || cycle == [5]);
                0
            },
        );
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6].map(|i| distance[&i]),
            [2, 1, 0, 0, 2, 0, 10]
        );
    }
}
