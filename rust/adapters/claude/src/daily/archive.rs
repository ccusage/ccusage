use std::{
    cmp::Reverse,
    fs::Metadata,
    path::{Path, PathBuf},
};

use ccusage_adapter_common::{Split, map_parallel};
use ccusage_core::{
    Diagnostics, Result, UsageSummary,
    cli::{CostMode, DateBound, IsoDate, SharedArgs, environment::Environment},
    date_at, date_range_bounds_ms,
    state_file::LogFile,
};
use ring::digest::{Context, SHA256};

use crate::{
    UsageLoadContext,
    cache::{
        self,
        index::{self, Archive, Builder},
    },
    load::ReportDays,
    paths::{claude_paths, containing_projects_root, projects_roots, visit_usage_files},
    read_discovered_paths,
};

use super::{ClaudeEntry, finish_daily_files, read::read_daily_batch};

mod wire;

pub(crate) fn load(shared: &SharedArgs, diagnostics: &Diagnostics) -> Option<Result<ReportDays>> {
    if Environment::current()
        .var_os("CCUSAGE_CLAUDE_DAILY_CACHE")
        .as_deref()
        != Some("1".as_ref())
        || shared.debug
        || shared.since.is_some()
        || shared.until.is_some()
        || (!shared.offline && shared.mode != CostMode::Display)
    {
        return None;
    }
    let context = UsageLoadContext::new(shared);
    let cache = Cache::new(
        shared,
        &context,
        cache::directory().ok()?.join("claude-days.bin"),
    )?;
    if let Some(rows) = cache.replay(shared, &context) {
        return Some(Ok(ReportDays { rows, source: None }));
    }
    let builder = Builder::new(cache.day, shared.clock.now().into())?;
    Some(cache.capture(shared, &context, diagnostics, builder))
}

struct Cache {
    path: PathBuf,
    key: [u8; 32],
    today: IsoDate,
    day: i64,
}

impl Cache {
    fn new(shared: &SharedArgs, context: &UsageLoadContext<'_>, path: PathBuf) -> Option<Self> {
        let zone = context.window().timezone();
        let today = date_at(shared.clock.now().into(), zone);
        let day = date_range_bounds_ms(Some(today.into()), None, zone).0?;
        let mut key = Context::new(&SHA256);
        key.update(
            &serde_json::to_vec(&(
                cache::roots()?,
                shared.mode,
                shared.offline,
                &shared.pricing_overrides,
                Environment::current().var("CCUSAGE_MODEL_ALIASES").ok(),
                shared.timezone.as_ref().map(|tz| tz.name()),
                today.to_string(),
            ))
            .ok()?,
        );
        // NOTE(2026-12-26): The local zone can change while today's midnight stays the same. Include all offsets that can affect an archived date.
        let start = jiff::Timestamp::UNIX_EPOCH;
        key.update(&zone.to_offset(start).seconds().to_le_bytes());
        for transition in zone.following(start) {
            let at = transition.timestamp().as_millisecond();
            if at >= day {
                break;
            }
            key.update(&at.to_le_bytes());
            key.update(&transition.offset().seconds().to_le_bytes());
        }
        Some(Self {
            path,
            key: key.finish().as_ref().try_into().ok()?,
            today,
            day,
        })
    }

    fn replay(
        &self,
        shared: &SharedArgs,
        context: &UsageLoadContext<'_>,
    ) -> Option<Vec<UsageSummary>> {
        let bytes = index::read(&self.path, self.day, cache::now_millis())?;
        let (archive, mut rows) = wire::decode(&self.key, &bytes)?;
        let last = DateBound::parse(rows.last()?.date.as_deref()?)?.day();
        let dirs = claude_paths().ok()?;
        let roots = projects_roots(&dirs);
        let diagnostics = Diagnostics::new("claude");
        let mut paths = Vec::new();
        visit_usage_files(&dirs, None, &mut |path| paths.push(path), &diagnostics);
        if !diagnostics.is_empty() {
            return None;
        }
        let matches = map_parallel(&paths, shared.single_thread, Split::ByCount, |path| {
            let (_, metadata) = LogFile::open(path).and_then(LogFile::inspect).ok()?;
            Some(archive.position(path, containing_projects_root(path, &roots), &metadata))
        });
        let mut live = Vec::new();
        let mut seen = vec![false; archive.file_count()];
        for (path, matched) in paths.into_iter().zip(matches) {
            match matched? {
                Some(i) if seen[i] => return None,
                Some(i) => seen[i] = true,
                None => live.push(path),
            }
        }
        if seen.contains(&false) {
            return None;
        }
        let batches = map_parallel(&live, shared.single_thread, Split::ByCount, |path| {
            let (entries, metadata) = read_daily_batch(
                path,
                containing_projects_root(path, &roots),
                context.window().timezone(),
                context.table(),
                &diagnostics,
            );
            metadata?;
            independent(&archive, last, self.today, &entries).then_some(entries)
        });
        if !diagnostics.is_empty() {
            return None;
        }
        let files = live
            .into_iter()
            .zip(batches)
            .map(|(p, rows)| Some((p, rows?)))
            .collect::<Option<Vec<_>>>()?;
        rows.extend(finish_daily_files(shared, files, || false).summaries(false, None));
        Some(rows)
    }

