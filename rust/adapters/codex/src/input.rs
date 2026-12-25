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
