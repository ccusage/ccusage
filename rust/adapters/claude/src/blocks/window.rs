#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Window {
    pub(crate) start: i64,
    pub(crate) end: i64,
    pub(crate) active: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(window =>
    requires
        duration > 0,
        rounded <= first,
        previous_end.is_some() ==> previous_end.unwrap() < first,
    ensures ({
        let start = if first < rounded + duration
            && (previous_end.is_none() || previous_end.unwrap() <= rounded)
            { rounded } else { first };
        &&& window.is_some() == (start + duration <= latest)
        &&& (window.is_some() ==> {
            let w = window.unwrap();
            &&& w.start == start
            &&& w.start <= first < w.end
            &&& (previous_end.is_some() ==> previous_end.unwrap() <= w.start)
            &&& w.end == w.start + duration
            &&& w.end <= latest
            &&& w.active == (first <= now && now < w.end)
        })
    }),
))]
pub(crate) const fn block_window(
    rounded: i64,
    first: i64,
    duration: i64,
    now: i64,
    previous_end: Option<i64>,
    latest: i64,
) -> Option<Window> {
    let overlaps = matches!(previous_end, Some(end) if rounded < end);
    let start = if overlaps || first as i128 - rounded as i128 >= duration as i128 {
        first
    } else {
        rounded
    };
    match start.checked_add(duration) {
        Some(end) if end <= latest => Some(Window {
            start,
            end,
            active: first <= now && now < end,
        }),
        _ => None,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(gap =>
    requires duration > 0,
    ensures
        gap.is_some() == (next - last > duration),
        gap.is_some() ==> gap.unwrap() == last + duration && last < gap.unwrap() < next,
))]
pub(crate) const fn gap_start(last: i64, next: i64, duration: i64) -> Option<i64> {
    match last.checked_add(duration) {
        Some(start) if start < next => Some(start),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_one_duration_never_leaves_an_empty_gap() {
        assert_eq!(gap_start(-5, 0, 5), None);
        assert_eq!(gap_start(-5, 1, 5), Some(0));
        assert_eq!(gap_start(i64::MIN, i64::MAX, i64::MAX), Some(-1));
        assert_eq!(gap_start(i64::MAX - 1, i64::MAX, 2), None);
    }

    #[test]
    fn the_first_record_opens_the_window_and_expiry_closes_it() {
        assert!(!block_window(0, 4, 5, 3, None, i64::MAX).unwrap().active);
        assert!(block_window(0, 4, 5, 4, None, i64::MAX).unwrap().active);
        assert!(!block_window(0, 4, 5, 5, None, i64::MAX).unwrap().active);
        assert_eq!(block_window(0, 5, 5, 5, None, i64::MAX).unwrap().start, 5);
        assert_eq!(
            block_window(0, 4, 5, 4, Some(0), i64::MAX).unwrap().start,
            0
        );
        assert_eq!(
            block_window(0, 4, 5, 4, Some(1), i64::MAX).unwrap().start,
            4
        );
    }

    #[test]
    fn the_last_representable_endpoint_is_inclusive() {
        let latest = jiff::Timestamp::MAX.as_millisecond();
        let exact = block_window(latest - 5, latest - 2, 5, latest - 1, None, latest).unwrap();
        assert_eq!(exact.end, latest);
        assert!(exact.active);
        assert!(block_window(latest - 5, latest - 2, 6, latest - 1, None, latest).is_none());
        assert!(block_window(i64::MAX - 1, i64::MAX - 1, 2, 0, None, i64::MAX).is_none());
    }
}
