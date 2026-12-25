#[cfg(verus_keep_ghost)]
use vstd::prelude::{SpecAdd, SpecOrd, verus_spec};

#[cfg_attr(verus_keep_ghost, verus_spec(billable =>
    ensures
        billable <= input_tokens,
        cached_input_tokens + cache_creation_tokens <= input_tokens ==>
            billable + cached_input_tokens + cache_creation_tokens == input_tokens,
        cached_input_tokens + cache_creation_tokens > input_tokens ==> billable == 0,
))]
pub(crate) const fn non_cached_input_tokens(
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_creation_tokens: u64,
) -> u64 {
    input_tokens.saturating_sub(cached_input_tokens.saturating_add(cache_creation_tokens))
}

#[cfg_attr(verus_keep_ghost, verus_spec(parts =>
    ensures
        parts.0 + parts.1 + parts.2 == input,
        read <= input ==> parts.0 == read,
        read > input ==> parts.0 == input,
        read + write <= input ==> parts.1 == write,
        read + write >= input ==> parts.2 == 0,
))]
pub(crate) const fn split_input(input: u64, read: u64, write: u64) -> (u64, u64, u64) {
    let cached = if read > input { input } else { read };
    let remaining = input - cached;
    let created = if write > remaining { remaining } else { write };
    (
        cached,
        created,
        non_cached_input_tokens(input, cached, created),
    )
}
