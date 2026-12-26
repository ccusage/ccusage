#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
verus! {
    spec fn latest_end(at: i64, duration: i64) -> int {
        at as int + duration as int
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(end =>
    ensures
        end.is_some() <==> (duration > 0 && latest < day && latest + duration < now),
        end.is_some() ==> {
            &&& end.unwrap() == latest + duration
            &&& end.unwrap() < now
            &&& forall |t: i64| t <= latest ==> t < day && #[trigger] latest_end(t, duration) <= end.unwrap()
        },
))]
pub(crate) const fn archive_end(latest: i64, day: i64, duration: i64, now: i64) -> Option<i64> {
    if duration <= 0 || latest >= day {
        return None;
    }
    match latest.checked_add(duration) {
        Some(end) if end < now => Some(end),
        _ => None,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok <==> (saved_day == day && observed <= now && now < observed + 300_000),
))]
pub(crate) const fn fresh(saved_day: i64, day: i64, observed: u64, now: u64) -> bool {
    saved_day == day && observed <= now && now - observed < 300_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_midnight_active_history_and_unrepresentable_block_ends() {
        assert_eq!(archive_end(10, 10, 5, 20), None);
        assert_eq!(archive_end(9, 10, 5, 14), None);
        assert_eq!(archive_end(9, 10, 5, 15), Some(14));
        assert_eq!(archive_end(i64::MAX - 1, i64::MAX, 5, i64::MAX), None);
        assert_eq!(archive_end(i64::MIN, 0, 5, 1), Some(i64::MIN + 5));
    }
}
