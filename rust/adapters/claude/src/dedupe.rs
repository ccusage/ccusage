use std::{
    hash::{BuildHasher, Hash, Hasher},
    num::NonZeroU64,
    path::PathBuf,
    sync::Arc,
};

use ccusage_core::{
    Speed, TimestampMs, TokenUsageRaw,
    fast::{FxHashMap, FxHashSet},
};
use rustc_hash::FxHasher;
use smallvec::SmallVec;

use super::paths::usage_file_order;

struct DedupeIndex {
    index: usize,
    session_alias: Option<Arc<str>>,
}

enum Bucket {
    Single(usize),
    Shared(Box<SmallVec<[DedupeIndex; 2]>>),
}

impl Bucket {
    fn entries(&self) -> impl Iterator<Item = (usize, Option<&str>)> {
        let (single, shared): (_, &[DedupeIndex]) = match self {
            Self::Single(index) => (Some((*index, None)), &[]),
            Self::Shared(entries) => (None, entries),
        };
        single.into_iter().chain(
            shared
                .iter()
                .map(|entry| (entry.index, entry.session_alias.as_deref())),
        )
    }

    fn find_map<T>(&self, mut find: impl FnMut(usize, Option<&str>) -> Option<T>) -> Option<T> {
        self.entries().find_map(|(slot, alias)| find(slot, alias))
    }

    fn insert(&mut self, index: usize, alias: Option<&str>) {
        if self
            .find_map(|slot, session| (slot == index && session == alias).then_some(()))
            .is_some()
        {
            return;
        }
        self.push(DedupeIndex {
            index,
            session_alias: alias.map(Arc::from),
        });
    }

    fn push(&mut self, next: DedupeIndex) {
        match self {
            Self::Single(first) => {
                let previous = DedupeIndex {
                    index: *first,
                    session_alias: None,
                };
                *self = Self::Shared(Box::new(smallvec::smallvec![previous, next]));
            }
            Self::Shared(entries) => entries.push(next),
        }
    }
}

#[derive(Default)]
pub(super) struct DedupeIndexes {
    buckets: FxHashMap<u64, Bucket>,
    merged: FxHashMap<usize, usize>,
    rewrite_owners: FxHashMap<usize, Box<str>>,
    completion_rewrites: FxHashSet<RewriteKey>,
    adopted_rows: FxHashSet<(u64, u64)>,
    copies: Vec<(usize, Arc<str>)>,
}

impl DedupeIndexes {
    fn insert(&mut self, hash: u64, index: usize, alias: Option<&str>) {
        self.buckets
            .entry(hash)
            .and_modify(|bucket| bucket.insert(index, alias))
            .or_insert_with(|| match alias {
                None => Bucket::Single(index),
                Some(session) => Bucket::Shared(Box::new(smallvec::smallvec![DedupeIndex {
                    index,
                    session_alias: Some(Arc::from(session)),
                }])),
            });
    }

    // NOTE(2026-12-25): New slots are appended in order. Scanning a shared replay route for each one makes reused message IDs quadratic.
    fn insert_new(&mut self, hash: u64, index: usize) {
        self.buckets
            .entry(hash)
            .and_modify(|bucket| {
                let last = match bucket {
                    Bucket::Single(first) => Some(*first),
                    Bucket::Shared(entries) => entries.last().map(|entry| entry.index),
                };
                if last != Some(index) {
                    bucket.push(DedupeIndex {
                        index,
                        session_alias: None,
                    });
                }
            })
            .or_insert(Bucket::Single(index));
    }

    fn request_id<'a>(&'a self, index: usize, row: &'a impl DedupEntry) -> Option<&'a str> {
        row.request_id()
            .or_else(|| self.rewrite_owners.get(&index).map(AsRef::as_ref))
    }

    // NOTE(2026-12-27, #2946): A rewrite can win on tokens or recorded price without carrying a request ID. Its slot still belongs to the parent, even when the parent arrived second.
    fn remember_parent(
        &mut self,
        index: usize,
        kept: &impl DedupEntry,
        discarded: &impl DedupEntry,
    ) {
        if kept.request_id().is_none()
            && !discarded.is_sidechain()
            && let Some(request) = discarded.request_id()
            && let Some(key) = entry_exact_hash(discarded)
        {
            self.rewrite_owners
                .entry(index)
                .or_insert_with(|| request.into());
            self.insert(key, index, None);
        }
    }

    fn request_slot<E: DedupEntry>(&self, slot: &Message, update: &E, rows: &[E]) -> Option<usize> {
        let message = update.message_id()?;
        let request = update.request_id()?;
        let matching = |slot| {
            let index = self.resolve(slot);
            let row = &rows[index];
            (row.message_id() == Some(message) && self.request_id(index, row) == Some(request))
                .then_some(index)
        };
        match slot {
            Message::Pending => None,
            Message::Single(slot) => matching(*slot),
            Message::Indexed => self
                .buckets
                .get(&entry_exact_hash(update)?)?
                .find_map(|slot, _| matching(slot)),
        }
    }

