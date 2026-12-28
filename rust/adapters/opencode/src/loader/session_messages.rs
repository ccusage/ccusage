use ccusage_adapter_common::{
    ReadSlot, ReadWorkers, jsonl,
    sqlite::{TextColumn, open_read_only_locking, read_i64},
    units::UnitError,
};
use ccusage_core::{Diagnostics, Skip, SkipKind};
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::mpsc::sync_channel,
    thread,
};

use super::{
    COLUMN_READ_FAILED, DatabaseLoadContext, DateWindow, EntryCollector, TableSchema,
    UnreadableRow, bind_window, parts::PartLinks, pushdown_condition, record_missing_timestamp,
    record_rows_failure, row_diagnostics, scan_rows, sqlite_rows_failure, sqlite_setup_failure,
};
use crate::{
    LoadedEntry, debug_log,
    parser::{
        NativeLink, SessionMessageError, SessionMessageKind, SessionMessageRow,
        session_message_value_to_entry_checked,
    },
};

struct SessionMessageMeta {
    id: String,
    session_id: String,
    kind: SessionMessageKind,
    created: Option<i64>,
    seq: Option<i64>,
}

impl SessionMessageMeta {
    fn read(statement: &sqlite::Statement<'_>) -> std::result::Result<Option<Self>, UnreadableRow> {
        let id = statement.read(0)?;
        let session_id = statement.read(1)?;
        let row_type: String = statement.read(2)?;
        let Some(kind) = SessionMessageKind::from_row_type(&row_type) else {
            return Ok(None);
        };
        Ok(Some(Self {
            id,
            session_id,
            kind,
            created: read_i64(statement, 4),
            seq: statement.read::<Option<i64>, _>(5).ok().flatten(),
        }))
    }

    // NOTE(2026-09-25, OpenCode 2.0.16, #1782): OpenCode starts fork session counters at zero, with only fork-local usage. Copied rows must leave the aggregate fallback available.
    fn is_fork_copy(&self, fork_copies: &HashMap<String, i64>) -> bool {
        fork_copies
            .get(&self.session_id)
            .is_some_and(|cutoff| self.seq.is_some_and(|seq| seq <= *cutoff))
    }
}

enum RowOutcome {
    Entry(SessionMessageKind, Box<LoadedEntry>, NativeLink),
    Skipped,
    Unreadable,
    MissingTimestamp,
    Decode(SkipKind, String),
}

pub(super) fn load_session_message_rows(
    connection: &sqlite::Connection,
    schema: &TableSchema,
    fork_copies: &HashMap<String, i64>,
    context: &DatabaseLoadContext<'_>,
    collector: &mut EntryCollector,
) {
    if !schema.has_all(&["id", "session_id", "type", "data"]) {
        UnitError::unsupported_schema().record(context.db_path, context.diagnostics);
        return;
    }
    let window = schema.pushdown(context);
    let parallel = parallel_workers(context).and_then(|workers| {
        load_rows_in_parallel(
            schema,
            window,
            fork_copies,
            context,
            collector,
            workers,
            &|| open_read_only_locking(context.db_path),
        )
    });
    let Some((rows, entries)) = parallel.or_else(|| {
        load_rows_in_order(connection, schema, window, fork_copies, context, collector)
    }) else {
        return;
    };
    if rows > 0 && entries == 0 {
        debug_log(
            context.shared,
            format!(
                "OpenCode v2 rows produced no usage entries: {rows} rows in {}",
                context.db_path.display()
            ),
        );
    }
}

const BYTES_PER_WORKER: u64 = 16 << 20;
const MAX_WORKERS: usize = 12;

fn parallel_workers(context: &DatabaseLoadContext<'_>) -> Option<ReadWorkers> {
    ReadWorkers::for_items(context.shared.single_thread, || {
        let bytes = std::fs::metadata(context.db_path).map_or(0, |metadata| metadata.len());
        usize::try_from(bytes / BYTES_PER_WORKER)
            .unwrap_or(usize::MAX)
            .min(MAX_WORKERS)
    })
}

