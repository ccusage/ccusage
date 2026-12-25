#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MILLIS_PER_SECOND: i64 = 1_000;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MILLIS_PER_MINUTE: i64 = 60 * MILLIS_PER_SECOND;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MILLIS_PER_HOUR: i64 = 60 * MILLIS_PER_MINUTE;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MILLIS_PER_DAY: i64 = 24 * MILLIS_PER_HOUR;

/// A conservative threshold for log probes, issued by a report window.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct PruneBefore(i64);

#[cfg(verus_keep_ghost)]
verus! {
    impl PruneBefore {
        pub closed spec fn limit(self) -> i64 { self.0 }
    }
}

impl PruneBefore {
    #[cfg_attr(verus_keep_ghost, verus_spec(stale =>
        ensures stale == (timestamp_ms < self.limit()),
    ))]
    pub const fn is_stale(self, timestamp_ms: i64) -> bool {
        timestamp_ms < self.0
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(cutoff =>
    ensures
        cutoff.is_some() == (since.is_some() && since.unwrap() <= now
            && since.unwrap() >= i64::MIN + 86_400_000),
        cutoff.is_some() ==> cutoff.unwrap().limit() + 86_400_000 == since.unwrap()
            && cutoff.unwrap().limit() < now,
))]
pub(crate) const fn pruning_cutoff(since: Option<i64>, now: i64) -> Option<PruneBefore> {
    match since {
        Some(start) if start <= now => match start.checked_sub(MILLIS_PER_DAY) {
            Some(limit) => Some(PruneBefore(limit)),
            None => None,
        },
        _ => None,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(start =>
    ensures
        start <= timestamp,
        timestamp < start + 3_600_000,
        start % 3_600_000 == 0 || start == i64::MIN,
        timestamp - timestamp % 3_600_000 >= i64::MIN ==> start == timestamp - timestamp % 3_600_000,
))]
pub(crate) const fn hour_start(timestamp: i64) -> i64 {
    let remainder = timestamp % MILLIS_PER_HOUR;
    let offset = if remainder < 0 {
        remainder + MILLIS_PER_HOUR
    } else {
        remainder
    };
    match timestamp.checked_sub(offset) {
        Some(start) => start,
        None => i64::MIN,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(utc =>
    ensures
        utc.is_some() == (hour < 24 && minute < 60 && second < 60 && millis < 1_000),
        utc.is_some() ==> utc.unwrap() + offset_minutes * 60_000
            == day * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1_000 + millis,
))]
pub(crate) const fn utc_millis(
    day: i32,
    hour: u32,
    minute: u32,
    second: u32,
    millis: u32,
    offset_minutes: i32,
) -> Option<i64> {
    if hour >= 24 || minute >= 60 || second >= 60 || millis >= 1_000 {
        return None;
    }
    Some(
        day as i64 * MILLIS_PER_DAY
            + hour as i64 * MILLIS_PER_HOUR
            + minute as i64 * MILLIS_PER_MINUTE
            + second as i64 * MILLIS_PER_SECOND
            + millis as i64
            - offset_minutes as i64 * MILLIS_PER_MINUTE,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unrepresentable_margin_disables_pruning() {
        let first = i64::MIN + MILLIS_PER_DAY;
        assert!(pruning_cutoff(Some(first - 1), i64::MAX).is_none());
        let threshold = pruning_cutoff(Some(first), first).unwrap();
        assert!(!threshold.is_stale(i64::MIN));
    }
}
