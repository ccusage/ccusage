use ccusage_adapter_common::{
    DiscoverFiles, DiscoveredFile, GroupedRead, file_cache::FileCache, read_discovered_files,
};
use ccusage_core::{Diagnostics, PricingMap};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use crate::{
    CodexGroup, CodexTokenUsageEvent, Result,
    cli::{AgentReportKind, SharedArgs, WeekDay},
};

use super::{
    parser, paths,
    replay::{self, CodexReplayFile, CodexReplayPlan, CodexSessionMetadata},
};

mod accumulate;
mod dedupe;
mod intern;

use dedupe::{CodexDedupe, CodexEventProvenance};

struct RolloutSources<'a> {
    sources: &'a [&'a paths::CodexUsageSource],
    selection_pool: Option<&'a [paths::CodexUsageFileGroup]>,
    overlap: Option<GroupedRead<'a>>,
}

pub(super) fn load_groups_with_diagnostics(
    shared: &SharedArgs,
    kind: AgentReportKind,
    pricing: Option<&PricingMap>,
    diagnostics: &Diagnostics,
) -> Result<(BTreeMap<String, CodexGroup>, bool)> {
    load_sources(
        &paths::codex_usage_sources()?,
        shared,
        kind,
        WeekDay::Monday,
        pricing,
        parser::RolloutReader {
            diagnostics,
            cache: None,
        },
        None,
    )
}

pub(super) fn load_groups_from_sources_with_diagnostics(
    sources: &[paths::CodexUsageSource],
    shared: &SharedArgs,
    kind: AgentReportKind,
    start_of_week: WeekDay,
    pricing: Option<&PricingMap>,
    diagnostics: &Diagnostics,
) -> Result<(BTreeMap<String, CodexGroup>, bool)> {
    load_groups_with_overlap(
        sources,
        shared,
        kind,
        start_of_week,
        pricing,
        diagnostics,
        None,
    )
}

pub(super) fn load_groups_with_overlap(
    sources: &[paths::CodexUsageSource],
    shared: &SharedArgs,
    kind: AgentReportKind,
    start_of_week: WeekDay,
    pricing: Option<&PricingMap>,
    diagnostics: &Diagnostics,
    overlap: Option<GroupedRead<'_>>,
) -> Result<(BTreeMap<String, CodexGroup>, bool)> {
    load_sources(
        sources,
        shared,
        kind,
        start_of_week,
        pricing,
        parser::RolloutReader {
            diagnostics,
            cache: FileCache::from_env().as_ref(),
        },
        overlap,
    )
}

fn load_sources(
    sources: &[paths::CodexUsageSource],
    shared: &SharedArgs,
    kind: AgentReportKind,
    start_of_week: WeekDay,
    pricing: Option<&PricingMap>,
    reader: parser::RolloutReader<'_>,
    overlap: Option<GroupedRead<'_>>,
) -> Result<(BTreeMap<String, CodexGroup>, bool)> {
    let source_refs = sources.iter().collect::<Vec<_>>();
    let mut discover = |emit: &mut dyn FnMut(usize, PathBuf)| {
        paths::visit_deduped_codex_usage_files(sources, reader.diagnostics, emit);
    };
    aggregate_discovered(
        RolloutSources {
            sources: &source_refs,
            selection_pool: None,
            overlap,
        },
        shared,
        kind,
        start_of_week,
        pricing,
        reader,
        &mut discover,
    )
}

pub(super) fn select_session_files(
    file_groups: &[paths::CodexUsageFileGroup],
    requested: &str,
    logical_only: bool,
) -> Vec<Vec<PathBuf>> {
    let requested = super::normalize_session_id(requested);
    let identity = |path: &Path| {
        path.file_name()
            .and_then(OsStr::to_str)
            .and_then(super::rollout_identity)
            .map(|(thread, rollout)| (thread == requested, thread != rollout))
    };
    let logical_session = logical_only
        || file_groups
            .iter()
            .flat_map(|group| &group.files)
            .any(|path| identity(path) == Some((true, true)));
    file_groups
        .iter()
        .map(|group| {
            group
                .files
                .iter()
                .filter(|path| {
                    identity(path).is_some_and(|(owned, _)| owned)
                        || (!logical_session
                            && super::session_id_matches(
                                &parser::codex_session_id(group.source.dir(), path),
                                requested,
                            ))
                })
                .cloned()
                .collect()
        })
        .collect()
}

