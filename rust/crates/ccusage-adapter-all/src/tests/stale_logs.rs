// NOTE(2026-12-28): A date-bounded report that skips stale logs must equal one that reads everything. A clock set before `--since` turns skipping off, so both reports come from the same files.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use crate::cli::{CostMode, ReportClock, ReportTimezone, SharedArgs};
use ccusage_test_support::{Environment, Fixture, Instant, instant, set_modified};

const DAY: u64 = 86_400;
const BASE: &str = "2099-04-01T00:00:00Z";
// NOTE(2026-12-28): Offsets in seconds from `BASE`. A test's files are created long before 2099, so their mtime alone decides whether they are stale.
const MAY_10: u64 = 39 * DAY;
const MAY_20: u64 = 49 * DAY;
const JUNE_3: u64 = 63 * DAY;
const JUNE_5: u64 = 65 * DAY;
const JUNE_6: u64 = 66 * DAY;

fn when(offset: u64) -> Instant {
    instant(BASE).plus(Duration::from_secs(offset))
}

#[derive(Clone, Copy)]
struct Record {
    id: u64,
    at: u64,
    input: u64,
    output: u64,
}

// NOTE(2026-12-28): Formats with a fallback write these records without their own time. It follows from the tokens, so identical copies agree.
fn is_untimed(record: &Record) -> bool {
    record.input % 7 == 0
}

fn record(id: u64, at: u64) -> Record {
    Record {
        id,
        at,
        input: 100 + id,
        output: 10 + id,
    }
}

#[derive(Clone)]
struct Log {
    group: usize,
    root: usize,
    records: Vec<Record>,
    modified: u64,
    // NOTE(2026-12-28): Some formats date a record by the start of its session. Give every copy in a group the same start.
    started: u64,
}

fn log(group: usize, root: usize, modified: u64, records: &[Record]) -> Log {
    Log {
        group,
        root,
        records: records.to_vec(),
        modified,
        started: MAY_10,
    }
}

type Write = fn(&Path, &[&Log]) -> Vec<(PathBuf, u64)>;

struct Layout {
    env: &'static str,
    roots: &'static [&'static str],
    diverges_across_groups: bool,
    skips_alone: bool,
    write: Write,
    reports: fn(&SharedArgs) -> (Vec<String>, bool),
}

struct History {
    fixture: Fixture,
    files: Vec<PathBuf>,
}

impl Layout {
    fn write_history(&self, logs: &[Log]) -> History {
        let fixture = Fixture::new();
        let mut files = Vec::new();
        for (root, name) in self.roots.iter().enumerate() {
            let dir = fixture.create_dir_all(name);
            let logs = logs
                .iter()
                .filter(|log| log.root == root)
                .collect::<Vec<_>>();
            if logs.is_empty() {
                continue;
            }
            for (file, modified) in (self.write)(&dir, &logs) {
                set_modified(&file, when(modified));
                files.push(file);
            }
        }
        History { fixture, files }
    }

    fn read(&self, history: &History, shared: &SharedArgs) -> (Vec<String>, bool) {
        let roots = self
            .roots
            .iter()
            .map(|name| history.fixture.path(name).display().to_string())
            .collect::<Vec<_>>()
            .join(",");
        Environment::with_var(self.env, roots).run(|| (self.reports)(shared))
    }
}

fn shared(since: &str, until: Option<&str>, timezone: &str, skipping: bool) -> SharedArgs {
    let now = if skipping {
        "2099-12-01T00:00:00Z"
    } else {
        "2000-01-01T00:00:00Z"
    };
    SharedArgs {
        since: Some(since.parse().unwrap()),
        until: until.map(|until| until.parse().unwrap()),
        timezone: Some(timezone.parse::<ReportTimezone>().unwrap()),
        clock: ReportClock::Fixed(instant(now).into()),
        mode: CostMode::Display,
        offline: true,
        json: true,
        ..SharedArgs::default()
    }
}

fn june(skipping: bool) -> SharedArgs {
    shared("20990601", None, "UTC", skipping)
}

// NOTE(2026-12-28): A writer on Windows can leave the modification time behind. No database counts as unchanged there.
fn can_skip(history: &History) -> bool {
    !cfg!(windows)
        || !history.files.iter().all(|file| {
            std::fs::read(file).is_ok_and(|bytes| bytes.starts_with(b"SQLite format 3"))
        })
}

