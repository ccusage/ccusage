#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(covered =>
    ensures
        covered >= counted,
        current <= previous ==> covered == counted,
        current > previous && counted + current <= u64::MAX + previous ==>
            covered + previous == counted + current,
        counted + current > u64::MAX + previous ==> covered == u64::MAX,
))]
pub(crate) const fn count_requests(counted: u64, previous: u64, current: u64) -> u64 {
    counted.saturating_add(current.saturating_sub(previous))
}

#[cfg_attr(verus_keep_ghost, verus_spec(remaining =>
    ensures
        *final(total) == (if session > *old(total) { session } else { *old(total) }),
        *old(attributed) + delta <= u64::MAX ==>
            *final(attributed) == *old(attributed) + delta,
        *old(attributed) + delta > u64::MAX ==> *final(attributed) == u64::MAX,
        *old(attributed) + delta + receipts <= *final(total) ==>
            *old(attributed) + delta + receipts + remaining == *final(total),
        *old(attributed) + delta + receipts > *final(total) ==> remaining == 0,
))]
pub(crate) const fn unexplained_credits(
    total: &mut u64,
    attributed: &mut u64,
    session: u64,
    delta: u64,
    receipts: u64,
) -> u64 {
    if session > *total {
        *total = session;
    }
    *attributed = attributed.saturating_add(delta);
    total.saturating_sub(*attributed).saturating_sub(receipts)
}

#[cfg_attr(verus_keep_ghost, verus_spec(gap =>
    ensures
        *old(reported) + gap == *final(reported),
        *final(reported) == (if lasting > *old(reported) { lasting } else { *old(reported) }),
))]
pub(crate) const fn claim_gap(reported: &mut u64, lasting: u64) -> u64 {
    let gap = lasting.saturating_sub(*reported);
    *reported += gap;
    gap
}
