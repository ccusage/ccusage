use ccusage_adapter_common::{Split, fold_parents, map_parallel};
use ccusage_core::PricingMap;
use std::{
    collections::BTreeMap,
    hash::{Hash, Hasher},
    sync::{Arc, Mutex},
};

use compact_str::CompactString;
use rustc_hash::FxHasher;
use smallvec::SmallVec;

use crate::{
    CodexGroup, CodexServiceTier, CodexTokenUsageEvent, Result,
    cli::{AgentReportKind, SharedArgs, WeekDay},
    fast::{FxHashMap, FxHashSet},
    merge_codex_service_tiers,
    types::ConfiguredTiers,
};

use super::{
    CodexSessionMetadata,
    accumulate::{CodexModels, CodexPeriod, accumulate_codex_usage_into_group, codex_period_for},
    intern::{StringId, StringInterner},
};

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
struct CodexUsageKey {
    timestamp: crate::TimestampMs,
    model: StringId,
    usage: crate::CodexRawUsage,
    occurrence: u32,
}

const _: () = assert!(size_of::<CodexUsageKey>() == 64);

mod occurrences;
#[cfg(test)]
mod tests;
use occurrences::{CodexFileOccurrences, paired_copies, record_occurrence};

pub(super) struct CodexEventProvenance {
    file_index: u32,
    configured_tier: Option<CodexServiceTier>,
    occurrences: FxHashMap<CodexUsageKey, CodexFileOccurrences>,
    models: FxHashMap<CompactString, StringId>,
    session: Option<StringId>,
}

impl CodexEventProvenance {
    pub(super) fn new(file_index: usize, configured_tier: Option<CodexServiceTier>) -> Self {
        Self {
            file_index: u32::try_from(file_index).unwrap_or(u32::MAX),
            configured_tier,
            occurrences: FxHashMap::default(),
            models: FxHashMap::default(),
            session: None,
        }
    }
}

pub(super) struct CodexAttribution {
    file_index: u32,
    rollout_count: u32,
    session: StringId,
    pub(super) last_activity: CompactString,
    pub(super) is_fallback: bool,
    service_tier: Option<CodexServiceTier>,
    reported_tier: Option<CodexServiceTier>,
    configured_tiers: ConfiguredTiers,
}

impl CodexAttribution {
    fn new(
        event: &CodexTokenUsageEvent,
        provenance: &CodexEventProvenance,
        session: StringId,
    ) -> Self {
        Self {
            file_index: provenance.file_index,
            rollout_count: 0,
            session,
            last_activity: CompactString::new(&event.last_activity),
            is_fallback: event.is_fallback_model,
            service_tier: event.service_tier,
            reported_tier: event.service_tier,
            configured_tiers: provenance.configured_tier.into(),
        }
    }

    pub(super) fn pricing_tiers(&self) -> (Option<CodexServiceTier>, Option<ConfiguredTiers>) {
        let tier = self.service_tier.or_else(|| self.configured_tiers.single());
        let candidates =
            (tier.is_none() && self.configured_tiers.is_mixed()).then_some(self.configured_tiers);
        (tier, candidates)
    }

    pub(super) const fn recorded_tier(&self) -> Option<CodexServiceTier> {
        self.reported_tier
    }

    const fn report_tier_of(&mut self, copy: &Self) {
        self.reported_tier = merge_codex_service_tiers(self.reported_tier, copy.reported_tier);
    }

    fn merge(&mut self, mut incoming: Self) -> bool {
        self.service_tier = merge_codex_service_tiers(self.service_tier, incoming.service_tier);
        self.report_tier_of(&incoming);
        self.configured_tiers.merge(incoming.configured_tiers);
        self.rollout_count = self.rollout_count.max(incoming.rollout_count);
        if incoming.file_index >= self.file_index {
            return false;
        }
        incoming.service_tier = self.service_tier;
        incoming.reported_tier = self.reported_tier;
        incoming.configured_tiers = self.configured_tiers;
        incoming.rollout_count = self.rollout_count;
        *self = incoming;
        true
    }
}

