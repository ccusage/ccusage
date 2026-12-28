use std::{collections::hash_map::Entry, hash::Hash};

use ccusage_core::fast::{FxHashMap, FxHashSet};

/// Marks the first occurrence of each key so the keys can borrow from the rows until compaction.
pub fn first_occurrences<K: Eq + Hash>(
    keys: impl Iterator<Item = K>,
    capacity: usize,
) -> Vec<bool> {
    let mut seen = FxHashSet::default();
    seen.reserve(capacity);
    let mut keep = Vec::with_capacity(capacity);
    keep.extend(keys.map(|key| seen.insert(key)));
    keep
}

pub fn dedupe_first_wins<T, K: Eq + Hash + ?Sized>(
    mut records: Vec<T>,
    key: impl FnMut(&T) -> &K,
) -> Vec<T> {
    let mut keep = first_occurrences(records.iter().map(key), records.len()).into_iter();
    records.retain(|_| keep.next().expect("one flag per record"));
    records
}

pub fn dedupe_last_wins<T, K: Eq + Hash + ?Sized>(
    mut records: Vec<T>,
    key: impl FnMut(&T) -> &K,
) -> Vec<T> {
    let mut keep = first_occurrences(records.iter().rev().map(key), records.len());
    records.retain(|_| keep.pop().expect("one flag per record"));
    records
}

pub fn dedupe_preferred<T, K: Eq + Hash>(
    records: impl IntoIterator<Item = T>,
    mut key: impl FnMut(&T) -> K,
    mut prefer: impl FnMut(&T, &T) -> bool,
) -> Vec<T> {
    let iter = records.into_iter();
    let hint = iter.size_hint().0;
    let mut positions = FxHashMap::<K, usize>::default();
    positions.reserve(hint);
    let mut kept = Vec::with_capacity(hint);
    for record in iter {
        match positions.entry(key(&record)) {
            Entry::Vacant(position) => {
                position.insert(kept.len());
                kept.push(record);
            }
            Entry::Occupied(position) => {
                let previous = &mut kept[*position.get()];
                if prefer(&record, previous) {
                    *previous = record;
                }
            }
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    #[test]
    fn marks_the_first_occurrence_across_empty_and_overlapping_batches() {
        let batches = [vec!["b", "a"], vec![], vec!["a", "c", "b"], vec!["a"]];
        assert_eq!(
            super::first_occurrences(batches.iter().flatten(), 6),
            [true, true, false, true, false, false]
        );
        assert!(super::first_occurrences(std::iter::empty::<&str>(), 0).is_empty());
    }

    #[test]
    fn keeps_the_original_buffer_and_borrows_keys_that_cannot_be_cloned() {
        #[derive(Eq, Hash, PartialEq)]
        struct Id(u8);

        for last in [false, true] {
            let records = vec![(Id(1), 0), (Id(2), 1), (Id(1), 2), (Id(1), 3)];
            let original = records.as_ptr();
            let kept = if last {
                super::dedupe_last_wins(records, |row| &row.0)
            } else {
                super::dedupe_first_wins(records, |row| &row.0)
            };
            assert_eq!(kept.as_ptr(), original);
            let positions: Vec<_> = kept.into_iter().map(|(_, i)| i).collect();
            assert_eq!(positions, if last { [1, 3] } else { [0, 1] });
        }
    }

    #[test]
    fn first_wins_preserves_the_order_of_surviving_records() {
        let records = [(2, "first"), (1, "one"), (2, "last"), (3, "three")];
        assert_eq!(
            super::dedupe_first_wins(records.to_vec(), |record| &record.0),
            [(2, "first"), (1, "one"), (3, "three")]
        );
    }

    #[test]
    fn last_wins_preserves_the_order_of_surviving_records() {
        let records = [(2, "first"), (1, "one"), (2, "last"), (3, "three")];
        assert_eq!(
            super::dedupe_last_wins(records.to_vec(), |record| &record.0),
            [(1, "one"), (2, "last"), (3, "three")]
        );
    }
}
