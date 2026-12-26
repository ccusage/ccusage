#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum RecordedTotalTokens {
    #[default]
    Absent,
    Invalid,
    Value(u64),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct OmpTokenCounts {
    pub(crate) input: u64,
    pub(crate) output: u64,
    pub(crate) cache_read: u64,
    pub(crate) cache_write: u64,
    pub(crate) orchestration_input: u64,
    pub(crate) orchestration_cache_read: u64,
    pub(crate) orchestration_output: u64,
}

#[cfg(verus_keep_ghost)]
verus! {
    spec fn clamp_u64(n: int) -> u64 {
        if n <= u64::MAX {
            n as u64
        } else {
            u64::MAX
        }
    }

    spec fn base_token_sum(counts: OmpTokenCounts) -> int {
        counts.input + counts.output + counts.cache_read + counts.cache_write
    }

    spec fn orchestration_token_sum(counts: OmpTokenCounts) -> int {
        counts.orchestration_input
            + counts.orchestration_cache_read
            + counts.orchestration_output
    }

    spec fn filled_token_sum(counts: OmpTokenCounts) -> u64 {
        clamp_u64(base_token_sum(counts) + orchestration_token_sum(counts))
    }

    spec fn max_u64(a: u64, b: u64) -> u64 {
        if a >= b { a } else { b }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(total =>
    ensures
        match recorded {
            RecordedTotalTokens::Value(v) => total == v,
            RecordedTotalTokens::Absent | RecordedTotalTokens::Invalid => total == 0,
        },
))]
pub(crate) const fn reported_total_tokens(recorded: RecordedTotalTokens) -> u64 {
    match recorded {
        RecordedTotalTokens::Value(value) => value,
        RecordedTotalTokens::Absent | RecordedTotalTokens::Invalid => 0,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(total =>
    ensures total == clamp_u64(base_token_sum(counts)),
))]
const fn component_total(counts: OmpTokenCounts) -> u64 {
    counts
        .input
        .saturating_add(counts.output)
        .saturating_add(counts.cache_read)
        .saturating_add(counts.cache_write)
}

// NOTE(2026-12-26, omp 19.6.1, #2730): omp `normalizeAssistantUsage` fills an absent or null `totalTokens` of an assistant message with `input + output + cacheRead + cacheWrite` plus the `orchestration` input, cacheRead, and output tokens when it loads a session, and forks are written from that loaded history. Only fork matching reads this filled total, so copies match originals while reports keep recorded values.
#[cfg_attr(verus_keep_ghost, verus_spec(total =>
    ensures
        match recorded {
            RecordedTotalTokens::Value(v) => total == v,
            RecordedTotalTokens::Invalid => total == 0,
            RecordedTotalTokens::Absent => total == filled_token_sum(counts),
        },
))]
const fn omp_filled_total_tokens(recorded: RecordedTotalTokens, counts: OmpTokenCounts) -> u64 {
    match recorded {
        RecordedTotalTokens::Value(value) => value,
        RecordedTotalTokens::Invalid => 0,
        RecordedTotalTokens::Absent => component_total(counts)
            .saturating_add(counts.orchestration_input)
            .saturating_add(counts.orchestration_cache_read)
            .saturating_add(counts.orchestration_output),
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(total =>
    ensures
        omp_fills_usage ==> total == match recorded {
            RecordedTotalTokens::Value(v) => v,
            RecordedTotalTokens::Invalid => 0,
            RecordedTotalTokens::Absent => filled_token_sum(counts),
        },
        !omp_fills_usage ==> total == match recorded {
            RecordedTotalTokens::Value(v) => v,
            RecordedTotalTokens::Absent | RecordedTotalTokens::Invalid => 0,
        },
))]
pub(crate) const fn replay_total_tokens(
    recorded: RecordedTotalTokens,
    counts: OmpTokenCounts,
    omp_fills_usage: bool,
) -> u64 {
    if omp_fills_usage {
        omp_filled_total_tokens(recorded, counts)
    } else {
        reported_total_tokens(recorded)
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(effective =>
    ensures
        effective == max_u64(
            clamp_u64(base_token_sum(counts)),
            if omp_fills_usage {
                match recorded {
                    RecordedTotalTokens::Value(v) => v,
                    RecordedTotalTokens::Invalid => 0,
                    RecordedTotalTokens::Absent => filled_token_sum(counts),
                }
            } else {
                match recorded {
                    RecordedTotalTokens::Value(v) => v,
                    RecordedTotalTokens::Absent | RecordedTotalTokens::Invalid => 0,
                }
            },
        ),
))]
pub(crate) const fn replay_effective_total(
    recorded: RecordedTotalTokens,
    counts: OmpTokenCounts,
    omp_fills_usage: bool,
) -> u64 {
    let base = component_total(counts);
    let total = replay_total_tokens(recorded, counts, omp_fills_usage);
    if total > base { total } else { base }
}

#[cfg(verus_keep_ghost)]
verus! {
    proof fn fork_copy_matches_original(counts: OmpTokenCounts)
        ensures
            filled_token_sum(counts) >= clamp_u64(base_token_sum(counts)),
            max_u64(clamp_u64(base_token_sum(counts)), filled_token_sum(counts))
                == filled_token_sum(counts),
    {
    }
}
