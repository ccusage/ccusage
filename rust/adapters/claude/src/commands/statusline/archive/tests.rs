use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

use ccusage_core::cli::CostMode;
use ccusage_test_support::{Environment, Fixture, fs_fixture, instant};

use super::super::{
    StatuslineArgs, StatuslineHook, calculate_session_cost, load_history, statusline_shared,
    statusline_today_shared,
};
use super::*;

const OLD: &str = r#"{"timestamp":"2026-01-01T01:00:00Z","sessionId":"recorded","requestId":"shared","costUSD":1,"message":{"id":"archived-id","usage":{"input_tokens":1,"output_tokens":1}}}"#;
const LIVE: &str = r#"{"timestamp":"2026-02-03T08:30:00Z","sessionId":"live","requestId":"last","costUSD":2,"message":{"id":"fresh","usage":{"input_tokens":1,"output_tokens":1}}}"#;

fn time(value: &str) -> TimestampMs {
    TimestampMs::from_millis(instant(value).millis())
}

struct Scan<'a> {
    fixture: &'a Fixture,
    hook: &'a StatuslineHook,
    update: CacheUpdate<'a>,
    args: StatuslineArgs,
    shared: SharedArgs,
    today: SharedArgs,
    now: TimestampMs,
}

impl Scan<'_> {
    fn seed(&self) {
        let before = ReportWindow::from_shared(&self.today)
            .bounds_ms()
            .0
            .unwrap();
        let builder = Builder::at(before, self.now, i64::MAX).unwrap();
        assert!(self.record_history(&builder));
        index::publish(
            &self.update.archive_path().unwrap(),
            &builder.finish().unwrap(),
        )
        .unwrap();
    }

    fn record_history(&self, builder: &Builder) -> bool {
        let roots = projects_roots(&claude_paths().unwrap());
        let context = UsageLoadContext::new(&self.shared);
        let path = self.fixture.path("projects/p/archive.jsonl");
        let root = containing_projects_root(&path, &roots);
        let (rows, meta) = read_block_file(
            &path,
            root,
            context.window().timezone(),
            context.table(),
            &Diagnostics::new("claude"),
            BlockView::Window,
        );
        builder.record_block(&path, root, &meta.unwrap(), &rows)
    }

    fn replay(&self) -> Option<Vec<BlockEntry>> {
        let bytes = fs::read(self.update.archive_path().unwrap()).unwrap();
        let archive = Archive::decode(&bytes)?;
        archive.replay(
            &self.update,
            if self.args.cost_source == ccusage_core::cli::CostSource::Cc {
                Scope::Window(ReportWindow::from_shared(&self.today).prune_before(self.now))
            } else {
                Scope::Session(&self.hook.session_id)
            },
            &self.shared,
            self.now,
        )
    }

    fn compare(&self) -> super::super::History {
        let render = |update| {
            load_history(
                self.hook,
                &self.args,
                &self.today,
                &self.shared,
                &Diagnostics::new("claude"),
                self.now,
                update,
            )
        };
        let full = render(None);
        let refreshed = render(Some(&self.update));
        assert_eq!(refreshed, full);
        refreshed
    }
}

fn scan(session: &str, run: impl FnOnce(Scan<'_>)) {
    let fixture = fs_fixture!({
        "projects/p/archive.jsonl": OLD,
        "projects/p/live.jsonl": LIVE,
    });
    let temp = fixture.create_dir_all("tmp");
    Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root()).run(|| {
        let hook: StatuslineHook = serde_json::from_value(serde_json::json!({
            "session_id": session,
            "transcript_path": fixture.path("projects/p/live.jsonl"),
            "model": {"display_name": "Model"},
            "context_window": {"total_input_tokens": 2,"context_window_size":100}
        }))
        .unwrap();
        let args = StatuslineArgs {
            timezone: Some("UTC".parse().unwrap()),
            mode: CostMode::Display,
            offline: true,
            refresh_interval: 300,
            ..StatuslineArgs::default()
        };
        let now = time("2026-02-03T10:00:00Z");
        let shared = statusline_shared(&args);
        let today = statusline_today_shared(&args, &shared, now);
        let update = CacheUpdate::for_fixture(temp.join("session.lock"), &hook).unwrap();
        let scan = Scan {
            fixture: &fixture,
            hook: &hook,
            update,
            args,
            shared,
            today,
            now,
        };
        scan.seed();
        run(scan);
    });
}

