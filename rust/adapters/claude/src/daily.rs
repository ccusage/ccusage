use ccusage_core::Diagnostics;
use std::{borrow::Cow, path::PathBuf, sync::Arc};

use crate::{
    Result, Speed, TokenUsageRaw, UsageSummary,
    cli::{IsoDate, SharedArgs},
    fast::suffix_string,
};

use super::{
    MainThreadSessions, UsageLoadContext, containing_projects_root,
    dedupe::{DedupKey, dedupe_borrowed, ordered_batches},
    main_thread_sessions,
    mirror_claims::read_claiming_files,
    paths::{claude_paths, projects_roots, read_usage_files_since, visit_usage_files},
};

mod accumulate;
mod read;
mod record;
mod response_chain;
pub(crate) mod session;

use accumulate::summarize_daily_entries;
use read::read_daily_usage_file_with_diagnostics;
pub(super) use read::{
    BlockEntry, BlockView, ClaimEntry, find_mirror_sessions, has_usage, read_block_file,
    read_claim_entries, read_usage_file, usage_reaches,
};
pub(super) use record::parse_usage_line;
use record::{ClaudeEntry, RecordedCost};

#[derive(Default)]
pub(super) struct DailyFiles {
    batches: Vec<Vec<ClaudeEntry>>,
}

pub(super) struct DailyEntries<'a> {
    entries: Vec<&'a ClaudeEntry>,
    copies: Vec<(usize, Arc<str>)>,
    pub(super) detected: bool,
}

impl DailyEntries<'_> {
    pub(super) fn summaries(
        &self,
        group_by_project: bool,
        window: Option<&ccusage_core::ReportWindow>,
    ) -> Vec<UsageSummary> {
        summarize_daily_entries(&self.entries, group_by_project, window)
    }

    pub(super) fn sessions(&self) -> MainThreadSessions {
        main_thread_sessions(&self.entries, &self.copies)
    }
}

pub(super) fn load_daily_entries<'a>(
    storage: &'a mut DailyFiles,
    shared: &SharedArgs,
    options: ccusage_adapter_common::source::SourceOptions<'_>,
    diagnostics: &Diagnostics,
) -> Result<DailyEntries<'a>> {
    let paths = claude_paths()?;
    let context = UsageLoadContext::new(shared);
    let projects_roots = projects_roots(&paths);
    let mut pruned = Vec::new();
    let read = |file: &PathBuf| {
        read_daily_usage_file_with_diagnostics(
            file,
            containing_projects_root(file, &projects_roots),
            context.window().timezone(),
            context.table(),
            diagnostics,
        )
    };
    let project_filter = options.claude_project;
    let loaded_files = if shared.since.is_some() {
        let since_files = read_usage_files_since(
            &paths,
            project_filter,
            diagnostics,
            shared,
            shared.clock.now().into(),
            read,
        );
        pruned = crate::paths::paths_only(since_files.pruned);
        since_files.kept
    } else {
        ccusage_adapter_common::read_shared_paths(
            shared.single_thread,
            options.read_overlap,
            |visit| {
                visit_usage_files(
                    &paths,
                    project_filter,
                    shared.single_thread,
                    visit,
                    diagnostics,
                );
            },
            read,
        )
    };
    Ok(finish_daily_files(storage, shared, loaded_files, || {
        pruned
            .iter()
            .any(|file| has_usage(file, containing_projects_root(file, &projects_roots)))
    }))
}

pub(super) fn load_claiming_daily_entries<'a>(
    storage: &'a mut DailyFiles,
    shared: &SharedArgs,
    project: &str,
    diagnostics: &Diagnostics,
) -> Result<(DailyEntries<'a>, MainThreadSessions)> {
    let context = UsageLoadContext::new(shared);
    let loaded = read_claiming_files(shared, project, diagnostics, |file, root| {
        read_daily_usage_file_with_diagnostics(
            file,
            root,
            context.window().timezone(),
            context.table(),
            diagnostics,
        )
    })?;
    Ok((
        finish_daily_files(storage, shared, loaded.report, || loaded.pruned_usage),
        loaded.sessions,
    ))
}

