#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
verus! {
    spec fn forecast(used: u64, elapsed: i64, minutes: u64) -> int {
        used + (used * (minutes * 60_000) + elapsed / 2) / (elapsed as int)
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(projection =>
    ensures
        projection.is_some() == (elapsed_ms > 0 && remaining_ms >= 0),
        projection.is_some() ==> {
            let (tokens, minutes) = projection.unwrap();
            let predicted = forecast(used, elapsed_ms, minutes);
            &&& minutes * 60_000 <= remaining_ms + 30_000
            &&& remaining_ms < minutes * 60_000 + 30_000
            &&& tokens >= used
            &&& predicted <= u64::MAX ==> tokens == predicted
            &&& predicted > u64::MAX ==> tokens == u64::MAX
        },
))]
pub(crate) const fn project_tokens(
    used: u64,
    elapsed_ms: i64,
    remaining_ms: i64,
) -> Option<(u64, u64)> {
    if elapsed_ms <= 0 || remaining_ms < 0 {
        return None;
    }
    let minutes = (remaining_ms as u64 + 30_000) / 60_000;
    let window = minutes * 60_000;
    let elapsed = elapsed_ms as u128;
    #[cfg(verus_keep_ghost)]
    proof! {
        vstd::arithmetic::mul::lemma_mul_upper_bound(
            used as int, u64::MAX as int, window as int, u64::MAX as int,
        );
    }
    let additional = (used as u128 * window as u128 + elapsed / 2) / elapsed;
    let total = if additional > (u64::MAX - used) as u128 {
        u64::MAX
    } else {
        used + additional as u64
    };
    Some((total, minutes))
}

#[derive(Debug, Eq, PartialEq)]
#[cfg_attr(
    not(verus_keep_ghost),
    derive(serde::Serialize),
    serde(rename_all = "lowercase")
)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum LimitStatus {
    Exceeds,
    Warning,
    Ok,
}

#[cfg_attr(verus_keep_ghost, verus_spec(status =>
    ensures
        status == LimitStatus::Exceeds <==> projected > limit,
        status == LimitStatus::Warning <==> projected <= limit && projected * 100 > limit * 80,
        status == LimitStatus::Ok <==> projected * 100 <= limit * 80,
))]
pub(crate) const fn classify_limit(projected: u64, limit: u64) -> LimitStatus {
    if projected > limit {
        LimitStatus::Exceeds
    } else if projected as u128 * 5 > limit as u128 * 4 {
        LimitStatus::Warning
    } else {
        LimitStatus::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::project_tokens;

    #[test]
    fn projections_round_once_per_unit_and_never_lose_consumed_tokens() {
        for (used, elapsed, remaining, expected) in [
            (2, 0, 30_000, None),
            (2, -1, 30_000, None),
            (2, 1, -1, None),
            (3, 104_000, 29_999, Some((3, 0))),
            (3, 104_000, 30_000, Some((5, 1))),
            (3, 104_000, 780_000, Some((26, 13))),
            ((1 << 53) + 1, 1, 0, Some(((1 << 53) + 1, 0))),
            (u64::MAX, 1, i64::MAX, Some((u64::MAX, 153_722_867_280_913))),
        ] {
            assert_eq!(project_tokens(used, elapsed, remaining), expected);
        }
    }
}