#[test]
fn rereads_the_active_transcript_and_recomputes_the_three_totals() {
    scan("live", |scan| {
        let path = scan.update.archive_path().unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        for id in ["projects/p", "recorded", "archived-id"] {
            assert!(!bytes.windows(id.len()).any(|w| w == id.as_bytes()));
        }
        assert_eq!(scan.replay().unwrap().len(), 1);
        let added = LIVE.replace("fresh", "next").replace("last", "more");
        scan.fixture
            .write_file("projects/p/live.jsonl", format!("{LIVE}\n{added}"));
        let rows = scan.replay().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(calculate_session_cost(&rows), 4.0);
        let history = scan.compare();
        assert_eq!(history.session.as_deref(), Some("$4.00"));
        assert_eq!(history.today, "$4.00");
        assert_eq!(history.block.unwrap().cost, "$4.00");
        assert_eq!(bytes, fs::read(&path).unwrap());
    });
}

#[test]
fn either_session_identity_requires_old_usage() {
    for session in ["archive", "recorded"] {
        scan(session, |scan| {
            assert!(scan.replay().is_none());
            assert_eq!(scan.compare().session.as_deref(), Some("$1.00"));
        });
    }
}

#[test]
fn an_earlier_request_copy_can_still_own_a_newly_appended_message() {
    scan("live", |scan| {
        let copy = LIVE
            .replace("fresh", "archived-id")
            .replace("last", "shared");
        scan.fixture
            .write_file("projects/p/live.jsonl", format!("{LIVE}\n{copy}"));
        assert!(scan.replay().is_none());
        assert_eq!(scan.compare().today, "$2.00");
    });
}

#[test]
fn restoring_the_same_mtime_and_size_cannot_hide_a_replacement() {
    scan("live", |scan| {
        let path = scan.fixture.path("projects/p/archive.jsonl");
        let previous = fs::metadata(&path).unwrap();
        let changed = OLD.replace("2026-01-01T01", "2026-02-03T09");
        let temp = scan.fixture.write_file("projects/p/replacement", changed);
        fs::File::open(&temp)
            .unwrap()
            .set_modified(previous.modified().unwrap())
            .unwrap();
        fs::rename(temp, &path).unwrap();
        assert_eq!(previous.len(), fs::metadata(&path).unwrap().len());
        assert!(scan.replay().is_none());
        assert_eq!(scan.compare().today, "$3.00");
    });
}

#[test]
fn a_future_row_or_a_diagnostic_requires_the_regular_scan() {
    for changed in [
        LIVE.replace("T08", "T11"),
        LIVE.replace("2026-02-03T08:30:00Z", "bad"),
    ] {
        scan("live", |scan| {
            scan.fixture.write_file("projects/p/live.jsonl", changed);
            assert!(scan.replay().is_none());
            scan.compare();
        });
    }
}

#[test]
fn a_session_with_only_expired_turns_keeps_its_cost() {
    scan("live", |scan| {
        let earlier = LIVE.replace("2026-02-03T08", "2026-01-01T06");
        scan.fixture.write_file("projects/p/live.jsonl", earlier);
        assert_eq!(scan.replay().unwrap().len(), 1);
        let rendered = scan.compare();
        assert_eq!(rendered.session.as_deref(), Some("$2.00"));
        assert_eq!(rendered.today, "$0.00");
        assert!(rendered.block.is_none());
    });
}

