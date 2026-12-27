#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Permission to start readers for a batch or a stream of discovered files.
///
/// ```compile_fail,E0382
/// use ccusage_adapter_common::ReadWorkers;
/// fn duplicate(plan: ReadWorkers) -> (ReadWorkers, ReadWorkers) { (plan, plan) }
/// ```
#[derive(Debug)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct ReadWorkers(usize);

/// One background reader. Starting the thread consumes its slot.
///
/// ```compile_fail,E0382
/// use ccusage_adapter_common::ReadSlot;
/// fn reuse(slot: ReadSlot) {
///     std::thread::scope(|scope| {
///         slot.spawn(scope, || ());
///         slot.spawn(scope, || ());
///     });
/// }
/// ```
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct ReadSlot(());

#[cfg(verus_keep_ghost)]
verus! {
    impl ReadWorkers {
        pub closed spec fn width(self) -> usize { self.0 }
    }
}

impl ReadWorkers {
    pub const fn count(&self) -> usize {
        self.0
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(slot =>
        ensures
            slot.is_some() == (old(self).width() > 0),
            final(self).width() + (if slot.is_some() { 1int } else { 0int }) == old(self).width(),
    ))]
    pub const fn take_slot(&mut self) -> Option<ReadSlot> {
        if self.0 == 0 {
            return None;
        }
        self.0 -= 1;
        Some(ReadSlot(()))
    }
}

/// A known batch stays inline if one worker suffices. An open stream
/// can overlap its producer with one reader.
#[cfg_attr(verus_keep_ghost, verus_spec(pool =>
    ensures
        pool.is_some() == (!single_thread && available > 0
            && (items.is_none() || (items.unwrap() > 1 && available > 1))),
        pool.is_some() ==> 0 < pool.unwrap().width() <= available,
        pool.is_some() && items.is_none() ==> pool.unwrap().width() == available,
        pool.is_some() && items.is_some() ==> {
            let n = pool.unwrap().width();
            &&& 1 < n <= items.unwrap()
            &&& (n == items.unwrap() || n == available)
        },
))]
pub const fn plan_reads(
    single_thread: bool,
    available: usize,
    items: Option<usize>,
) -> Option<ReadWorkers> {
    if single_thread || available == 0 {
        return None;
    }
    match items {
        Some(len) if len <= 1 || available == 1 => None,
        Some(len) if len < available => Some(ReadWorkers(len)),
        _ => Some(ReadWorkers(available)),
    }
}

// NOTE(2026-12-26): A reader per tiny log makes thread startup dominate mixed reports. Keep enough readers for both large files and large numbers of small files.
#[cfg_attr(verus_keep_ghost, verus_spec(n =>
    ensures
        n <= limit && n <= files,
        (n == 0) == (limit == 0 || files == 0),
        n < limit && n < files ==> n * 16 >= files && n * 524_288 >= bytes,
        n > 0 ==> (n - 1) * 16 < files || (n - 1) * 524_288 < bytes,
))]
pub(crate) const fn file_workers(limit: usize, files: usize, bytes: u64) -> usize {
    let cap = if files < limit { files } else { limit };
    if cap == 0 {
        return 0;
    }
    let by_count = 1 + (files - 1) / 16;
    let by_size = if bytes == 0 {
        0
    } else {
        1 + (bytes - 1) / 524_288
    };
    if by_count >= cap || by_size >= cap as u64 {
        cap
    } else if by_size > by_count as u64 {
        by_size as usize
    } else {
        by_count
    }
}

// NOTE(2026-12-26): Each JSON reader holds a complete document alongside the decoded rows. Aim for 32 MiB of input across readers while keeping eight readers for CPU-intensive parsing.
#[cfg_attr(verus_keep_ghost, verus_spec(n =>
    ensures
        n <= limit,
        limit <= 8 ==> n == limit,
        limit > 8 ==> n >= 8,
        (files == 0 || bytes == 0) ==> n == limit,
        files > 0 && bytes > 0 && n > 8 ==> (n - 1) * bytes < 33_554_432 * files,
        n < limit ==> n * bytes >= 33_554_432 * files,
))]
#[cfg_attr(verus_keep_ghost, verifier::nonlinear)]
pub(crate) const fn document_workers(limit: usize, files: usize, bytes: u64) -> usize {
    if limit <= 8 || files == 0 || bytes == 0 {
        return limit;
    }
    let budget = 32 * 1024 * 1024 * files as u128;
    let readers = 1 + (budget - 1) / bytes as u128;
    if readers >= limit as u128 {
        limit
    } else if readers < 8 {
        8
    } else {
        readers as usize
    }
}

// NOTE(2026-11-21, #2476): Codex parsing gets faster with every core on 2-, 4- and 12-core machines, but on a 32-vCPU box it stops at about 22 parsers, and 32 parsers only add 23-29% CPU. Above 16 cores use 16 parsers, or two thirds of the cores once that is more (25 cores and up), until the contention past that point is understood.
#[cfg_attr(verus_keep_ghost, verus_spec(workers =>
    ensures
        workers <= available,
        available <= 16 ==> workers == available,
        available > 16 ==> workers >= 16 && workers * 3 >= available * 2
            && (workers == 16 || workers * 3 < available * 2 + 3),
))]
pub(crate) const fn grouped_workers(available: usize) -> usize {
    let scaled = available - available / 3;
    if available <= 16 {
        available
    } else if scaled < 16 {
        16
    } else {
        scaled
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(wake =>
    ensures
        wake == (waiting > 0 && pending > 0 &&
            (waiting >= spawned || pending > 4 * (spawned - waiting))),
))]
pub(crate) const fn wake_path_reader(spawned: usize, waiting: usize, pending: usize) -> bool {
    waiting != 0 && pending != 0 && (waiting >= spawned || (pending - 1) / 4 >= spawned - waiting)
}

#[cfg(test)]
mod tests {
    use super::plan_reads;

    #[test]
    fn path_readers_wake_for_an_idle_pool_and_a_growing_backlog() {
        assert!(!super::wake_path_reader(8, 0, 100));
        assert!(super::wake_path_reader(8, 8, 1));
        assert!(!super::wake_path_reader(8, 7, 1));
        assert!(!super::wake_path_reader(8, 6, 8));
        assert!(super::wake_path_reader(8, 6, 9));
    }

    #[test]
    fn dropping_a_slot_does_not_replenish_the_plan() {
        let mut readers = plan_reads(false, 4, Some(2)).unwrap();
        for remaining in [1, 0] {
            assert!(readers.take_slot().is_some());
            assert_eq!(readers.count(), remaining);
        }
        assert!(readers.take_slot().is_none());
        assert!(readers.take_slot().is_none());
        assert_eq!(readers.count(), 0);
    }

    #[test]
    fn only_parallel_streams_can_use_a_single_background_reader() {
        for available in [0, 1, 2, 8, usize::MAX] {
            for items in [None, Some(0), Some(1), Some(3), Some(usize::MAX)] {
                assert!(plan_reads(true, available, items).is_none());
                let count = plan_reads(false, available, items).map(|plan| plan.count());
                let expected = match items {
                    None => (available > 0).then_some(available),
                    Some(len) => Some(len.min(available)).filter(|n| *n > 1),
                };
                assert_eq!(count, expected);
            }
        }
    }
}
