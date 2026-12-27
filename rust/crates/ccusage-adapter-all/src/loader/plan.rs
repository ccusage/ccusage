use std::{collections::BTreeMap, sync::Arc};

use ccusage_adapter_common::{
    ReadOverlap, claims,
    source::{LoadKind, SourceOptions, UsageSource},
};

use super::{RunSource, RunSourceKind, pi_stores::resolve_pi_stores};
use crate::{
    PricingMap, Result,
    adapter::{claude, codex, opencode, pi},
    cli::{AgentReportKind, SharedArgs, SourceArgs},
    sources::SOURCES,
    types::{AgentLoadSpec, AgentRows, LoadedAgentRows},
};

pub(super) fn run_sources<'a>(
    shared: &'a SharedArgs,
    sources: &'a BTreeMap<String, SourceArgs>,
) -> Result<Vec<RunSource<'a>>> {
    let default_pi = SourceOptions::from_source(sources.get("pi"));
    let mut pi_stores =
        resolve_pi_stores(&shared.pi_stores, default_pi, shared.single_thread)?.into_iter();
    let mut run_sources = SOURCES
        .iter()
        .map(|source| {
            let args = sources.get(source.id());
            let kind = match source.id() {
                id if id == claude::SOURCE.id() => RunSourceKind::Claude,
                id if id == opencode::SOURCE.id() => RunSourceKind::OpenCode,
                id if id == pi::SOURCE.id() => pi_stores
                    .next()
                    .map_or(RunSourceKind::BuiltIn(*source), |store| {
                        RunSourceKind::PiStore(Box::new(store))
                    }),
                _ => RunSourceKind::BuiltIn(*source),
            };
            RunSource {
                source: kind,
                shared: args.map_or(shared, |args| &args.shared),
                options: SourceOptions::from_source(args),
            }
        })
        .collect::<Vec<_>>();
    for store in pi_stores {
        run_sources.push(RunSource {
            source: RunSourceKind::PiStore(Box::new(store)),
            shared,
            options: SourceOptions::default(),
        });
    }
    Ok(run_sources)
}

pub(super) fn shared_readers(sources: &[RunSource<'_>]) -> Option<[&'static str; 2]> {
    let pair = [claude::SOURCE.id(), codex::SOURCE.id()];
    pair.iter()
        .all(|&id| {
            sources.iter().any(|s| {
                s.source().id() == id
                    && !s.shared.single_thread
                    && s.shared.since.is_none()
                    && s.shared.until.is_none()
            })
        })
        .then_some(pair)
}

pub(super) fn load_specs<'a>(
    load_kind: LoadKind,
    sources: &'a [RunSource<'a>],
    pricing: &'a BTreeMap<&'static str, Arc<PricingMap>>,
    overlap: &'a ReadOverlap,
) -> Vec<AgentLoadSpec<'a>> {
    let (mut claims_tx, mut claims_rx) = if linked_sources(sources).is_some() {
        let (sender, receiver) = claims::channel();
        (Some(sender), Some(receiver))
    } else {
        (None, None)
    };
    let mut specs = Vec::with_capacity(sources.len());
    let share = shared_readers(sources);
    for (index, source) in sources.iter().enumerate() {
        let id = source.source().id();
        let mut request = source.request(load_kind, pricing.get(id).map(Arc::as_ref));
        if share.is_some_and(|ids| ids.contains(&id)) {
            request.options.read_overlap = Some(overlap);
        }
        let load: Box<dyn FnOnce() -> Result<AgentRows> + Send + '_> = match &source.source {
            RunSourceKind::Claude => match claims_tx.take() {
                Some(sender) => Box::new(move || {
                    let (rows, counted) =
                        claude::SOURCE.load_with_claims(&request, || sender.requested())?;
                    sender.publish(counted);
                    Ok(rows)
                }),
                None => Box::new(move || claude::SOURCE.load_rows(&request)),
            },
            RunSourceKind::OpenCode => match claims_rx.take() {
                Some(receiver) => Box::new(move || {
                    let ((), rows) = opencode::SOURCE.load_with_claims(&request, |sessions| {
                        let counted = match sessions {
                            Some(sessions) => receiver.receive(sessions)?,
                            None => claims::ClaudeCounted::nothing(),
                        };
                        Ok(((), counted))
                    })?;
                    Ok(rows)
                }),
                None => Box::new(move || opencode::SOURCE.load_rows(&request)),
            },
            RunSourceKind::BuiltIn(_) | RunSourceKind::PiStore(_) => {
                Box::new(move || source.source().load_rows(&request))
            }
        };
        specs.push(AgentLoadSpec {
            index,
            agent: id,
            progress_agent: crate::progress::UsageLoadAgent(source.source().label()),
            load,
        });
    }
    specs
}