#[test]
fn an_expired_overlap_is_safe_only_if_all_live_files_leave_a_gap() {
    scan("live", |scan| {
        let yesterday = OLD.replace("2026-01-01T01:00", "2026-02-02T23:30");
        scan.fixture
            .write_file("projects/p/archive.jsonl", yesterday);
        scan.seed();
        let earlier = LIVE
            .replace("08:30", "02:15")
            .replace("fresh", "earlier")
            .replace("last", "first");
        scan.fixture
            .write_file("projects/p/live.jsonl", format!("{earlier}\n{LIVE}"));
        let files = first_pass(&scan, &["live", "archive"]);
        assert_eq!(files.len(), 1);
        assert_eq!(scan.replay().unwrap().len(), 2);
        let rendered = scan.compare();
        assert_eq!(rendered.session.as_deref(), Some("$4.00"));
        assert_eq!(rendered.today, "$4.00");
        assert_eq!(rendered.block.unwrap().cost, "$2.00");

        let bridge = LIVE
            .replace("08:30", "06:30")
            .replace("fresh", "bridge")
            .replace("last", "middle");
        scan.fixture.write_file("projects/p/other.jsonl", bridge);
        assert!(scan.replay().is_none());
        let rendered = scan.compare();
        assert_eq!(rendered.today, "$6.00");
        assert_eq!(rendered.block.unwrap().cost, "$4.00");
    });
}

#[test]
fn corrupt_or_truncated_bytes_never_authorize_skipping_a_read() {
    scan("live", |scan| {
        let path = scan.update.archive_path().unwrap();
        let mut bytes = fs::read(&path).unwrap();
        for n in 0..bytes.len() {
            assert!(Archive::decode(&bytes[..n]).is_none());
        }
        for i in 0..bytes.len() {
            bytes[i] ^= 1;
            assert!(Archive::decode(&bytes).is_none());
            bytes[i] ^= 1;
        }
        fs::write(path, b"unreadable").unwrap();
        assert_eq!(scan.compare().today, "$2.00");
    });
}

#[test]
fn resuming_after_a_long_gap_keeps_the_whole_session_and_only_todays_block() {
    scan("live", |scan| {
        let earlier = LIVE
            .replace("2026-02-03", "2025-12-01")
            .replace("fresh", "before");
        scan.fixture
            .write_file("projects/p/live.jsonl", format!("{earlier}\n{LIVE}"));
        assert_eq!(scan.replay().unwrap().len(), 2);
        let history = scan.compare();
        assert_eq!(history.session.as_deref(), Some("$4.00"));
        assert_eq!(history.today, "$2.00");
        assert_eq!(history.block.unwrap().cost, "$2.00");
    });
}

