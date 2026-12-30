use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

use ccusage_core::{Diagnostics, PruneBefore};
use sqlite::{Connection, OpenFlags, State, Statement, Type};

use crate::{SqliteStage, UnitError, timestamps, units::read_typed_units_with};

// NOTE(2026-11-22, SQLite 3.49.1, #2519): Racing first opens crash on arm64 because lazy sqlite3_initialize() can read a null xMutexInit, so initialize once before any worker opens a connection. SQLite fixed this on trunk after 3.54.1 (check-in 37b83ad2f5); drop this once the bundled copy has it. The empty name opens a private temporary database that never touches the disk, because this build omits ":memory:".
static SQLITE_UTF8_ONLY: LazyLock<bool> = LazyLock::new(|| {
    // NOTE(2026-12-21): Only the linked SQLite knows whether it was built with SQLITE_OMIT_UTF16. That build omits PRAGMA encoding.
    matches!(
        sqlite::open("").and_then(|db| db.prepare("PRAGMA encoding")?.next()),
        Ok(State::Done)
    )
});

mod session;
#[cfg(unix)]
mod settled;

pub fn open_read_only(path: &Path) -> Result<Connection, UnitError> {
    session::open(path)
}

/// Counts a database as scanned once a connection to it is open.
pub fn record_opened(path: &Path, diagnostics: &Diagnostics) {
    let bytes = ccusage_core::profiler::metadata(path).map_or(0, |metadata| metadata.len());
    diagnostics.record_scanned_file(path, bytes);
}

// NOTE(2026-12-28): SQLite copies whole pages even for a few columns, so more readers only compete for memory bandwidth. On 1,800 databases (3.9 GB) with 32 vCPUs, 8 took 139 ms and 32 took 192 ms with five times the CPU time.
const MAX_READERS: usize = 8;

struct Unit<'a, U> {
    unit: &'a U,
    #[cfg(unix)]
    idle: Option<settled::Database>,
}

impl<U: AsRef<Path>> AsRef<Path> for Unit<'_, U> {
    fn as_ref(&self) -> &Path {
        self.unit.as_ref()
    }
}

/// Returns one slot per database, in input order. A failed database records a diagnostic and leaves an empty slot.
///
/// `read` sees a consistent snapshot. It runs again if the database changed during the first read, so it must record skips only in the diagnostics it receives.
// NOTE(2026-12-28, #2954): Opening a WAL database normally creates `-wal` and `-shm` files beside it, and SQLite sets them up under one process-wide lock. Skip both while nobody is writing. Windows can report a stale modification time while a writer holds the file open, so it always opens normally.
pub fn read_databases<U, T, R>(
    units: &[U],
    single_thread: bool,
    diagnostics: &Diagnostics,
    read: R,
) -> Vec<Option<T>>
where
    U: AsRef<Path> + Sync,
    T: Send,
    R: Fn(&Connection, &U, &Diagnostics) -> Result<T, UnitError> + Sync,
{
    // NOTE(2026-12-28, #2954): Closing any handle to a file drops all POSIX locks this process holds on it. Inspect every database before the first connection opens, because two units can name the same file.
    #[cfg(unix)]
    let units = crate::map_parallel(units, single_thread, crate::Split::ByCount, |unit| {
        settled::Database::find(unit.as_ref())
    })
    .into_iter()
    .zip(units)
    .map(|(idle, unit)| Unit { unit, idle })
    .collect::<Vec<_>>();
    #[cfg(not(unix))]
    let units = units.iter().map(|unit| Unit { unit }).collect::<Vec<_>>();

    let readers = crate::worker_count(single_thread, units.len()).min(MAX_READERS);
    let readers = crate::plan_reads(single_thread, readers, Some(units.len()));
    read_typed_units_with(&units, readers, diagnostics, |unit| {
        #[cfg(unix)]
        if let Some(idle) = &unit.idle {
            let skipped = diagnostics.isolated();
            if let Some(value) = idle.read(|connection| read(connection, unit.unit, &skipped)) {
                diagnostics.record_scanned_file(unit.as_ref(), idle.len());
                diagnostics.merge(&skipped);
                return Ok(value);
            }
        }
        let connection = open_read_only(unit.as_ref())?;
        record_opened(unit.as_ref(), diagnostics);
        read(&connection, unit.unit, diagnostics)
    })
}

// NOTE(2026-12-28): SQLite puts `-wal` and `-journal` beside the file a link points to. Resolve the path before calling this.
fn sidecar(database: &Path, suffix: &str) -> PathBuf {
    let mut sidecar = database.as_os_str().to_owned();
    sidecar.push(suffix);
    PathBuf::from(sidecar)
}