fn a_stale_log_is_not_opened(layout: &Layout) {
    // NOTE(2026-12-28): No real log records a time after its last change. This one does, so that a report which opened it would show the record.
    let stale = log(0, 0, MAY_20, &[record(1, JUNE_5)]);
    let history = layout.write_history(std::slice::from_ref(&stale));
    let nothing = layout.write_history(&[]);

    let (reports, skipped) = layout.read(&history, &june(true));
    let skips = can_skip(&history);
    let unread = layout.read(&nothing, &june(true)).0;
    let read = layout.read(&history, &june(false)).0;
    assert_eq!(skipped, skips);
    assert_eq!(&reports, if skips { &unread } else { &read });
    assert_ne!(read, unread);

    if layout.skips_alone {
        let fresh = log(1, 0, JUNE_6, &[record(2, JUNE_5)]);
        let both = layout.write_history(&[stale, fresh.clone()]);
        let alone = layout.write_history(&[fresh]);
        assert_eq!(
            layout.read(&both, &june(true)).0,
            layout.read(&alone, &june(true)).0
        );
    }
}

fn a_fresh_log_with_old_records_is_read(layout: &Layout) {
    let history =
        layout.write_history(&[log(0, 0, JUNE_6, &[record(1, MAY_10), record(2, JUNE_5)])]);
    let nothing = layout.write_history(&[]);

    let (reports, skipped) = layout.read(&history, &june(true));
    assert!(!skipped);
    assert_ne!(reports, layout.read(&nothing, &june(true)).0);
    assert_eq!(reports, layout.read(&history, &june(false)).0);
}

fn copies_across_a_stale_and_a_fresh_log_count_as_before(layout: &Layout) {
    let original = record(1, MAY_10);
    let diverged = Record {
        at: JUNE_3,
        input: 8,
        ..original
    };
    let elsewhere = if layout.diverges_across_groups {
        diverged
    } else {
        original
    };
    let last = layout.roots.len() - 1;
    let mut histories = Vec::new();
    for (stale, fresh) in [(0, 0), (0, last), (last, 0)] {
        for (old_group, new_group) in [(0, 1), (1, 0)] {
            histories.push(vec![
                log(old_group, stale, MAY_20, &[original]),
                log(new_group, fresh, JUNE_6, &[elsewhere, record(2, JUNE_5)]),
            ]);
        }
        if stale != fresh {
            histories.push(vec![
                log(0, stale, MAY_20, &[original]),
                log(0, fresh, JUNE_6, &[diverged]),
            ]);
        }
    }

    for logs in histories {
        let history = layout.write_history(&logs);
        assert_eq!(
            layout.read(&history, &june(true)).0,
            layout.read(&history, &june(false)).0
        );
    }
}

fn a_record_without_a_time_of_its_own_is_counted(layout: &Layout) {
    let untimed = Record {
        input: 105,
        ..record(1, JUNE_5)
    };
    assert!(is_untimed(&untimed));
    let history = layout.write_history(&[log(0, 0, JUNE_6, &[untimed])]);
    let nothing = layout.write_history(&[]);
    let since_may = shared("20990501", None, "UTC", true);

    assert_ne!(
        layout.read(&history, &since_may).0,
        layout.read(&nothing, &since_may).0
    );
}

struct Random(u64);

