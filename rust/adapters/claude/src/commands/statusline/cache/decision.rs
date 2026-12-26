#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum CacheDecision {
    Reuse,
    Refresh,
    CheckOwner(u32),
}

#[cfg(verus_keep_ghost)]
verus! {
    spec fn fresh(last_update: u64, now: u64, seconds: u64) -> bool {
        seconds > 0 && now < last_update + seconds * 1000 && now < last_update + u64::MAX
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(action =>
    ensures
        !has_output ==> action == CacheDecision::Refresh,
        action == CacheDecision::Reuse <==>
            (has_output && !changed && fresh(last_update, now, refresh_interval)),
        forall |id: u32| action == CacheDecision::CheckOwner(id) <==>
            (has_output && (changed || !fresh(last_update, now, refresh_interval))
                && updating && pid == Some(id)),
))]
pub(crate) const fn decide(
    has_output: bool,
    last_update: u64,
    now: u64,
    refresh_interval: u64,
    changed: bool,
    updating: bool,
    pid: Option<u32>,
) -> CacheDecision {
    if !has_output {
        return CacheDecision::Refresh;
    }
    if !changed && now.saturating_sub(last_update) < refresh_interval.saturating_mul(1000) {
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

    #[test]
    fn only_stale_output_with_an_updater_can_request_an_owner_check() {
        const FRESH: CacheDecision = decide(true, 10, 1_009, 1, false, true, Some(41));
        const EXPIRED: CacheDecision = decide(true, 10, 1_010, 1, false, true, Some(41));
        assert!(matches!(FRESH, CacheDecision::Reuse));
        assert!(matches!(EXPIRED, CacheDecision::CheckOwner(41)));
        for action in [
            decide(false, 10, 1_010, 1, false, true, Some(41)),
            decide(true, 10, 1_010, 1, false, false, Some(41)),
            decide(true, 10, 1_010, 1, false, true, None),
            decide(true, 10, 9, 0, false, false, None),
            decide(true, 0, u64::MAX, u64::MAX, false, false, None),
        ] {
            assert!(matches!(action, CacheDecision::Refresh));
        }
    }
}
