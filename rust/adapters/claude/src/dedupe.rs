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
    message_is_reused: bool,
    copies: Vec<(usize, Arc<str>)>,
}

impl DedupeIndexes {
    fn replay_input(&self, row: &impl DedupEntry) -> Option<Input> {
        self.message_is_reused.then(|| input(row))
    }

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
    request_detail(candidate) > request_detail(existing)
}

fn request_detail(entry: &(impl DedupEntry + ?Sized)) -> (u8, bool, bool) {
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

fn sidechain_replay_dedupe_hash(message_id: &str, session_id: &str, input: Option<Input>) -> u64 {
    let mut hasher = FxHasher::default();
    "sidechain-replay".hash(&mut hasher);
    message_id.hash(&mut hasher);
    session_id.hash(&mut hasher);
    input.hash(&mut hasher);
    hasher.finish()
}

fn sidechain_entry_replay_dedupe_hash(
    message_id: &str,
    session_id: &str,
    input: Option<Input>,
) -> u64 {
    let mut hasher = FxHasher::default();
    "sidechain-replay-entry".hash(&mut hasher);
    message_id.hash(&mut hasher);
    session_id.hash(&mut hasher);
    input.hash(&mut hasher);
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
        reused,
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
    let Replays {
        copies: dropped,
        in_hook_session,
        rewrites,
    } = replays;
    let mut in_hook_session = in_hook_session.into_iter().peekable();
    let mut dropped = dropped.into_iter().peekable();
    for (position, mut entry) in rows {
        let slot = by_row[position];
        deduped_indexes.message_is_reused = reused.contains(&slot);
        let replayed = dropped.next_if_eq(&position).is_some();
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
        if in_hook_session.next_if_eq(&position).is_some() {
            entry.include_hook_session();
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
    for rewrite in rewrites {
        let slot = |hash| {
            deduped_indexes
                .buckets
                .get(&hash)?
                .find_map(|slot, _| Some(deduped_indexes.resolve(slot)))
        };
        if let Some((request, record)) = slot(rewrite.request).zip(slot(rewrite.record))
            && deduped[request].message_id() == deduped[record].message_id()
            && input(&deduped[request]) == input(&deduped[record])
        {
            let in_hook_session =
                deduped[request].in_hook_session() || deduped[record].in_hook_session();
            let kept = merge_slots(&mut deduped_indexes, &mut deduped, request, record);
            if in_hook_session && deduped_indexes.resolve(record) == kept {
                deduped[kept].include_hook_session();
            }
        }
    }
    for (slot, mut update, rewrites) in updates {
        deduped_indexes.message_is_reused = reused.contains(&slot);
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
            if current.in_hook_session() {
                update.include_hook_session();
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
    replays: Replays,
    reused: FxHashSet<usize>,
}

impl MessageIndex {
    fn new<'a, E: DedupEntry + 'a>(
        rows: impl Iterator<Item = &'a E> + Clone,
        entry_count: usize,
    ) -> Self {
        let mut ids = FxHashMap::with_capacity_and_hasher(entry_count, Default::default());
        let mut origins = Vec::with_capacity(entry_count);
        let mut by_row = Vec::with_capacity(entry_count);
        let mut sessions = SessionIds::default();
        for row in rows.clone() {
            let next = origins.len();
            let slot = match row.message_id() {
                Some(id) => {
                    let hash = ids.hasher().hash_one(id);
                    *ids.entry(hash).or_insert(next)
                }
                None => next,
            };
            let session = sessions.id(row.session_id());
            if slot == next {
                origins.push(Origins {
                    session,
                    ..Origins::default()
                });
            }
            let origin = &mut origins[slot];
            origin.spans_sessions |= origin.session != session;
            if row.is_sidechain() {
                origin.sides = origin.sides.saturating_add(1);
            } else {
                origin.parent = true;
                origin.unnamed_parent |= row.request_id().is_none();
            }
            by_row.push(slot);
        }
        drop(ids);
        // NOTE(2026-12-27, #2946): Only messages seen in both streams can have a completion. Keep every copy in those groups until the price and timestamp checks finish.
        let candidates = rows.clone().enumerate().filter(|(position, _)| {
            let origin = &origins[by_row[*position]];
            origin.parent && origin.sides != 0
        });
        let reused = reused_messages(
            candidates
                .clone()
                .map(|(position, row)| (by_row[position], row)),
        );
        let replays = if !reused.is_empty() || origins.iter().any(Origins::may_repeat_a_charge) {
            let mut shared = rows.enumerate().filter_map(|(position, row)| {
                let slot = by_row[position];
                let reused = reused.contains(&slot);
                (reused || origins[slot].may_repeat_a_charge()).then_some((
                    position,
                    row as &dyn DedupEntry,
                    reused,
                ))
            });
            resolve_replays(&mut shared)
        } else {
            Replays::default()
        };
        let completions = completed_responses(candidates);
        let messages = vec![Message::Pending; origins.len()];
        Self {
            messages,
            by_row,
            completions,
            replays,
            reused,
        }
    }
}

struct ParentIds<'a> {
    request: Option<&'a str>,
    input: Input,
    unnamed: bool,
    inputs_differ: bool,
}

// NOTE(2026-12-28, #1635): A gateway can give every response the same message ID. Parents with two request IDs, or with different input counts that are not rewrites of one request, prove it. From then on the ID alone cannot show that a sidechain row repeats a parent.
fn reused_messages<'a, E: DedupEntry + 'a>(
    rows: impl Iterator<Item = (usize, &'a E)>,
) -> FxHashSet<usize> {
    let mut reused = FxHashSet::default();
    let mut parents = FxHashMap::<usize, ParentIds<'_>>::default();
    for (slot, row) in rows {
        if row.is_sidechain() || reused.contains(&slot) {
            continue;
        }
        let request = row.request_id();
        if request.is_none() && usage_token_total(row) == 0 {
            continue;
        }
        let input = Input {
            uncounted: None,
            ..input(row)
        };
        let known = parents.entry(slot).or_insert(ParentIds {
            request,
            input,
            unnamed: false,
            inputs_differ: false,
        });
        known.unnamed |= request.is_none();
        known.inputs_differ |= known.input != input;
        let other_request =
            request.is_some() && known.request.is_some() && known.request != request;
        known.request = known.request.or(request);
        if other_request || known.inputs_differ && known.unnamed {
            reused.insert(slot);
        }
    }
    reused
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Route<'a> {
    Session(&'a str, Option<Input>),
    Request(&'a str),
}

type Routes<'a> = FxHashMap<Route<'a>, Vec<(usize, &'a dyn DedupEntry, Route<'a>)>>;

fn linked_sides<'a>(
    routes: &mut Routes<'a>,
    pending: &mut Vec<Route<'a>>,
) -> Vec<(usize, &'a dyn DedupEntry)> {
    let mut found = Vec::new();
    while let Some(route) = pending.pop() {
        for (position, row, next) in routes.remove(&route).into_iter().flatten() {
            if matches!(route, Route::Session(..)) {
                found.push((position, row));
            }
            pending.push(next);
        }
    }
    found
}

#[derive(Default)]
struct Replays {
    copies: Vec<usize>,
    in_hook_session: Vec<usize>,
    rewrites: Vec<Rewrite>,
}

struct Rewrite {
    record: u64,
    request: u64,
}

// NOTE(2026-12-27, #913): A /btw replay can change request IDs in its own session, then keep its new ID across sessions (#1765). Resolve both links before a parent replaces the replay.
fn resolve_replays(rows: &mut dyn Iterator<Item = (usize, &dyn DedupEntry, bool)>) -> Replays {
    let mut groups = FxHashMap::default();
    for (position, row, reused) in rows {
        if let Some(message) = row.message_id().filter(|id| !id.is_empty()) {
            let group = groups.entry(message).or_insert((reused, Vec::new()));
            group.1.push((position, row));
        }
    }
    let mut resolved = Replays::default();
    for (reused, group) in groups.values() {
        resolved.add_message(group, *reused);
    }
    resolved.copies.sort_unstable();
    resolved.in_hook_session.sort_unstable();
    resolved
}

impl Replays {
    fn add_message(&mut self, group: &[(usize, &dyn DedupEntry)], reused: bool) {
        let Some((_, first)) = group.first() else {
            return;
        };
        let one_session = group
            .iter()
            .all(|(_, row)| row.session_id() == first.session_id());
        let unnamed = group
            .iter()
            .filter(|(_, row)| row.request_id().is_none() && !row.is_sidechain())
            .map(|(_, row)| *row)
            .collect::<Vec<_>>();
        if one_session && unnamed.is_empty() && !reused
            || group.iter().any(|(_, row)| row.request_id() == Some(""))
        {
            return;
        }
        if !unnamed.is_empty() {
            self.add_rewrites(group, &unnamed);
        }
        if one_session && !reused {
            return;
        }
        let mut routes = Routes::default();
        let mut pending = Vec::new();
        for &(position, row) in group {
            let session = Route::Session(row.session_id(), reused.then(|| input(row)));
            let Some(id) = row.request_id() else {
                if row.is_sidechain() {
                    let link = (position, row, session);
                    routes.entry(session).or_default().push(link);
                } else {
                    pending.push(session);
                }
                continue;
            };
            let request = Route::Request(id);
            if row.is_sidechain() {
                let link = |next| (position, row, next);
                routes.entry(session).or_default().push(link(request));
                routes.entry(request).or_default().push(link(session));
            } else {
                pending.extend([session, request]);
            }
        }
        let charged = linked_sides(&mut routes, &mut pending);
        self.copies
            .extend(charged.into_iter().map(|(position, _)| position));
        for (_, side) in group {
            pending.push(Route::Session(
                side.session_id(),
                reused.then(|| input(*side)),
            ));
            let found = linked_sides(&mut routes, &mut pending);
            // NOTE(2026-12-28): No parent explains these copies, so they describe one charge. Keep the fullest one.
            let kept = found
                .iter()
                .max_by_key(|(position, side)| {
                    (
                        ccusage_core::total_usage_tokens(*side.usage()),
                        request_detail(*side),
                        std::cmp::Reverse((
                            side.timestamp(),
                            side.session_id(),
                            side.request_id(),
                            input(*side),
                            side.usage().output_tokens,
                            *position,
                        )),
                    )
                })
                .map(|(position, _)| *position);
            if let Some(kept) = kept
                && found.iter().any(|(_, side)| side.in_hook_session())
            {
                self.in_hook_session.push(kept);
            }
            self.copies.extend(
                found
                    .into_iter()
                    .map(|(position, _)| position)
                    .filter(|position| Some(*position) != kept),
            );
        }
    }

    // NOTE(2026-12-28, #2255): A gateway can log a response again without its request ID. A replay with the same session and timestamp ties the record to a request, and equal input counts show that both describe one response.
    fn add_rewrites(&mut self, group: &[(usize, &dyn DedupEntry)], unnamed: &[&dyn DedupEntry]) {
        let mut replays: FxHashMap<_, SmallVec<[Option<&str>; 1]>> = FxHashMap::default();
        let mut parents: FxHashMap<_, (_, &dyn DedupEntry)> = FxHashMap::default();
        for &(_, row) in group {
            if row.is_sidechain() {
                replays
                    .entry((row.session_id(), row.timestamp(), input(row)))
                    .or_default()
                    .push(row.request_id());
            } else if let Some(id) = row.request_id() {
                let rank = (completion_rank(row), id);
                for route in [
                    Route::Request(id),
                    Route::Session(row.session_id(), Some(input(row))),
                ] {
                    let best = parents.entry((route, input(row))).or_insert((rank, row));
                    if rank > best.0 {
                        *best = (rank, row);
                    }
                }
            }
        }
        let mut records = unnamed.to_vec();
        records.sort_by_key(|row| (row.timestamp(), row.session_id(), input(*row)));
        for row in records {
            let key = input(row);
            let Some(ids) = replays.remove(&(row.session_id(), row.timestamp(), key)) else {
                continue;
            };
            let owner = ids
                .iter()
                .flatten()
                .filter_map(|id| parents.get(&(Route::Request(id), key)))
                .max_by_key(|(rank, _)| *rank)
                .or_else(|| {
                    parents.get(&(Route::Session(row.session_id(), Some(input(row))), key))
                });
            if let Some((_, owner)) = owner
                && let Some((record, request)) = entry_exact_hash(row).zip(entry_exact_hash(*owner))
            {
                self.rewrites.push(Rewrite { record, request });
            }
        }
    }
}

#[derive(Default)]
struct Origins {
    session: u32,
    sides: u8,
    parent: bool,
    unnamed_parent: bool,
    spans_sessions: bool,
}

const _: () = assert!(size_of::<Origins>() == 8);

impl Origins {
    // NOTE(2026-12-28): Rows of one session with request IDs already merge the same way in any order. Skip them, because grouping every streamed sidechain slows large reports.
    fn may_repeat_a_charge(&self) -> bool {
        self.sides != 0
            && (self.unnamed_parent || self.spans_sessions && (self.parent || self.sides > 1))
    }
}

#[derive(Default)]
struct SessionIds<'a> {
    last: Option<(&'a str, u32)>,
    ids: FxHashMap<&'a str, u32>,
}

impl<'a> SessionIds<'a> {
    fn id(&mut self, session: &'a str) -> u32 {
        if let Some((last, id)) = self.last
            && std::ptr::eq(last, session)
        {
            return id;
        }
        let next = u32::try_from(self.ids.len()).unwrap_or(u32::MAX);
        let id = *self.ids.entry(session).or_insert(next);
        self.last = Some((session, id));
        id
    }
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
            && indexes.replay_input(first) == indexes.replay_input(&entry)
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
        let index = claim_replays(&entry, message_id, existing_index, deduped_indexes, deduped);
        (exact_hash, index)
    });

    if let Some((hash, Some(index))) = dedupe_lookup {
        let existing = &deduped[index];
        if (existing.session_id() != entry.session_id()
            || deduped_indexes.replay_input(existing) != deduped_indexes.replay_input(&entry))
            && let Some(message_id) = entry.message_id()
        {
            // NOTE(2026-12-28): In one session the slot already has a route for its own input. Adding it again for every row makes long histories quadratic.
            let other = (existing.session_id() != entry.session_id()).then_some(existing);
            for row in std::iter::once(&entry).chain(other) {
                let session_id = row.session_id();
                for route_hash in [
                    sidechain_replay_dedupe_hash(
                        message_id,
                        session_id,
                        deduped_indexes.replay_input(row),
                    ),
                    sidechain_entry_replay_dedupe_hash(
                        message_id,
                        session_id,
                        deduped_indexes.replay_input(row),
                    ),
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
                || previous.message_id() != survivor.message_id()
                || deduped_indexes.replay_input(&previous)
                    != deduped_indexes.replay_input(survivor);
            if replay_route_changed && let Some(message_id) = survivor.message_id() {
                let session_id = survivor.session_id();
                deduped_indexes.insert(
                    sidechain_replay_dedupe_hash(
                        message_id,
                        session_id,
                        deduped_indexes.replay_input(survivor),
                    ),
                    index,
                    None,
                );
                if survivor.is_sidechain() {
                    deduped_indexes.insert(
                        sidechain_entry_replay_dedupe_hash(
                            message_id,
                            session_id,
                            deduped_indexes.replay_input(survivor),
                        ),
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
// NOTE(2026-12-27, #2255): A parent claims every surviving replay in its session at once. Claiming one per line would leave the rest for a repeated parent.
fn claim_replays<E: DedupEntry>(
    entry: &E,
    message_id: &str,
    matched: Option<usize>,
    deduped_indexes: &mut DedupeIndexes,
    deduped: &mut [E],
) -> Option<usize> {
    let session = entry.session_id();
    if entry.is_sidechain() {
        return matched.or_else(|| {
            let route = sidechain_replay_dedupe_hash(
                message_id,
                session,
                deduped_indexes.replay_input(entry),
            );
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
    let route = sidechain_entry_replay_dedupe_hash(
        message_id,
        session,
        deduped_indexes.replay_input(entry),
    );
    let Some(bucket) = deduped_indexes.buckets.get(&route) else {
        return matched;
    };
    let mut kept = matched;
    let mut replays = SmallVec::<[usize; 2]>::new();
    for (slot, alias) in bucket.entries() {
        let index = deduped_indexes.resolve(slot);
        let existing = &deduped[index];
        if !existing.is_sidechain()
            || kept == Some(index)
            || existing.message_id() != Some(message_id)
            || alias.unwrap_or(existing.session_id()) != session
        {
            continue;
        }
        if kept.is_none() {
            kept = Some(index);
        } else {
            replays.push(index);
        }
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
        deduped_indexes.insert_new(
            sidechain_replay_dedupe_hash(
                message_id,
                session_id,
                deduped_indexes.replay_input(entry),
            ),
            index,
        );
        if entry.is_sidechain() {
            deduped_indexes.insert_new(
                sidechain_entry_replay_dedupe_hash(
                    message_id,
                    session_id,
                    deduped_indexes.replay_input(entry),
                ),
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

fn entry_exact_hash(entry: &(impl DedupEntry + ?Sized)) -> Option<u64> {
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

// NOTE(2026-12-28, #1635): A gateway can give every response the same message ID. Only equal input counts show that a sidechain row repeats a parent instead of being its own request.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Input {
    tokens: u64,
    cache_reads: u64,
    cache_writes: u64,
    uncounted: Option<(TimestampMs, u64)>,
}

fn input(row: &(impl DedupEntry + ?Sized)) -> Input {
    let usage = row.usage();
    let tokens = usage.input_tokens;
    let cache_reads = usage.cache_read_input_tokens;
    let cache_writes = usage.cache_creation_token_count();
    // NOTE(2026-12-28): Without any input count, equal zeros would join every response, or tie two of them through an unfinished first line. Copies keep their timestamp, so compare that and the output.
    let uncounted = tokens == 0 && cache_reads == 0 && cache_writes == 0;
    Input {
        tokens,
        cache_reads,
        cache_writes,
        uncounted: uncounted.then(|| (row.timestamp(), usage.output_tokens)),
    }
}

fn prompt(row: &(impl DedupEntry + ?Sized)) -> Option<Prompt<'_>> {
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

fn completion_rank(row: &(impl DedupEntry + ?Sized)) -> (u64, bool, TimestampMs) {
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