// NOTE(2026-11-01, #2007): OpenCode's claude-agent provider records the same main-thread turns that Claude Code writes to its transcript. Cross-source claims keep matching turns from being counted twice.
fn linked_sources(sources: &[RunSource<'_>]) -> Option<(usize, usize)> {
    let claude = sources
        .iter()
        .position(|s| matches!(s.source, RunSourceKind::Claude))?;
    let opencode = sources
        .iter()
        .position(|s| matches!(s.source, RunSourceKind::OpenCode))?;
    Some((claude, opencode))
}

pub(super) fn load_serial(
    kind: LoadKind,
    sources: &[RunSource<'_>],
    pricing: &BTreeMap<&'static str, Arc<PricingMap>>,
    progress: &mut crate::progress::UsageLoadProgress,
) -> Result<Vec<LoadedAgentRows>> {
    let request = |index: usize| {
        let source = &sources[index];
        source.request(kind, pricing.get(source.source().id()).map(Arc::as_ref))
    };
    let label = |index: usize| crate::progress::UsageLoadAgent(sources[index].source().label());
    let loaded = |index: usize, agent_rows| LoadedAgentRows {
        index,
        agent: sources[index].source().id(),
        agent_rows,
    };
    let mut rows = Vec::with_capacity(sources.len());
    let linked = linked_sources(sources);
    for (index, source) in sources.iter().enumerate() {
        if let Some((claude, opencode)) = linked {
            if index == opencode {
                continue;
            }
            if index == claude {
                // NOTE(2026-12-24, #2786): The parallel loaders each wait for the other. Resolve the claims inline to avoid deadlocking a single reader.
                progress.start(label(opencode));
                let (native, mirrors) = opencode::SOURCE
                    .load_with_claims(&request(opencode), |mut wanted| {
                        progress.start(label(claude));
                        let result = claude::SOURCE
                            .load_with_claims(&request(claude), || wanted.take())
                            .inspect_err(|_| progress.fail(label(claude)))?;
                        progress.succeed(label(claude));
                        Ok(result)
                    })
                    .inspect_err(|_| progress.fail(label(opencode)))?;
                progress.succeed(label(opencode));
                rows.push(loaded(claude, native));
                rows.push(loaded(opencode, mirrors));
                continue;
            }
        }
        progress.start(label(index));
        let result = source
            .source()
            .load_rows(&request(index))
            .inspect_err(|_| progress.fail(label(index)))?;
        progress.succeed(label(index));
        rows.push(loaded(index, result));
    }
    rows.sort_by_key(|row| row.index);
    Ok(rows)
}

pub(super) fn needs_daily_family(kinds: &[AgentReportKind]) -> bool {
    kinds
        .iter()
        .any(|&kind| LoadKind::for_report(kind) == LoadKind::Day)
}

pub(super) fn needs_session(kinds: &[AgentReportKind]) -> bool {
    kinds
        .iter()
        .any(|&kind| LoadKind::for_report(kind) == LoadKind::Session)
}