struct CodexResponseUsage {
    key: CodexUsageKey,
    attribution: CodexAttribution,
}

#[derive(PartialEq, Eq)]
enum RecordedKey {
    Inline {
        timestamp: crate::TimestampMs,
        model: StringId,
        input: u32,
        read: u32,
        written: u32,
        output: u32,
        reasoning: u32,
        total: u32,
    },
    Full(Box<CodexUsageKey>),
}

impl RecordedKey {
    fn new(key: CodexUsageKey) -> Self {
        let usage = key.usage;
        match (
            key.occurrence,
            u32::try_from(usage.input_tokens),
            u32::try_from(usage.cached_input_tokens),
            u32::try_from(usage.cache_creation_tokens),
            u32::try_from(usage.output_tokens),
            u32::try_from(usage.reasoning_output_tokens),
            u32::try_from(usage.total_tokens),
        ) {
            (0, Ok(input), Ok(read), Ok(written), Ok(output), Ok(reasoning), Ok(total)) => {
                Self::Inline {
                    timestamp: key.timestamp,
                    model: key.model,
                    input,
                    read,
                    written,
                    output,
                    reasoning,
                    total,
                }
            }
            _ => Self::Full(Box::new(key)),
        }
    }

    fn signature(&self) -> CodexUsageKey {
        match *self {
            Self::Inline {
                timestamp,
                model,
                input,
                read,
                written,
                output,
                reasoning,
                total,
            } => CodexUsageKey {
                timestamp,
                model,
                usage: crate::CodexRawUsage {
                    input_tokens: u64::from(input),
                    cached_input_tokens: u64::from(read),
                    cache_creation_tokens: u64::from(written),
                    output_tokens: u64::from(output),
                    reasoning_output_tokens: u64::from(reasoning),
                    total_tokens: u64::from(total),
                },
                occurrence: 0,
            },
            Self::Full(ref values) => **values,
        }
    }
}

// NOTE(2026-12-27): Shards drain in hash order. Keep the original signature's hash so pricing batches split at the same overflows.
impl Hash for RecordedKey {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.signature().hash(h)
    }
}

struct CodexRecordedUsage {
    id: Arc<str>,
    attribution: CodexAttribution,
}

const _: () = assert!(size_of::<CodexAttribution>() == 40);
const _: () = assert!(size_of::<(RecordedKey, SmallVec<[CodexRecordedUsage; 1]>)>() == 104);

// NOTE(2026-12-28): A serial scan sees the selected files, then missing ancestors, then fork events. Copies can disagree, so keep the first parent and last thread in that order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LineageOrder {
    Discovery(u32),
    Ancestors,
    Replay(u32),
}

#[derive(Default)]
struct CodexLineage {
    threads: FxHashMap<StringId, (LineageOrder, CompactString)>,
    parents: FxHashMap<CompactString, (LineageOrder, CompactString)>,
}

impl CodexLineage {
    fn add_thread(&mut self, index: LineageOrder, session: StringId, thread: &str) {
        let entry = self
            .threads
            .entry(session)
            .or_insert_with(|| (index, CompactString::new(thread)));
        if index > entry.0 {
            *entry = (index, CompactString::new(thread));
        }
    }

    fn add_parent(&mut self, index: LineageOrder, thread: &str, parent: &str) {
        let entry = self
            .parents
            .entry(CompactString::new(thread))
            .or_insert_with(|| (index, CompactString::new(parent)));
        if index < entry.0 {
            *entry = (index, CompactString::new(parent));
        }
    }

    fn parent(&self, thread: &CompactString) -> Option<&CompactString> {
        self.parents.get(thread).map(|(_, parent)| parent)
    }

