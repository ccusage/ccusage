#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct AllocationTotals {
    pub calls: u64,
    pub bytes: u64,
}

#[cfg(verus_keep_ghost)]
verus! {
    spec fn capped(n: int) -> int {
        if n > u64::MAX { u64::MAX as int } else { n }
    }

    spec fn delta(end: u64, start: u64) -> int {
        if end > start { end - start } else { 0 }
    }

    spec fn merged(total: u64, reported: u64, end: u64) -> int {
        capped(total + delta(end, reported))
    }

    proof fn two_flushes_count_once(total: u64, start: u64, middle: u64, end: u64)
        requires start <= middle <= end,
        ensures
            merged(merged(total, start, middle) as u64, middle, end) == merged(total, start, end),
            merged(total, end, end) == total,
    {}
}

impl AllocationTotals {
    #[cfg_attr(verus_keep_ghost, verus_spec(diff =>
        ensures
            diff.calls == delta(self.calls, earlier.calls),
            diff.bytes == delta(self.bytes, earlier.bytes),
    ))]
    pub(crate) const fn since(self, earlier: Self) -> Self {
        Self {
            calls: self.calls.saturating_sub(earlier.calls),
            bytes: self.bytes.saturating_sub(earlier.bytes),
        }
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(sum =>
        ensures
            sum.calls == capped(self.calls + other.calls),
            sum.bytes == capped(self.bytes + other.bytes),
    ))]
    pub(crate) const fn plus(self, other: Self) -> Self {
        Self {
            calls: self.calls.saturating_add(other.calls),
            bytes: self.bytes.saturating_add(other.bytes),
        }
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(overhead =>
        ensures
            *final(reported) == end,
            final(self).calls == merged(old(self).calls, old(reported).calls, end.calls),
            final(self).bytes == merged(old(self).bytes, old(reported).bytes, end.bytes),
            overhead.calls == delta(end.calls, begin.calls),
            overhead.bytes == delta(end.bytes, begin.bytes),
            old(reported).calls <= begin.calls <= end.calls ==>
                final(self).calls == capped(old(self).calls + (begin.calls - old(reported).calls) + overhead.calls),
            old(reported).bytes <= begin.bytes <= end.bytes ==>
                final(self).bytes == capped(old(self).bytes + (begin.bytes - old(reported).bytes) + overhead.bytes),
    ))]
    pub(crate) fn record_flush(&mut self, reported: &mut Self, begin: Self, end: Self) -> Self {
        *self = self.plus(end.since(*reported));
        *reported = end;
        end.since(begin)
    }
}
