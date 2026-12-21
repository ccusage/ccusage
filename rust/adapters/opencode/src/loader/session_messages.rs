use ccusage_adapter_common::{
    jsonl,
    sqlite::{TextColumn, open_read_only, read_i64},
    units::UnitError,
    worker_count,
};
use ccusage_core::{Diagnostics, Skip, SkipKind, parallel::spawn_scoped_worker};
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
    let workers = parallel_workers(context);
    let parallel = (workers > 1)
        .then(|| {
            load_rows_in_parallel(
                schema,
                window,
                fork_copies,
                context,
                collector,
                workers,
                &|| open_read_only(context.db_path),
            )
        })
        .flatten();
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
const MAX_WORKERS: usize = 8;

fn parallel_workers(context: &DatabaseLoadContext<'_>) -> usize {
    let bytes = std::fs::metadata(context.db_path).map_or(0, |metadata| metadata.len());
    worker_count(
        context.shared.single_thread,
        usize::try_from(bytes / BYTES_PER_WORKER).unwrap_or(usize::MAX),
    )
    .min(MAX_WORKERS)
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

const BATCH_ROWS: usize = 256;

fn load_rows_in_parallel(
    schema: &TableSchema,
    window: DateWindow,
    fork_copies: &HashMap<String, i64>,
    context: &DatabaseLoadContext<'_>,
    collector: &mut EntryCollector,
    workers: usize,
    open: &OpenConnection<'_>,
) -> Option<(u32, u32)> {
    // NOTE(2026-11-21): SQLite resolves `rowid` to a declared column of that name. Such a column need not identify rows, so only the ordered scan reads those tables.
    if schema.declares("rowid") {
        return None;
    }
    let (scan, lanes) = pin_snapshots(context.db_path, workers, open)?;
    let mut seek = prepare_session_message_query(&scan, schema, window, Query::Boundary).ok()?;
    let mut part_links = PartLinks::new(&scan);
    let diagnostics = context.diagnostics.for_table(schema.table.name());
    let (mut rows, mut entries) = (0_u32, 0_u32);
    let mut lower = Some(i64::MIN);
    let mut failure = None;
    let mut next_range = |filled: usize| {
        let start = lower.take()?;
        let mut range = None;
        match scan_range(&mut seek, start, filled, &mut range) {
            Ok(()) => lower = range.and_then(|(_, last)| last.checked_add(1)),
            Err(error) => failure = Some(sqlite_rows_failure(error)),
        }
        range
    };

    let result = thread::scope(|scope| {
        let mut pending = VecDeque::with_capacity(lanes.len());
        for db in lanes {
            let Some(range) = next_range(BATCH_ROWS) else {
                break;
            };
            let (assign, jobs) = sync_channel(1);
            let (send, results) = sync_channel(1);
            let setup_failure = if pending.is_empty() {
                sqlite_setup_failure
            } else {
                sqlite_rows_failure
            };
            spawn_scoped_worker(scope, move || {
                let mut reader = RangeReader::new(&db, schema, window).map_err(setup_failure);
                for range in jobs {
                    let batch = match &mut reader {
                        Ok(reader) => reader.read(range, fork_copies, context),
                        Err(error) => vec![Err(error.clone())],
                    };
                    if send.send(batch).is_err() {
                        break;
                    }
                }
            });
            assign.send(range).expect("worker awaits its first range");
            pending.push_back((assign, results));
        }

        // NOTE(2026-12-21): A later worker can finish before an earlier one fails. Apply batches in order to keep the same rows and diagnostics as the serial scan.
        while let Some((assign, results)) = pending.pop_front() {
            let batch = results.recv().expect("worker returns one batch per range");
            if let Some(next) = next_range(batch.len()) {
                assign.send(next).expect("worker awaits another range");
                pending.push_back((assign, results));
            }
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
        }
        Ok(())
    });
    if let Some(error) = result.err().or(failure) {
        record_rows_failure(error, context, schema.table);
    }
    Some((rows, entries))
}

fn scan_range(
    seek: &mut sqlite::Statement<'_>,
    start: i64,
    filled: usize,
    range: &mut Option<(i64, i64)>,
) -> sqlite::Result<()> {
    seek.reset()?;
    seek.bind((3, start))?;
    if seek.next()? == sqlite::State::Done {
        return Ok(());
    }
    let first = seek.read::<i64, _>(0)?;
    if filled >= BATCH_ROWS / 2 {
        let span = i64::try_from(BATCH_ROWS - 1).expect("batch fits in a rowid");
        *range = Some((first, first.saturating_add(span)));
        return Ok(());
    }

    // NOTE(2026-12-21): OFFSET discards the entire lookahead if a page is damaged. Track the last readable rowid to preserve the partial batch.
    *range = Some((first, first));
    for _ in 1..BATCH_ROWS {
        if seek.next()? == sqlite::State::Done {
            break;
        }
        *range = Some((first, seek.read(0)?));
    }
    Ok(())
}

type OpenConnection<'a> =
    dyn Fn() -> std::result::Result<sqlite::Connection, UnitError> + Sync + 'a;

// NOTE(2026-11-21): The metadata scan and each worker read through their own connection and snapshot. A read transaction holds each snapshot, and equal data_version reads on a probe connection before and after taking them prove no other connection committed in between, so all of them match. The same file identity right before and after every open shows they opened one file, short of the path changing twice within one open call, which needs the opened descriptor to rule out. Otherwise the ordered scan reads everything.
fn pin_snapshots(
    path: &Path,
    workers: usize,
    open: &OpenConnection<'_>,
) -> Option<(sqlite::Connection, Vec<sqlite::Connection>)> {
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
    let mut lanes = Vec::with_capacity(workers);
    for _ in 0..workers {
        lanes.push(pinned()?);
    }
    (data_version(&probe)? == version).then_some((scan, lanes))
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
    payload: sqlite::Statement<'db>,
}

impl<'db> RangeReader<'db> {
    fn new(
        db: &'db sqlite::Connection,
        schema: &TableSchema,
        window: DateWindow,
    ) -> sqlite::Result<Self> {
        let rows = prepare_session_message_query(db, schema, window, Query::Range)?;
        // NOTE(2026-12-21): SQLite reads overflow pages before returning the selected columns. Defer the payload lookup to avoid reading ignored messages and copied history.
        let payload = db.prepare("SELECT data FROM session_message WHERE rowid = ?1")?;
        Ok(Self { rows, payload })
    }

    fn read(
        &mut self,
        (first, last): (i64, i64),
        fork_copies: &HashMap<String, i64>,
        context: &DatabaseLoadContext<'_>,
    ) -> Vec<ScannedRow> {
        let bound = self
            .rows
            .reset()
            .and_then(|()| self.rows.bind((3, first)))
            .and_then(|()| self.rows.bind((4, last)));
        if let Err(error) = bound {
            return vec![Err(sqlite_rows_failure(error))];
        }
        let mut batch = Vec::with_capacity(BATCH_ROWS);
        loop {
            match self.next(fork_copies, context) {
                Ok(Some(record)) => batch.push(Ok(record)),
                Ok(None) => break,
                Err(error) => {
                    batch.push(Err(sqlite_rows_failure(error)));
                    break;
                }
            }
        }
        batch
    }

    fn next(
        &mut self,
        fork_copies: &HashMap<String, i64>,
        context: &DatabaseLoadContext<'_>,
    ) -> sqlite::Result<Option<(Option<String>, RowOutcome)>> {
        if self.rows.next()? == sqlite::State::Done {
            return Ok(None);
        }
        let outcome = match SessionMessageMeta::read(&self.rows) {
            Ok(Some(meta)) if !meta.is_fork_copy(fork_copies) => {
                let rowid = self.rows.read::<i64, _>(3)?;
                self.payload.reset()?;
                self.payload.bind((1, rowid))?;
                match self.payload.next()? {
                    sqlite::State::Row => read_payload(&self.payload, 0, meta, context),
                    sqlite::State::Done => RowOutcome::Unreadable,
                }
            }
            Ok(_) => RowOutcome::Skipped,
            Err(UnreadableRow) => RowOutcome::Unreadable,
        };
        let id = match outcome {
            RowOutcome::Entry(..) | RowOutcome::Skipped => None,
            RowOutcome::Unreadable | RowOutcome::MissingTimestamp | RowOutcome::Decode(..) => {
                self.rows.read(0).ok()
            }
        };
        Ok(Some((id, outcome)))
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
    Boundary,
}

fn prepare_session_message_query<'a>(
    connection: &'a sqlite::Connection,
    schema: &TableSchema,
    window: DateWindow,
    query: Query,
) -> sqlite::Result<sqlite::Statement<'a>> {
    let columns = match query {
        Query::Boundary => "rowid".to_string(),
        Query::Ordered | Query::Range => format!(
            "id, session_id, type, {}, {}, {}",
            if matches!(query, Query::Range) {
                "rowid"
            } else {
                "data"
            },
            schema.column_or("time_created", "NULL"),
            schema.column_or("seq", "NULL"),
        ),
    };
    let mut sql = format!("SELECT {columns} FROM session_message NOT INDEXED");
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
        sql.push_str("rowid >= ?3");
    }
    match query {
        Query::Ordered => {}
        Query::Range => sql.push_str(" AND rowid <= ?4 ORDER BY rowid"),
        Query::Boundary => sql.push_str(" ORDER BY rowid"),
    }
    let mut statement = connection.prepare(sql)?;
    bind_window(&mut statement, window)?;
    Ok(statement)
}

#[cfg(test)]
mod tests;
