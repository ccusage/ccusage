use std::{
    path::Path,
    sync::{Mutex, PoisonError},
};

use ccusage_adapter_common::{
    file_cache::{Entry, FileCache, MAX_PAYLOAD, Source, open_source},
    jsonl::{Encoding, jsonl_encoding},
};

use super::{
    CodexForkReplay, CodexOwnershipMarker, CodexRawUsage, CodexReplayFilter, CodexReplayResolution,
    CodexServiceTier, CodexSessionMetadata, CodexTokenUsageEvent, ParentUsage, TimestampMs,
};

use crate::reader::RolloutVersion;

mod limits;
mod wire;

const SCHEMA: &[u8] = b"codex-rollout-v2";

pub(super) enum Lookup<'a> {
    Direct,
    Hit(Box<Rollout>, u64),
    Miss(Box<Writer<'a>>),
}

pub(super) struct Writer<'a> {
    entry: Entry<'a>,
    pub(super) source: Source,
}

impl<'a> Lookup<'a> {
    pub(super) fn open(cache: Option<&'a FileCache>, path: &'a Path) -> Self {
        let Some(cache) = cache else {
            return Self::Direct;
        };
        if jsonl_encoding(path) != Some(Encoding::Zstd) {
            return Self::Direct;
        }
        let Some(entry) = cache.entry(path, SCHEMA) else {
            return Self::Direct;
        };
        let Some(mut source) = open_source(path) else {
            return Self::Direct;
        };
        if let Some(hit) = entry.load(&mut source)
            && let Some(rollout) = Rollout::decode(&hit)
            && rollout.valid()
        {
            return Self::Hit(Box::new(rollout), source.opened_bytes());
        }
        if source.rewind().is_err() {
            return Self::Direct;
        }
        Self::Miss(Box::new(Writer { entry, source }))
    }
}

pub(super) struct Rollout {
    is_session_meta: bool,
    session_id: Option<String>,
    parent_id: Option<String>,
    lineage_parent_id: Option<String>,
    timestamp: Option<i64>,
    spawned: bool,
    compactions: Vec<(String, i64)>,
    records: Vec<Record>,
}

enum Record {
    Marker(CodexOwnershipMarker, Option<String>),
    Usage {
        timestamp: i64,
        activity: String,
        model: String,
        fallback: bool,
        tier: Option<CodexServiceTier>,
        usage: CodexRawUsage,
        response: Option<String>,
        record: Option<String>,
    },
}

pub(super) struct Recording {
    records: Vec<Record>,
    bytes: usize,
    limit: usize,
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            records: Vec::new(),
            bytes: 0,
            limit: MAX_PAYLOAD,
        }
    }
}

impl Recording {
    pub(super) fn for_fork() -> Self {
        Self {
            limit: FORK_BYTES,
            ..Self::default()
        }
    }

    fn reserve(&mut self, strings: usize) -> bool {
        self.bytes = self
            .bytes
            .saturating_add(size_of::<Record>())
            .saturating_add(strings);
        self.bytes <= self.limit
    }

    pub(super) fn marker(&mut self, marker: CodexOwnershipMarker, thread: Option<&str>) {
        if self.reserve(thread.map_or(0, str::len)) {
            self.records
                .push(Record::Marker(marker, thread.map(str::to_owned)));
        }
    }

    pub(super) fn event(&mut self, event: &CodexTokenUsageEvent) {
        let strings = event.model.len()
            + event.last_activity.len()
            + event.response_id.as_deref().map_or(0, str::len)
            + event.record_response_id.as_deref().map_or(0, str::len);
        if !self.reserve(strings) {
            return;
        }
        self.records.push(Record::Usage {
            timestamp: event.timestamp.as_millis(),
            activity: event.last_activity.clone(),
            model: event.model.clone(),
            fallback: event.is_fallback_model,
            tier: event.service_tier,
            usage: event.raw_usage(),
            response: event.response_id.clone(),
            record: event.record_response_id.as_deref().map(str::to_owned),
        });
    }
}

// NOTE(2026-12-27): Probing a compressed fork can decompress its entire first frame. Retain small forks until their parents are known to avoid decoding them twice.
#[derive(Default)]
pub(crate) struct DeferredForks(Mutex<Batch>);

