use ccusage_adapter_common::{collect_files_in_roots, source::LoadContext, units::read_documents};

use crate::{LoadedEntry, Result};

use super::{parser, paths};

pub(crate) fn load_entries(cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
    let pricing = cx.pricing.table(cx.shared.mode);
    let roots = paths::paths()?
        .into_iter()
        .map(|path| path.join("threads"))
        .collect::<Vec<_>>();
    let mut files = collect_files_in_roots(
        &roots,
        &|_, file| file.extension().is_some_and(|ext| ext == "json"),
        cx.diagnostics,
    );
    cx.stale_logs().retain_files(&mut files);
    let mut entries = read_documents(
        &files,
        cx.shared.single_thread,
        cx.diagnostics,
        |reader, file| {
            parser::read_thread(reader, file, cx.window.timezone(), pricing, cx.diagnostics)
        },
    );
    LoadedEntry::sort_by_timestamp(&mut entries);
    Ok(entries)
}
