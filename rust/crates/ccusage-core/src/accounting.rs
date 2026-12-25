#[cfg(verus_keep_ghost)]
use vstd::prelude::{SpecAdd, SpecOrd, verus_spec};

/// Splits a count into the tokens up to a limit and the excess.
#[cfg_attr(verus_keep_ghost, verus_spec(parts =>
    ensures
        parts.0 + parts.1 == tokens,
        parts.0 <= limit,
        tokens <= limit ==> parts.1 == 0,
        tokens > limit ==> parts.0 == limit,
))]
pub const fn split_tokens_at(tokens: u64, limit: u64) -> (u64, u64) {
    if tokens > limit {
        (limit, tokens - limit)
    } else {
        (tokens, 0)
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(remainder =>
    ensures
        known + reasoning <= reported ==> known + reasoning + remainder == reported,
        known + reasoning > reported ==> remainder == 0,
        remainder <= reported,
))]
pub(crate) const fn report_remainder(known: u64, reasoning: u64, reported: u64) -> u64 {
    reported.saturating_sub(known.saturating_add(reasoning))
}

#[cfg_attr(verus_keep_ghost, verus_spec(above =>
    ensures
        above == (threshold < u64::MAX && input + read + write_5m + write_1h > threshold),
))]
pub(crate) const fn exceeds_context_threshold(
    input: u64,
    read: u64,
    write_5m: u64,
    write_1h: u64,
    threshold: u64,
) -> bool {
    input
        .saturating_add(read)
        .saturating_add(write_5m)
        .saturating_add(write_1h)
        > threshold
}