// NOTE(2026-12-28): Looks at paths only, because a skipped database is never opened. Committed rows can sit in `-wal`, and a rollback journal marks a write in progress. An empty one holds nothing, and a read-only open can create an empty `-wal`, which would make every database it read look changed. Windows can report a stale modification time while a writer holds a file open, so no database counts as unchanged there.
pub(crate) fn changed_before(path: &Path, cutoff: PruneBefore) -> bool {
    if cfg!(windows) || !timestamps::changed_before(path, cutoff) {
        return false;
    }
    let database = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let sidecars_unchanged = ["-wal", "-journal"].into_iter().all(|suffix| {
        let sidecar = sidecar(&database, suffix);
        match std::fs::metadata(&sidecar) {
            Ok(metadata) => metadata.len() == 0 || timestamps::changed_before(&sidecar, cutoff),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    });
    // NOTE(2026-12-28): A checkpoint moves rows into the main file and then empties the `-wal` file. Look at the main file once more, or a checkpoint between the two looks would hide recent rows.
    sidecars_unchanged && timestamps::changed_before(&database, cutoff)
}

fn setup_error(error: sqlite::Error) -> UnitError {
    UnitError::sqlite(SqliteStage::Setup, error.code)
}

impl session::Reader for Connection {
    type Error = UnitError;
    type Path = Path;

    fn open_existing(path: &Path) -> Result<Self, UnitError> {
        LazyLock::force(&SQLITE_UTF8_ONLY);
        Self::open_with_flags(path, OpenFlags::new().with_read_only()).map_err(setup_error)
    }

    fn wait_for_locks(&mut self, millis: usize) -> Result<(), UnitError> {
        self.set_busy_timeout(millis).map_err(setup_error)
    }

    fn restrict_to_queries(&mut self) -> Result<(), UnitError> {
        self.execute("PRAGMA query_only = ON")
            .map_err(setup_error)?;
        // NOTE(2026-12-25): SQLite silently accepts unknown pragmas. Read the setting back so a build without the pragma cannot appear to enforce it.
        let mut check = self.prepare("PRAGMA query_only").map_err(setup_error)?;
        if check.next().map_err(setup_error)? != State::Row
            || check.read::<i64, _>(0).map_err(setup_error)? != 1
        {
            return Err(UnitError::sqlite(SqliteStage::Setup, None));
        }
        Ok(())
    }
}

pub fn table_exists(connection: &Connection, table: &str) -> sqlite::Result<bool> {
    let mut statement = connection
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1")?;
    statement.bind((1, table))?;
    Ok(matches!(statement.next()?, State::Row))
}

pub fn sqlite_units<U, T, P, R>(
    units: &[U],
    single_thread: bool,
    diagnostics: &Diagnostics,
    prepare: P,
    read: R,
) -> Vec<T>
where
    U: AsRef<Path> + Sync,
    T: Send,
    P: for<'a> Fn(&'a Connection, &U) -> Result<Statement<'a>, UnitError> + Sync,
    R: Fn(&Statement<'_>, &U, u32, &Diagnostics) -> Result<Option<T>, UnitError> + Sync,
{
    sqlite_units_with_state(
        units,
        single_thread,
        diagnostics,
        |connection, unit| prepare(connection, unit).map(|statement| (statement, ())),
        |(), statement, unit, row, diagnostics| read(statement, unit, row, diagnostics),
    )
}

pub fn sqlite_units_with_state<U, T, S, P, R>(
    units: &[U],
    single_thread: bool,
    diagnostics: &Diagnostics,
    prepare: P,
    read: R,
) -> Vec<T>
where
    U: AsRef<Path> + Sync,
    T: Send,
    P: for<'a> Fn(&'a Connection, &U) -> Result<(Statement<'a>, S), UnitError> + Sync,
    R: Fn(&mut S, &Statement<'_>, &U, u32, &Diagnostics) -> Result<Option<T>, UnitError> + Sync,
{
    let read_rows = |connection: &Connection, unit: &U, diagnostics: &Diagnostics| {
        let (mut statement, mut state) = prepare(connection, unit)?;
        let mut records = Vec::new();
        let mut row_number = 0_u32;
        loop {
            match statement.next() {
                Ok(State::Row) => {
                    row_number = row_number.saturating_add(1);
                    match read(&mut state, &statement, unit, row_number, diagnostics) {
                        Ok(Some(record)) => records.push(record),
                        Ok(None) => {}
                        Err(error) => error.record_row(unit.as_ref(), row_number, diagnostics),
                    }
                }
                Ok(State::Done) => return Ok(records),
                Err(error) => {
                    UnitError::sqlite(SqliteStage::Rows, error.code)
                        .record(unit.as_ref(), diagnostics);
                    return Ok(records);
                }
            }
        }
    };
    read_databases(units, single_thread, diagnostics, read_rows)
        .into_iter()
        .flatten()
        .flatten()
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
    Integer(i64),
    Real(f64),
}

impl Number {
    fn as_i64(self) -> Option<i64> {
        match self {
            Self::Integer(value) => Some(value),
            Self::Real(value) => {
                let truncated = value.trunc();
                (truncated >= i64::MIN as f64 && truncated < i64::MAX as f64)
                    .then_some(truncated as i64)
            }
        }
    }

    fn as_f64(self) -> f64 {
        match self {
            Self::Integer(value) => value as f64,
            Self::Real(value) => value,
        }
    }
}

// NOTE(2026-11-17, sqlite 0.37.4): SQLite's numeric reads coerce NULL to zero and clamp out-of-range REAL values in integer reads. Inspect the stored type first to preserve the distinction between absent and zero values.
pub(crate) fn read_number(statement: &Statement<'_>, index: usize) -> Option<Number> {
    match statement.column_type(index).ok()? {
        Type::Integer => statement.read::<i64, _>(index).ok().map(Number::Integer),
        Type::Float | Type::String => statement
            .read::<f64, _>(index)
            .ok()
            .filter(|value| value.is_finite())
            .map(Number::Real),
        Type::Binary | Type::Null => None,
    }
}

pub fn read_i64(statement: &Statement<'_>, index: usize) -> Option<i64> {
    read_number(statement, index)?.as_i64()
}

pub fn read_f64(statement: &Statement<'_>, index: usize) -> Option<f64> {
    read_number(statement, index).map(Number::as_f64)
}

/// Missing or malformed counts must remain distinguishable from an explicit zero.
pub fn read_optional_count(statement: &Statement<'_>, index: usize) -> Option<u64> {
    let count = if statement.column_type(index).ok()? == Type::String {
        let text = TextColumn::read(statement, index).ok()??;
        std::str::from_utf8(&text.0)
            .ok()?
            .trim()
            .parse::<i64>()
            .ok()?
    } else {
        let number = read_number(statement, index)?;
        if matches!(number, Number::Real(value) if value.fract() != 0.0) {
            return None;
        }
        number.as_i64()?
    };
    u64::try_from(count).ok()
}

pub fn read_count(statement: &Statement<'_>, index: usize) -> u64 {
    session::count(read_i64(statement, index))
}

/// A potentially large SQLite text column with the same decoding as `read::<String, _>`.
pub struct TextColumn(Vec<u8>);

impl TextColumn {
    pub fn read(statement: &Statement<'_>, column: usize) -> sqlite::Result<Option<Self>> {
        // NOTE(2026-12-21): The blob accessor preserves the database encoding. Only the driver's text accessor converts UTF-16 to UTF-8.
        if !*SQLITE_UTF8_ONLY {
            return statement
                .read::<Option<String>, _>(column)
                .map(|data| data.map(|text| Self(text.into_bytes())));
        }
        statement
            .read::<Option<Vec<u8>>, _>(column)
            .map(|data| data.map(Self))
    }

    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        // NOTE(2026-12-21): The SQLite driver reads text through a C string. Bytes after an embedded NUL must stay invisible to the JSON reader.
        let bytes = std::ffi::CStr::from_bytes_until_nul(&self.0)
            .map_or(self.0.as_slice(), std::ffi::CStr::to_bytes);
        match simdutf8::basic::from_utf8(bytes) {
            Ok(text) => std::borrow::Cow::Borrowed(text),
            Err(_) => String::from_utf8_lossy(bytes),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Number, read_count, read_f64, read_i64, read_number};

    #[cfg(unix)]
    #[test]
    fn a_database_is_unchanged_only_while_its_sidecars_hold_nothing_newer() {
        use ccusage_core::{
            ReportWindow, TimestampMs,
            cli::{ReportTimezone, SharedArgs},
        };
        use ccusage_test_support::{instant, set_modified};

        let cutoff = ReportWindow::from_shared(&SharedArgs {
            since: Some("20990601".parse().unwrap()),
            timezone: Some(ReportTimezone::UTC),
            ..SharedArgs::default()
        })
        .prune_before(TimestampMs::from_millis(
            instant("2099-07-01T00:00:00Z").millis(),
        ))
        .unwrap();
        let (old, new) = ("2099-05-01T00:00:00Z", "2099-06-02T00:00:00Z");

        for (sidecar, contents, modified, unchanged) in [
            ("-wal", "frames", new, false),
            ("-journal", "pages", new, false),
            ("-wal", "frames", old, true),
            ("-wal", "", new, true),
            ("-shm", "index", new, true),
        ] {
            let fixture = ccusage_test_support::Fixture::new();
            let database = fixture.write_file("store/usage.db", "main");
            let beside = fixture.write_file(format!("store/usage.db{sidecar}"), contents);
            let link = fixture.path("link.db");
            std::os::unix::fs::symlink(&database, &link).unwrap();
            set_modified(&database, instant(old));
            set_modified(&beside, instant(modified));

            for path in [&database, &link] {
                assert_eq!(
                    super::changed_before(path, cutoff),
                    unchanged,
                    "{sidecar} {contents:?} {modified} through {path:?}"
                );
            }
        }
    }

    fn table_probe(table: &str) -> Option<bool> {
        let fixture = ccusage_test_support::Fixture::new();
        let path = fixture.path(format!("{table}.db"));
        sqlite::open(&path)
            .unwrap()
            .execute("CREATE TABLE records (value INTEGER); CREATE VIEW record_view AS SELECT value FROM records")
            .unwrap();
        let connection = super::open_read_only(&path).unwrap();
        super::table_exists(&connection, table).ok()
    }

    #[test]
    fn table_exists_sees_tables_but_not_views_or_missing_names() {
        assert_eq!(table_probe("records"), Some(true));
        assert_eq!(table_probe("record_view"), Some(false));
        assert_eq!(table_probe("missing"), Some(false));
    }

    #[test]
    fn table_exists_reports_a_corrupt_database_instead_of_claiming_the_table_is_absent() {
        let fixture = ccusage_test_support::Fixture::new();
        let path = fixture.write_file("corrupt.db", "not a SQLite database");
        let connection = super::open_read_only(&path).unwrap();
        assert!(super::table_exists(&connection, "records").is_err());
    }

    #[test]
    fn read_only_database_waits_for_an_exclusive_writer() {
        let fixture = ccusage_test_support::Fixture::new();
        let path = fixture.path("locked.db");
        let writer = sqlite::open(&path).unwrap();
        writer.execute("CREATE TABLE records (value INTEGER); INSERT INTO records VALUES (7); BEGIN EXCLUSIVE").unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let reader = ccusage_core::parallel::spawn_worker(move || {
            started_tx.send(()).unwrap();
            let connection = super::open_read_only(&path).unwrap();
            let result =
                connection
                    .prepare("SELECT value FROM records")
                    .and_then(|mut statement| {
                        statement.next()?;
                        statement.read::<i64, _>(0)
                    });
            done_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(matches!(
            done_rx.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        writer.execute("COMMIT").unwrap();
        assert_eq!(
            done_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .unwrap(),
            7
        );
        reader.join().unwrap();
    }

    #[test]
    fn sqlite_units_keep_healthy_rows_and_record_rejected_rows() {
        use crate::UnitError;
        use ccusage_core::{Diagnostics, SkipKind};
        let fixture = ccusage_test_support::Fixture::new();
        let path = fixture.path("rows.db");
        sqlite::open(&path)
            .unwrap()
            .execute(
                "CREATE TABLE records (value INTEGER); INSERT INTO records VALUES (1), (-1), (3)",
            )
            .unwrap();
        for single_thread in [true, false] {
            let diagnostics = Diagnostics::new("test");
            let loaded = super::sqlite_units(
                std::slice::from_ref(&path),
                single_thread,
                &diagnostics,
                |connection, _| {
                    connection
                        .prepare("SELECT value FROM records ORDER BY rowid")
                        .map_err(|error| UnitError::sqlite(crate::SqliteStage::Setup, error.code))
                },
                |statement, _, _, _| {
                    let value = read_i64(statement, 0).unwrap();
                    if value < 0 {
                        Err(UnitError::new(SkipKind::InvalidData, "invalid record"))
                    } else {
                        Ok(Some(value))
                    }
                },
            );
            assert_eq!(loaded, [1, 3]);
            assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 1);
        }
    }

    fn values(
        units: &[std::path::PathBuf],
        sql: &str,
        diagnostics: &ccusage_core::Diagnostics,
    ) -> Vec<i64> {
        let mut loaded = super::sqlite_units(
            units,
            true,
            diagnostics,
            |connection, _| {
                connection.prepare(sql).map_err(|error| {
                    crate::UnitError::sqlite(crate::SqliteStage::Setup, error.code)
                })
            },
            |statement, _, _, _| Ok(read_i64(statement, 0)),
        );
        loaded.sort_unstable();
        loaded
    }

    #[test]
    fn sqlite_units_keep_healthy_units_beside_a_corrupt_one() {
        use ccusage_core::{Diagnostics, SkipKind};
        let fixture = ccusage_test_support::Fixture::new();
        let healthy = fixture.path("healthy.db");
        sqlite::open(&healthy)
            .unwrap()
            .execute("CREATE TABLE records (value INTEGER); INSERT INTO records VALUES (1), (2)")
            .unwrap();
        let corrupt = fixture.write_file("corrupt.db", "SECRET_CANARY is not a database");
        let diagnostics = Diagnostics::new("test");

        let loaded = values(
            &[healthy, corrupt],
            "SELECT value FROM records",
            &diagnostics,
        );

        assert_eq!(loaded, [1, 2]);
        assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 1);
        assert!(
            !diagnostics
                .warnings(&ccusage_core::cli::SharedArgs {
                    debug: true,
                    ..Default::default()
                })
                .join("\n")
                .contains("SECRET_CANARY")
        );
    }

    #[test]
    fn sqlite_units_keep_rows_read_before_a_stepping_failure() {
        use ccusage_core::Diagnostics;
        let fixture = ccusage_test_support::Fixture::new();
        let path = fixture.path("rows.db");
        sqlite::open(&path)
            .unwrap()
            .execute(
                "CREATE TABLE records (value INTEGER); INSERT INTO records VALUES (1), (2), (3), (4)",
            )
            .unwrap();
        let diagnostics = Diagnostics::new("test");

        let loaded = values(
            &[path],
            "SELECT CASE WHEN value = 3 THEN abs(-9223372036854775807 - 1) ELSE value END FROM records ORDER BY rowid",
            &diagnostics,
        );

        assert_eq!(loaded, [1, 2]);
        assert!(
            !diagnostics
                .warnings(&ccusage_core::cli::SharedArgs::default())
                .is_empty()
        );
    }

    #[cfg(unix)]
    mod settled {
        use std::{
            path::{Path, PathBuf},
            sync::{
                Mutex,
                atomic::{AtomicUsize, Ordering},
            },
            time::{Duration, SystemTime},
        };

        use ccusage_test_support::Fixture;

        use super::super::{read_databases, read_i64};
        use crate::{SqliteStage, UnitError};

        fn read_database<T: Send>(
            path: &Path,
            read: impl Fn(&sqlite::Connection) -> Result<T, UnitError> + Sync,
        ) -> Option<T> {
            let diagnostics = ccusage_core::Diagnostics::new("test");
            read_databases(&[path], true, &diagnostics, |connection, _, _| {
                read(connection)
            })
            .pop()
            .unwrap()
        }

        fn age(path: &Path) {
            set_modified(path, SystemTime::now() - Duration::from_secs(60));
        }

        fn set_modified(path: &Path, time: SystemTime) {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }

        fn fresh_wal_database(fixture: &Fixture, name: &str) -> PathBuf {
            let path = fixture.path(name);
            sqlite::open(&path)
                .unwrap()
                .execute(
                    "PRAGMA journal_mode = WAL; CREATE TABLE records (value INTEGER); INSERT INTO records VALUES (1)",
                )
                .unwrap();
            path
        }

        fn wal_database(fixture: &Fixture, name: &str) -> PathBuf {
            let path = fresh_wal_database(fixture, name);
            age(&path);
            path
        }

        fn sum(connection: &sqlite::Connection) -> Result<i64, UnitError> {
            let failed = |error: sqlite::Error| UnitError::sqlite(SqliteStage::Setup, error.code);
            let mut statement = connection
                .prepare("SELECT SUM(value) FROM records")
                .map_err(failed)?;
            statement.next().map_err(failed)?;
            Ok(read_i64(&statement, 0).unwrap_or(0))
        }

        fn names(directory: &Path) -> Vec<String> {
            let mut names = std::fs::read_dir(directory)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect::<Vec<_>>();
            names.sort();
            names
        }

        fn check_without_later_tick(path: &Path, wal: bool) -> impl FnOnce(bool) {
            let idle_at =
                std::fs::metadata(path).unwrap().modified().unwrap() + Duration::from_secs(5);
            let eligible = move || wal && SystemTime::now() >= idle_at;
            let before = eligible();
            move |speculative| {
                let after = eligible();
                assert!(speculative == before || speculative == after);
            }
        }

        fn read_during_checkpoint(path: &Path) -> (Option<i64>, usize) {
            let reads = AtomicUsize::new(0);
            let result = read_database(path, |connection| {
                let total = sum(connection)?;
                if reads.fetch_add(1, Ordering::Relaxed) == 0 {
                    sqlite::open(path)
                        .unwrap()
                        .execute("UPDATE records SET value = 2; PRAGMA wal_checkpoint(TRUNCATE)")
                        .unwrap();
                }
                Ok(total)
            });
            (result, reads.into_inner())
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn a_later_apfs_tick_avoids_sidecars_and_replays_a_checkpoint() {
            let fixture = Fixture::new();
            let name = rustix::fs::statfs(fixture.root()).unwrap().f_fstypename;
            if !name.map(i8::cast_unsigned).starts_with(b"apfs\0") {
                return;
            }
            let path = fresh_wal_database(&fixture, "recent.db");
            std::fs::remove_file(fixture.write_file("advance-parent-ctime", "")).unwrap();
            assert!(super::super::settled::Database::find(&path).is_some());

            assert_eq!(read_database(&path, sum), Some(1));
            assert_eq!(names(fixture.root()), ["recent.db"]);
            assert_eq!(read_during_checkpoint(&path), (Some(2), 2));
        }

        #[test]
        fn without_a_later_tick_a_fresh_database_keeps_the_first_read() {
            let fixture = Fixture::new();
            let path = fresh_wal_database(&fixture, "checkpoint.db");
            set_modified(&path, SystemTime::now());
            let check = check_without_later_tick(&path, true);
            check(super::super::settled::Database::find(&path).is_some());

            let check = check_without_later_tick(&path, true);
            let (result, reads) = read_during_checkpoint(&path);

            check(reads == 2);
            assert!(matches!((result, reads), (Some(1), 1) | (Some(2), 2)));
        }

        #[test]
        fn leaves_no_files_beside_an_idle_wal_database() {
            for name in ["plain.db", "a b%20#?&é.db"] {
                let fixture = Fixture::new();
                fixture.create_dir_all("data");
                let path = wal_database(&fixture, &format!("data/{name}"));

                assert_eq!(read_database(&path, sum).unwrap(), 1);

                assert_eq!(names(&fixture.path("data")), [name]);
            }
        }

        #[test]
        fn two_names_for_an_idle_database_leave_no_files_beside_either() {
            let fixture = Fixture::new();
            fixture.create_dir_all("data");
            fixture.create_dir_all("links");
            let path = wal_database(&fixture, "data/real.db");
            let link = fixture.path("links/link.db");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            let diagnostics = ccusage_core::Diagnostics::new("test");

            for single_thread in [true, false] {
                let sums = read_databases(
                    &[&path, &link],
                    single_thread,
                    &diagnostics,
                    |connection, _, _| sum(connection),
                );
                assert_eq!(sums, [Some(1), Some(1)]);
            }

            assert_eq!(names(&fixture.path("data")), ["real.db"]);
            assert_eq!(names(&fixture.path("links")), ["link.db"]);
        }

        #[test]
        fn reads_commits_that_are_still_in_the_wal() {
            let fixture = Fixture::new();
            let path = wal_database(&fixture, "pending.db");
            let writer = sqlite::open(&path).unwrap();
            writer.execute("INSERT INTO records VALUES (10)").unwrap();
            age(&path);

            assert_eq!(read_database(&path, sum).unwrap(), 11);

            let link = fixture.path("link.db");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert_eq!(read_database(&link, sum).unwrap(), 11);
        }

        #[test]
        fn reads_again_when_a_writer_appears_during_the_read() {
            for checkpoint in ["", "PRAGMA wal_checkpoint(TRUNCATE)"] {
                let fixture = Fixture::new();
                let path = wal_database(&fixture, "racing.db");
                let writer = Mutex::new(None);
                let reads = AtomicUsize::new(0);

                let total = read_database(&path, |connection| {
                    let total = sum(connection)?;
                    if reads.fetch_add(1, Ordering::Relaxed) == 0 {
                        let other = sqlite::open(&path).unwrap();
                        other.execute("INSERT INTO records VALUES (10)").unwrap();
                        other.execute(checkpoint).unwrap();
                        *writer.lock().unwrap() = Some(other);
                    }
                    Ok(total)
                })
                .unwrap();

                assert_eq!(
                    (total, reads.load(Ordering::Relaxed)),
                    (11, 2),
                    "{checkpoint:?}"
                );
            }
        }

        #[test]
        fn reads_again_when_another_file_with_the_same_time_and_size_takes_the_place() {
            let fixture = Fixture::new();
            let path = wal_database(&fixture, "replaced.db");
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            let other = fixture.path("other.db");
            std::fs::copy(&path, &other).unwrap();
            sqlite::open(&other)
                .unwrap()
                .execute("UPDATE records SET value = 2")
                .unwrap();
            set_modified(&other, modified);
            let reads = AtomicUsize::new(0);

            let total = read_database(&path, |connection| {
                let total = sum(connection)?;
                if reads.fetch_add(1, Ordering::Relaxed) == 0 {
                    std::fs::rename(&other, &path).unwrap();
                }
                Ok(total)
            })
            .unwrap();

            assert_eq!((total, reads.load(Ordering::Relaxed)), (2, 2));
        }

        #[test]
        fn a_failed_read_is_reported_by_the_normal_connection() {
            let fixture = Fixture::new();
            let path = wal_database(&fixture, "failing.db");
            let reads = AtomicUsize::new(0);

            let result = read_database(&path, |_| -> Result<(), _> {
                reads.fetch_add(1, Ordering::Relaxed);
                Err(UnitError::unsupported_schema())
            });

            assert!(result.is_none());
            assert_eq!(reads.load(Ordering::Relaxed), 2);
        }

        #[test]
        fn rejected_rows_of_an_idle_database_are_recorded_once() {
            use ccusage_core::{Diagnostics, SkipKind};
            let fixture = Fixture::new();
            let path = wal_database(&fixture, "rows.db");
            let diagnostics = Diagnostics::new("test");

            let loaded = super::super::sqlite_units(
                std::slice::from_ref(&path),
                true,
                &diagnostics,
                |connection, _| {
                    connection
                        .prepare("SELECT value FROM records")
                        .map_err(|error| UnitError::sqlite(SqliteStage::Setup, error.code))
                },
                |_, _, _, _| -> Result<Option<i64>, _> {
                    Err(UnitError::new(SkipKind::InvalidData, "invalid record"))
                },
            );

            assert!(loaded.is_empty());
            assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 1);
        }

        #[test]
        fn a_discarded_read_leaves_no_diagnostics() {
            use ccusage_core::{Diagnostics, Skip, SkipKind};
            let fixture = Fixture::new();
            let path = wal_database(&fixture, "discarded.db");
            let diagnostics = Diagnostics::new("test");
            let reads = AtomicUsize::new(0);

            let loaded = super::super::sqlite_units(
                std::slice::from_ref(&path),
                true,
                &diagnostics,
                |connection, _| {
                    connection
                        .prepare("SELECT value FROM records")
                        .map_err(|error| UnitError::sqlite(SqliteStage::Setup, error.code))
                },
                |statement, path, row, diagnostics| {
                    if reads.fetch_add(1, Ordering::Relaxed) == 0 {
                        diagnostics.record(Skip::record(
                            path,
                            row,
                            SkipKind::InvalidData,
                            "half-written",
                        ));
                        sqlite::open(path)
                            .unwrap()
                            .execute("INSERT INTO records VALUES (10)")
                            .unwrap();
                    }
                    Ok(read_i64(statement, 0))
                },
            );

            assert_eq!(loaded, [1, 10]);
            assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 0);
        }

        #[test]
        fn rollback_mode_or_an_unconfirmed_clock_requires_a_normal_read() {
            for (mode, aged) in [("WAL", false), ("DELETE", true)] {
                let fixture = Fixture::new();
                let path = wal_database(&fixture, "normal.db");
                sqlite::open(&path)
                    .unwrap()
                    .execute(format!(
                        "PRAGMA journal_mode = {mode}; UPDATE records SET value = 3"
                    ))
                    .unwrap();
                if aged {
                    age(&path);
                } else {
                    set_modified(&path, SystemTime::now());
                }
                let check = check_without_later_tick(&path, mode == "WAL");
                let reads = AtomicUsize::new(0);

                let result = read_database(&path, |_| -> Result<(), _> {
                    reads.fetch_add(1, Ordering::Relaxed);
                    Err(UnitError::unsupported_schema())
                });

                assert!(result.is_none());
                let reads = reads.into_inner();
                check(reads == 2);
                assert!(matches!(reads, 1 | 2), "{mode}");
            }
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn opens_paths_that_are_not_utf8() {
            use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
            let fixture = Fixture::new();
            let path = fixture.path("").join(OsStr::from_bytes(b"calf\xe9.db"));
            std::fs::rename(wal_database(&fixture, "plain.db"), &path).unwrap();

            assert_eq!(
                super::super::settled::Database::find(&path).and_then(|idle| idle.read(sum)),
                Some(1)
            );
        }
    }

    #[test]
    fn read_only_open_never_creates_or_writes_a_database() {
        let fixture = ccusage_test_support::Fixture::new();
        let missing = fixture.path("missing.db");
        assert!(super::open_read_only(&missing).is_err());
        assert!(!missing.exists());
        let path = fixture.path("existing.db");
        sqlite::open(&path)
            .unwrap()
            .execute("CREATE TABLE records (value INTEGER)")
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        let connection = super::open_read_only(&path).unwrap();
        let mut query_only = connection.prepare("PRAGMA query_only").unwrap();
        assert_eq!(query_only.next().unwrap(), sqlite::State::Row);
        assert_eq!(query_only.read::<i64, _>(0).unwrap(), 1);
        drop(query_only);
        assert!(
            connection
                .execute("CREATE TEMP TABLE scratch (id INTEGER)")
                .is_err()
        );
        assert!(connection.execute("PRAGMA user_version = 4").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(
            connection
                .execute("INSERT INTO records VALUES (1)")
                .is_err()
        );
    }

    fn with_row(values: &str, check: impl FnOnce(&sqlite::Statement<'_>)) {
        let fixture = ccusage_test_support::Fixture::new();
        let connection = sqlite::open(fixture.path("row.db")).unwrap();
        let mut statement = connection.prepare(format!("SELECT {values}")).unwrap();
        assert_eq!(statement.next().unwrap(), sqlite::State::Row);
        check(&statement);
    }

    #[test]
    fn text_columns_preserve_non_ascii_json_in_each_database_encoding() {
        let encodings: &[&str] = if *super::SQLITE_UTF8_ONLY {
            &["UTF-8"]
        } else {
            &["UTF-8", "UTF-16le", "UTF-16be"]
        };
        for &encoding in encodings {
            let fixture = ccusage_test_support::Fixture::new();
            let db = sqlite::open(fixture.path("text.db")).unwrap();
            let json = r#"{"label":"東京 🎧"}"#;
            db.execute(format!(
                "PRAGMA encoding = '{encoding}'; CREATE TABLE messages (data TEXT)"
            ))
            .unwrap();
            let mut actual = db.prepare("PRAGMA encoding").unwrap();
            if *super::SQLITE_UTF8_ONLY {
                assert_eq!(actual.next().unwrap(), sqlite::State::Done);
            } else {
                assert_eq!(actual.next().unwrap(), sqlite::State::Row);
                assert_eq!(actual.read::<String, _>(0).unwrap(), encoding);
            }
            db.execute(format!("INSERT INTO messages VALUES ('{json}')"))
                .unwrap();
            let mut row = db.prepare("SELECT data FROM messages").unwrap();
            assert_eq!(row.next().unwrap(), sqlite::State::Row);
            let data = super::TextColumn::read(&row, 0).unwrap().unwrap();
            assert_eq!(data.text(), json, "{encoding}");
        }
    }

    #[test]
    fn text_columns_match_the_driver_for_all_storage_classes() {
        let fixture = ccusage_test_support::Fixture::new();
        let connection = sqlite::open(fixture.path("row.db")).unwrap();
        let mut statement = connection
            .prepare("SELECT NULL, '', '山🌱', 42, 1.25, zeroblob(0), ?1, ?2, ?3")
            .unwrap();
        statement.bind((1, &b"a\0b"[..])).unwrap();
        statement.bind((2, &b"\xffd"[..])).unwrap();
        statement.bind((3, &b"\xff\xed\x80\x80\xa0"[..])).unwrap();
        assert_eq!(statement.next().unwrap(), sqlite::State::Row);
        for index in 0..statement.column_count() {
            let column = super::TextColumn::read(&statement, index).unwrap();
            let driver = statement.read::<String, _>(index).ok();
            assert_eq!(
                column.as_ref().map(|value| value.text().into_owned()),
                driver,
                "column {index}"
            );
        }
    }

    #[test]
    fn reads_each_value_by_its_stored_type() {
        with_row(
            "NULL, 7, 2.5, '12abc', 'x', zeroblob(1), 9e999",
            |statement| {
                assert_eq!(read_number(statement, 0), None);
                assert_eq!(read_number(statement, 1), Some(Number::Integer(7)));
                assert_eq!(read_number(statement, 2), Some(Number::Real(2.5)));
                assert_eq!(read_number(statement, 3), Some(Number::Real(12.0)));
                assert_eq!(read_number(statement, 4), Some(Number::Real(0.0)));
                assert_eq!(read_number(statement, 5), None);
                assert_eq!(read_number(statement, 6), None);
            },
        );
    }

    #[test]
    fn rejects_a_real_outside_the_integer_range_instead_of_clamping_it() {
        with_row("1e300, -1e300, 9e18, 1.9", |statement| {
            assert_eq!(read_i64(statement, 0), None);
            assert_eq!(read_i64(statement, 1), None);
            assert_eq!(read_i64(statement, 2), Some(9_000_000_000_000_000_000));
            assert_eq!(read_i64(statement, 3), Some(1));
            assert_eq!(read_f64(statement, 0), Some(1e300));
        });
    }

    #[test]
    fn counts_missing_negative_and_unreadable_values_as_zero() {
        with_row("NULL, -5, 1e300, 42, 3.7", |statement| {
            assert_eq!(read_count(statement, 0), 0);
            assert_eq!(read_count(statement, 1), 0);
            assert_eq!(read_count(statement, 2), 0);
            assert_eq!(read_count(statement, 3), 42);
            assert_eq!(read_count(statement, 4), 3);
        });
    }
}
