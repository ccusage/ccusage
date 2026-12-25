#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Permission to start readers for a batch or a stream of discovered files.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct ReadWorkers(usize);

#[cfg(verus_keep_ghost)]
verus! {
    impl ReadWorkers {
        pub closed spec fn width(self) -> usize { self.0 }
    }
}

impl ReadWorkers {
    pub const fn count(self) -> usize {
        self.0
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

#[cfg(test)]
mod tests {
    use super::{ReadWorkers, plan_reads};

    #[test]
    fn only_parallel_streams_can_use_a_single_background_reader() {
        for available in [0, 1, 2, 8, usize::MAX] {
            for items in [None, Some(0), Some(1), Some(3), Some(usize::MAX)] {
                assert!(plan_reads(true, available, items).is_none());
                let count = plan_reads(false, available, items).map(ReadWorkers::count);
                let expected = match items {
                    None => (available > 0).then_some(available),
                    Some(len) => Some(len.min(available)).filter(|n| *n > 1),
                };
                assert_eq!(count, expected);
            }
        }
    }
}