fn load_rows_in_order(
    connection: &sqlite::Connection,
    schema: &TableSchema,
    window: DateWindow,
    fork_copies: &HashMap<String, i64>,
    context: &DatabaseLoadContext<'_>,
    collector: &mut EntryCollector,
) -> Option<(u32, u32)> {
    let statement = match prepare_session_message_query(connection, schema, window, Query::Ordered)
    {
        Ok(statement) => statement,
        Err(error) => {
            sqlite_setup_failure(error).record(context.db_path, context.diagnostics);
            return None;
        }
    };
    let mut entries = 0;
    let mut part_links = PartLinks::new(connection);
    let diagnostics = context.diagnostics.for_table(schema.table.name());
    let rows = scan_rows(
        statement,
        context,
        schema.table,
        COLUMN_READ_FAILED,
        SessionMessageMeta::read,
        |row, meta, statement| {
            if meta.is_fork_copy(fork_copies) {
                return;
            }
            let outcome = read_payload(statement, 3, meta, context);
            apply_outcome(
                outcome,
                row,
                &|| row_diagnostics(statement, &diagnostics),
                context,
                collector,
                &mut part_links,
                &mut entries,
            );
        },
    );
    Some((rows, entries))
}

const BATCH_ROWS: usize = 512;

fn load_rows_in_parallel(
    schema: &TableSchema,
    window: DateWindow,
    fork_copies: &HashMap<String, i64>,
    context: &DatabaseLoadContext<'_>,
    collector: &mut EntryCollector,
    workers: ReadWorkers,
    open: &OpenConnection<'_>,
) -> Option<(u32, u32)> {
    // NOTE(2026-11-21): SQLite resolves `rowid` to a declared column of that name. Such a column need not identify rows, so only the ordered scan reads those tables.
    if schema.declares("rowid") {
        return None;
    }
    let (scan, lanes) = pin_snapshots(context.db_path, workers, open)?;
    let ranges = rowid_ranges(&scan)?;
    let mut part_links = PartLinks::new(&scan);
    let diagnostics = context.diagnostics.for_table(schema.table.name());
    let (mut rows, mut entries) = (0_u32, 0_u32);
    let result = thread::scope(|scope| {
        let width = lanes.len();
        let mut pending = VecDeque::with_capacity(width);
        for (lane, (slot, db)) in lanes.into_iter().take(ranges.len()).enumerate() {
            let jobs = ranges.iter().copied().skip(lane).step_by(width);
            let (send, results) = sync_channel(1);
            slot.spawn(scope, move || {
                let mut reader =
                    match RangeReader::new(&db, schema, window, !fork_copies.is_empty()) {
                        Ok(reader) => reader,
                        Err(error) => {
                            let _ = send.send(Err(error));
                            return;
                        }
                    };
                for range in jobs {
                    if let Err(error) = reader.start(range) {
                        let _ = send.send(Err(error));
                        return;
                    }
                    loop {
                        let batch = reader.read(fork_copies, context);
                        let end =
                            batch.len() < BATCH_ROWS || batch.last().is_some_and(Result::is_err);
                        if send.send(Ok((batch, end))).is_err() {
                            return;
                        }
                        if end {
                            break;
                        }
                    }
                }
            });
            pending.push_back(results);
        }

        // NOTE(2026-12-21): A later worker can finish before an earlier one fails. Apply batches in order to keep the same rows and diagnostics as the serial scan.
        while let Some(results) = pending.pop_front() {
            while let Ok(received) = results.recv() {
                let (batch, end) = received.map_err(if rows == 0 {
                    sqlite_setup_failure
                } else {
                    sqlite_rows_failure
                })?;
                for result in batch {
                    let (id, outcome) = result?;
                    rows = rows.saturating_add(1);
                    apply_outcome(
                        outcome,
                        rows,
                        &|| diagnostics.for_row(id.as_deref()),
                        context,
                        collector,
                        &mut part_links,
                        &mut entries,
                    );
                }
                if end {
                    pending.push_back(results);
                    break;
                }
            }
        }
        Ok(())
    });
    if let Err(error) = result {
        record_rows_failure(error, context, schema.table);
    }
    Some((rows, entries))
}