    fn requestless_rewrite<E: DedupEntry>(
        &self,
        key: u64,
        parent: usize,
        update: &E,
        rows: &[E],
    ) -> Option<usize> {
        let expected = prompt(update)?;
        self.buckets.get(&key)?.find_map(|slot, _| {
            let index = self.resolve(slot);
            let row = &rows[index];
            (index != parent
                && self.request_id(index, row).is_none()
                && prompt(row).as_ref() == Some(&expected))
            .then_some(index)
        })
    }

    fn resolve(&self, mut index: usize) -> usize {
        while let Some(&survivor) = self.merged.get(&index) {
            index = survivor;
        }
        index
    }
}

// NOTE(2026-03-09, #886): Claude Code bills fast-mode usage at a higher rate. Prefer the fast record when otherwise equal copies disagree on speed.
fn reports_more_of_the_request<E: DedupEntry>(candidate: &E, existing: &E) -> bool {
    let detail = |entry: &E| {
        let usage = entry.usage();
        let speed_rank = match usage.speed {
            None => 0,
            Some(Speed::Standard) => 1,
            Some(Speed::Fast) => 2,
        };
        (
            speed_rank,
            usage.cache_creation.is_some(),
            entry.records_cost(),
        )
    };
    detail(candidate) > detail(existing)
}

// NOTE(2026-09-18, #1765): Claude Code can copy a response into multiple transcripts with the same message and request IDs. Match those IDs across sessions.
fn usage_dedupe_hash(
    message_id: &str,
    request_id: Option<&str>,
    session_id: &str,
    timestamp: TimestampMs,
) -> u64 {
    let mut hasher = FxHasher::default();
    message_id.hash(&mut hasher);
    request_id.hash(&mut hasher);
    if request_id.is_none() {
        session_id.hash(&mut hasher);
        // NOTE(2026-09-25, #1799): Some gateways reuse a message ID for independent responses without request IDs. Keep their distinct timestamps separate.
        timestamp.hash(&mut hasher);
    }
    hasher.finish()
}

// NOTE(2026-11-20, #2255): Claude Code writes each content block of a response on its own line with its own timestamp. Without a request ID, match blocks across timestamps only when the transcript chain places them in one response (#1838, #1935).
fn response_dedupe_hash(message_id: &str, session_id: &str, response: NonZeroU64) -> u64 {
    let mut hasher = FxHasher::default();
    "response".hash(&mut hasher);
    message_id.hash(&mut hasher);
    session_id.hash(&mut hasher);
    response.hash(&mut hasher);
    hasher.finish()
}

fn requestless_response_hash(entry: &impl DedupEntry) -> Option<u64> {
    let response = entry.request().response()?;
    Some(response_dedupe_hash(
        entry.message_id()?,
        entry.session_id(),
        response,
    ))
}

fn sidechain_replay_dedupe_hash(message_id: &str, session_id: &str) -> u64 {
    let mut hasher = FxHasher::default();
    "sidechain-replay".hash(&mut hasher);
    message_id.hash(&mut hasher);
    session_id.hash(&mut hasher);
    hasher.finish()
}

