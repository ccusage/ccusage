use ccusage_adapter_common::{
    billing::ModelPriceCache, dedupe::first_occurrences, source::LoadContext,
    units::read_typed_units_state,
};
use ccusage_core::cli::AgentReportKind;

use crate::{LoadedEntry, Result};

use super::parser;

pub(crate) fn load_entries_with_context(cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
    let shared = cx.shared;
    let pricing = cx.pricing.table(cx.shared.mode);
    let mut files = super::paths::discover_chat_files(cx.diagnostics)?;
    // NOTE(2026-11-23, #2531): A session report keeps every record of a session last active in the window, and a session can span a live and an archived file. Only the other reports skip a stale file.
    if cx.kind != AgentReportKind::Session {
        let stale = cx.stale_files();
        files.retain(|file| !stale(file));
    }
    let loaded = read_typed_units_state(
        &files,
        shared.single_thread,
        cx.diagnostics,
        |prices: &mut ModelPriceCache, file| {
            parser::read_chat_file(prices, file, cx.window.timezone(), pricing, cx.diagnostics)
        },
    );
    let count = loaded.iter().flatten().map(Vec::len).sum();
    let keep = first_occurrences(
        loaded.iter().flatten().flatten().map(parser::ReplayKey),
        count,
    );
    let mut entries = loaded
        .into_iter()
        .flatten()
        .flatten()
        .zip(keep)
        .filter_map(|(entry, keep)| keep.then_some(entry.entry))
        .collect::<Vec<_>>();
    LoadedEntry::sort_by_timestamp(&mut entries);
    Ok(entries)
}