// NOTE(2026-12-21): A fixed number of ranges bounds SQLite statement executions as histories grow. Keep the handoff batches smaller than a large range to bound queued entries per worker.
const MAX_RANGES: u64 = 256;
const MIN_SPAN: u64 = 32;

fn rowid_ranges(connection: &sqlite::Connection) -> Option<Vec<(i64, i64)>> {
    let mut limits = connection
        .prepare(
            "SELECT (SELECT rowid FROM session_message NOT INDEXED ORDER BY rowid LIMIT 1), \
                (SELECT rowid FROM session_message NOT INDEXED ORDER BY rowid DESC LIMIT 1)",
        )
        .ok()?;
    limits.next().ok()?;
    let Some(mut first) = limits.read::<Option<i64>, _>(0).ok()? else {
        return Some(Vec::new());
    };
    let last = limits.read::<i64, _>(1).ok()?;
    let distance = first.abs_diff(last);
    let mut remaining = (distance / MIN_SPAN + 1).min(MAX_RANGES);
    let mut ranges = Vec::with_capacity(remaining as usize);
    while remaining > 1 {
        let end = first.saturating_add_unsigned(first.abs_diff(last) / remaining);
        ranges.push((first, end));
        first = end + 1;
        remaining -= 1;
    }
    ranges.push((first, last));
    Some(ranges)
}

type OpenConnection<'a> =
    dyn Fn() -> std::result::Result<sqlite::Connection, UnitError> + Sync + 'a;

// NOTE(2026-11-21): The metadata scan and each worker read through their own connection and snapshot. A read transaction holds each snapshot, and equal data_version reads on a probe connection before and after taking them prove no other connection committed in between, so all of them match. The same file identity right before and after every open shows they opened one file, short of the path changing twice within one open call, which needs the opened descriptor to rule out. Otherwise the ordered scan reads everything.
fn pin_snapshots(
    path: &Path,
    mut workers: ReadWorkers,
    open: &OpenConnection<'_>,
) -> Option<(sqlite::Connection, Vec<(ReadSlot, sqlite::Connection)>)> {
    let identity = file_identity(path)?;
    let same_file = || file_identity(path).is_some_and(|current| current == identity);
    let open_same = || {
        same_file().then_some(())?;
        let connection = open().ok()?;
        same_file().then_some(connection)
    };
    let probe = open_same()?;
    let version = data_version(&probe)?;
    let pinned = || {
        let connection = open_same()?;
        // NOTE(2026-11-21): Each overflow page is read once. A default-sized cache per connection would only hold memory.
        step(&connection, "PRAGMA cache_size = -64")?;
        step(&connection, "BEGIN")?;
        data_version(&connection)?;
        Some(connection)
    };
    let scan = pinned()?;
    let mut lanes = Vec::with_capacity(workers.count());
    while let Some(slot) = workers.take_slot() {
        lanes.push((slot, pinned()?));
    }
    (!lanes.is_empty() && data_version(&probe)? == version).then_some((scan, lanes))
}

#[cfg(unix)]
fn file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

// NOTE(2026-11-21): SQLite opens Windows files without FILE_SHARE_DELETE. The open probe keeps the path from being replaced or renamed until every snapshot is pinned.
#[cfg(not(unix))]
fn file_identity(_: &Path) -> Option<()> {
    Some(())
}

fn step<'a>(connection: &'a sqlite::Connection, sql: &str) -> Option<sqlite::Statement<'a>> {
    let mut statement = connection.prepare(sql).ok()?;
    statement.next().ok()?;
    Some(statement)
}

fn data_version(connection: &sqlite::Connection) -> Option<i64> {
    step(connection, "PRAGMA data_version")?.read(0).ok()
}

type ScannedRow = std::result::Result<(Option<String>, RowOutcome), UnitError>;

struct RangeReader<'db> {
    rows: sqlite::Statement<'db>,
    payload: Option<sqlite::Statement<'db>>,
}

