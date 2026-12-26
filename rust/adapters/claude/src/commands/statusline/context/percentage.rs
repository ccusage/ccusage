#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(value =>
    ensures
        limit == 0 ==> value == 0,
        limit > 0 ==> {
            let nearest = (tokens * 100 + limit / 2) / (limit as int);
            &&& nearest <= u64::MAX ==> value == nearest
            &&& nearest > u64::MAX ==> value == u64::MAX
        },
))]
pub(crate) const fn rounded_percent(tokens: u64, limit: u64) -> u64 {
    if limit == 0 {
        return 0;
    }
    let nearest = (tokens as u128 * 100 + (limit / 2) as u128) / limit as u128;
    if nearest > u64::MAX as u128 {
        u64::MAX
    } else {
        nearest as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_points_round_up_across_the_context_window() {
        for integer in 0..=100 {
            let half = integer * 2_000 + 1_000;
            assert_eq!(rounded_percent(half - 1, 200_000), integer);
            assert_eq!(rounded_percent(half, 200_000), integer + 1);
            assert_eq!(rounded_percent(half + 1, 200_000), integer + 1);
        }
        assert_eq!(rounded_percent(1, 3), 33);
        assert_eq!(rounded_percent(2, 3), 67);
        assert_eq!(rounded_percent(u64::MAX, 0), 0);
        assert_eq!(rounded_percent(u64::MAX, 1), u64::MAX);
        assert_eq!(rounded_percent(u64::MAX, u64::MAX), 100);
    }
}
