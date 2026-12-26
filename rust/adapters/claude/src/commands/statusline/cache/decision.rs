#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum CacheCheck {
    Interval(u64),
    WriterBusy,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum CacheDecision {
    Reuse,
    Refresh,
    CheckOwner(u32),
}

#[cfg(verus_keep_ghost)]
verus! {
    spec fn permits_age(last_update: u64, now: u64, check: CacheCheck) -> bool {
        match check {
            CacheCheck::WriterBusy => true,
            CacheCheck::Interval(seconds) =>
                seconds > 0 && now < last_update + seconds * 1000 && now < last_update + u64::MAX,
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(action =>
    ensures
        (!has_output || changed || now < last_update) ==> action == CacheDecision::Refresh,
        action == CacheDecision::Reuse <==>
            (has_output && !changed && last_update <= now && permits_age(last_update, now, check)),
        forall |id: u32| action == CacheDecision::CheckOwner(id) <==>
            (has_output && !changed && last_update <= now && !permits_age(last_update, now, check)
                && updating && pid == Some(id)),
))]
pub(crate) const fn decide(
    has_output: bool,
    last_update: u64,
    now: u64,
    check: CacheCheck,
    changed: bool,
    updating: bool,
    pid: Option<u32>,
) -> CacheDecision {
    if !has_output || changed || now < last_update {
        return CacheDecision::Refresh;
    }
    let CacheCheck::Interval(seconds) = check else {
        return CacheDecision::Reuse;
    };
    if now - last_update < seconds.saturating_mul(1000) {
        return CacheDecision::Reuse;
    }
    match (updating, pid) {
        (true, Some(id)) => CacheDecision::CheckOwner(id),
        _ => CacheDecision::Refresh,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CacheCheck::{Interval, WriterBusy};

    #[test]
    fn a_busy_writer_only_waives_the_upper_age_limit() {
        assert!(matches!(
            decide(true, 0, u64::MAX, WriterBusy, false, false, None),
            CacheDecision::Reuse
        ));
        for action in [
            decide(false, 0, 0, WriterBusy, false, true, Some(41)),
            decide(true, 0, 0, WriterBusy, true, true, Some(41)),
        ] {
            assert!(matches!(action, CacheDecision::Refresh));
        }
    }

    #[test]
    fn a_future_entry_cannot_be_reused_by_an_updater_or_reader() {
        for check in [Interval(0), Interval(30), Interval(u64::MAX), WriterBusy] {
            assert!(matches!(
                decide(true, 10, 9, check, false, true, Some(41)),
                CacheDecision::Refresh
            ));
        }
        assert!(matches!(
            decide(true, 10, 10, Interval(1), false, false, None),
            CacheDecision::Reuse
        ));
    }

    #[test]
    fn only_stale_output_with_an_updater_can_request_an_owner_check() {
        const FRESH: CacheDecision = decide(true, 10, 1_009, Interval(1), false, true, Some(41));
        const EXPIRED: CacheDecision = decide(true, 10, 1_010, Interval(1), false, true, Some(41));
        assert!(matches!(FRESH, CacheDecision::Reuse));
        assert!(matches!(EXPIRED, CacheDecision::CheckOwner(41)));
        for action in [
            decide(false, 10, 1_010, Interval(1), false, true, Some(41)),
            decide(true, 10, 1_010, Interval(1), false, false, Some(41)),
            decide(true, 10, 1_010, Interval(1), false, true, None),
            decide(true, 10, 1_009, Interval(1), true, true, Some(41)),
            decide(true, 10, 1_010, Interval(1), true, true, Some(41)),
            decide(true, 10, 9, Interval(0), false, false, None),
            decide(true, 0, u64::MAX, Interval(u64::MAX), false, false, None),
        ] {
            assert!(matches!(action, CacheDecision::Refresh));
        }
    }
}
