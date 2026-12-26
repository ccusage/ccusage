use std::{fs, os::unix::fs::PermissionsExt};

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
        let roots = projects_roots(&claude_paths().unwrap());
        let before = ReportWindow::from_shared(&self.today)
            .bounds_ms()
            .0
            .unwrap();
        let mut builder = Builder::new(before).unwrap();
        builder.accept_files_before(i64::MAX);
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
        builder.record(&path, root, &meta.unwrap(), &rows);
        index::publish(&self.update.archive_path(), &builder.finish().unwrap()).unwrap();
    }

    fn replay(&self) -> Option<Vec<BlockEntry>> {
        let bytes = fs::read(self.update.archive_path()).unwrap();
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

    fn compare(&mut self) -> super::super::History {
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
        let refreshed = render(Some(&mut self.update));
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
    scan("live", |mut scan| {
        let path = scan.update.archive_path();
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
        scan(session, |mut scan| {
            assert!(scan.replay().is_none());
            assert_eq!(scan.compare().session.as_deref(), Some("$1.00"));
        });
    }
}

#[test]
fn an_earlier_request_copy_can_still_own_a_newly_appended_message() {
    scan("live", |mut scan| {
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
    scan("live", |mut scan| {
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
fn an_ambiguous_gap_a_future_row_or_a_diagnostic_requires_the_regular_scan() {
    for changed in [
        LIVE.replace("2026-02-03T08", "2026-01-01T06"),
        LIVE.replace("T08", "T11"),
        LIVE.replace("2026-02-03T08:30:00Z", "bad"),
    ] {
        scan("live", |mut scan| {
            scan.fixture.write_file("projects/p/live.jsonl", changed);
            assert!(scan.replay().is_none());
            scan.compare();
        });
    }
}

#[test]
fn corrupt_or_truncated_bytes_never_authorize_skipping_a_read() {
    scan("live", |mut scan| {
        let path = scan.update.archive_path();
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
    scan("live", |mut scan| {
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
    scan("live", |mut scan| {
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
fn replays_keep_the_original_deadline_and_never_run_before_the_observation() {
    scan("live", |mut scan| {
        let observed = super::super::cache::now_millis() - 10_000;
        for (when, interval) in [(observed, 0), (observed, 1), (u64::MAX, 60)] {
            assert_eq!(
                scan.update
                    .reuse_within(when, interval, |_| panic!("expired index")),
                None::<()>,
            );
        }
        assert!(
            scan.update
                .reuse_within(observed, 60, |_| Some(()))
                .is_some()
        );
        scan.update
            .complete("rendered".to_owned(), None, &Diagnostics::new("claude"));
        let entry = fs::read(scan.fixture.path("tmp/session.lock")).unwrap();
        let entry: super::super::cache::StatuslineCache = serde_json::from_slice(&entry).unwrap();
        assert_eq!(entry.last_update_time, observed);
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

#[test]
fn the_first_pass_drops_only_history_that_cannot_influence_a_total() {
    for session in ["live", "recorded"] {
        scan(session, |scan| {
            let before = ReportWindow::from_shared(&scan.today)
                .bounds_ms()
                .0
                .unwrap();
            let mut builder = Builder::new(before).unwrap();
            builder.accept_files_before(i64::MAX);
            let context = UsageLoadContext::new(&scan.shared);
            let root = scan.fixture.path("projects");
            let mut batches = vec![];
            for name in ["archive", "live"] {
                let file = scan.fixture.path(format!("projects/p/{name}.jsonl"));
                let (rows, meta) = read_block_file(
                    &file,
                    Some(&root),
                    context.window().timezone(),
                    context.table(),
                    &Diagnostics::new("claude"),
                    BlockView::Session(session),
                );
                let archived = builder.record(&file, Some(&root), &meta.unwrap(), &rows);
                batches.push((file, Batch::new(rows, archived)));
            }
            assert!(matches!(batches[0].1, Batch::Archived(_)));
            assert!(matches!(batches[1].1, Batch::Live(_)));
            let original = fs::read(scan.update.archive_path()).unwrap();
            narrow(
                &builder,
                &mut batches,
                Scope::Session(session),
                scan.now,
                &scan.update.archive_path(),
            );
            if session == "live" {
                assert_eq!(batches.len(), 1);
                assert!(matches!(batches[0].1, Batch::Live(_)));
            } else {
                assert_eq!(batches.len(), 2);
                assert_eq!(fs::read(scan.update.archive_path()).unwrap(), original);
            }
            let entries = dedupe_files(into_files(batches)).0;
            assert_eq!(
                calculate_session_cost(&entries),
                if session == "live" { 2.0 } else { 1.0 }
            );
        });
    }
}

#[test]
fn a_partial_window_does_not_replace_a_complete_index() {
    scan("live", |scan| {
        let old = scan.fixture.path("projects/p/archive.jsonl");
        ccusage_test_support::set_modified(&old, instant("2026-01-01T01:00:00Z"));
        let path = scan.update.archive_path();
        let initial = fs::read(&path).unwrap();
        let before = ReportWindow::from_shared(&scan.today)
            .bounds_ms()
            .0
            .unwrap();
        let diagnostics = Diagnostics::new("claude");
        for include_gap in [true, false] {
            let mut builder = Builder::new(before).unwrap();
            builder.accept_files_before(i64::MAX);
            let capture = Capture {
                builder,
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