#[derive(Default)]
struct Batch {
    bytes: usize,
    files: super::FxHashMap<usize, (RolloutVersion, Box<Rollout>)>,
}

#[derive(Clone, Copy)]
pub(crate) struct ForkFile<'a> {
    index: usize,
    batch: &'a DeferredForks,
}

impl DeferredForks {
    pub(crate) fn file(&self, index: usize) -> ForkFile<'_> {
        ForkFile { index, batch: self }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Batch> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

const REPORT_BYTES: usize = 16 << 20;
const FORK_BYTES: usize = 1 << 20;
const ARCHIVE_BYTES: u64 = 2 << 20;

const MAX_SCAN: usize = 8 << 20;

pub(super) struct Reservation<'a> {
    file: ForkFile<'a>,
    remaining: usize,
    refund: usize,
}

impl<'a> ForkFile<'a> {
    pub(super) fn reserve(self, archive_bytes: u64) -> Option<Reservation<'a>> {
        if archive_bytes > ARCHIVE_BYTES {
            return None;
        }
        let mut batch = self.batch.lock();
        if batch.bytes > REPORT_BYTES - FORK_BYTES {
            return None;
        }
        batch.bytes += FORK_BYTES;
        Some(Reservation {
            file: self,
            remaining: MAX_SCAN,
            refund: FORK_BYTES,
        })
    }

    pub(super) fn take(self, path: &Path) -> Option<Lookup<'a>> {
        let (version, rollout) = self.batch.lock().files.remove(&self.index)?;
        let current = ccusage_core::profiler::metadata(path).ok()?;
        (RolloutVersion::from_metadata(&current).ok()? == version)
            .then_some(Lookup::Hit(rollout, current.len()))
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.file.batch.lock().bytes -= self.refund;
    }
}

impl Reservation<'_> {
    pub(super) fn scan(&mut self, bytes: usize) -> bool {
        let Some(remaining) = self.remaining.checked_sub(bytes) else {
            return false;
        };
        self.remaining = remaining;
        true
    }

    pub(super) fn save(
        mut self,
        version: RolloutVersion,
        metadata: &CodexSessionMetadata,
        recording: Recording,
    ) {
        let bytes = recording.footprint()
            + size_of::<(RolloutVersion, Rollout)>()
            + metadata.session_id.as_ref().map_or(0, String::len)
            + metadata.parent_id.as_ref().map_or(0, String::len)
            + metadata.lineage_parent_id.as_ref().map_or(0, String::len);
        if bytes > FORK_BYTES {
            return;
        }
        self.refund -= bytes;
        self.file.batch.lock().files.insert(
            self.file.index,
            (version, Box::new(recording.finish(metadata, None))),
        );
    }
}

impl Recording {
    fn footprint(&self) -> usize {
        self.bytes
            .saturating_add((self.records.capacity() - self.records.len()) * size_of::<Record>())
    }

    pub(super) fn too_large(&self) -> bool {
        self.footprint() > self.limit
    }
}

impl Writer<'_> {
    pub(super) fn store(
        &self,
        metadata: &CodexSessionMetadata,
        history: Option<&ParentUsage>,
        recording: Recording,
    ) {
        if recording.bytes > MAX_PAYLOAD {
            return;
        }
        let rollout = recording.finish(metadata, history);
        if rollout.valid()
            && let Some(payload) = rollout.encode()
        {
            self.entry.store(&self.source, &payload);
        }
    }
}

impl Recording {
    fn finish(self, metadata: &CodexSessionMetadata, history: Option<&ParentUsage>) -> Rollout {
        Rollout {
            is_session_meta: metadata.is_session_meta,
            session_id: metadata.session_id.clone(),
            parent_id: metadata.parent_id.clone(),
            lineage_parent_id: metadata.lineage_parent_id.clone(),
            timestamp: metadata.timestamp.map(TimestampMs::as_millis),
            spawned: metadata.spawned,
            compactions: history
                .into_iter()
                .flat_map(|h| &h.compactions)
                .map(|(id, timestamp)| (id.clone(), timestamp.as_millis()))
                .collect(),
            records: self.records,
        }
    }
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:".contains(&b))
}