impl<'db> RangeReader<'db> {
    fn new(
        db: &'db sqlite::Connection,
        schema: &TableSchema,
        window: DateWindow,
        has_forks: bool,
    ) -> sqlite::Result<Self> {
        let query = if has_forks {
            Query::Deferred
        } else {
            Query::Range
        };
        let rows = prepare_session_message_query(db, schema, window, query)?;
        // NOTE(2026-12-21): SQLite reads overflow pages before returning a row. In a forked history the Rust cutoff check must be able to skip even a damaged copied payload.
        let payload = has_forks
            .then(|| {
                let ids = std::iter::repeat_n("?", BATCH_ROWS)
                    .collect::<Vec<_>>()
                    .join(",");
                db.prepare(format!(
                    "SELECT id, data FROM session_message WHERE rowid IN ({ids}) ORDER BY rowid"
                ))
            })
            .transpose()?;
        Ok(Self { rows, payload })
    }

    fn start(&mut self, (first, last): (i64, i64)) -> sqlite::Result<()> {
        self.rows.reset()?;
        self.rows.bind((3, first))?;
        self.rows.bind((4, last))
    }

    fn read(
        &mut self,
        fork_copies: &HashMap<String, i64>,
        context: &DatabaseLoadContext<'_>,
    ) -> Vec<ScannedRow> {
        let mut batch = Vec::with_capacity(BATCH_ROWS);
        let mut pending = Vec::new();
        while batch.len() < BATCH_ROWS {
            match self.rows.next() {
                Ok(sqlite::State::Done) => break,
                Err(error) => {
                    batch.push(Err(sqlite_rows_failure(error)));
                    break;
                }
                Ok(sqlite::State::Row) => {}
            }
            let outcome = match SessionMessageMeta::read(&self.rows) {
                Ok(Some(meta)) if !meta.is_fork_copy(fork_copies) => {
                    if self.payload.is_some() {
                        match self.rows.read::<i64, _>(3) {
                            Ok(rowid) => pending.push((batch.len(), rowid, meta)),
                            Err(error) => {
                                batch.push(Err(sqlite_rows_failure(error)));
                                break;
                            }
                        }
                        RowOutcome::Skipped
                    } else {
                        read_payload(&self.rows, 3, meta, context)
                    }
                }
                Ok(_) => RowOutcome::Skipped,
                Err(UnreadableRow) => RowOutcome::Unreadable,
            };
            batch.push(Ok(scanned_row(&self.rows, outcome)));
        }
        if let Some(payload) = &mut self.payload
            && !pending.is_empty()
        {
            read_selected_payloads(payload, context, pending, &mut batch);
        }
        batch
    }
}

fn scanned_row(
    statement: &sqlite::Statement<'_>,
    outcome: RowOutcome,
) -> (Option<String>, RowOutcome) {
    let id = match outcome {
        RowOutcome::Entry(..) | RowOutcome::Skipped => None,
        RowOutcome::Unreadable | RowOutcome::MissingTimestamp | RowOutcome::Decode(..) => {
            statement.read(0).ok()
        }
    };
    (id, outcome)
}

fn read_selected_payloads(
    payload: &mut sqlite::Statement<'_>,
    context: &DatabaseLoadContext<'_>,
    pending: Vec<(usize, i64, SessionMessageMeta)>,
    batch: &mut Vec<ScannedRow>,
) {
    let mut at = pending[0].0;
    let fill = || -> sqlite::Result<()> {
        payload.reset()?;
        // NOTE(2026-12-21): Resetting a statement retains its bindings. Pad with the last selected rowid so a shorter batch cannot read stale payloads.
        let last = pending.last().expect("has pending rows").1;
        for (index, rowid) in pending
            .iter()
            .map(|(_, rowid, _)| *rowid)
            .chain(std::iter::repeat(last))
            .take(BATCH_ROWS)
            .enumerate()
        {
            payload.bind((index + 1, rowid))?;
        }
        for (index, _, meta) in pending {
            at = index;
            let outcome = match payload.next()? {
                sqlite::State::Row => read_payload(payload, 1, meta, context),
                sqlite::State::Done => RowOutcome::Unreadable,
            };
            batch[at] = Ok(scanned_row(payload, outcome));
        }
        Ok(())
    };
    if let Err(error) = fill() {
        batch.truncate(at);
        batch.push(Err(sqlite_rows_failure(error)));
    }
}