pub(super) fn load_groups_from_file_selection(
    file_groups: &[paths::CodexUsageFileGroup],
    files_by_group: &[Vec<PathBuf>],
    shared: &SharedArgs,
    kind: AgentReportKind,
    pricing: Option<&PricingMap>,
    diagnostics: &Diagnostics,
) -> Result<BTreeMap<String, CodexGroup>> {
    let sources = file_groups
        .iter()
        .map(|group| &group.source)
        .collect::<Vec<_>>();
    let filtered = file_groups
        .iter()
        .zip(files_by_group)
        .any(|(group, files)| files.len() != group.files.len());
    aggregate_discovered(
        RolloutSources {
            sources: &sources,
            selection_pool: (filtered || has_date_bounds(shared)).then_some(file_groups),
            overlap: None,
        },
        shared,
        kind,
        WeekDay::Monday,
        pricing,
        parser::RolloutReader {
            diagnostics,
            cache: None,
        },
        &mut |emit| {
            for (group, files) in files_by_group.iter().enumerate() {
                for file in files {
                    emit(group, file.clone());
                }
            }
        },
    )
    .map(|(groups, _)| groups)
}

fn aggregate_discovered(
    RolloutSources {
        sources,
        selection_pool,
        overlap,
    }: RolloutSources<'_>,
    shared: &SharedArgs,
    kind: AgentReportKind,
    start_of_week: WeekDay,
    pricing: Option<&PricingMap>,
    reader: parser::RolloutReader<'_>,
    discover: &mut DiscoverFiles<'_>,
) -> Result<(BTreeMap<String, CodexGroup>, bool)> {
    let diagnostics = reader.diagnostics;
    let seen = CodexDedupe::new(usize::MAX, pricing).for_report(shared);
    let eligibility = match selection_pool {
        Some(_) => None,
        None => paths::CodexFileEligibility::from_shared(shared),
    };
    let histories = Mutex::new(replay::ReplayHistories::default());
    let deferred = parser::DeferredForks::default();
    let cost = |group: usize, path: &Path| {
        if eligibility
            .is_some_and(|filter| filter.path_decision(sources[group].dir(), path) != Some(true))
        {
            return None;
        }
        super::reader::large_rollout_cost(path, ccusage_core::profiler::metadata(path).ok()?.len())
    };
    let mut loaded = read_discovered_files(shared.single_thread, overlap, discover, cost, |file| {
        let source = sources[file.group];
        eligibility
            .is_none_or(|filter| filter.admit_file(source.dir(), &file.path, diagnostics))
            .then(|| -> Result<_> {
                let mut metadata = fold_rollout(&seen, None, source, file, reader, &deferred)?;
                if let Some(meta) = &mut metadata {
                    histories
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .observe(file.index, meta);
                }
                Ok(metadata)
            })
            .transpose()
    });
    let mut histories = histories
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .finish();
    let detected = !loaded.is_empty();
    let has_forks = loaded.iter().any(|(_, result)| {
        result
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .and_then(Option::as_ref)
            .is_some_and(CodexSessionMetadata::is_fork)
    });
    if has_forks {
        loaded.sort_unstable_by_key(|(file, _)| file.index);
        let bounded = selection_pool.is_some() || has_date_bounds(shared);
        let mut available = vec![Vec::new(); sources.len()];
        let mut probes = Vec::new();
        let mut replay_files = Vec::new();
        let mut forks = Vec::new();
        for (file, result) in loaded {
            let mut metadata = result?;
            if let Some(Some(meta)) = &mut metadata {
                meta.history = histories.remove(&file.index);
            }
            let dir = sources[file.group].dir();
            if metadata
                .as_ref()
                .and_then(Option::as_ref)
                .is_some_and(CodexSessionMetadata::is_fork)
            {
                forks.push(DiscoveredFile {
                    path: file.path.clone(),
                    ..file
                });
            }
            if bounded {
                if let Some(metadata) = metadata {
                    probes.push((file.path.clone(), dir, metadata));
                }
                if selection_pool.is_none() {
                    available[file.group].push(file.path);
                }
            } else if let Some(metadata) = metadata {
                replay_files.push(CodexReplayFile {
                    path: file.path,
                    sessions_dir: dir,
                    metadata: metadata.unwrap_or_default(),
                });
            }
        }
        let replay = if bounded {
            CodexReplayPlan::for_probes(
                probes,
                sources.iter().enumerate().map(|(index, source)| {
                    let files = match selection_pool {
                        Some(groups) => &groups[index].files,
                        None => &available[index],
                    };
                    (source.dir(), files.as_slice())
                }),
                shared.single_thread,
                diagnostics,
            )
        } else {
            CodexReplayPlan::new(replay_files, None, shared.single_thread, diagnostics)
        };
        seen.record_lineage_edges(replay.lineage_edges())?;
        ccusage_adapter_common::map_parallel(
            &forks,
            shared.single_thread,
            ccusage_adapter_common::Split::BySize(|file| &file.path),
            |file| {
                fold_rollout(
                    &seen,
                    Some(&replay),
                    sources[file.group],
                    file,
                    reader,
                    &deferred,
                )
                .map(|_| ())
            },
        )
        .into_iter()
        .collect::<Result<()>>()?;
    } else {
        let mut excluded = Vec::new();
        let mut has_lineage = false;
        for (file, result) in loaded {
            match result? {
                None => excluded.push(file),
                Some(metadata) => {
                    has_lineage |= metadata
                        .as_ref()
                        .is_some_and(|metadata| metadata.lineage_parent_id().is_some());
                }
            }
        }
        if has_lineage && !excluded.is_empty() {
            excluded.sort_unstable_by_key(|file| file.index);
            let excluded = excluded
                .into_iter()
                .map(|file| (file.path, sources[file.group].dir()))
                .collect::<Vec<_>>();
            seen.record_lineage_edges(&replay::read_lineage_edges(
                &excluded,
                shared.single_thread,
            ))?;
        }
    }
    seen.fold(shared, kind, start_of_week)
        .map(|groups| (groups, detected))
}