    // NOTE(2026-11-20, #2208): A fork and its ancestors each send their own requests after the fork, while unrelated sessions with the same recordless usage hold copies of one request. Matches at the same fork depth never descend from one another, so each depth counts once.
    fn fork_depths(&self, sessions: &[StringId], related: &[StringId]) -> Vec<usize> {
        if self.parents.is_empty() {
            return vec![0; sessions.len()];
        }
        let mut participants = FxHashSet::default();
        let parents = sessions
            .iter()
            .map(|session| {
                let (_, thread) = self.threads.get(session)?;
                participants.insert(thread);
                self.parent(thread)
            })
            .collect::<Vec<_>>();
        participants.extend(
            related
                .iter()
                .filter_map(|session| self.threads.get(session).map(|(_, thread)| thread)),
        );
        let depths = fold_parents(
            parents.iter().copied().flatten(),
            |thread| self.parent(thread),
            |thread, depth| depth.unwrap_or(0) + usize::from(participants.contains(thread)),
            |cycle| {
                cycle
                    .iter()
                    .filter(|thread| participants.contains(**thread))
                    .count()
            },
        );
        parents
            .into_iter()
            .map(|parent| parent.map_or(0, |thread| depths[thread]))
            .collect()
    }

    fn collapse_copies(
        &self,
        attributions: Vec<CodexAttribution>,
        related: &[StringId],
    ) -> Vec<CodexAttribution> {
        if self.parents.is_empty() {
            return attributions
                .into_iter()
                .reduce(|mut first, next| {
                    first.merge(next);
                    first
                })
                .into_iter()
                .collect();
        }
        let sessions = attributions
            .iter()
            .map(|attribution| attribution.session)
            .collect::<Vec<_>>();
        let depths = self.fork_depths(&sessions, related);
        let mut requests = Vec::<CodexAttribution>::new();
        let mut by_depth = FxHashMap::<usize, usize>::default();
        for (depth, attribution) in depths.into_iter().zip(attributions) {
            if let Some(&index) = by_depth.get(&depth) {
                requests[index].merge(attribution);
            } else {
                by_depth.insert(depth, requests.len());
                requests.push(attribution);
            }
        }
        requests
    }
}

#[derive(Default)]
struct CodexDedupeMap {
    usage: FxHashMap<CodexUsageKey, CodexAttribution>,
    responses: FxHashMap<CompactString, CodexResponseUsage>,
    recorded: FxHashMap<RecordedKey, SmallVec<[CodexRecordedUsage; 1]>>,
    other_sessions: FxHashMap<CodexUsageKey, Vec<CodexAttribution>>,
    copy_indexes: FxHashMap<CodexUsageKey, FxHashMap<StringId, usize>>,
}

impl CodexDedupeMap {
    fn record_legacy(&mut self, key: CodexUsageKey, attribution: CodexAttribution) {
        let Some(existing) = self.usage.get_mut(&key) else {
            self.usage.insert(key, attribution);
            return;
        };
        if existing.session == attribution.session {
            existing.merge(attribution);
            return;
        }
        let sessions = self.other_sessions.entry(key).or_default();
        // NOTE(2026-12-26): Mirrors usually add one copy. Bound the linear scan without allocating a separate table for every mirrored event.
        let position = if sessions.len() < 8 {
            sessions
                .iter()
                .position(|item| item.session == attribution.session)
                .unwrap_or(sessions.len())
        } else {
            let index = self.copy_indexes.entry(key).or_insert_with(|| {
                sessions
                    .iter()
                    .enumerate()
                    .map(|(i, item)| (item.session, i))
                    .collect()
            });
            *index.entry(attribution.session).or_insert(sessions.len())
        };
        if let Some(copy) = sessions.get_mut(position) {
            copy.merge(attribution);
        } else {
            sessions.push(attribution);
        }
    }

