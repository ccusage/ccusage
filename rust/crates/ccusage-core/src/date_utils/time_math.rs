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

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct DayTime {
    pub(crate) days: i64,
    pub(crate) hour: u32,
    pub(crate) minute: u32,
    pub(crate) second: u32,
    pub(crate) millisecond: u32,
}

#[cfg_attr(verus_keep_ghost, verus_spec(time =>
    ensures
        time.hour < 24,
        time.minute < 60,
        time.second < 60,
        time.millisecond < 1_000,
        time.days * 86_400_000 + time.hour * 3_600_000 + time.minute * 60_000
            + time.second * 1_000 + time.millisecond == timestamp,
))]
pub(crate) const fn day_time(timestamp: i64) -> DayTime {
    let days = timestamp / MILLIS_PER_DAY;
    let millis = timestamp % MILLIS_PER_DAY;
    let (days, within_day) = if millis < 0 {
        (days - 1, millis + MILLIS_PER_DAY)
    } else {
        (days, millis)
    };
    let seconds = within_day / MILLIS_PER_SECOND;
    DayTime {
        days,
        hour: (seconds / 3_600) as u32,
        minute: ((seconds % 3_600) / 60) as u32,
        second: (seconds % 60) as u32,
        millisecond: (within_day % MILLIS_PER_SECOND) as u32,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(offset =>
    ensures
        offset.is_some() == (hours < 24 && minutes < 60),
        offset.is_some() ==> -1_439 <= offset.unwrap() <= 1_439,
        offset.is_some() ==> offset.unwrap() == if negative
            { -(hours * 60 + minutes) } else { hours * 60 + minutes },
))]
pub(crate) const fn offset_minutes(negative: bool, hours: u8, minutes: u8) -> Option<i32> {
    if hours >= 24 || minutes >= 60 {
        return None;
    }
    let offset = hours as i32 * 60 + minutes as i32;
    Some(if negative { -offset } else { offset })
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
    fn days_and_clock_fields_follow_euclidean_division() {
        for timestamp in [
            i64::MIN,
            -MILLIS_PER_DAY - 1,
            -MILLIS_PER_DAY,
            -1,
            0,
            MILLIS_PER_DAY - 1,
            MILLIS_PER_DAY,
            i64::MAX,
        ] {
            let time = day_time(timestamp);
            assert_eq!(time.days, timestamp.div_euclid(MILLIS_PER_DAY));
            assert_eq!(
                i64::from(time.hour) * MILLIS_PER_HOUR
                    + i64::from(time.minute) * MILLIS_PER_MINUTE
                    + i64::from(time.second) * MILLIS_PER_SECOND
                    + i64::from(time.millisecond),
                timestamp.rem_euclid(MILLIS_PER_DAY)
            );
        }
    }

    #[test]
    fn an_unrepresentable_margin_disables_pruning() {
        let first = i64::MIN + MILLIS_PER_DAY;
        assert!(pruning_cutoff(Some(first - 1), i64::MAX).is_none());
        let threshold = pruning_cutoff(Some(first), first).unwrap();
        assert!(!threshold.is_stale(i64::MIN));
    }
}