fn fold_rollout(
    seen: &CodexDedupe<'_>,
    replay: Option<&CodexReplayPlan>,
    source: &paths::CodexUsageSource,
    file: &DiscoveredFile,
    reader: parser::RolloutReader<'_>,
    deferred: &parser::DeferredForks,
) -> Result<Option<CodexSessionMetadata>> {
    let path = &file.path;
    let index = file.index;
    let mut provenance = CodexEventProvenance::new(index, source.configured_tier);
    let mut result = Ok(());
    let mut visit = |event: CodexTokenUsageEvent| {
        if result.is_ok()
            && !replay.is_some_and(|replay| {
                replay.is_replayed_compaction(path, event.response_id.as_deref())
            })
        {
            result = seen.record(&event, &mut provenance);
        }
    };
    let _span = ccusage_core::profiler::span("codex.fold_rollout");
    let metadata = if let Some(replay) = replay {
        parser::visit_codex_session_file_with_metadata(
            source.dir(),
            path,
            replay.fork_replay(path),
            &mut visit,
            reader,
            deferred.file(index),
        )
    } else {
        parser::visit_codex_session_file_unless_fork(
            source.dir(),
            path,
            &mut visit,
            reader,
            deferred.file(index),
        )
    };
    result?;
    if let Some(metadata) = &metadata {
        seen.record_lineage(&provenance, metadata, replay.is_some())?;
    }
    Ok(metadata.filter(|_| replay.is_none()))
}

fn has_date_bounds(shared: &SharedArgs) -> bool {
    shared.since.is_some() || shared.until.is_some()
}

#[cfg(test)]
mod tests;