    fn into_usage(
        self,
        lineage: &CodexLineage,
    ) -> impl Iterator<Item = (CodexUsageKey, CodexAttribution)> {
        let Self {
            mut usage,
            responses,
            mut recorded,
            mut other_sessions,
            copy_indexes,
        } = self;
        drop(copy_indexes);
        let mut pairing_sessions = FxHashMap::<CodexUsageKey, Vec<StringId>>::default();
        // NOTE(2026-11-20, #2366): A recordless occurrence can only be a copy of a named request at the same fork depth. A fork's own request that shares a signature with an ancestor's recorded request is a separate request.
        for (packed, requests) in &mut recorded {
            if usage.is_empty() {
                break;
            }
            let signature = packed.signature();
            let mut recordless = Vec::new();
            let mut stand_in = signature;
            while let Some(item) = usage.get(&stand_in) {
                let sessions = other_sessions.get(&stand_in).into_iter().flatten();
                for attribution in std::iter::once(item).chain(sessions) {
                    recordless.push((
                        stand_in.occurrence,
                        attribution.session,
                        attribution.rollout_count,
                    ));
                }
                stand_in.occurrence += 1;
            }
            if recordless.is_empty() {
                continue;
            }
            let sessions = requests
                .iter()
                .map(|request| request.attribution.session)
                .chain(recordless.iter().map(|(_, session, _)| *session))
                .collect::<Vec<_>>();
            let depths = lineage.fork_depths(&sessions, &[]);
            let (named_depths, recordless_depths) = depths.split_at(requests.len());
            let depth_of = recordless
                .iter()
                .zip(recordless_depths)
                .map(|((_, session, _), depth)| (*session, *depth))
                .collect::<FxHashMap<_, _>>();
            let mut levels = recordless_depths.to_vec();
            levels.sort_unstable();
            levels.dedup();
            for depth in levels {
                let named = named_depths.iter().filter(|level| **level == depth).count();
                if named == 0 {
                    continue;
                }
                let at_depth = recordless
                    .iter()
                    .zip(recordless_depths)
                    .filter(|(_, level)| **level == depth)
                    .map(|(occurrence, _)| *occurrence);
                let recordless_count = at_depth
                    .clone()
                    .map(|(occurrence, _, _)| occurrence + 1)
                    .max()
                    .unwrap_or_default();
                let max_in_rollout = requests
                    .iter()
                    .zip(named_depths)
                    .filter(|(_, level)| **level == depth)
                    .map(|(request, _)| request.attribution.rollout_count)
                    .chain(at_depth.map(|(_, _, rollout_count)| rollout_count))
                    .max()
                    .unwrap_or_default();
                let named = u32::try_from(named).unwrap_or(u32::MAX);
                let paired = paired_copies(named, recordless_count, max_in_rollout);
                let copy = |attribution: &CodexAttribution| {
                    depth_of.get(&attribution.session) == Some(&depth)
                };
                // NOTE(2026-12-02, #2546): With one named request at this depth, every paired copy is a copy of it. Its recorded tier then belongs in the report even though pricing keeps the named request's own attribution.
                let mut named_request = (named == 1).then(|| {
                    requests
                        .iter_mut()
                        .zip(named_depths)
                        .find_map(|(request, level)| {
                            (*level == depth).then_some(&mut request.attribution)
                        })
                });
                let mut report_copy = |attribution: &CodexAttribution| {
                    if let Some(Some(request)) = named_request.as_mut() {
                        request.report_tier_of(attribution);
                    }
                };
                for occurrence in 0..paired {
                    stand_in.occurrence = occurrence;
                    if usage.get(&stand_in).is_some_and(copy)
                        && let Some(attribution) = usage.remove(&stand_in)
                    {
                        report_copy(&attribution);
                    }
                    if let Some(sessions) = other_sessions.get_mut(&stand_in) {
                        sessions.retain(|attribution| {
                            let paired = copy(attribution);
                            if paired {
                                report_copy(attribution);
                            }
                            !paired
                        });
                        if sessions.is_empty() {
                            other_sessions.remove(&stand_in);
                        }
                    }
                }
            }
            pairing_sessions.insert(signature, sessions);
        }
        let mut recordless_matches = Vec::new();
        for (key, sessions) in other_sessions {
            let matches = usage.remove(&key).into_iter().chain(sessions).collect();
            // NOTE(2026-11-20, #2366): Settlement measures fork depth against every session that matched the signature during pairing. Paired copies are already removed, so their threads would otherwise drop out and change a fork's depth.
            let related = pairing_sessions
                .get(&CodexUsageKey {
                    occurrence: 0,
                    ..key
                })
                .map_or(&[][..], Vec::as_slice);
            recordless_matches.extend(
                lineage
                    .collapse_copies(matches, related)
                    .into_iter()
                    .map(|attribution| (key, attribution)),
            );
        }
        let named = recorded.into_iter().flat_map(|(packed, requests)| {
            let signature = packed.signature();
            requests
                .into_iter()
                .map(move |request| (signature, request.attribution))
        });
        usage
            .into_iter()
            .chain(recordless_matches)
            .chain(named)
            .chain(
                responses
                    .into_values()
                    .map(|record| (record.key, record.attribution)),
            )
    }
}

