#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Allocator calls made on one thread since it started.
///
/// Only successful calls count, and `dealloc` is forwarded without counting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct Stats {
    /// Successful `alloc` and `alloc_zeroed` calls.
    pub allocations: u64,
    /// Successful `realloc` calls.
    pub reallocations: u64,
    /// Bytes requested by allocations plus the growth of reallocated blocks.
    pub bytes_allocated: u64,
}

impl Stats {
    pub(crate) const ZERO: Self = Self {
        allocations: 0,
        reallocations: 0,
        bytes_allocated: 0,
    };

    #[cfg_attr(verus_keep_ghost, verus_spec(
        ensures
            final(self).allocations == if previous.is_some() || old(self).allocations == u64::MAX {
                old(self).allocations as int
            } else { old(self).allocations + 1 },
            final(self).reallocations == if previous.is_none() || old(self).reallocations == u64::MAX {
                old(self).reallocations as int
            } else { old(self).reallocations + 1 },
            {
                let prior = if previous.is_some() { previous.unwrap() } else { 0u64 };
                let growth = if size > prior { size - prior } else { 0int };
                let bytes = old(self).bytes_allocated + growth;
                final(self).bytes_allocated == if bytes > u64::MAX { u64::MAX as int } else { bytes }
            },
    ))]
    pub(crate) const fn record(&mut self, previous: Option<u64>, size: u64) {
        let growth = if let Some(old_size) = previous {
            self.reallocations = self.reallocations.saturating_add(1);
            size.saturating_sub(old_size)
        } else {
            self.allocations = self.allocations.saturating_add(1);
            size
        };
        self.bytes_allocated = self.bytes_allocated.saturating_add(growth);
    }
}
