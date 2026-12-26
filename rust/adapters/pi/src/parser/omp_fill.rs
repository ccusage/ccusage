#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum RecordedTotalTokens {
    #[default]
    Missing,
    Null,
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

    spec fn reported_total_spec(recorded: RecordedTotalTokens) -> u64 {
        match recorded {
            RecordedTotalTokens::Value(v) => v,
            RecordedTotalTokens::Missing
            | RecordedTotalTokens::Null
            | RecordedTotalTokens::Invalid => 0,
        }
    }

    spec fn omp_fills_total_spec(
        recorded: RecordedTotalTokens,
        omp_fills_usage: bool,
        complete_for_omp: bool,
    ) -> bool {
        omp_fills_usage
            && !complete_for_omp
            && matches!(recorded, RecordedTotalTokens::Missing | RecordedTotalTokens::Null)
    }

    spec fn replay_total_spec(
        recorded: RecordedTotalTokens,
        counts: OmpTokenCounts,
        omp_fills_usage: bool,
        complete_for_omp: bool,
    ) -> u64 {
        if omp_fills_total_spec(recorded, omp_fills_usage, complete_for_omp) {
            filled_token_sum(counts)
        } else {
            reported_total_spec(recorded)
        }
    }

    spec fn replay_effective_spec(
        recorded: RecordedTotalTokens,
        counts: OmpTokenCounts,
        omp_fills_usage: bool,
        complete_for_omp: bool,
    ) -> u64 {
        max_u64(
            clamp_u64(base_token_sum(counts)),
            replay_total_spec(recorded, counts, omp_fills_usage, complete_for_omp),
        )
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(total =>
    ensures total == reported_total_spec(recorded),
))]
pub(crate) const fn reported_total_tokens(recorded: RecordedTotalTokens) -> u64 {
    match recorded {
        RecordedTotalTokens::Value(value) => value,
        RecordedTotalTokens::Missing | RecordedTotalTokens::Null | RecordedTotalTokens::Invalid => {
            0
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(fills =>
    ensures fills == omp_fills_total_spec(recorded, omp_fills_usage, complete_for_omp),
))]
pub(crate) const fn omp_fills_total(
    recorded: RecordedTotalTokens,
    omp_fills_usage: bool,
    complete_for_omp: bool,
) -> bool {
    omp_fills_usage
        && !complete_for_omp
        && matches!(
            recorded,
            RecordedTotalTokens::Missing | RecordedTotalTokens::Null
        )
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

// NOTE(2026-12-26, omp 19.6.1, #2730): omp `normalizeAssistantUsage` returns early without rewriting when all ten usage and cost fields are defined (including `totalTokens: null`). Otherwise `usage?.totalTokens ?? ...` fills missing or null `totalTokens` with the component sum plus `orchestration` input, cacheRead, and output tokens. Only fork matching reads this filled total, so copies match originals while reports keep recorded values.
#[cfg_attr(verus_keep_ghost, verus_spec(total =>
    ensures total == replay_total_spec(recorded, counts, omp_fills_usage, complete_for_omp),
))]
pub(crate) const fn replay_total_tokens(
    recorded: RecordedTotalTokens,
    counts: OmpTokenCounts,
    omp_fills_usage: bool,
    complete_for_omp: bool,
) -> u64 {
    if omp_fills_total(recorded, omp_fills_usage, complete_for_omp) {
        component_total(counts)
            .saturating_add(counts.orchestration_input)
            .saturating_add(counts.orchestration_cache_read)
            .saturating_add(counts.orchestration_output)
    } else {
        reported_total_tokens(recorded)
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(effective =>
    ensures effective == replay_effective_spec(recorded, counts, omp_fills_usage, complete_for_omp),
))]
pub(crate) const fn replay_effective_total(
    recorded: RecordedTotalTokens,
    counts: OmpTokenCounts,
    omp_fills_usage: bool,
    complete_for_omp: bool,
) -> u64 {
    let base = component_total(counts);
    let total = replay_total_tokens(recorded, counts, omp_fills_usage, complete_for_omp);
    if total > base { total } else { base }
}

#[cfg(verus_keep_ghost)]
verus! {
    proof fn fork_copy_matches_original(
        counts: OmpTokenCounts,
        original: RecordedTotalTokens,
    )
        requires
            matches!(original, RecordedTotalTokens::Missing | RecordedTotalTokens::Null),
        ensures
            replay_total_spec(original, counts, true, false)
                == replay_total_spec(
                    RecordedTotalTokens::Value(filled_token_sum(counts)),
                    counts,
                    true,
                    true,
                ),
            replay_effective_spec(original, counts, true, false)
                == replay_effective_spec(
                    RecordedTotalTokens::Value(filled_token_sum(counts)),
                    counts,
                    true,
                    true,
                ),
    {
    }

    proof fn complete_null_and_explicit_zero_stay_unfilled(counts: OmpTokenCounts)
        ensures
            replay_total_spec(RecordedTotalTokens::Null, counts, true, true) == 0,
            replay_effective_spec(RecordedTotalTokens::Null, counts, true, true)
                == clamp_u64(base_token_sum(counts)),
            replay_total_spec(RecordedTotalTokens::Value(0), counts, true, false) == 0,
            replay_total_spec(RecordedTotalTokens::Invalid, counts, true, false) == 0,
            reported_total_spec(RecordedTotalTokens::Missing) == 0,
            reported_total_spec(RecordedTotalTokens::Null) == 0,
    {
    }
}