#[test]
fn unrecorded_requests_and_derived_advisor_ids_can_force_a_full_scan() {
    scan("live", |scan| {
        let advisor = OLD.replace(
            r#""input_tokens":1,"output_tokens":1"#,
            r#""input_tokens":1,"output_tokens":1,"iterations":[{"type":"message","input_tokens":1,"output_tokens":1},{"type":"advisor_message","model":"advisor","input_tokens":10,"output_tokens":2}]"#,
        );
        scan.fixture.write_file("projects/p/archive.jsonl", advisor);
        scan.seed();
        for id in ["archived-id", "archived-id:advisor:0"] {
            let copy = LIVE
                .replace("fresh", id)
                .replace(r#""requestId":"last","#, "");
            scan.fixture.write_file("projects/p/live.jsonl", copy);
            assert!(scan.replay().is_none(), "{id}");
            scan.compare();
        }
    });
}

#[test]
fn a_revalidated_index_keeps_its_deadline_but_the_new_totals_get_their_own() {
    scan("live", |scan| {
        let before = ReportWindow::from_shared(&scan.today)
            .bounds_ms()
            .0
            .unwrap();
        let path = scan.update.archive_path().unwrap();
        let bytes = fs::read(&path).unwrap();
        let observed = u64::from_le_bytes(bytes[40..48].try_into().unwrap());
        for age in [0, 1_001, 299_999] {
            assert_eq!(index::read(&path, before, observed + age).unwrap(), bytes);
        }
        for at in [observed - 1, observed + 300_000, u64::MAX] {
            assert!(index::read(&path, before, at).is_none());
        }
        assert!(index::read(&path, before - 1, observed).is_none());
        let start = crate::cache::now_millis();
        scan.update
            .complete("rendered".to_owned(), None, &Diagnostics::new("claude"));
        let entry = fs::read(scan.fixture.path("tmp/session.lock")).unwrap();
        let entry: super::super::cache::StatuslineCache = serde_json::from_slice(&entry).unwrap();
        assert!(entry.last_update_time >= start);
        assert_eq!(fs::read(path).unwrap(), bytes);
    });
}

#[test]
fn the_transcript_and_its_aliases_are_never_skipped() {
    scan("live", |scan| {
        let path = scan.fixture.path("projects/p/live.jsonl");
        let link = scan.fixture.path("projects/p/alias.jsonl");
        fs::hard_link(&path, &link).unwrap();
        for file in [&path, &link] {
            assert!(scan.update.tracks(file, &fs::metadata(file).unwrap()));
        }
    });
}

#[test]
fn hook_cost_still_counts_the_midnight_block_and_today_separately() {
    scan("recorded", |mut scan| {
        scan.args.cost_source = ccusage_core::cli::CostSource::Cc;
        scan.now = time("2026-02-03T02:00:00Z");
        let earlier = LIVE
            .replace("02-03T08", "02-02T23")
            .replace("fresh", "midnight")
            .replace("last", "prior");
        let recent = LIVE.replace("T08", "T01");
        scan.fixture
            .write_file("projects/p/live.jsonl", format!("{earlier}\n{recent}"));
        assert_eq!(scan.replay().unwrap().len(), 2);
        let history = scan.compare();
        assert_eq!(history.session, None);
        assert_eq!(history.today, "$2.00");
        assert_eq!(history.block.unwrap().cost, "$4.00");
    });
}

#[test]
fn backdated_live_files_keep_the_initial_window_and_widening_rules() {
    scan("live", |mut scan| {
        scan.args.cost_source = ccusage_core::cli::CostSource::Cc;
        let live = scan.fixture.path("projects/p/live.jsonl");
        ccusage_test_support::set_modified(&live, instant("2025-12-01T01:00:00Z"));
        assert!(scan.replay().is_none());
        assert_eq!(scan.compare().today, "$2.00");
    });
}

#[test]
fn hook_cost_cannot_hide_the_earlier_winner_of_an_identical_request() {
    scan("live", |mut scan| {
        scan.args.cost_source = ccusage_core::cli::CostSource::Cc;
        let copy = LIVE
            .replace("fresh", "archived-id")
            .replace("last", "shared");
        scan.fixture
            .write_file("projects/p/live.jsonl", format!("{LIVE}\n{copy}"));
        assert!(scan.replay().is_none());
        let history = scan.compare();
        assert_eq!(history.today, "$2.00");
        assert_eq!(history.block.unwrap().cost, "$2.00");
    });
}

#[test]
fn a_changed_day_rejects_an_otherwise_reusable_index() {
    scan("live", |mut scan| {
        scan.args.cost_source = ccusage_core::cli::CostSource::Cc;
        scan.now = time("2026-01-01T10:00:00Z");
        scan.today = statusline_today_shared(&scan.args, &scan.shared, scan.now);
        scan.fixture.write_file("projects/p/live.jsonl", "");
        assert!(scan.replay().unwrap().is_empty());
        let history = scan.compare();
        assert_eq!(history.today, "$1.00");
        assert!(history.block.is_none());
    });
}

#[test]
fn a_previously_archived_row_can_be_in_the_active_block_after_clock_rollback() {
    scan("live", |mut scan| {
        scan.args.cost_source = ccusage_core::cli::CostSource::Cc;
        scan.now = time("2026-01-01T02:00:00Z");
        scan.today = statusline_today_shared(&scan.args, &scan.shared, scan.now);
        scan.fixture.write_file("projects/p/live.jsonl", "");
        assert!(scan.replay().is_none());
        let history = scan.compare();
        assert_eq!(history.today, "$1.00");
        assert_eq!(history.block.unwrap().cost, "$1.00");
    });
}

#[test]
fn a_new_transcript_is_read_at_the_next_refresh() {
    scan("live", |mut scan| {
        scan.args.cost_source = ccusage_core::cli::CostSource::Cc;
        let added = LIVE
            .replace("live", "other")
            .replace("fresh", "extra")
            .replace("last", "another");
        scan.fixture.write_file("projects/p/other.jsonl", added);
        assert_eq!(scan.replay().unwrap().len(), 2);
        assert_eq!(scan.compare().today, "$4.00");
        fs::remove_file(scan.fixture.path("projects/p/other.jsonl")).unwrap();
        assert_eq!(scan.compare().today, "$2.00");
    });
}

fn first_pass(scan: &Scan<'_>, names: &[&str]) -> Vec<(PathBuf, Batch)> {
    let before = ReportWindow::from_shared(&scan.today)
        .bounds_ms()
        .0
        .unwrap();
    let builder = Builder::at(before, scan.now, i64::MAX).unwrap();
    let context = UsageLoadContext::new(&scan.shared);
    let root = scan.fixture.path("projects");
    let session = &scan.hook.session_id;
    let mut batches = vec![];
    for name in names {
        let file = scan.fixture.path(format!("projects/p/{name}.jsonl"));
        let (rows, meta) = read_block_file(
            &file,
            Some(&root),
            context.window().timezone(),
            context.table(),
            &Diagnostics::new("claude"),
            BlockView::Session(session),
        );
        let archived = builder.record_block(&file, Some(&root), &meta.unwrap(), &rows);
        batches.push((file, Batch::new(rows, archived)));
    }
    narrow(
        &builder,
        &mut batches,
        Scope::Session(session),
        scan.now,
        &scan.update.archive_path().unwrap(),
    );
    batches
}

#[test]
fn resuming_a_session_keeps_its_charges_without_rescanning_unrelated_history() {
    for session in ["live", "archive", "recorded"] {
        scan(session, |scan| {
            let other = OLD
                .replace("recorded", "other")
                .replace("archived-id", "independent");
            scan.fixture.write_file("projects/p/other.jsonl", other);
            let files = first_pass(&scan, &["archive", "live", "other"]);
            let count = if session == "live" { 1 } else { 2 };
            assert_eq!(files.len(), count);
            assert!(
                files
                    .iter()
                    .all(|(_, batch)| matches!(batch, Batch::Live(_)))
            );
            let entries = dedupe_files(into_files(files)).0;
            let expected = if session == "live" { 2.0 } else { 1.0 };
            assert_eq!(calculate_session_cost(&entries), expected);
            let refreshed = scan.replay().unwrap();
            assert_eq!(refreshed.len(), count);
            assert_eq!(calculate_session_cost(&refreshed), expected);
            let history = scan.compare();
            assert_eq!(history.today, "$2.00");
            assert_eq!(history.block.unwrap().cost, "$2.00");
        });
    }
}

#[test]
fn a_subagent_with_no_usage_cannot_veto_an_index_for_its_parent() {
    scan("live", |scan| {
        let path = "projects/p/live/subagents/agent-empty.jsonl";
        scan.fixture.write_file(path, r#"{"type":"summary"}"#);
        let files = first_pass(&scan, &["archive", "live", "live/subagents/agent-empty"]);
        assert_eq!(files.len(), 1);
        assert_eq!(calculate_session_cost(&scan.replay().unwrap()), 2.0);

        let charge = OLD.replace("archived-id", "added").replace("shared", "new");
        scan.fixture.write_file(path, charge);
        assert_eq!(calculate_session_cost(&scan.replay().unwrap()), 3.0);
        scan.compare();
    });
}

#[test]
fn duplicate_requests_keep_the_first_scan_and_previous_index_intact() {
    scan("live", |scan| {
        let path = scan.update.archive_path().unwrap();
        let original = fs::read(&path).unwrap();
        let copy = LIVE
            .replace("fresh", "archived-id")
            .replace("last", "shared");
        scan.fixture
            .write_file("projects/p/live.jsonl", format!("{LIVE}\n{copy}"));
        let files = first_pass(&scan, &["archive", "live"]);
        assert_eq!(files.len(), 2);
        assert_eq!(fs::read(path).unwrap(), original);
        let entries = dedupe_files(into_files(files)).0;
        assert_eq!(calculate_session_cost(&entries), 2.0);
    });
}

#[test]
fn a_partial_window_does_not_replace_a_complete_index() {
    scan("live", |scan| {
        let old = scan.fixture.path("projects/p/archive.jsonl");
        ccusage_test_support::set_modified(&old, instant("2026-01-01T01:00:00Z"));
        let path = scan.update.archive_path().unwrap();
        let initial = fs::read(&path).unwrap();
        let before = ReportWindow::from_shared(&scan.today)
            .bounds_ms()
            .0
            .unwrap();
        let diagnostics = Diagnostics::new("claude");
        for include_gap in [true, false] {
            let builder = Builder::at(before, scan.now, i64::MAX).unwrap();
            let capture = Capture {
                builder,
                path: &path,
                diagnostics: &diagnostics,
                update: &scan.update,
                scope: Scope::Window(ReportWindow::from_shared(&scan.today).prune_before(scan.now)),
                now: scan.now,
            };
            if include_gap {
                let prior = LIVE
                    .replace("02-03T08", "02-02T22")
                    .replace("fresh", "earlier")
                    .replace("last", "prior");
                scan.fixture
                    .write_file("projects/p/live.jsonl", format!("{prior}\n{LIVE}"));
            } else {
                scan.fixture.write_file("projects/p/live.jsonl", LIVE);
            }
            let render = |observation: Option<&dyn Observation>| {
                block::windowed_costs(
                    &scan.args,
                    &scan.shared,
                    &scan.today,
                    scan.now,
                    &diagnostics,
                    observation,
                )
                .unwrap()
            };
            let (full_day, full_block) = render(None);
            let (day, block) = render(Some(&capture));
            assert_eq!(day, full_day);
            assert_eq!(day, 2.0);
            assert_eq!(block.as_ref().unwrap().cost_usd, 2.0);
            assert_eq!(
                block.map(super::super::history::Block::from),
                full_block.map(super::super::history::Block::from)
            );
            assert_eq!(fs::read(&path).unwrap() == initial, include_gap);
        }
    });
}

#[test]
fn distinct_config_roots_do_not_displace_one_another_indexes() {
    let name = || {
        let mut name = None;
        scan("live", |scan| {
            name = scan
                .update
                .archive_path()
                .unwrap()
                .file_name()
                .map(ToOwned::to_owned);
        });
        name.unwrap()
    };
    assert_ne!(name(), name());
}

#[test]
fn a_recently_written_transcript_stays_live_even_when_its_usage_is_old() {
    scan("live", |scan| {
        let start = ReportWindow::from_shared(&scan.today)
            .bounds_ms()
            .0
            .unwrap();
        let changed = fs::metadata(scan.fixture.path("projects/p/archive.jsonl"))
            .unwrap()
            .ctime();
        let at = |seconds| Builder::at(start, scan.now, changed + seconds).unwrap();
        assert!(!scan.record_history(&at(59)));
        assert!(!scan.record_history(&at(60)));
        assert!(scan.record_history(&at(61)));
    });
}

#[test]
fn a_late_evening_transcript_stays_live_across_midnight() {
    scan("live", |scan| {
        let before = time("2026-02-03T00:00:00Z").as_millis();
        let builder = Builder::at(before, time("2026-02-03T00:30:00Z"), i64::MAX).unwrap();
        let context = UsageLoadContext::new(&scan.shared);
        let root = scan.fixture.path("projects");
        let diagnostics = Diagnostics::new("claude");
        for (name, timestamp, expected) in [
            ("older", "2026-02-02T19:29:59Z", true),
            ("boundary", "2026-02-02T19:30:00Z", false),
            ("evening", "2026-02-02T23:30:00Z", false),
        ] {
            let file = scan.fixture.write_file(
                format!("projects/p/{name}.jsonl"),
                OLD.replace("2026-01-01T01:00:00Z", timestamp),
            );
            let (rows, metadata) = read_block_file(
                &file,
                Some(&root),
                context.window().timezone(),
                context.table(),
                &diagnostics,
                BlockView::Window,
            );
            assert_eq!(
                builder.record_block(&file, Some(&root), &metadata.unwrap(), &rows),
                expected
            );
        }
    });
}