fn shard_index(key: &impl Hash, width: usize) -> Result<usize> {
    let mut hasher = FxHasher::default();
    key.hash(&mut hasher);
    let count = u64::try_from(width).map_err(|error| crate::cli_error(error.to_string()))?;
    usize::try_from(hasher.finish() % count).map_err(|error| crate::cli_error(error.to_string()))
}

const SHARDS_PER_BATCH: usize = 8;

pub(super) struct CodexDedupe<'a> {
    pricing: Option<&'a PricingMap>,
    window: Option<ccusage_core::ReportWindow>,
    shards: Vec<Mutex<CodexDedupeMap>>,
    models: Mutex<CodexModels>,
    sessions: Mutex<StringInterner<CompactString>>,
    lineage: Mutex<CodexLineage>,
}

impl<'a> CodexDedupe<'a> {
    pub(super) fn new(files: usize, pricing: Option<&'a PricingMap>) -> Self {
        let workers = ccusage_adapter_common::worker_count(false, files);
        // NOTE(2026-12-26): At one shard per worker a small machine buffers the whole report in one batch. Spread large inputs over at least four batches without adding threads.
        let count = if workers == 1 {
            1
        } else {
            workers.max(4 * SHARDS_PER_BATCH).min(files)
        };
        Self::with_shards(count, pricing)
    }

    pub(super) fn with_shards(count: usize, pricing: Option<&'a PricingMap>) -> Self {
        Self {
            pricing,
            window: None,
            shards: (0..count.max(1))
                .map(|_| Mutex::new(CodexDedupeMap::default()))
                .collect(),
            models: Mutex::new(CodexModels::default()),
            sessions: Mutex::new(StringInterner::default()),
            lineage: Mutex::new(CodexLineage::default()),
        }
    }

    pub(super) fn for_report(mut self, shared: &SharedArgs) -> Self {
        if super::has_date_bounds(shared) {
            self.window = Some(ccusage_core::ReportWindow::from_shared(shared));
        }
        self
    }

    fn shard(&self, key: &impl Hash) -> Result<&Mutex<CodexDedupeMap>> {
        Ok(&self.shards[shard_index(key, self.shards.len())?])
    }