fn match_report_files<P>(
    batches: &mut Vec<Vec<ClaudeEntry<P>>>,
    files: Vec<(PathBuf, Vec<ClaudeEntry<P>>)>,
) -> crate::load::ResolvedRows<&ClaudeEntry<P>> {
    let _span = ccusage_core::profiler::span("claude.dedupe");
    *batches = ordered_batches(files);
    let count = batches.iter().map(Vec::len).sum();
    dedupe_borrowed(batches.iter().map(Vec::as_slice), count)
}

fn finish_daily_files<'a>(
    storage: &'a mut DailyFiles,
    shared: &SharedArgs,
    files: Vec<(PathBuf, Vec<ClaudeEntry>)>,
    pruned_usage: impl FnOnce() -> bool,
) -> DailyEntries<'a> {
    let (mut entries, mut copies) = match_report_files(&mut storage.batches, files);
    let detected = !entries.is_empty() || pruned_usage();
    super::retain_copied_entries(
        &mut entries,
        &mut copies,
        &ccusage_core::ReportWindow::from_shared(shared),
        |entry| entry.date,
    );
    DailyEntries {
        entries,
        copies,
        detected,
    }
}

pub(super) struct ParsedUsage<'a> {
    pub(super) key: DedupKey,
    pub(super) is_sidechain: bool,
    pub(super) date: IsoDate,
    pub(super) project: Arc<str>,
    pub(super) usage: TokenUsageRaw,
    pub(super) cost: f64,
    pub(super) missing_pricing_model: Option<String>,
    pub(super) estimated_pricing: bool,
    pub(super) stored_cost: Option<f64>,
    pub(super) raw_model: Option<String>,
    pub(super) timestamp_text: Cow<'a, str>,
    pub(super) version: Option<Cow<'a, str>>,
    pub(super) recorded_session_id: Option<Arc<str>>,
    pub(super) cost_usd: Option<f64>,
    pub(super) is_api_error_message: Option<bool>,
}

impl ParsedUsage<'_> {
    pub(super) fn display_model(
        raw_model: Option<String>,
        usage: &TokenUsageRaw,
    ) -> Option<String> {
        raw_model.and_then(|model| {
            if model == "<synthetic>" {
                None
            } else if matches!(usage.speed, Some(Speed::Fast)) {
                Some(suffix_string(&model, "-fast"))
            } else {
                Some(model)
            }
        })
    }

    fn into_daily(self, models: &mut DisplayModels) -> ClaudeEntry {
        self.into_report(models, std::convert::identity)
    }

    fn into_report<P>(
        self,
        models: &mut DisplayModels,
        project: impl FnOnce(Arc<str>) -> P,
    ) -> ClaudeEntry<P> {
        ClaudeEntry {
            repeats: 0,
            model: models.intern(self.raw_model.as_deref(), &self.usage),
            key: self.key,
            is_sidechain: self.is_sidechain,
            date: self.date,
            project: project(self.project),
            usage: self.usage,
            cost: self.cost,
            missing_pricing: self.missing_pricing_model.is_some(),
            estimated_pricing: self.estimated_pricing,
            recorded_cost: RecordedCost::new(self.cost_usd, self.stored_cost),
        }
    }
}

struct DisplayModel {
    raw: Box<str>,
    fast: bool,
    display: Option<Arc<str>>,
}

#[derive(Default)]
struct DisplayModels(smallvec::SmallVec<[DisplayModel; 2]>);

impl DisplayModels {
    fn intern(&mut self, raw_model: Option<&str>, usage: &TokenUsageRaw) -> Option<Arc<str>> {
        let raw_model = raw_model?;
        let fast = matches!(usage.speed, Some(Speed::Fast));
        if let Some(known) = self
            .0
            .iter()
            .find(|known| known.fast == fast && known.raw.as_ref() == raw_model)
        {
            return known.display.clone();
        }
        let display =
            ParsedUsage::display_model(Some(raw_model.to_owned()), usage).map(Arc::<str>::from);
        self.0.push(DisplayModel {
            raw: raw_model.into(),
            fast,
            display: display.clone(),
        });
        display
    }
}

#[cfg(test)]
mod tests;
