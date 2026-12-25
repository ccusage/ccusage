use ccusage_core::{LoadedEntry, ReportWindow, cli::SharedArgs};

mod discovery;
mod latency;
mod lineage;
mod parallel;
mod walk;

pub use discovery::{
    DiscoverFiles, DiscoveredFile, GroupedRead, ReadOverlap, read_discovered_files,
    read_discovered_paths, read_discovered_paths_with_limit, read_shared_paths,
};
pub use latency::is_latency_bound;
pub use lineage::fold_parents;
pub use parallel::{
    ReadSlot, ReadWorkers, Split, flatten_and_sort_entries, map_parallel, plan_reads, worker_count,
};
pub use walk::{
    DirectoryMatch, FileCandidate, any_file_matching, collect_files_by_root,
    collect_files_in_roots, collect_files_with_extension, collect_files_with_links,
    collect_layout_files, dir_entries, visit_file_candidates, visit_files_matching,
    visit_usage_files, visit_usage_files_with_threads,
};

pub mod billing;
pub mod claims;
pub mod dedupe;
pub mod file_cache;
pub mod json;
pub mod jsonl;
pub(crate) mod pipeline;
pub mod report;
pub mod roots;
pub mod rows;
pub mod source;
#[cfg(feature = "sqlite")]
pub mod sqlite;
pub mod stale;
#[cfg(test)]
mod test_source;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod timestamps;
pub mod units;

#[cfg(any(test, feature = "testing"))]
pub use pipeline::parity;
pub use units::{SqliteStage, UnitError, read_units};

pub fn filter_loaded_entries_by_date(entries: &mut Vec<LoadedEntry>, shared: &SharedArgs) {
    pipeline::retain_entries_in(entries, &ReportWindow::from_shared(shared));
}