    pub(super) fn record(
        &self,
        event: &CodexTokenUsageEvent,
        provenance: &mut CodexEventProvenance,
    ) -> Result<()> {
        let session = if let Some(session) = provenance.session {
            session
        } else {
            let session = self
                .sessions
                .lock()
                .map_err(|_| crate::cli_error("codex interner poisoned"))?
                .intern(&event.session_id, || CompactString::new(&event.session_id))?;
            provenance.session = Some(session);
            session
        };
        // NOTE(2026-12-26): A response can have copies on different dates. All other keys include the timestamp. Preserve session lineage even for skipped rows.
        if event.response_id.is_none()
            && self
                .window
                .as_ref()
                .is_some_and(|window| !window.contains_timestamp(event.timestamp))
        {
            return Ok(());
        }
        let mut key = CodexUsageKey {
            timestamp: event.timestamp,
            model: self.intern_model(provenance, &event.model)?,
            usage: event.raw_usage(),
            occurrence: 0,
        };
        let mut attribution = CodexAttribution::new(event, provenance, session);
        if let Some(response) = &event.response_id {
            let mut shard = self
                .shard(response)?
                .lock()
                .map_err(|_| crate::cli_error("codex dedupe poisoned"))?;
            if let Some(record) = shard.responses.get_mut(response.as_str()) {
                if record.attribution.merge(attribution) {
                    record.key = key;
                }
            } else {
                shard.responses.insert(
                    CompactString::new(response),
                    CodexResponseUsage { key, attribution },
                );
            }
        } else {
            let shard = self.shard(&key)?;
            let recorded = event.record_response_id.is_some();
            let (occurrence, rollout_count) =
                record_occurrence(provenance.occurrences.entry(key).or_default(), recorded)
                    .ok_or_else(|| {
                        crate::cli_error("too many identical Codex usage events in one rollout")
                    })?;
            attribution.rollout_count = rollout_count;
            if !recorded {
                key.occurrence = occurrence;
            }
            let mut shard = shard
                .lock()
                .map_err(|_| crate::cli_error("codex dedupe poisoned"))?;
            if let Some(id) = &event.record_response_id {
                let requests = shard.recorded.entry(RecordedKey::new(key)).or_default();
                if let Some(request) = requests.iter_mut().find(|request| request.id == *id) {
                    request.attribution.merge(attribution);
                } else {
                    requests.push(CodexRecordedUsage {
                        id: Arc::clone(id),
                        attribution,
                    });
                }
            } else {
                shard.record_legacy(key, attribution);
            }
        }
        Ok(())
    }

    pub(super) fn record_lineage(
        &self,
        provenance: &CodexEventProvenance,
        metadata: &CodexSessionMetadata,
        replay: bool,
    ) -> Result<()> {
        let Some(thread) = metadata.session_id() else {
            return Ok(());
        };
        let mut lineage = self
            .lineage
            .lock()
            .map_err(|_| crate::cli_error("codex lineage poisoned"))?;
        let order = if replay {
            LineageOrder::Replay(provenance.file_index)
        } else {
            LineageOrder::Discovery(provenance.file_index)
        };
        if let Some(session) = provenance.session {
            lineage.add_thread(order, session, thread);
        }
        if let Some(parent) = metadata.lineage_parent_id() {
            lineage.add_parent(order, thread, parent);
        }
        Ok(())
    }

    pub(super) fn record_lineage_edges(&self, edges: &[(String, String)]) -> Result<()> {
        let mut lineage = self
            .lineage
            .lock()
            .map_err(|_| crate::cli_error("codex lineage poisoned"))?;
        for (thread, parent) in edges {
            lineage.add_parent(LineageOrder::Ancestors, thread, parent);
        }
        Ok(())
    }

    fn intern_model(
        &self,
        provenance: &mut CodexEventProvenance,
        logged: &str,
    ) -> Result<StringId> {
        let cache = &mut provenance.models;
        if let Some(id) = cache.get(logged) {
            return Ok(*id);
        }

        let id = self
            .models
            .lock()
            .map_err(|_| crate::cli_error("codex interner poisoned"))?
            .intern(logged, self.pricing)?;
        cache.insert(CompactString::new(logged), id);
        Ok(id)
    }

