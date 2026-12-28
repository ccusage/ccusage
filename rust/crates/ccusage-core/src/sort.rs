use std::cmp::Ordering;

/// Stable sort that shares one sort instantiation across every caller.
///
/// `slice::sort_by` compiles the whole sort again for each element type and
/// comparator. Use this for sorts over report rows, sessions, models and other
/// short lists. For usage rows see [`by_timestamp`] and [`by_timestamp_then`].
/// Keep `slice::sort_by` for discovered files and per-record sorts, where the
/// indirect comparator and the extra position vector cost measurable time.
pub fn stable_by<T>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    let order = sorted_order(items.len(), &mut |left, right| {
        compare(&items[left], &items[right])
    });
    apply_order(items, order);
}

/// [`stable_by`] keyed by `key`.
pub fn stable_by_key<T, K: Ord>(items: &mut [T], mut key: impl FnMut(&T) -> K) {
    stable_by(items, |left, right| key(left).cmp(&key(right)));
}

/// Stably orders usage rows by time without sorting full rows in scratch space.
pub fn by_timestamp<T>(items: &mut [T], timestamp: impl Fn(&T) -> crate::TimestampMs) {
    if items.is_sorted_by_key(&timestamp) {
        return;
    }
    if items.is_sorted_by(|a, b| timestamp(a) > timestamp(b)) {
        items.reverse();
        return;
    }
    // NOTE(2026-12-28): A timestamp is cheap to read. Caching it keeps full entries out of the sort buffer.
    items.sort_by_cached_key(timestamp);
}

/// Orders usage rows by time, comparing secondary keys only within a timestamp.
pub fn by_timestamp_then<T>(
    items: &mut [T],
    timestamp: impl Fn(&T) -> crate::TimestampMs,
    mut compare: impl FnMut(&T, &T) -> Ordering,
) {
    by_timestamp(items, &timestamp);
    for group in items.chunk_by_mut(|a, b| timestamp(a) == timestamp(b)) {
        if group.len() > 1 {
            group.sort_by(&mut compare);
        }
    }
}

#[inline(never)]
fn sorted_order(len: usize, compare: &mut dyn FnMut(usize, usize) -> Ordering) -> Vec<usize> {
    let mut order = (0..len).collect::<Vec<_>>();
    order.sort_by(|&left, &right| compare(left, right));
    order
}

fn apply_order<T>(items: &mut [T], mut order: Vec<usize>) {
    for start in 0..order.len() {
        let mut position = start;
        loop {
            let source = order[position];
            order[position] = position;
            if source == start || source == position {
                break;
            }
            items.swap(position, source);
            position = source;
        }
    }
}

#[cfg(test)]
mod tests;