impl Random {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (value ^ (value >> 31)) % bound
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

fn generate(layout: &Layout, random: &mut Random) -> Vec<Log> {
    // NOTE(2026-12-28): A database is stale only if every log in it is. Leave some roots and some groups without anything recent.
    let age = |random: &mut Random| {
        if random.chance(35) {
            40 * DAY
        } else {
            80 * DAY
        }
    };
    let roots = [age(random), age(random)];
    let mut next_id = 1;
    let mut logs: Vec<(usize, usize, Vec<Record>)> = Vec::new();
    let mut spans = Vec::new();
    for group in 0..1 + random.below(5) as usize {
        let group_age = age(random);
        let span = roots.map(|root| root.min(group_age));
        let mut at = random.below(span[0]);
        let mut records = Vec::new();
        for _ in 0..1 + random.below(4) {
            records.push(Record {
                id: next_id,
                at,
                input: 1 + random.below(1_000),
                output: 1 + random.below(100),
            });
            next_id += 1;
            at += random.below(DAY);
        }
        if layout.roots.len() > 1 && random.chance(40) {
            let mut copy = records.clone();
            copy.truncate(1 + random.below(copy.len() as u64) as usize);
            for record in &mut copy {
                if random.chance(30) {
                    record.at = random.below(span[1]);
                    record.input = 1 + random.below(1_000);
                }
            }
            logs.push((group, 1, copy));
            spans.push(span[1]);
        }
        logs.push((group, 0, records));
        spans.push(span[0]);
    }
    for _ in 0..random.below(5) {
        let from = random.below(logs.len() as u64) as usize;
        let to = random.below(logs.len() as u64) as usize;
        if logs[from].0 == logs[to].0 {
            continue;
        }
        let mut copy = logs[from].2[random.below(logs[from].2.len() as u64) as usize];
        if layout.diverges_across_groups {
            if random.chance(50) {
                copy.at = random.below(spans[to]);
                copy.input = 1 + random.below(1_000);
            }
        } else if logs.iter().flat_map(|log| &log.2).any(|record| {
            record.id == copy.id && (record.at, record.input) != (copy.at, copy.input)
        }) {
            continue;
        }
        logs[to].2.push(copy);
    }
    let mut logs = logs
        .into_iter()
        .map(|(group, root, records)| dated(group, root, records, random))
        .collect::<Vec<_>>();
    let mut starts = [u64::MAX; 5];
    for log in &logs {
        for record in &log.records {
            starts[log.group] = starts[log.group].min(record.at);
        }
    }
    for log in &mut logs {
        log.started = starts[log.group];
    }
    logs
}

fn dated(group: usize, root: usize, records: Vec<Record>, random: &mut Random) -> Log {
    let latest = records.iter().map(|record| record.at).max().unwrap_or(0);
    let mut modified = (latest + random.below(3 * DAY)).saturating_sub(20 * 3_600);
    if random.chance(10) {
        modified += random.below(40 * DAY);
    }
    Log {
        group,
        root,
        records,
        modified,
        started: 0,
    }
}

fn a_history_reports_the_same_as_reading_everything(layout: &Layout) {
    const DATES: [&str; 8] = [
        "20990501", "20990515", "20990525", "20990601", "20990602", "20990610", "20990620",
        "20990701",
    ];
    const TIMEZONES: [&str; 3] = ["UTC", "Asia/Tokyo", "America/Los_Angeles"];
    let histories = Environment::current()
        .var_os("CCUSAGE_STALE_LOG_HISTORIES")
        .and_then(|count| count.to_str()?.parse().ok())
        .unwrap_or(40);
    let nothing = layout.write_history(&[]);
    let (mut skippable, mut skipping, mut reporting) = (0, 0, 0);
    for seed in 0..histories {
        let mut random = Random(seed);
        let history = layout.write_history(&generate(layout, &mut random));
        let start = random.below(DATES.len() as u64) as usize;
        let since = DATES[start];
        let until = random
            .chance(40)
            .then(|| DATES[start + random.below((DATES.len() - start) as u64) as usize]);
        let timezone = TIMEZONES[random.below(3) as usize];

        let pruned = shared(since, until, timezone, true);
        let (reports, skipped) = layout.read(&history, &pruned);
        let (everything, _) = layout.read(&history, &shared(since, until, timezone, false));

        assert_eq!(
            reports, everything,
            "seed {seed}: since {since}, until {until:?}, timezone {timezone}"
        );
        skippable += u64::from(can_skip(&history));
        skipping += u64::from(skipped);
        reporting += u64::from(reports != layout.read(&nothing, &pruned).0);
    }
    assert!(
        (skipping > 0 || skippable == 0) && reporting > 0,
        "the histories must exercise skipping ({skipping}) and usage ({reporting})"
    );
}

#[cfg(unix)]
fn rows_only_in_the_wal_are_read(layout: &Layout) {
    let history = layout.write_history(&[log(0, 0, MAY_20, &[record(1, MAY_10)])]);
    let newer = layout.write_history(&[log(0, 0, JUNE_6, &[record(1, MAY_10), record(2, JUNE_5)])]);
    let [database] = history.files.as_slice() else {
        panic!("a database layout writes one file per root");
    };
    sqlite::open(database)
        .unwrap()
        .execute("PRAGMA journal_mode=WAL")
        .unwrap();
    let writer = sqlite::open(database).unwrap();
    writer
        .execute(format!(
            "PRAGMA wal_autocheckpoint=0; ATTACH '{}' AS newer",
            newer.files[0].to_str().unwrap().replace('\'', "''")
        ))
        .unwrap();
    let mut tables = Vec::new();
    writer
        .iterate(
            "SELECT name FROM newer.sqlite_master WHERE type = 'table'",
            |row| {
                tables.extend(row[0].1.map(str::to_owned));
                true
            },
        )
        .unwrap();
    for table in tables {
        writer
            .execute(format!(
                "BEGIN; DELETE FROM main.{table}; INSERT INTO main.{table} SELECT * FROM newer.{table}; COMMIT"
            ))
            .unwrap();
    }
    let mut wal = database.clone().into_os_string();
    wal.push("-wal");
    let wal = PathBuf::from(wal);
    set_modified(database, when(MAY_20));
    set_modified(&wal, when(JUNE_6));

    let (reports, skipped) = layout.read(&history, &june(true));
    assert!(!skipped);
    assert_eq!(reports, layout.read(&newer, &june(true)).0);

    set_modified(database, when(MAY_20));
    set_modified(&wal, when(MAY_20));
    assert!(layout.read(&history, &june(true)).1);
}

macro_rules! stale_log_tests {
    ($layout:expr) => {
        #[test]
        fn a_stale_log_is_not_opened() {
            crate::tests::stale_logs::a_stale_log_is_not_opened(&$layout);
        }

        #[test]
        fn a_fresh_log_with_old_records_is_read() {
            crate::tests::stale_logs::a_fresh_log_with_old_records_is_read(&$layout);
        }

        #[test]
        fn copies_across_a_stale_and_a_fresh_log_count_as_before() {
            crate::tests::stale_logs::copies_across_a_stale_and_a_fresh_log_count_as_before(
                &$layout,
            );
        }

        #[test]
        fn a_history_reports_the_same_as_reading_everything() {
            crate::tests::stale_logs::a_history_reports_the_same_as_reading_everything(&$layout);
        }
    };
}

macro_rules! fallback_time_test {
    ($layout:expr) => {
        #[test]
        fn a_record_without_a_time_of_its_own_is_counted() {
            crate::tests::stale_logs::a_record_without_a_time_of_its_own_is_counted(&$layout);
        }
    };
}

// NOTE(2026-12-28): A layout with two stores can skip one and read the other. Do not expect a stale history to stay wholly unread.
macro_rules! mixed_store_tests {
    ($layout:expr) => {
        #[test]
        fn a_fresh_log_with_old_records_is_read() {
            crate::tests::stale_logs::a_fresh_log_with_old_records_is_read(&$layout);
        }

        #[test]
        fn copies_across_a_stale_and_a_fresh_log_count_as_before() {
            crate::tests::stale_logs::copies_across_a_stale_and_a_fresh_log_count_as_before(
                &$layout,
            );
        }

        #[test]
        fn a_history_reports_the_same_as_reading_everything() {
            crate::tests::stale_logs::a_history_reports_the_same_as_reading_everything(&$layout);
        }
    };
}

macro_rules! stale_database_tests {
    ($layout:expr) => {
        stale_log_tests!($layout);

        #[cfg(unix)]
        #[test]
        fn rows_only_in_the_wal_are_read() {
            crate::tests::stale_logs::rows_only_in_the_wal_are_read(&$layout);
        }
    };
}

fn write_file(path: PathBuf, contents: &str, modified: u64) -> (PathBuf, u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, contents).unwrap();
    (path, modified)
}

fn database(path: PathBuf, schema: &str, logs: &[&Log]) -> (sqlite::Connection, PathBuf, u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let connection = sqlite::open(&path).unwrap();
    connection.execute("PRAGMA synchronous=OFF").unwrap();
    connection.execute(schema).unwrap();
    let modified = logs.iter().map(|log| log.modified).max().unwrap_or(0);
    (connection, path, modified)
}

fn insert(connection: &sqlite::Connection, statement: &str, values: &[sqlite::Value]) {
    let mut statement = connection.prepare(statement).unwrap();
    for (index, value) in values.iter().enumerate() {
        statement.bind((index + 1, value)).unwrap();
    }
    statement.next().unwrap();
}

fn integer(value: u64) -> sqlite::Value {
    sqlite::Value::Integer(i64::try_from(value).unwrap())
}

fn text(value: impl Into<String>) -> sqlite::Value {
    sqlite::Value::String(value.into())
}

mod amp;
mod antigravity;
mod cline;
mod codebuff;
mod droid;
mod dsh;
mod gemini;
mod goose;
mod grok;
mod hermes;
mod kilo;
mod openclaw;
mod opencode;
mod zcode;