    pub(super) fn fold(
        mut self,
        shared: &SharedArgs,
        kind: AgentReportKind,
        start_of_week: WeekDay,
    ) -> Result<BTreeMap<String, CodexGroup>> {
        let models = self
            .models
            .into_inner()
            .map_err(|_| crate::cli_error("codex interner poisoned"))?;
        let sessions = self
            .sessions
            .into_inner()
            .map_err(|_| crate::cli_error("codex interner poisoned"))?;
        let lineage = self
            .lineage
            .into_inner()
            .map_err(|_| crate::cli_error("codex lineage poisoned"))?;
        let window = ccusage_core::ReportWindow::from_shared(shared);
        type Row = (CodexPeriod, CodexUsageKey, CodexAttribution);
        let select = |(key, attribution): (CodexUsageKey, CodexAttribution)| {
            let period = codex_period_for(
                key.timestamp,
                attribution.session,
                kind,
                start_of_week,
                &window,
            )?;
            Some((period, key, attribution))
        };
        let accumulate = |groups: &mut FxHashMap<CodexPeriod, CodexGroup>,
                          (period, key, attribution): &Row|
         -> Result<()> {
            let model = models
                .resolved
                .values
                .get(key.model.index())
                .ok_or_else(|| crate::cli_error("missing interned Codex model"))?;
            accumulate_codex_usage_into_group(
                groups.entry(*period).or_default(),
                key.usage,
                model,
                key.timestamp,
                attribution,
            );
            Ok(())
        };
        let poisoned = || crate::cli_error("codex dedupe poisoned");
        let width = self.shards.len().min(SHARDS_PER_BATCH);
        let mut labeled = BTreeMap::new();
        let mut finish = |groups: FxHashMap<CodexPeriod, CodexGroup>| {
            for (period, group) in groups {
                labeled.insert(period.label(kind, &sessions), group);
            }
        };
        if shared.single_thread || width == 1 || !enough_to_partition(&mut self.shards)? {
            let mut groups = FxHashMap::default();
            for shard in self.shards {
                let records = shard.into_inner().map_err(|_| poisoned())?;
                for row in records.into_usage(&lineage).filter_map(select) {
                    accumulate(&mut groups, &row)?;
                }
            }
            finish(groups);
            return Ok(labeled);
        }

        // NOTE(2026-12-26): The serial fold drains these shards in order. Keep that order for each period so the same input maps split pricing batches at the same overflows.
        let owners = (0..width)
            .map(|index| (index, Mutex::new(FxHashMap::default())))
            .collect::<Vec<_>>();
        for slice in self.shards.chunks(SHARDS_PER_BATCH) {
            let parts = map_parallel(slice, shared.single_thread, Split::ByCount, |shard| {
                let records = std::mem::take(&mut *shard.lock().map_err(|_| poisoned())?);
                let mut buckets = (0..width).map(|_| Vec::new()).collect::<Vec<_>>();
                for row in records.into_usage(&lineage).filter_map(select) {
                    buckets[shard_index(&row.0, width)?].push(row);
                }
                Ok(buckets)
            })
            .into_iter()
            .collect::<Result<Vec<_>>>()?;
            map_parallel(
                &owners,
                shared.single_thread,
                Split::ByCount,
                |(bucket, owner)| -> Result<()> {
                    let mut groups = owner.lock().map_err(|_| poisoned())?;
                    for part in &parts {
                        for row in &part[*bucket] {
                            accumulate(&mut groups, row)?;
                        }
                    }
                    Ok(())
                },
            )
            .into_iter()
            .collect::<Result<()>>()?;
        }
        for (_, owner) in owners {
            finish(owner.into_inner().map_err(|_| poisoned())?);
        }
        Ok(labeled)
    }
}

fn enough_to_partition(shards: &mut [Mutex<CodexDedupeMap>]) -> Result<bool> {
    const MIN_PARALLEL_ROWS: usize = 16_384;
    let mut remaining = MIN_PARALLEL_ROWS;
    for shard in shards {
        let shard = shard
            .get_mut()
            .map_err(|_| crate::cli_error("codex dedupe poisoned"))?;
        remaining = remaining
            .saturating_sub(shard.usage.len() + shard.recorded.len() + shard.responses.len());
        if remaining == 0 {
            return Ok(true);
        }
    }
    Ok(false)
}
