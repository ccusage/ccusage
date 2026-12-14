use std::collections::{HashMap, HashSet};

use super::{PiEntryLink, PiEntryLinks, PiUsageRecord, PiUsageSignature};
use crate::cli::CostMode;

pub(super) fn copied_by_position(
    child_usage: &[PiUsageRecord],
    child_inherited_usage: usize,
    parent_usage: &[PiUsageRecord],
    fork_timestamp: crate::TimestampMs,
) -> usize {
    copied_prefix(
        child_usage,
        child_inherited_usage,
        parent_usage.iter().map(Some),
        fork_timestamp,
    )
}

pub(super) fn copied_by_entry_id(
    child_usage: &[PiUsageRecord],
    child_inherited_usage: usize,
    parent_usage: &[PiUsageRecord],
    fork_timestamp: crate::TimestampMs,
) -> usize {
    let parent_by_id = parent_usage
        .iter()
        .filter_map(|usage| Some((usage.entry_id.as_deref()?, usage)))
        .collect::<HashMap<_, _>>();
    // NOTE(2026-12-14, omp 19.4.1, #2728): omp gives a version 1 session random entry IDs both when it forks it and when it resumes and saves the original, so the two files share no ID. Their copies then line up only by file order, as in sessions without IDs.
    if !child_usage.iter().any(|child| {
        child
            .entry_id
            .as_deref()
            .is_some_and(|id| parent_by_id.contains_key(id))
    }) {
        return copied_by_position(
            child_usage,
            child_inherited_usage,
            parent_usage,
            fork_timestamp,
        );
    }
    copied_prefix(
        child_usage,
        child_inherited_usage,
        child_usage.iter().map(|child| {
            child
                .entry_id
                .as_deref()
                .and_then(|id| parent_by_id.get(id).copied())
        }),
        fork_timestamp,
    )
}

fn copied_prefix<'a>(
    child_usage: &[PiUsageRecord],
    child_inherited_usage: usize,
    originals: impl Iterator<Item = Option<&'a PiUsageRecord>>,
    fork_timestamp: crate::TimestampMs,
) -> usize {
    child_usage
        .iter()
        .zip(originals)
        .enumerate()
        .take_while(|(index, (child, original))| {
            original.is_some_and(|parent| {
                parent.signature.timestamp <= fork_timestamp
                    && is_copy_of(
                        *index,
                        child_inherited_usage,
                        &child.signature,
                        &parent.signature,
                    )
            })
        })
        .count()
}

fn is_copy_of(
    index: usize,
    child_inherited_usage: usize,
    child: &PiUsageSignature,
    parent: &PiUsageSignature,
) -> bool {
    // NOTE(2026-12-03, omp 19.4.1, #2629): omp `/tan` zeroes the billed cost of every entry it copies from the parent. A copy inside the marked inherited prefix matches its paid original on everything but cost.
    if index < child_inherited_usage {
        child.matches_ignoring_billed_cost(parent)
    } else {
        child == parent
    }
}

pub(super) fn entry_links(links: Vec<PiEntryLink>) -> PiEntryLinks {
    // NOTE(2026-08-29, #1662): Version 1 Pi sessions predate entry links. Their physical order is the only available replay history.
    if links
        .iter()
        .all(|link| link.id.is_none() && link.parent_id.is_none())
    {
        return PiEntryLinks::Absent;
    }

    let mut parents_by_id = HashMap::new();
    for link in links {
        let Some(id) = link.id else {
            return PiEntryLinks::Invalid;
        };
        if parents_by_id.insert(id, link.parent_id).is_some() {
            return PiEntryLinks::Invalid;
        }
    }
    if parents_by_id
        .values()
        .flatten()
        .any(|parent| !parents_by_id.contains_key(parent))
        || has_cyclic_entry_links(&parents_by_id)
    {
        return PiEntryLinks::Invalid;
    }
    PiEntryLinks::Linked
}

fn has_cyclic_entry_links(parents_by_id: &HashMap<String, Option<String>>) -> bool {
    let mut validated = HashSet::new();
    for start in parents_by_id.keys() {
        if validated.contains(start) {
            continue;
        }

        let mut path = HashSet::new();
        let mut entry_id = start.clone();
        while !validated.contains(&entry_id) {
            if !path.insert(entry_id.clone()) {
                return true;
            }
            let Some(parent_id) = parents_by_id.get(&entry_id) else {
                return true;
            };
            let Some(parent_id) = parent_id else {
                break;
            };
            entry_id = parent_id.clone();
        }
        validated.extend(path);
    }
    false
}

pub(super) fn replay_billed_cost_bits(mode: CostMode, cost: f64) -> Option<u64> {
    if mode == CostMode::Calculate {
        return None;
    }
    Some(if cost == 0.0 {
        0.0_f64.to_bits()
    } else {
        cost.to_bits()
    })
}
