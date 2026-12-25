#[cfg(verus_keep_ghost)]
use vstd::prelude::{SpecAdd, SpecOrd, verus_spec, verus_verify};

/// The ordinary input count when a source retains its original cache counts.
#[cfg_attr(verus_keep_ghost, verus_spec(billable =>
    ensures
        billable <= input_tokens,
        cached_input_tokens + cache_creation_tokens <= input_tokens ==>
            billable + cached_input_tokens + cache_creation_tokens == input_tokens,
        cached_input_tokens + cache_creation_tokens > input_tokens ==> billable == 0,
))]
pub const fn non_cached_input_tokens(
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_creation_tokens: u64,
) -> u64 {
    input_tokens.saturating_sub(cached_input_tokens.saturating_add(cache_creation_tokens))
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct InputSplit {
    pub read: u64,
    pub write: u64,
    pub ordinary: u64,
}

/// Allocates reads first, then writes, capping both at the inclusive total.
#[cfg_attr(verus_keep_ghost, verus_spec(parts =>
    ensures
        parts.read + parts.write + parts.ordinary == input,
        parts.read <= read,
        parts.write <= write,
        read <= input ==> parts.read == read,
        read > input ==> parts.read == input,
        read + write <= input ==> parts.write == write,
        read + write >= input ==> parts.ordinary == 0,
))]
pub const fn split_input(input: u64, read: u64, write: u64) -> InputSplit {
    let read = if read > input { input } else { read };
    let remaining = input - read;
    let write = if write > remaining { remaining } else { write };
    InputSplit {
        read,
        write,
        ordinary: non_cached_input_tokens(input, read, write),
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct ContextInput {
    pub long: InputSplit,
    pub short: InputSplit,
}

/// Accounts for the long-context subset before splitting the remaining input.
#[cfg_attr(verus_keep_ghost, verus_spec(parts =>
    ensures
        parts.long.read + parts.long.write + parts.long.ordinary
            + parts.short.read + parts.short.write + parts.short.ordinary == input,
        parts.long.read + parts.short.read <= read,
        parts.long.write + parts.short.write <= write,
        long_input <= input ==> parts.long.read + parts.long.write + parts.long.ordinary == long_input,
        long_input >= input ==> parts.short.read + parts.short.write + parts.short.ordinary == 0,
        long_input <= input && long_read <= read && long_write <= write
            && long_read + long_write <= long_input
            && read + write + long_input <= input + long_read + long_write ==>
                parts.long.read == long_read && parts.long.write == long_write
                && parts.long.read + parts.short.read == read
                && parts.long.write + parts.short.write == write,
))]
pub const fn split_context_input(
    input: u64,
    read: u64,
    write: u64,
    long_input: u64,
    long_read: u64,
    long_write: u64,
) -> ContextInput {
    let long_input = if long_input > input {
        input
    } else {
        long_input
    };
    let long = split_input(
        long_input,
        if long_read > read { read } else { long_read },
        if long_write > write {
            write
        } else {
            long_write
        },
    );
    let short = split_input(input - long_input, read - long.read, write - long.write);
    ContextInput { long, short }
}

#[cfg(test)]
mod tests {
    use super::split_input;

    #[test]
    fn inclusive_input_pays_for_reads_before_writes() {
        for (input, read, write, expected) in [
            (100, 40, 0, (60, 40, 0)),
            (10, 40, 0, (0, 10, 0)),
            (0, 5, 0, (0, 0, 0)),
            (100, 40, 25, (35, 40, 25)),
            (100, 40, 999, (0, 40, 60)),
            (u64::MAX, u64::MAX - 2, u64::MAX, (0, u64::MAX - 2, 2)),
        ] {
            let split = split_input(input, read, write);
            assert_eq!((split.ordinary, split.read, split.write), expected);
        }
    }
}