fn read_payload(
    statement: &sqlite::Statement<'_>,
    column: usize,
    meta: SessionMessageMeta,
    context: &DatabaseLoadContext<'_>,
) -> RowOutcome {
    let Ok(Some(column)) = TextColumn::read(statement, column) else {
        return RowOutcome::Unreadable;
    };
    let data = column.text();
    if !context.window.admits_payload(data.as_bytes()) {
        return RowOutcome::Skipped;
    }
    let kind = meta.kind;
    match session_message_value_to_entry_checked(
        SessionMessageRow {
            kind,
            data: &data,
            id: meta.id,
            session_id: meta.session_id,
            created: meta.created,
        },
        context.tz,
        context.mode,
        context.pricing,
    ) {
        Ok(Some((entry, link))) => RowOutcome::Entry(kind, Box::new(entry), link),
        Ok(None) => RowOutcome::Skipped,
        Err(SessionMessageError::MissingTimestamp) => RowOutcome::MissingTimestamp,
        Err(SessionMessageError::Decode(error)) => {
            let (kind, detail) = jsonl::classify_decode_error(
                data.as_bytes(),
                &error,
                Some(|_: &serde_json::Value| true),
            );
            RowOutcome::Decode(kind, detail)
        }
    }
}

fn apply_outcome(
    outcome: RowOutcome,
    row: u32,
    row_diagnostics: &dyn Fn() -> Diagnostics,
    context: &DatabaseLoadContext<'_>,
    collector: &mut EntryCollector,
    part_links: &mut PartLinks<'_>,
    entries: &mut u32,
) {
    let skip = match outcome {
        RowOutcome::Entry(kind, entry, link) => {
            *entries += 1;
            let native_session = part_links.resolve(link, entry.message_id.as_deref());
            let linked = (*entry, native_session);
            if kind == SessionMessageKind::Compaction {
                collector.push_compaction(linked);
            } else {
                collector.push_message(linked);
            }
            return;
        }
        RowOutcome::Skipped => return,
        RowOutcome::MissingTimestamp => {
            return record_missing_timestamp(&row_diagnostics(), context.db_path, row);
        }
        RowOutcome::Unreadable => Skip::record(
            context.db_path,
            row,
            SkipKind::InvalidData,
            COLUMN_READ_FAILED,
        ),
        RowOutcome::Decode(kind, detail) => Skip::record(context.db_path, row, kind, detail),
    };
    row_diagnostics().record(skip);
}

#[derive(Clone, Copy)]
enum Query {
    Ordered,
    Range,
    Deferred,
}

fn prepare_session_message_query<'a>(
    connection: &'a sqlite::Connection,
    schema: &TableSchema,
    window: DateWindow,
    query: Query,
) -> sqlite::Result<sqlite::Statement<'a>> {
    let payload = match query {
        Query::Ordered => "data",
        Query::Range => {
            "CASE WHEN id IS NOT NULL AND session_id IS NOT NULL AND (type GLOB 'assistant' OR type GLOB 'compaction') THEN data END"
        }
        Query::Deferred => "rowid",
    };
    let mut sql = format!(
        "SELECT id, session_id, type, {payload}, {}, {} FROM session_message NOT INDEXED",
        schema.column_or("time_created", "NULL"),
        schema.column_or("seq", "NULL"),
    );
    if let Some(condition) = pushdown_condition(window) {
        sql.push_str(" WHERE ");
        sql.push_str(&condition);
    }
    if !matches!(query, Query::Ordered) {
        sql.push_str(if window.is_unbounded() {
            " WHERE "
        } else {
            " AND "
        });
        sql.push_str("rowid >= ?3 AND rowid <= ?4 ORDER BY rowid");
    }
    let mut statement = connection.prepare(sql)?;
    bind_window(&mut statement, window)?;
    Ok(statement)
}

#[cfg(test)]
mod tests;