pub(super) fn matches_replay(
    is_fork: bool,
    session_id: Option<&str>,
    spawned: bool,
    replay: Option<CodexForkReplay<'_>>,
) -> bool {
    is_fork == replay.is_some()
        && replay.is_none_or(|fork| {
            fork.child_id == session_id.filter(|id| !id.trim().is_empty())
                && fork.ends_at_usage_record == spawned
        })
}

impl Rollout {
    pub(super) fn matches_replay(&self, replay: Option<CodexForkReplay<'_>>) -> bool {
        matches_replay(
            self.parent_id.is_some(),
            self.session_id.as_deref(),
            self.spawned,
            replay,
        )
    }

    fn valid(&self) -> bool {
        let instant = |ms| TimestampMs::from_instant_millis(ms).is_some();
        self.timestamp.is_none_or(instant)
            && self.session_id.as_deref().is_none_or(identifier)
            && self.parent_id.as_deref().is_none_or(identifier)
            && self.lineage_parent_id.as_deref().is_none_or(identifier)
            && self
                .compactions
                .iter()
                .all(|(id, ms)| identifier(id) && instant(*ms))
            && self.records.iter().all(|record| match record {
                Record::Marker(_, thread) => thread.as_deref().is_none_or(identifier),
                Record::Usage {
                    timestamp,
                    activity,
                    model,
                    usage,
                    response,
                    record,
                    ..
                } => {
                    instant(*timestamp)
                        && crate::parse_ts_timestamp(activity)
                            == Some(TimestampMs::from_millis(*timestamp))
                        && identifier(model)
                        && response.as_deref().is_none_or(identifier)
                        && record.as_deref().is_none_or(identifier)
                        && !(response.is_some() && record.is_some())
                        && !usage.is_empty()
                        && super::normalize_codex_raw_usage(*usage) == *usage
                }
            })
    }

    pub(super) fn replay<'a>(
        self,
        session_id: &str,
        metadata: &mut CodexSessionMetadata,
        candidate: Option<ParentUsage>,
        history: &mut Option<ParentUsage>,
        filter: &mut CodexReplayFilter<'a>,
        emit: &mut impl FnMut(CodexTokenUsageEvent),
    ) -> Option<&'a str> {
        *metadata = CodexSessionMetadata {
            is_session_meta: self.is_session_meta,
            session_id: self.session_id,
            parent_id: self.parent_id,
            lineage_parent_id: self.lineage_parent_id,
            timestamp: self.timestamp.map(TimestampMs::from_millis),
            spawned: self.spawned,
            history: None,
        };
        if let Some(mut parent) = candidate {
            if metadata.is_fork() {
                return None;
            }
            if metadata.session_id().is_some() {
                parent.compactions.extend(
                    self.compactions
                        .into_iter()
                        .map(|(id, ms)| (id, TimestampMs::from_millis(ms))),
                );
                *history = Some(parent);
            }
        }
        let mut missing_parent = None;
        for record in self.records {
            match record {
                Record::Marker(marker, thread) => {
                    if let Some(CodexReplayResolution::MissingParent(parent)) =
                        filter.observe_marker(marker, thread.as_deref(), emit)
                    {
                        missing_parent = Some(parent);
                    }
                }
                Record::Usage {
                    timestamp,
                    activity,
                    model,
                    fallback,
                    tier,
                    usage,
                    response,
                    record,
                } => {
                    let event = CodexTokenUsageEvent {
                        session_id: session_id.to_owned(),
                        response_id: response,
                        record_response_id: record.map(Into::into),
                        timestamp: TimestampMs::from_millis(timestamp),
                        last_activity: activity,
                        model,
                        is_fallback_model: fallback,
                        service_tier: tier,
                        input_tokens: usage.input_tokens,
                        cached_input_tokens: usage.cached_input_tokens,
                        cache_creation_tokens: usage.cache_creation_tokens,
                        output_tokens: usage.output_tokens,
                        reasoning_output_tokens: usage.reasoning_output_tokens,
                        total_tokens: usage.total_tokens,
                    };
                    if let Some(history) = history.as_mut() {
                        history.record(&event);
                    }
                    filter.visit(event, emit);
                }
            }
        }
        if let Some(history) = history {
            history.compact();
        }
        missing_parent
    }
}

#[cfg(test)]
mod tests;