fn sidechain_entry_replay_dedupe_hash(message_id: &str, session_id: &str) -> u64 {
    let mut hasher = FxHasher::default();
    "sidechain-replay-entry".hash(&mut hasher);
    message_id.hash(&mut hasher);
    session_id.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn ordered_batches<E>(mut files: Vec<(PathBuf, Vec<E>)>) -> Vec<Vec<E>> {
    files.sort_by(|(left, _), (right, _)| usage_file_order(left, right));
    files.into_iter().map(|(_, rows)| rows).collect()
}

pub(super) fn dedupe_files<E: DedupEntry>(
    files: Vec<(PathBuf, Vec<E>)>,
) -> (Vec<E>, Vec<(usize, Arc<str>)>) {
    let _span = ccusage_core::profiler::span("claude.dedupe");
    let batches = ordered_batches(files);
    let entry_count = batches.iter().map(Vec::len).sum();
    dedupe_ordered(batches, entry_count)
}

fn dedupe_ordered<E: DedupEntry, B: AsRef<[E]> + IntoIterator<Item = E>>(
    batches: impl IntoIterator<Item = B>,
    entry_count: usize,
) -> (Vec<E>, Vec<(usize, Arc<str>)>) {
    let batches: Vec<_> = batches.into_iter().collect();
    let index = MessageIndex::new(batches.iter().flat_map(|batch| batch.as_ref()), entry_count);
    dedupe_rows(batches.into_iter().flatten().enumerate(), index)
}

pub(super) fn dedupe_borrowed<'a, E: DedupEntry + 'a>(
    batches: impl Iterator<Item = &'a [E]> + Clone,
    entry_count: usize,
) -> (Vec<&'a E>, Vec<(usize, Arc<str>)>) {
    let rows = batches.flatten();
    let index = MessageIndex::new(rows.clone(), entry_count);
    // NOTE(2026-12-27, #2956): Only identical parents share a position. Each sidechain completion needs its own position so it can be consumed exactly once.
    let occurrences = rows
        .enumerate()
        .flat_map(|(position, row)| std::iter::repeat_n((position, row), row.occurrences()));
    dedupe_rows(occurrences, index)
}

pub(super) fn logical_rows<E: DedupEntry>(entries: &[E]) -> impl Iterator<Item = &E> + Clone {
    entries
        .iter()
        .flat_map(|row| std::iter::repeat_n(row, row.occurrences()))
}

fn dedupe_rows<E: DedupEntry>(
    rows: impl Iterator<Item = (usize, E)>,
    index: MessageIndex,
) -> (Vec<E>, Vec<(usize, Arc<str>)>) {
    let MessageIndex {
        mut messages,
        by_row,
        completions,
        replays,
    } = index;
    let mut deduped_indexes = DedupeIndexes {
        completion_rewrites: completions
            .iter()
            .flat_map(|c| c.rewrites.iter().copied())
            .collect(),
        ..DedupeIndexes::default()
    };
    let mut deduped = Vec::with_capacity(by_row.len());
    let mut copies = Vec::new();
    let mut updates = Vec::with_capacity(completions.len());
    let mut completions = completions.into_iter().peekable();
    let mut replays = replays.into_iter().peekable();
    for (position, entry) in rows {
        let slot = by_row[position];
        let replayed = replays.next_if_eq(&position).is_some();
        let completion = completions.next_if(|c| c.position == position);
        if let Some(completion) = completion {
            let mut update = entry;
            if completion.in_hook_session {
                update.include_hook_session();
            }
            updates.push((slot, update, completion.rewrites));
            continue;
        }
        if replayed {
            continue;
        }
        if let Some((index, discarded)) = push_message(
            entry,
            &mut messages[slot],
            &mut deduped_indexes,
            &mut deduped,
        ) && !discarded.is_sidechain()
            && discarded.session_id() != deduped[index].session_id()
        {
            copies.push((index, discarded.owned_session_id()));
        }
    }
    for (slot, mut update, rewrites) in updates {
        let Some(index) = deduped_indexes.request_slot(&messages[slot], &update, &deduped) else {
            push_message(
                update,
                &mut messages[slot],
                &mut deduped_indexes,
                &mut deduped,
            );
            continue;
        };
        for key in rewrites {
            if let Some(rewrite) =
                deduped_indexes.requestless_rewrite(key.bucket, index, &update, &deduped)
            {
                if deduped[rewrite].in_hook_session() {
                    update.include_hook_session();
                }
                merge_slots(&mut deduped_indexes, &mut deduped, index, rewrite);
            }
        }
        if update.in_hook_session() {
            deduped[index].include_hook_session();
        }
        let current = &deduped[index];
        if (!current.records_cost() || update.records_cost())
            && (requested_prompt(current) == requested_prompt(&update)
                || reports_more_usage(&update, current))
        {
            if !current.is_sidechain() {
                copies.push((index, current.owned_session_id()));
            }
            deduped[index] = update;
        }
    }
    if deduped_indexes.merged.is_empty() {
        return (deduped, copies);
    }
    copies.append(&mut deduped_indexes.copies);
    let mut kept = vec![usize::MAX; deduped.len()];
    let mut survivors = Vec::with_capacity(deduped.len() - deduped_indexes.merged.len());
    for (index, entry) in deduped.into_iter().enumerate() {
        if !deduped_indexes.merged.contains_key(&index) {
            kept[index] = survivors.len();
            survivors.push(entry);
        }
    }
    for (index, _) in &mut copies {
        *index = kept[deduped_indexes.resolve(*index)];
    }
    (survivors, copies)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Request {
    Id(Box<str>),
    Missing(Option<NonZeroU64>),
}

const _: () = assert!(size_of::<Request>() == size_of::<Option<Box<str>>>());

impl Request {
    pub(super) fn new(request_id: Option<String>, response: Option<NonZeroU64>) -> Self {
        request_id.map_or(Self::Missing(response), |id| Self::Id(id.into_boxed_str()))
    }

    pub(super) fn id(&self) -> Option<&str> {
        match self {
            Self::Id(id) => Some(id),
            Self::Missing(_) => None,
        }
    }

    pub(super) fn response(&self) -> Option<NonZeroU64> {
        match self {
            Self::Id(_) => None,
            Self::Missing(response) => *response,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct DedupKey {
    pub(super) timestamp: TimestampMs,
    pub(super) session_id: Arc<str>,
    pub(super) message_id: Option<Box<str>>,
    pub(super) request: Request,
}

impl DedupKey {
    pub(super) fn advisor(&self, index: usize) -> Self {
        Self {
            timestamp: self.timestamp,
            session_id: Arc::clone(&self.session_id),
            message_id: self
                .message_id
                .as_ref()
                .map(|id| format!("{id}:advisor:{index}").into_boxed_str()),
            request: self.request.clone(),
        }
    }
}

pub(super) trait DedupEntry {
    fn timestamp(&self) -> TimestampMs;
    fn session_id(&self) -> &str;
    fn owned_session_id(&self) -> Arc<str>;
    fn message_id(&self) -> Option<&str>;
    fn request(&self) -> &Request;
    fn request_id(&self) -> Option<&str> {
        self.request().id()
    }
    fn is_sidechain(&self) -> bool;
    fn usage(&self) -> &TokenUsageRaw;
    fn model(&self) -> Option<&str>;
    fn records_cost(&self) -> bool;
    fn occurrences(&self) -> usize {
        1
    }
    fn in_hook_session(&self) -> bool {
        false
    }
    fn include_hook_session(&mut self) {}
}

impl<E: DedupEntry> DedupEntry for &E {
    fn timestamp(&self) -> TimestampMs {
        E::timestamp(self)
    }
    fn session_id(&self) -> &str {
        E::session_id(self)
    }
    fn owned_session_id(&self) -> Arc<str> {
        E::owned_session_id(self)
    }
    fn message_id(&self) -> Option<&str> {
        E::message_id(self)
    }
    fn request(&self) -> &Request {
        E::request(self)
    }
    fn is_sidechain(&self) -> bool {
        E::is_sidechain(self)
    }
    fn usage(&self) -> &TokenUsageRaw {
        E::usage(self)
    }
    fn model(&self) -> Option<&str> {
        E::model(self)
    }
    fn records_cost(&self) -> bool {
        E::records_cost(self)
    }
    fn occurrences(&self) -> usize {
        E::occurrences(self)
    }
}

fn usage_token_total(entry: &impl DedupEntry) -> u64 {
    ccusage_core::total_usage_tokens(*entry.usage())
}

struct MessageIndex {
    messages: Vec<Message>,
    by_row: Vec<usize>,
    completions: Vec<Completion>,
    replays: Vec<usize>,
}

impl MessageIndex {
    fn new<'a, E: DedupEntry + 'a>(
        rows: impl Iterator<Item = &'a E> + Clone,
        entry_count: usize,
    ) -> Self {
        let mut ids = FxHashMap::with_capacity_and_hasher(entry_count, Default::default());
        let mut origins = Vec::with_capacity(entry_count);
        let mut by_row = Vec::with_capacity(entry_count);
        for row in rows.clone() {
            let next = origins.len();
            let slot = match row.message_id() {
                Some(id) => {
                    let hash = ids.hasher().hash_one(id);
                    *ids.entry(hash).or_insert(next)
                }
                None => next,
            };
            if slot == next {
                origins.push(Origins::default());
            }
            if row.is_sidechain() {
                origins[slot].sides = origins[slot].sides.saturating_add(1);
            } else {
                origins[slot].parent = true;
            }
            by_row.push(slot);
        }
        drop(ids);
        // NOTE(2026-12-27, #2946): Only messages seen in both streams can have a completion. Keep every copy in those groups until the price and timestamp checks finish.
        let candidates = rows.enumerate().filter(|(position, _)| {
            let origin = &origins[by_row[*position]];
            origin.parent && origin.sides != 0
        });
        let replays = if origins
            .iter()
            .any(|origin| origin.parent && origin.sides > 1)
        {
            let mut shared = candidates
                .clone()
                .filter(|(position, _)| origins[by_row[*position]].sides > 1)
                .map(|(position, row)| (position, row as &dyn DedupEntry));
            copied_replays(&mut shared)
        } else {
            Vec::new()
        };
        let completions = completed_responses(candidates);
        let messages = vec![Message::Pending; origins.len()];
        Self {
            messages,
            by_row,
            completions,
            replays,
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Route<'a> {
    Session(&'a str),
    Request(&'a str),
}

// NOTE(2026-12-27, #913): A /btw replay can change request IDs in its own session, then keep its new ID across sessions (#1765). Resolve both links before a parent replaces the replay.
fn copied_replays(rows: &mut dyn Iterator<Item = (usize, &dyn DedupEntry)>) -> Vec<usize> {
    let mut groups: FxHashMap<_, Vec<_>> = FxHashMap::default();
    for (position, row) in rows {
        if let Some(message) = row.message_id().filter(|id| !id.is_empty()) {
            groups.entry(message).or_default().push((position, row));
        }
    }
    let mut copies = Vec::new();
    'message: for group in groups.values() {
        let Some((_, first)) = group.first() else {
            continue;
        };
        if group
            .iter()
            .all(|(_, row)| row.session_id() == first.session_id())
        {
            continue;
        }
        let requestless = || group.iter().filter(|(_, row)| row.request_id().is_none());
        if requestless().next().is_some() && requestless().all(|(_, row)| row.is_sidechain()) {
            continue;
        }
        // NOTE(2026-12-27, #913): A record without a request ID leaves the charges in its session ambiguous. Follow links through that session, but leave its sidechains to the timestamp and response checks.
        let ambiguous = requestless()
            .map(|(_, row)| row.session_id())
            .collect::<FxHashSet<_>>();
        let mut pending = Vec::new();
        let mut routes: FxHashMap<_, Vec<_>> = FxHashMap::default();
        for &(position, row) in group {
            let id = match row.request_id() {
                None => continue,
                Some("") => continue 'message,
                Some(id) => id,
            };
            let request = Route::Request(id);
            let session = Route::Session(row.session_id());
            if row.is_sidechain() {
                routes.entry(session).or_default().push((position, request));
                routes.entry(request).or_default().push((position, session));
            } else {
                pending.extend([session, request]);
            }
        }
        while let Some(route) = pending.pop() {
            let Some(neighbors) = routes.remove(&route) else {
                continue;
            };
            for (position, next) in neighbors {
                if let Route::Session(id) = route
                    && !ambiguous.contains(id)
                {
                    copies.push(position);
                }
                pending.push(next);
            }
        }
    }
    copies.sort_unstable();
    copies
}

#[derive(Default)]
struct Origins {
    parent: bool,
    sides: u8,
}

#[derive(Clone)]
enum Message {
    Pending,
    Single(usize),
    Indexed,
}

fn push_message<E: DedupEntry>(
    entry: E,
    slot: &mut Message,
    indexes: &mut DedupeIndexes,
    rows: &mut Vec<E>,
) -> Option<(usize, E)> {
    let Some(id) = entry.message_id() else {
        rows.push(entry);
        return None;
    };

    if let Message::Pending = *slot {
        *slot = Message::Single(rows.len());
        rows.push(entry);
        return None;
    }
    if let Message::Single(index) = *slot {
        let first = &rows[index];
        if first.message_id() == Some(id)
            && first.request() == entry.request()
            && (entry.request_id().is_some() || first.timestamp() == entry.timestamp())
            && first.is_sidechain() == entry.is_sidechain()
            && first.session_id() == entry.session_id()
        {
            if indexes.should_replace(&entry, first) {
                rows[index] = entry;
            }
            return None;
        }
        if let Some(key) = entry_exact_hash(first) {
            index_entry(indexes, first, key, index);
        }
        *slot = Message::Indexed;
    }
    push_deduped_entry(entry, indexes, rows)
}

pub(super) fn push_deduped_entry<E: DedupEntry>(
    entry: E,
    deduped_indexes: &mut DedupeIndexes,
    deduped: &mut Vec<E>,
) -> Option<(usize, E)> {
    let requestless_hashes = requestless_hashes(&entry);
    let dedupe_lookup = entry.message_id().map(|message_id| {
        let request_id = entry.request_id();
        let exact_hash = usage_dedupe_hash(
            message_id,
            request_id,
            entry.session_id(),
            entry.timestamp(),
        );
        let requestless_match = |hash: u64| {
            deduped_indexes.buckets.get(&hash)?.find_map(|slot, _| {
                let index = deduped_indexes.resolve(slot);
                let existing = &deduped[index];
                (existing.message_id() == Some(message_id)).then_some(index)
            })
        };
        let existing_index = if request_id.is_none() {
            let exact = requestless_match(exact_hash);
            let response = requestless_response_hash(&entry).and_then(requestless_match);
            match (exact, response) {
                (Some(exact), Some(response)) if exact != response => {
                    Some(merge_slots(deduped_indexes, deduped, exact, response))
                }
                (exact, response) => exact.or(response),
            }
        } else {
            deduped_indexes
                .buckets
                .get(&exact_hash)
                .and_then(|indexes| {
                    indexes.find_map(|slot, _| {
                        let index = deduped_indexes.resolve(slot);
                        let existing = &deduped[index];
                        (existing.message_id() == Some(message_id)
                            && deduped_indexes
                                .request_id(index, existing)
                                .is_none_or(|id| Some(id) == request_id))
                        .then_some(index)
                    })
                })
        };
        let index = claim_replays(
            &entry,
            message_id,
            exact_hash,
            existing_index,
            deduped_indexes,
            deduped,
        );
        (exact_hash, index)
    });

    if let Some((hash, Some(index))) = dedupe_lookup {
        if deduped[index].session_id() != entry.session_id()
            && let Some(message_id) = entry.message_id()
        {
            let existing_session_id = deduped[index].session_id();
            for session_id in [entry.session_id(), existing_session_id] {
                for route_hash in [
                    sidechain_replay_dedupe_hash(message_id, session_id),
                    sidechain_entry_replay_dedupe_hash(message_id, session_id),
                ] {
                    deduped_indexes.insert(route_hash, index, Some(session_id));
                }
            }
        }
        for hash in requestless_hashes.into_iter().flatten() {
            deduped_indexes.insert(hash, index, None);
        }
        let discarded = if deduped_indexes.should_replace(&entry, &deduped[index]) {
            let previous = std::mem::replace(&mut deduped[index], entry);
            if entry_exact_hash(&previous) != Some(hash) {
                deduped_indexes.insert(hash, index, None);
            }
            let survivor = &deduped[index];
            let replay_route_changed = previous.session_id() != survivor.session_id()
                || previous.is_sidechain() != survivor.is_sidechain()
                || previous.message_id() != survivor.message_id();
            if replay_route_changed && let Some(message_id) = survivor.message_id() {
                let session_id = survivor.session_id();
                deduped_indexes.insert(
                    sidechain_replay_dedupe_hash(message_id, session_id),
                    index,
                    None,
                );
                if survivor.is_sidechain() {
                    deduped_indexes.insert(
                        sidechain_entry_replay_dedupe_hash(message_id, session_id),
                        index,
                        None,
                    );
                }
            }
            previous
        } else {
            entry
        };
        deduped_indexes.remember_parent(index, &deduped[index], &discarded);
        return Some((index, discarded));
    }

    let index = deduped.len();
    deduped.push(entry);
    if let Some((hash, None)) = dedupe_lookup {
        index_entry(deduped_indexes, &deduped[index], hash, index);
    }
    None
}

// NOTE(2026-05-25, #913): Claude Code /btw sidechains can replay parent usage with the same message ID and a new request ID. Match across request IDs to avoid overcounting (https://github.com/ccusage/ccusage/issues/913).
// NOTE(2026-12-27, #2255): A parent claims every surviving replay in its session at once, but only one record without a request ID. Claiming on every line would let a repeated parent absorb a different request's charge.
fn claim_replays<E: DedupEntry>(
    entry: &E,
    message_id: &str,
    exact_hash: u64,
    matched: Option<usize>,
    deduped_indexes: &mut DedupeIndexes,
    deduped: &mut [E],
) -> Option<usize> {
    let session = entry.session_id();
    if entry.is_sidechain() {
        return matched.or_else(|| {
            let route = sidechain_replay_dedupe_hash(message_id, session);
            deduped_indexes
                .buckets
                .get(&route)?
                .find_map(|slot, alias| {
                    let index = deduped_indexes.resolve(slot);
                    let existing = &deduped[index];
                    (existing.message_id() == Some(message_id)
                        && alias.unwrap_or(existing.session_id()) == session)
                        .then_some(index)
                })
        });
    }
    if let Some(index) = matched
        && entry.request_id().is_some()
        && !deduped[index].is_sidechain()
        && deduped[index].request_id().is_none()
    {
        let owner = sidechain_entry_replay_dedupe_hash(message_id, deduped[index].session_id());
        deduped_indexes.adopted_rows.insert((exact_hash, owner));
    }
    let route = sidechain_entry_replay_dedupe_hash(message_id, session);
    let Some(bucket) = deduped_indexes.buckets.get(&route) else {
        return matched;
    };
    let mut may_adopt = matched.is_none_or(|index| {
        deduped[index].is_sidechain() || deduped[index].session_id() != session
    }) && !deduped_indexes.adopted_rows.contains(&(exact_hash, route));
    let mut adopted = false;
    let mut kept = matched;
    let mut replays = SmallVec::<[usize; 2]>::new();
    for (slot, alias) in bucket.entries() {
        let index = deduped_indexes.resolve(slot);
        let existing = &deduped[index];
        let is_parent = !existing.is_sidechain();
        if is_parent && !(may_adopt && absorbs_unclaimed_replay(entry, existing)) {
            continue;
        }
        if kept == Some(index)
            || existing.message_id() != Some(message_id)
            || alias.unwrap_or(existing.session_id()) != session
        {
            continue;
        }
        if is_parent {
            if deduped_indexes
                .request_id(index, existing)
                .is_some_and(|id| Some(id) != entry.request_id())
            {
                continue;
            }
            may_adopt = false;
            adopted = true;
        }
        if kept.is_none() {
            kept = Some(index);
        } else {
            replays.push(index);
        }
    }
    if adopted {
        deduped_indexes.adopted_rows.insert((exact_hash, route));
    }
    let kept = kept?;
    for replay in replays {
        let replay = deduped_indexes.resolve(replay);
        merge_slots(deduped_indexes, deduped, kept, replay);
    }
    Some(kept)
}

fn index_entry<E: DedupEntry>(
    deduped_indexes: &mut DedupeIndexes,
    entry: &E,
    hash: u64,
    index: usize,
) {
    deduped_indexes.insert_new(hash, index);
    if let Some(response_hash) = requestless_response_hash(entry) {
        deduped_indexes.insert_new(response_hash, index);
    }
    if let Some(message_id) = entry.message_id() {
        let session_id = entry.session_id();
        deduped_indexes.insert_new(sidechain_replay_dedupe_hash(message_id, session_id), index);
        if entry.is_sidechain() {
            deduped_indexes.insert_new(
                sidechain_entry_replay_dedupe_hash(message_id, session_id),
                index,
            );
        }
    }
}

// NOTE(2026-11-20, #2255): A slot can hold records at several timestamps, of several transcript responses and of several sessions, for example blocks of one response, a same-timestamp rewrite, or a sidechain replay absorbed by a request-bearing parent that a copy in another session later replaced. Each requestless record stays findable by its own timestamp and response key, whose hashes already name its message and session, so a match is checked against the bucket rather than the survivor, and an explicit request ID likewise stays findable once a requestless record wins its slot. A record matching two slots by those keys connects them, so the slots merge.
fn requestless_hashes(entry: &impl DedupEntry) -> [Option<u64>; 2] {
    if entry.request_id().is_some() {
        return [None, None];
    }
    [entry_exact_hash(entry), requestless_response_hash(entry)]
}

// NOTE(2026-11-20, #2255): A requestless record at a replay's timestamp can win the replay's slot before any parent absorbs the replay. The slot then still waits for its parent, so a request-bearing record may absorb it although the survivor is no longer a sidechain record.
fn absorbs_unclaimed_replay(candidate: &impl DedupEntry, existing: &impl DedupEntry) -> bool {
    candidate.request_id().is_some()
        && existing.request_id().is_none()
        && candidate.session_id() == existing.session_id()
}

fn merge_slots<E: DedupEntry>(
    deduped_indexes: &mut DedupeIndexes,
    deduped: &mut [E],
    kept: usize,
    merged: usize,
) -> usize {
    if kept == merged {
        return kept;
    }
    if !deduped[kept].is_sidechain()
        && !deduped[merged].is_sidechain()
        && let Some(left) = deduped_indexes.request_id(kept, &deduped[kept])
        && let Some(right) = deduped_indexes.request_id(merged, &deduped[merged])
        && left != right
    {
        return kept;
    }
    if deduped_indexes.should_replace(&deduped[merged], &deduped[kept]) {
        deduped.swap(kept, merged);
    }
    if let Some(owner) = deduped_indexes.rewrite_owners.remove(&merged) {
        deduped_indexes.rewrite_owners.entry(kept).or_insert(owner);
    }
    let forwarded = &deduped[merged];
    deduped_indexes.remember_parent(kept, &deduped[kept], forwarded);
    if !forwarded.is_sidechain() && forwarded.session_id() != deduped[kept].session_id() {
        deduped_indexes
            .copies
            .push((kept, forwarded.owned_session_id()));
    }
    deduped_indexes.merged.insert(merged, kept);
    kept
}

fn entry_exact_hash(entry: &impl DedupEntry) -> Option<u64> {
    entry.message_id().map(|message_id| {
        usage_dedupe_hash(
            message_id,
            entry.request_id(),
            entry.session_id(),
            entry.timestamp(),
        )
    })
}

#[derive(PartialEq, Eq, Hash)]
struct Prompt<'a> {
    message: &'a str,
    model: &'a str,
    fast: bool,
    input: u64,
    cache_reads: u64,
    cache_writes: u64,
    long_writes: u64,
}

fn requested_prompt(row: &impl DedupEntry) -> Option<(&str, Prompt<'_>)> {
    Some((row.request_id().filter(|id| !id.is_empty())?, prompt(row)?))
}

fn prompt(row: &impl DedupEntry) -> Option<Prompt<'_>> {
    let usage = row.usage();
    Some(Prompt {
        message: row.message_id().filter(|id| !id.is_empty())?,
        model: row.model().filter(|model| !model.is_empty())?,
        fast: matches!(usage.speed, Some(Speed::Fast)),
        input: usage.input_tokens,
        cache_reads: usage.cache_read_input_tokens,
        cache_writes: usage.cache_creation_token_count(),
        long_writes: usage
            .cache_creation
            .map_or(0, |split| split.one_hour_tokens()),
    })
}

fn completion_rank(row: &impl DedupEntry) -> (u64, bool, TimestampMs) {
    (
        row.usage().output_tokens,
        row.records_cost(),
        row.timestamp(),
    )
}

#[derive(Default)]
struct ParentRequest {
    latest: Option<TimestampMs>,
    priced: bool,
    in_hook_session: bool,
}

#[derive(Default)]
struct ParentCopies<'a> {
    sessions: FxHashSet<&'a str>,
    rewrites: SmallVec<[RewriteKey; 1]>,
    output: u64,
}

impl<'a> ParentCopies<'a> {
    fn include(&mut self, row: &'a impl DedupEntry, rewrites: &FxHashSet<RewriteKey>) {
        self.sessions.insert(row.session_id());
        if let Some(key) = RewriteKey::matching(row, rewrites) {
            self.rewrites.push(key);
        }
        self.output = self.output.max(row.usage().output_tokens);
    }

    fn accepts(&self, update: &impl DedupEntry, request: &ParentRequest) -> bool {
        self.sessions.contains(update.session_id())
            && request
                .latest
                .is_some_and(|time| update.timestamp() >= time)
            && update.usage().output_tokens > self.output
            && (!request.priced || update.records_cost())
    }
}

// NOTE(2026-12-27, #2946): A requestless copy can share the timestamp of any progress record or of the final response. Only an explicit request ID links those different times.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RewriteKey {
    bucket: u64,
    prompt: u64,
}

impl RewriteKey {
    fn new(row: &impl DedupEntry) -> Option<Self> {
        let prompt = prompt(row)?;
        let mut hasher = FxHasher::default();
        prompt.hash(&mut hasher);
        Some(Self {
            bucket: usage_dedupe_hash(prompt.message, None, row.session_id(), row.timestamp()),
            prompt: hasher.finish(),
        })
    }

    fn matching(row: &impl DedupEntry, rewrites: &FxHashSet<Self>) -> Option<Self> {
        if rewrites.is_empty() {
            return None;
        }
        Self::new(row).filter(|key| rewrites.contains(key))
    }
}

struct Completion {
    position: usize,
    rewrites: SmallVec<[RewriteKey; 1]>,
    in_hook_session: bool,
}

// NOTE(2026-12-27, #2946): Equal parent copies keep the first slot. Check all their timestamps before a later copy disappears.
fn completed_responses<'a, E: DedupEntry + 'a>(
    rows: impl Iterator<Item = (usize, &'a E)> + Clone,
) -> Vec<Completion> {
    let mut sides = FxHashMap::default();
    let mut rewrites = FxHashSet::default();
    for (position, row) in rows.clone() {
        if row.request_id().is_none()
            && let Some(key) = RewriteKey::new(row)
        {
            rewrites.insert(key);
        } else if row.is_sidechain()
            && row.usage().output_tokens > 0
            && let Some(key) = requested_prompt(row)
        {
            let (candidates, _) = sides
                .entry(key)
                .or_insert_with(|| (SmallVec::<[(usize, &E); 1]>::new(), ParentCopies::default()));
            candidates.push((position, row));
        }
    }
    if sides.is_empty() {
        return Vec::new();
    }
    // NOTE(2026-12-27, #2946): A copy with different input counts can still win the request slot. Protect its timestamp and recorded price too.
    let mut requests: FxHashMap<_, _> = sides
        .keys()
        .map(|(request, key)| ((key.message, *request), ParentRequest::default()))
        .collect();
    for (_, row) in rows {
        if row.is_sidechain() {
            continue;
        }
        let Some(ids) = row.message_id().zip(row.request_id()) else {
            continue;
        };
        let Some(request) = requests.get_mut(&ids) else {
            continue;
        };
        request.latest = request.latest.max(Some(row.timestamp()));
        request.priced |= row.records_cost();
        request.in_hook_session |= row.in_hook_session();
        if let Some(key) = requested_prompt(row)
            && let Some((_, parents)) = sides.get_mut(&key)
        {
            parents.include(row, &rewrites);
        }
    }
    let mut positions = Vec::new();
    for ((id, key), (candidates, parents)) in sides {
        let request = &requests[&(key.message, id)];
        if let Some((position, update)) = candidates
            .into_iter()
            .filter(|(_, update)| parents.accepts(*update, request))
            .max_by_key(|(_, update)| completion_rank(*update))
        {
            let mut matching = parents.rewrites;
            if let Some(key) = RewriteKey::matching(update, &rewrites) {
                matching.push(key);
            }
            positions.push(Completion {
                position,
                rewrites: matching,
                in_hook_session: request.in_hook_session,
            });
        }
    }
    positions.sort_unstable_by_key(|completion| completion.position);
    positions
}

impl DedupeIndexes {
    fn matches_completion(&self, row: &impl DedupEntry) -> bool {
        row.request_id().is_none() && RewriteKey::matching(row, &self.completion_rewrites).is_some()
    }

    fn should_replace<E: DedupEntry>(&self, candidate: &E, existing: &E) -> bool {
        let candidate_is_sidechain = candidate.is_sidechain();
        let existing_is_sidechain = existing.is_sidechain();
        if candidate_is_sidechain != existing_is_sidechain {
            return existing_is_sidechain;
        }

        // NOTE(2026-12-27, #2946): A shorter copy can be the only row with a price. Keep it through earlier merges so an unpriced completion cannot erase the charge.
        if !candidate_is_sidechain
            && !self.completion_rewrites.is_empty()
            && candidate.records_cost() != existing.records_cost()
            && (self.matches_completion(candidate) || self.matches_completion(existing))
            && let Some(key) = prompt(candidate)
            && prompt(existing) == Some(key)
        {
            return candidate.records_cost();
        }
        reports_more_usage(candidate, existing)
    }
}

fn reports_more_usage<E: DedupEntry>(candidate: &E, existing: &E) -> bool {
    let candidate_total = usage_token_total(candidate);
    let existing_total = usage_token_total(existing);
    if candidate_total != existing_total {
        return candidate_total > existing_total;
    }
    reports_more_of_the_request(candidate, existing)
}

#[cfg(test)]
mod tests;
