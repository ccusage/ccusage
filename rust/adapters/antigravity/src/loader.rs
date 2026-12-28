use std::collections::HashMap;

use ccusage_adapter_common::{source::LoadContext, sqlite::read_databases};

use crate::{LoadedEntry, Result};

use super::{
    parser::{
        AntigravityUsageEvent, ParsedDatabase, event_to_loaded, merge_usage_event, parse_database,
    },
    paths::conversation_db_paths,
};

pub(crate) fn load_entries_for_context(cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
    let pricing = cx.pricing.table(cx.shared.mode);
    let mut databases = conversation_db_paths(cx.diagnostics, cx.shared.debug)?;
    // NOTE(2026-12-28): Events that share a usage ID merge across databases whatever their names, and the earliest time wins. Skip databases only when all of them are stale.
    cx.stale_logs()
        .retain_database_groups(&mut databases, |_| ());
    let parsed = read_databases(
        &databases,
        cx.shared.single_thread,
        cx.diagnostics,
        |connection, path, diagnostics| parse_database(connection, path, diagnostics),
    );
    let mut events = Vec::new();
    for (database_path, parsed) in databases.iter().zip(parsed) {
        match parsed {
            Some(ParsedDatabase::Events(parsed)) => events.extend(parsed),
            Some(ParsedDatabase::EmptySnapshot) => cx.diagnostics.debug_note(
                database_path,
                format!(
                    "Skipping uninitialized Antigravity database '{}': empty SQLite snapshot",
                    database_path.display()
                ),
            ),
            Some(ParsedDatabase::NoGenerationTable) => cx.diagnostics.debug_note(
                database_path,
                format!(
                    "Skipping Antigravity database '{}': no gen_metadata table",
                    database_path.display()
                ),
            ),
            None => {}
        }
    }
    let mut events = deduplicate_events(events);
    ccusage_core::sort::by_timestamp(&mut events, |event| event.timestamp);
    Ok(events
        .into_iter()
        .map(|event| event_to_loaded(event, cx.window.timezone(), pricing))
        .collect())
}

fn deduplicate_events(
    events: impl IntoIterator<Item = AntigravityUsageEvent>,
) -> Vec<AntigravityUsageEvent> {
    let mut slots: Vec<Option<AntigravityUsageEvent>> = Vec::new();
    let mut identity_indexes = HashMap::new();
    for event in events {
        let mut matching_indexes = event
            .identities
            .iter()
            .filter_map(|identity| identity_indexes.get(identity).copied())
            .collect::<Vec<_>>();
        matching_indexes.sort_unstable();
        matching_indexes.dedup();
        let Some(target_index) = matching_indexes.first().copied() else {
            let target_index = slots.len();
            for identity in &event.identities {
                identity_indexes.insert(identity.clone(), target_index);
            }
            slots.push(Some(event));
            continue;
        };

        for duplicate_index in matching_indexes.into_iter().skip(1) {
            if let Some(duplicate) = slots[duplicate_index].take() {
                merge_usage_event(
                    slots[target_index]
                        .as_mut()
                        .expect("deduplication target must exist"),
                    duplicate,
                );
            }
        }
        merge_usage_event(
            slots[target_index]
                .as_mut()
                .expect("deduplication target must exist"),
            event,
        );
        if let Some(target) = slots[target_index].as_ref() {
            for identity in &target.identities {
                identity_indexes.insert(identity.clone(), target_index);
            }
        }
    }
    slots.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests;
