#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Default)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct CodexFileOccurrences {
    total: u32,
    recordless: u32,
}

#[cfg_attr(verus_keep_ghost, verus_spec(next =>
    requires old(counts).recordless <= old(counts).total,
    ensures
        final(counts).recordless <= final(counts).total,
        next.is_none() == (old(counts).total == u32::MAX),
        next.is_none() ==> *final(counts) == *old(counts),
        next.is_some() ==> next.unwrap().0 == old(counts).recordless
            && next.unwrap().1 == old(counts).total + 1
            && next.unwrap().1 == final(counts).total
            && next.unwrap().0 < next.unwrap().1
            && final(counts).recordless == old(counts).recordless + (if recorded { 0u32 } else { 1u32 }),
))]
pub(crate) const fn record_occurrence(
    counts: &mut CodexFileOccurrences,
    recorded: bool,
) -> Option<(u32, u32)> {
    if counts.total == u32::MAX {
        return None;
    }
    let occurrence = counts.recordless;
    counts.total += 1;
    if !recorded {
        counts.recordless += 1;
    }
    Some((occurrence, counts.total))
}

#[cfg_attr(verus_keep_ghost, verus_spec(pairs =>
    ensures
        pairs <= named,
        pairs <= recordless,
        named + recordless >= largest ==> named + recordless - pairs >= largest,
        largest >= named + recordless ==> pairs == 0,
        pairs == named || pairs == recordless || named + recordless - pairs <= largest,
))]
pub(crate) const fn paired_copies(named: u32, recordless: u32, largest: u32) -> u32 {
    let distinct = largest.saturating_sub(named);
    let candidates = recordless.saturating_sub(distinct);
    if candidates > named {
        named
    } else {
        candidates
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_occurrence_after_the_last_representable_count_is_rejected() {
        for recorded in [true, false] {
            let mut counts = CodexFileOccurrences {
                total: u32::MAX - 1,
                recordless: u32::MAX - 1,
            };
            assert_eq!(
                record_occurrence(&mut counts, recorded),
                Some((u32::MAX - 1, u32::MAX))
            );
            assert_eq!(record_occurrence(&mut counts, recorded), None);
            assert_eq!(counts.total, u32::MAX);
            assert_eq!(counts.recordless, u32::MAX - u32::from(recorded));
        }
    }

    #[test]
    fn pairs_as_many_copies_as_the_largest_rollout_allows() {
        for named in [0, 1, 2, u32::MAX] {
            for anonymous in [0, 1, 3, u32::MAX] {
                for largest in [0, 1, 2, 4, u32::MAX] {
                    let pairs = paired_copies(named, anonymous, largest);
                    let available = u64::from(named) + u64::from(anonymous);
                    let retained = largest.max(named).max(anonymous);
                    assert_eq!(
                        available - u64::from(pairs),
                        u64::from(retained).min(available)
                    );
                }
            }
        }
    }
}