    fn capture(
        &self,
        shared: &SharedArgs,
        context: &UsageLoadContext<'_>,
        diagnostics: &Diagnostics,
        builder: Builder,
    ) -> Result<ReportDays> {
        let dirs = claude_paths()?;
        let roots = projects_roots(&dirs);
        let batches = read_discovered_paths(
            shared.single_thread,
            |visit| visit_usage_files(&dirs, None, visit, diagnostics),
            |file| {
                let root = containing_projects_root(file, &roots);
                let (entries, metadata) = read_daily_batch(
                    file,
                    root,
                    context.window().timezone(),
                    context.table(),
                    diagnostics,
                );
                if entries.is_empty()
                    && let Some(meta) = &metadata
                {
                    builder.record(file, root, meta, &entries, |_| false);
                }
                Batch { entries, metadata }
            },
        );
        let candidate = diagnostics
            .is_empty()
            .then(|| closed_days(&builder, &batches, self.today, &roots, shared.single_thread))
            .flatten();
        let files = batches
            .into_iter()
            .map(|(path, batch)| (path, batch.entries))
            .collect();
        let daily = finish_daily_files(shared, files, || false);
        let rows = daily.summaries(false, None);
        if let Some((bytes, last)) = candidate {
            let end = rows.partition_point(|row| {
                row.date
                    .as_deref()
                    .and_then(DateBound::parse)
                    .is_some_and(|date| date.day() <= last)
            });
            if let Some(bytes) = wire::encode(&self.key, bytes, &rows[..end]) {
                index::publish(&self.path, &bytes);
            }
        }
        Ok(ReportDays {
            rows,
            source: Some(daily),
        })
    }
}

fn independent(archive: &Archive<'_>, last: IsoDate, today: IsoDate, rows: &[ClaudeEntry]) -> bool {
    rows.iter()
        .all(|entry| entry.date > last && entry.date <= today)
        && !archive.shares_message(rows)
}

struct Batch {
    entries: Vec<ClaudeEntry>,
    metadata: Option<Metadata>,
}

struct Span<'a> {
    start: IsoDate,
    end: IsoDate,
    path: &'a Path,
    metadata: &'a Metadata,
    rows: &'a [ClaudeEntry],
}

fn closed_days(
    builder: &Builder,
    batches: &[(PathBuf, Batch)],
    today: IsoDate,
    roots: &[PathBuf],
    single_thread: bool,
) -> Option<(Vec<u8>, IsoDate)> {
    let mut first_live = today;
    let mut spans = Vec::with_capacity(batches.len());
    for (path, batch) in batches {
        let metadata = batch.metadata.as_ref()?;
        let Some(row) = batch.entries.first() else {
            continue;
        };
        let mut start = row.date;
        let mut end = row.date;
        let mut latest = i64::MIN;
        for row in &batch.entries {
            let stamp = row.key.timestamp.as_millis();
            if stamp < 0 || row.date > today {
                return None;
            }
            start = start.min(row.date);
            end = end.max(row.date);
            latest = latest.max(stamp);
        }
        if !builder.stable(metadata, latest) {
            first_live = first_live.min(start);
        }
        spans.push(Span {
            start,
            end,
            path,
            metadata,
            rows: &batch.entries,
        });
    }

    // NOTE(2026-12-26): A transcript crossing midnight keeps both days live. Walk backwards so that every earlier overlap extends the same interval.
    spans.sort_unstable_by_key(|file| Reverse(file.end));
    let mut live = 0;
    for file in &spans {
        if file.end < first_live {
            break;
        }
        first_live = first_live.min(file.start);
        live += 1;
    }
    let (live, closed) = spans.split_at(live);
    let last = closed.first()?.end;
    let recorded = map_parallel(closed, single_thread, Split::ByCount, |file| {
        builder.record(
            file.path,
            containing_projects_root(file.path, roots),
            file.metadata,
            file.rows,
            |_| false,
        )
    });
    if recorded.contains(&false) {
        return None;
    }
    let bytes = builder.finish()?;
    let archive = Archive::decode(&bytes)?;
    if live.iter().any(|file| archive.shares_message(file.rows)) {
        return None;
    }
    Some((bytes, last))
}

#[cfg(test)]
mod tests;
