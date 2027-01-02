use crate::{TimestampMs, cli::SharedArgs};
use ccusage_core::MILLIS_PER_DAY;
use ccusage_test_support::{Fixture, fs_fixture, instant, read_fixture_dir, set_modified};
use std::path::{Path, PathBuf};

struct Split {
    kept: Vec<PathBuf>,
    pruned: Vec<PathBuf>,
}

fn split_files_before_since(files: Vec<PathBuf>, shared: &SharedArgs, now: TimestampMs) -> Split {
    let in_input_order = |mut split: Vec<PathBuf>| {
        split.sort_by_key(|file| files.iter().position(|input| input == file));
        split
    };
    let roots = files
        .iter()
        .filter_map(|file| super::fixture_projects_root(file))
        .collect::<Vec<_>>();
    let split_at = |site| {
        let split = super::read_files_since_at(
            site,
            shared.single_thread,
            super::prune_threshold(shared, now),
            &roots,
            |visit| files.iter().cloned().for_each(visit),
            |file| file.clone(),
        );
        assert!(split.kept.iter().all(|(file, read)| file == read));
        Split {
            kept: in_input_order(split.kept.into_iter().map(|(file, _)| file).collect()),
            pruned: in_input_order(super::paths_only(split.pruned)),
        }
    };
    let split = split_at(super::ProbeSite::Walker);
    for site in [super::ProbeSite::Readers, super::ProbeSite::BeforeRead] {
        let parallel = split_at(site);
        assert_eq!(parallel.kept, split.kept);
        assert_eq!(parallel.pruned, split.pruned);
    }
    split
}

fn shared_since(since: Option<&str>) -> SharedArgs {
    SharedArgs {
        since: since.map(|date| date.parse().unwrap()),
        timezone: Some(ccusage_core::cli::ReportTimezone::UTC),
        ..SharedArgs::default()
    }
}

#[test]
fn the_statusline_only_splits_probing_from_parsing_on_parallel_linux_scans() {
    use super::ProbeSite;
    assert!(matches!(ProbeSite::for_statusline(true), ProbeSite::Walker));
    assert_eq!(
        matches!(ProbeSite::for_statusline(false), ProbeSite::BeforeRead),
        cfg!(target_os = "linux"),
    );
}

#[test]
fn runs_stale_probes_from_readers_only_for_parallel_windows_scans() {
    assert!(matches!(
        super::ProbeSite::for_run(true),
        super::ProbeSite::Walker
    ));
    #[cfg(windows)]
    assert!(matches!(
        super::ProbeSite::for_run(false),
        super::ProbeSite::Readers
    ));
    #[cfg(not(windows))]
    assert!(matches!(
        super::ProbeSite::for_run(false),
        super::ProbeSite::Walker
    ));
}

fn file_names(files: &[PathBuf]) -> Vec<String> {
    files
        .iter()
        .map(|file| file.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

fn fixture_files(root: &Path) -> Vec<PathBuf> {
    let old = root.join("projects/p/old.jsonl");
    let margin = root.join("projects/p/margin.jsonl");
    let fresh = root.join("projects/p/fresh.jsonl");
    for (file, written) in [
        (&old, "2026-09-18T12:00:00Z"),
        (&margin, "2026-09-19T12:00:00Z"),
        (&fresh, "2026-09-20T12:00:00Z"),
    ] {
        std::fs::write(file, record_at(written)).unwrap();
        set_modified(file, instant(written));
    }
    vec![fresh, margin, old]
}

#[cfg(unix)]
#[test]
fn project_filters_do_not_reassign_an_ordinary_transcript_to_an_alias() {
    let fixture = fs_fixture!({
        "projects/original/s.jsonl": "{}",
    });
    std::os::unix::fs::symlink(
        fixture.path("projects/original"),
        fixture.path("projects/alias"),
    )
    .unwrap();
    let scan = |project| {
        super::usage_files(
            &[fixture.root().to_path_buf()],
            project,
            &crate::Diagnostics::new("claude"),
        )
    };
    assert_eq!(scan(None), [fixture.path("projects/original/s.jsonl")]);
    assert_eq!(scan(Some("original")), scan(None));
    assert!(scan(Some("alias")).is_empty());
}

#[cfg(unix)]
#[test]
fn an_unreadable_project_directory_is_reported_and_the_rest_still_found() {
    use std::{fs, os::unix::fs::PermissionsExt};

    use ccusage_core::{Diagnostics, SkipKind};

    let fixture = fs_fixture!({
        "projects/blocked/s.jsonl": "{}",
        "projects/healthy/s.jsonl": "{}",
    });
    let blocked = fixture.path("projects/blocked");
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let denied = read_fixture_dir(&blocked).is_err();
    let diagnostics = Diagnostics::new("claude");
    let files = super::usage_files(&[fixture.root().to_path_buf()], None, &diagnostics);
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
    if !denied {
        return;
    }

    assert_eq!(files, [fixture.path("projects/healthy/s.jsonl")]);
    assert_eq!(diagnostics.skipped(SkipKind::Unreadable), 1);
}

#[cfg(unix)]
#[test]
fn the_streaming_walk_reports_an_unreadable_project_directory() {
    use std::{fs, os::unix::fs::PermissionsExt};

    use ccusage_core::{Diagnostics, SkipKind};

    let fixture = fs_fixture!({
        "projects/blocked/s.jsonl": "{}",
        "projects/healthy/s.jsonl": "{}",
    });
    let blocked = fixture.path("projects/blocked");
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let denied = read_fixture_dir(&blocked).is_err();
    let diagnostics = Diagnostics::new("claude");
    let mut files = Vec::new();
    super::visit_usage_files(
        &[fixture.root().to_path_buf()],
        None,
        &mut |path| files.push(path),
        &diagnostics,
    );
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
    if !denied {
        return;
    }

    assert_eq!(files, [fixture.path("projects/healthy/s.jsonl")]);
    assert_eq!(diagnostics.skipped(SkipKind::Unreadable), 1);
}

#[test]
fn lists_a_parent_transcript_before_its_subagent_transcripts() {
    let fixture = fs_fixture!({
        "projects/project1/session-a.jsonl": "",
        "projects/project1/session-a/subagents/agent-a.jsonl": "",
    });

    let files = super::usage_files(
        &[fixture.root().to_path_buf()],
        None,
        &crate::Diagnostics::new("claude"),
    );

    assert_eq!(
        files,
        [
            fixture.path("projects/project1/session-a.jsonl"),
            fixture.path("projects/project1/session-a/subagents/agent-a.jsonl"),
        ]
    );
}

#[cfg(target_os = "linux")]
#[test]
fn reports_select_readers_only_for_matching_windows_drive_roots() {
    use super::{ProbeSite, drvfs::report_site};
    use ccusage_test_support::Environment;
    use std::os::unix::fs::{MetadataExt, symlink};

    let fixture = fs_fixture!({ "drive/session.jsonl": "{}" });
    let projects = fixture.path("projects");
    let target = fixture.path("drive");
    symlink(&target, &projects).unwrap();
    let device = target.metadata().unwrap().dev();
    let (major, minor) = (rustix::fs::major(device), rustix::fs::minor(device));
    let table = |minor| format!("50 3 {major}:{minor} / /custom rw - 9p D: rw,aname=drvfs\n");
    let mountinfo = fixture.write_file("mountinfo", table(minor));
    let roots = [projects, fixture.path("missing")];
    let known = &roots[..1];
    let cutoff = super::prune_threshold(
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );
    let select =
        |serial, threshold, roots: &[PathBuf]| report_site(serial, threshold, roots, &mountinfo);

    Environment::with_var("WSL_DISTRO_NAME", "").run(|| {
        assert!(matches!(select(false, cutoff, known), ProbeSite::Walker));
    });
    Environment::with_var("WSL_DISTRO_NAME", "fixture").run(|| {
        assert!(matches!(select(false, cutoff, known), ProbeSite::Readers));
        assert!(matches!(select(true, cutoff, known), ProbeSite::Walker));
        assert!(matches!(select(false, None, known), ProbeSite::Walker));
        assert!(matches!(select(false, cutoff, &roots), ProbeSite::Walker));

        fixture.write_file("mountinfo", table(minor + 1));
        assert!(matches!(select(false, cutoff, known), ProbeSite::Walker));
    });
}

#[cfg(unix)]
#[test]
fn probing_a_linked_project_keeps_the_same_transcripts_on_readers() {
    let fixture = fs_fixture!({
        "projects/.keep": "",
        "outside/.keep": "",
    });
    std::os::unix::fs::symlink(fixture.path("outside"), fixture.path("projects/p")).unwrap();
    fixture_files(fixture.root());
    let files = super::usage_files(
        &[fixture.root().to_path_buf()],
        None,
        &crate::Diagnostics::new("claude"),
    );
    let split = split_files_before_since(
        files,
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );
    assert_eq!(file_names(&split.kept), ["fresh.jsonl", "margin.jsonl"]);
    assert_eq!(file_names(&split.pruned), ["old.jsonl"]);
}

#[test]
fn prunes_files_last_written_before_the_since_margin() {
    let fixture = fs_fixture!({
        "projects/p/old.jsonl": "{}",
        "projects/p/margin.jsonl": "{}",
        "projects/p/fresh.jsonl": "{}",
    });
    let files = fixture_files(fixture.root());

    let kept = split_files_before_since(
        files,
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    )
    .kept;

    assert_eq!(file_names(&kept), ["fresh.jsonl", "margin.jsonl"]);
}

#[test]
fn picks_the_deepest_projects_root_for_a_nested_config_directory() {
    let roots = [
        PathBuf::from("/tmp/x/projects"),
        PathBuf::from("/tmp/x/projects/cfg/projects"),
    ];

    assert_eq!(
        super::containing_projects_root(
            Path::new("/tmp/x/projects/cfg/projects/myproj/s.jsonl"),
            &roots,
        ),
        Some(Path::new("/tmp/x/projects/cfg/projects"))
    );
}

#[test]
fn keeps_every_file_without_a_since_bound() {
    let fixture = fs_fixture!({
        "projects/p/old.jsonl": "{}",
        "projects/p/margin.jsonl": "{}",
        "projects/p/fresh.jsonl": "{}",
    });
    let files = fixture_files(fixture.root());

    let kept = split_files_before_since(
        files,
        &shared_since(None),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    )
    .kept;

    assert_eq!(kept.len(), 3);
}

#[test]
fn keeps_every_file_when_the_window_opens_in_the_future() {
    let fixture = fs_fixture!({
        "projects/p/old.jsonl": "{}",
        "projects/p/margin.jsonl": "{}",
        "projects/p/fresh.jsonl": "{}",
    });
    let files = fixture_files(fixture.root());
    let now = TimestampMs::from_millis(instant("2026-09-30T00:00:00Z").millis() - MILLIS_PER_DAY);

    let kept = split_files_before_since(files, &shared_since(Some("20260930")), now).kept;

    assert_eq!(kept.len(), 3);
}

#[test]
fn keeps_files_whose_metadata_cannot_be_read() {
    let missing = PathBuf::from("/nonexistent/ccusage/projects/p/missing.jsonl");

    let kept = split_files_before_since(
        vec![missing.clone()],
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    )
    .kept;

    assert_eq!(kept, [missing]);
}

#[test]
fn keeps_or_prunes_a_session_together_with_its_subagents() {
    let fixture = fs_fixture!({
        "projects/p/live.jsonl": record_at("2026-09-01T12:00:00Z"),
        "projects/p/live/subagents/agent-a.jsonl": "{}",
        "projects/p/stale.jsonl": record_at("2026-09-01T12:00:00Z"),
        "projects/p/stale/subagents/agent-b.jsonl": record_at("2026-09-02T12:00:00Z"),
    });
    let root = fixture.root();
    let live_parent = root.join("projects/p/live.jsonl");
    let live_agent = root.join("projects/p/live/subagents/agent-a.jsonl");
    let stale_parent = root.join("projects/p/stale.jsonl");
    let stale_agent = root.join("projects/p/stale/subagents/agent-b.jsonl");
    set_modified(&live_parent, instant("2026-09-01T12:00:00Z"));
    set_modified(&live_agent, instant("2026-09-21T12:00:00Z"));
    set_modified(&stale_parent, instant("2026-09-01T12:00:00Z"));
    set_modified(&stale_agent, instant("2026-09-02T12:00:00Z"));

    let split = split_files_before_since(
        vec![
            live_parent.clone(),
            live_agent.clone(),
            stale_parent.clone(),
            stale_agent.clone(),
        ],
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );

    assert_eq!(split.kept, [live_parent, live_agent]);
    assert_eq!(split.pruned, [stale_parent, stale_agent]);
}

#[test]
fn keeps_legacy_flat_agent_transcripts_and_config_root_copies_with_their_session() {
    let fixture = fs_fixture!({
        "a/projects/p/live.jsonl": "{}",
        "a/projects/p/agent-1234.jsonl": r#"{"sessionId":"live","timestamp":"2026-09-01T12:00:00Z"}"#,
        "a/projects/p/agent-5678.jsonl": r#"{"sessionId":"stale","timestamp":"2026-09-01T12:00:00Z"}"#,
        "b/projects/p/live.jsonl": record_at("2026-09-01T12:00:00Z"),
    });
    let root = fixture.root();
    let live = root.join("a/projects/p/live.jsonl");
    let live_agent = root.join("a/projects/p/agent-1234.jsonl");
    let stale_agent = root.join("a/projects/p/agent-5678.jsonl");
    let other_root_copy = root.join("b/projects/p/live.jsonl");
    set_modified(&live, instant("2026-09-21T12:00:00Z"));
    for stale in [&live_agent, &stale_agent, &other_root_copy] {
        set_modified(stale, instant("2026-09-01T12:00:00Z"));
    }

    let split = split_files_before_since(
        vec![
            live_agent.clone(),
            stale_agent.clone(),
            live.clone(),
            other_root_copy.clone(),
        ],
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );

    assert_eq!(split.kept, [live_agent, live, other_root_copy]);
    assert_eq!(split.pruned, [stale_agent]);
}

#[test]
fn keeps_sessions_linked_by_a_recorded_session_id_in_another_directory() {
    let fixture = fs_fixture!({
        "projects/p/session-y.jsonl": r#"{"sessionId":"session-y","timestamp":"2026-09-01T12:00:00Z"}"#,
        "projects/p/session-x/subagents/workflows/wf_1/agent-a.jsonl": "{\"type\":\"summary\"}\n{\"sessionId\" : \"session-y\"}",
    });
    let root = fixture.root();
    let parent = root.join("projects/p/session-y.jsonl");
    let workflow_agent = root.join("projects/p/session-x/subagents/workflows/wf_1/agent-a.jsonl");
    set_modified(&parent, instant("2026-09-01T12:00:00Z"));
    set_modified(&workflow_agent, instant("2026-09-21T12:00:00Z"));

    let split = split_files_before_since(
        vec![parent.clone(), workflow_agent.clone()],
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );

    assert_eq!(split.kept, [parent, workflow_agent]);
    assert!(split.pruned.is_empty());
}

#[test]
fn reads_a_recorded_session_id_under_an_escaped_key() {
    let fixture = fs_fixture!({
        "projects/p/agent-1.jsonl": r#"{"sessionI\u0064":"parent"}"#,
    });

    assert_eq!(
        super::first_recorded_session_id(&fixture.root().join("projects/p/agent-1.jsonl"))
            .as_deref(),
        Some("parent")
    );
}

#[test]
fn reads_the_recorded_session_id_past_long_leading_lines() {
    let padding = format!(
        r#"{{"type":"summary","text":"{}"}}"#,
        "x".repeat(100 * 1024)
    );
    let fixture = fs_fixture!({
        "projects/p/agent-1.jsonl": format!("{padding}\n{{\"sessionId\":  \"parent\"}}"),
    });

    assert_eq!(
        super::first_recorded_session_id(&fixture.root().join("projects/p/agent-1.jsonl"))
            .as_deref(),
        Some("parent")
    );
}

#[test]
fn keeps_a_stale_transcript_whose_recorded_session_links_it_after_its_live_sibling() {
    let fixture = fs_fixture!({
        "a/projects/p/live.jsonl": "{}",
        "b/projects/p/live.jsonl": r#"{"sessionId":"resumed","timestamp":"2026-09-01T12:00:00Z"}"#,
        "b/projects/p/resumed.jsonl": record_at("2026-09-01T12:00:00Z"),
    });
    let root = fixture.root();
    let live = root.join("a/projects/p/live.jsonl");
    let stale_copy = root.join("b/projects/p/live.jsonl");
    let stale_resumed = root.join("b/projects/p/resumed.jsonl");
    set_modified(&live, instant("2026-09-21T12:00:00Z"));
    set_modified(&stale_copy, instant("2026-09-01T12:00:00Z"));
    set_modified(&stale_resumed, instant("2026-09-01T12:00:00Z"));

    let split = split_files_before_since(
        vec![live.clone(), stale_copy.clone(), stale_resumed.clone()],
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );

    assert_eq!(split.kept, [live, stale_copy, stale_resumed]);
    assert!(split.pruned.is_empty());
}

#[test]
fn revives_a_stale_transcript_longer_than_its_tail_by_the_session_it_records() {
    let old = record_at("2026-09-01T12:00:00Z");
    let fixture = fs_fixture!({
        "projects/p/live.jsonl": record_at("2026-09-21T12:00:00Z"),
        "projects/p/agent-1.jsonl": format!(
            "{{\"sessionId\":\"live\",\"timestamp\":\"2026-09-01T12:00:00Z\"}}\n{}",
            vec![old; 32 * 1024 / 60].join("\n")
        ),
    });
    let live = fixture.path("projects/p/live.jsonl");
    let agent = fixture.path("projects/p/agent-1.jsonl");
    set_modified(&live, instant("2026-09-21T12:00:00Z"));
    set_modified(&agent, instant("2026-09-01T12:00:00Z"));

    let split = split_files_before_since(
        vec![live.clone(), agent.clone()],
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );

    assert_eq!(split.kept, [live, agent]);
}

#[test]
fn splits_a_window_that_keeps_or_prunes_every_file() {
    let fixture = fs_fixture!({
        "projects/p/old.jsonl": "{}",
        "projects/p/margin.jsonl": "{}",
        "projects/p/fresh.jsonl": "{}",
    });
    let files = fixture_files(fixture.root());
    let now = TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis());

    let keep_all = split_files_before_since(files.clone(), &shared_since(Some("20260918")), now);
    let prune_all = split_files_before_since(files.clone(), &shared_since(Some("20260923")), now);

    assert_eq!(keep_all.kept, files);
    assert!(keep_all.pruned.is_empty());
    assert!(prune_all.kept.is_empty());
    assert_eq!(prune_all.pruned, files);
}

fn stale_since_split(files: Vec<PathBuf>) -> Split {
    for file in &files {
        set_modified(file, instant("2026-09-01T12:00:00Z"));
    }
    split_files_before_since(
        files,
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    )
}

fn record_at(timestamp: &str) -> String {
    format!(r#"{{"timestamp":"{timestamp}","message":{{"id":"m","usage":{{"input_tokens":1}}}}}}"#)
}

#[test]
fn keeps_a_stale_transcript_whose_tail_records_fall_inside_the_window() {
    let fixture = fs_fixture!({
        "projects/p/restored.jsonl": format!(
            "{}\n{}\n",
            record_at("2026-09-01T12:00:00Z"),
            record_at("2026-09-21T12:00:00Z")
        ),
    });
    let restored = fixture.path("projects/p/restored.jsonl");

    let split = stale_since_split(vec![restored.clone()]);

    assert_eq!(split.kept, [restored]);
    assert!(split.pruned.is_empty());
}

#[test]
fn keeps_stale_transcripts_with_in_window_tails_beside_live_and_pruned_ones() {
    let fixture = fs_fixture!({
        "projects/p/fresh.jsonl": record_at("2026-09-21T12:00:00Z"),
        "projects/p/restored.jsonl": record_at("2026-09-21T12:00:00Z"),
        "projects/p/old.jsonl": record_at("2026-09-01T12:00:00Z"),
    });
    let fresh = fixture.path("projects/p/fresh.jsonl");
    let restored = fixture.path("projects/p/restored.jsonl");
    let old = fixture.path("projects/p/old.jsonl");

    set_modified(&fresh, instant("2026-09-21T12:00:00Z"));
    set_modified(&restored, instant("2026-09-01T12:00:00Z"));
    set_modified(&old, instant("2026-09-01T12:00:00Z"));

    let split = split_files_before_since(
        vec![fresh.clone(), restored.clone(), old.clone()],
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );

    assert_eq!(split.kept, [fresh, restored]);
    assert_eq!(split.pruned, [old]);
}

#[test]
fn judges_a_stale_transcript_by_the_records_in_its_last_16_kib_only() {
    let padding = record_at("2026-09-01T12:00:00Z");
    let lines = std::iter::once(record_at("2026-09-21T12:00:00Z"))
        .chain(std::iter::repeat_n(padding, 32 * 1024 / 60))
        .collect::<Vec<_>>();
    let fixture = fs_fixture!({
        "projects/p/old.jsonl": lines.join("\n"),
    });
    let old = fixture.path("projects/p/old.jsonl");

    let split = stale_since_split(vec![old.clone()]);

    assert!(split.kept.is_empty());
    assert_eq!(split.pruned, [old]);
}

#[test]
fn reads_the_latest_record_after_a_tail_that_starts_mid_line() {
    let fixture = fs_fixture!({
        "projects/p/restored.jsonl": format!(
            r#"{{"timestamp":"2026-09-01T12:00:00Z","text":"{}"}}{}{}"#,
            "x".repeat(32 * 1024),
            "\n",
            record_at("2026-09-21T12:00:00Z")
        ),
    });
    let restored = fixture.path("projects/p/restored.jsonl");

    let split = stale_since_split(vec![restored.clone()]);

    assert_eq!(split.kept, [restored]);
}

fn records_then_undated(last_record: &str, undated_bytes: usize) -> String {
    let undated = format!(r#"{{"type":"progress","text":"{}"}}"#, "x".repeat(1000));
    std::iter::repeat_n(record_at("2026-09-01T12:00:00Z"), 200 * 1024 / 60)
        .chain([record_at(last_record)])
        .chain(std::iter::repeat_n(undated, undated_bytes / 1024 + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

fn nested_time_line(timestamp: &str) -> String {
    format!(
        r#"{{"type":"file-history-snapshot","snapshot":{{"timestamp":"{timestamp}","text":"{}"}}}}"#,
        "x".repeat(1024)
    )
}

fn trailer_without_timestamps() -> String {
    format!(
        r#"{{"type":"file-history-snapshot","snapshot":{{"timestamp":"2026-09-21T12:00:00Z","text":"{}"}}}}"#,
        "x".repeat(32 * 1024)
    )
}

#[test]
fn judges_a_stale_transcript_by_its_latest_record_before_a_tail_without_timestamps() {
    let long_line = |timestamp: &str| {
        format!(
            r#"{{"timestamp":"{timestamp}","text":"{}"}}"#,
            "x".repeat(32 * 1024)
        )
    };
    let cases = [
        (
            "in-window long line",
            long_line("2026-09-21T12:00:00Z"),
            true,
        ),
        ("old long line", long_line("2026-09-01T12:00:00Z"), false),
        (
            "in-window record, then a trailer",
            format!(
                "{}\n{}\n",
                record_at("2026-09-21T12:00:00Z"),
                trailer_without_timestamps()
            ),
            true,
        ),
        (
            "old record, then a trailer",
            format!(
                "{}\n{}\n",
                record_at("2026-09-01T12:00:00Z"),
                trailer_without_timestamps()
            ),
            false,
        ),
        (
            "in-window record under an escaped key",
            r#"{"\u0074imestamp":"2026-09-21T12:00:00Z"}"#.to_string(),
            true,
        ),
        (
            "in-window record under an escaped key after older records",
            format!(
                "{}\n{}",
                record_at("2026-09-01T12:00:00Z"),
                r#"{"\u0074imestamp":"2026-09-21T12:00:00Z"}"#
            ),
            true,
        ),
        (
            "in-window record beside control-character escapes",
            format!(
                "{}\n{}",
                r#"{"timestamp":"2026-09-01T12:00:00Z","text":"\u001b[0m"}"#,
                record_at("2026-09-21T12:00:00Z")
            ),
            true,
        ),
        (
            "in-window record before 16 KiB of older nested times",
            format!(
                "{}\n{}",
                record_at("2026-09-21T12:00:00Z"),
                vec![nested_time_line("2026-09-01T12:00:00Z"); 20].join("\n")
            ),
            true,
        ),
        (
            "older record before 16 KiB of older nested times",
            format!(
                "{}\n{}",
                record_at("2026-09-01T12:00:00Z"),
                vec![nested_time_line("2026-09-01T12:00:00Z"); 20].join("\n")
            ),
            false,
        ),
        (
            "in-window record whose timestamp carries an escape",
            r#"{"timestamp":"2026-09-21T12:00:00\u005a","message":{"id":"m","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":1}}}"#.to_string(),
            true,
        ),
        (
            "in-window record three reads back",
            records_then_undated("2026-09-21T12:00:00Z", 64 * 1024),
            true,
        ),
        (
            "older record three reads back",
            records_then_undated("2026-09-01T12:00:00Z", 64 * 1024),
            false,
        ),
        (
            "in-window record behind more than the read limit of undated lines",
            records_then_undated("2026-09-21T12:00:00Z", 3 * 1024 * 1024),
            true,
        ),
        (
            "older record behind more than the read limit of undated lines",
            records_then_undated("2026-09-01T12:00:00Z", 3 * 1024 * 1024),
            false,
        ),
        (
            "undated last line longer than the read limit",
            format!(
                "{}\n{{\"text\":\"{}\"}}",
                record_at("2026-09-01T12:00:00Z"),
                "x".repeat(2 * 1024 * 1024)
            ),
            true,
        ),
        (
            "no record timestamps",
            r#"{"type":"summary"}"#.to_string(),
            false,
        ),
    ];
    let fixture = fs_fixture!({ "projects/p/.keep": "" });
    for (index, (name, content, kept)) in cases.into_iter().enumerate() {
        let file = fixture.path(format!("projects/p/{index}.jsonl"));
        std::fs::write(&file, content).unwrap();

        let split = stale_since_split(vec![file.clone()]);

        assert_eq!(split.kept.is_empty(), !kept, "{name}");
    }
}

fn stale_probe() -> super::StaleProbe {
    let threshold = super::prune_threshold(
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    )
    .unwrap();
    super::StaleProbe::new(threshold)
}

#[test]
fn keeps_the_probe_buffer_bounded_on_a_large_undated_file() {
    let fixture = fs_fixture!({
        "projects/p/undated.jsonl": records_then_undated("2026-09-01T12:00:00Z", 8 * 1024 * 1024),
    });
    let undated = fixture.path("projects/p/undated.jsonl");
    set_modified(&undated, instant("2026-09-01T12:00:00Z"));
    let mut probe = stale_probe();

    let (live, _) = probe.file(&undated, &[]);

    assert!(!live);
    let limit = usize::try_from(super::PROBE_READ_LIMIT).unwrap();
    assert!(
        probe.tail.capacity() < 3 * limit,
        "{}",
        probe.tail.capacity()
    );
}

#[test]
fn a_reader_probe_drops_buffers_grown_by_a_large_undated_file() {
    let trailer = format!(r#"{{"type":"progress","text":"{}"}}"#, "x".repeat(1000));
    let with_trailer = |line: String| {
        let mut lines = vec![line; 6000];
        lines.extend(std::iter::repeat_n(trailer.clone(), 520));
        lines.join("\n")
    };
    let fixture = fs_fixture!({
        "projects/p/undated.jsonl": records_then_undated("2026-09-01T12:00:00Z", 8 * 1024 * 1024),
        "projects/p/escaped.jsonl": with_trailer(r#"{"\u0074imestamp":"2026-09-01T12:00:00Z"}"#.to_string()),
        "projects/p/older.jsonl": with_trailer(record_at("2026-09-01T12:00:00Z")),
        "projects/p/small.jsonl": record_at("2026-09-01T12:00:00Z"),
    });
    let undated = fixture.path("projects/p/undated.jsonl");
    let escaped = fixture.path("projects/p/escaped.jsonl");
    let older = fixture.path("projects/p/older.jsonl");
    let small = fixture.path("projects/p/small.jsonl");
    for file in [&undated, &escaped, &older, &small] {
        set_modified(file, instant("2026-09-01T12:00:00Z"));
    }
    let line_bytes =
        |lines: &Vec<(usize, usize)>| lines.capacity() * std::mem::size_of::<(usize, usize)>();
    let mut probe = stale_probe();

    probe.file(&undated, &[]);
    assert!(probe.tail.capacity() > super::RETAINED_PROBE_BYTES);
    probe.release_grown_buffers();
    assert!(probe.tail.capacity() <= super::RETAINED_PROBE_BYTES);

    probe.file(&escaped, &[]);
    assert!(line_bytes(&probe.escaped_lines) > super::RETAINED_PROBE_BYTES);
    probe.release_grown_buffers();
    assert!(line_bytes(&probe.escaped_lines) <= super::RETAINED_PROBE_BYTES);

    probe.file(&older, &[]);
    assert!(line_bytes(&probe.older_lines) > super::RETAINED_PROBE_BYTES);
    probe.release_grown_buffers();
    assert!(line_bytes(&probe.older_lines) <= super::RETAINED_PROBE_BYTES);
    assert!(probe.tail.capacity() <= super::RETAINED_PROBE_BYTES);

    let mut small_probe = stale_probe();
    small_probe.file(&small, &[]);
    let small_capacity = small_probe.tail.capacity();
    small_probe.release_grown_buffers();
    assert_ne!(small_capacity, 0, "a small tail keeps its buffer");
    assert_eq!(small_probe.tail.capacity(), small_capacity);
}

#[test]
fn readers_read_live_session_ids_only_once_a_stale_file_is_found() {
    let fixture = fs_fixture!({
        "projects/p/live.jsonl": r#"{"sessionId":"s","timestamp":"2026-09-21T12:00:00Z"}"#,
        "projects/p/old.jsonl": record_at("2026-09-01T12:00:00Z"),
    });
    let live = fixture.path("projects/p/live.jsonl");
    let old = fixture.path("projects/p/old.jsonl");
    set_modified(&live, instant("2026-09-21T12:00:00Z"));
    set_modified(&old, instant("2026-09-01T12:00:00Z"));
    let threshold = super::prune_threshold(
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    )
    .unwrap();
    let live_session = |files: &[&PathBuf]| {
        let (_, discovered) = super::probe_in_readers(
            true,
            usize::MAX,
            true,
            threshold,
            &[fixture.path("projects")],
            |visit| files.iter().for_each(|file| visit((*file).clone())),
            &|_| (),
        );
        discovered
            .into_iter()
            .find(|(file, _, _)| *file == live)
            .and_then(|(_, _, session)| session)
    };

    assert_eq!(live_session(&[&live, &old]), None);
    assert_eq!(live_session(&[&old, &live]), Some(Some("s".to_string())));
}

#[test]
fn reused_reader_probe_picks_up_a_later_threshold() {
    let fixture = fs_fixture!({
        "projects/p/restored.jsonl": record_at("2026-09-10T12:00:00Z"),
    });
    let file = fixture.path("projects/p/restored.jsonl");
    set_modified(&file, instant("2026-08-25T12:00:00Z"));
    let roots = [fixture.path("projects")];
    let now = TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis());
    let split = |since| {
        super::read_files_since_at(
            super::ProbeSite::Readers,
            true,
            super::prune_threshold(&shared_since(Some(since)), now),
            &roots,
            |visit| visit(file.clone()),
            |file| file.clone(),
        )
    };

    let pruned = split("20260920");
    assert_eq!(
        super::paths_only(pruned.pruned),
        std::slice::from_ref(&file)
    );
    let kept = split("20260902");
    assert_eq!(kept.kept, [(file.clone(), file)]);
}

#[test]
fn revives_a_stale_transcript_whose_recorded_session_follows_a_head_longer_than_the_probe() {
    let fixture = fs_fixture!({
        "projects/p/live.jsonl": record_at("2026-09-21T12:00:00Z"),
        "projects/p/agent-1.jsonl": format!(
            "{{\"type\":\"summary\",\"text\":\"{}\"}}\n{{\"sessionId\":\"live\",\"timestamp\":\"2026-09-01T12:00:00Z\"}}\n{}",
            "x".repeat(100 * 1024),
            record_at("2026-09-01T12:00:00Z")
        ),
    });
    let live = fixture.path("projects/p/live.jsonl");
    let agent = fixture.path("projects/p/agent-1.jsonl");
    set_modified(&live, instant("2026-09-21T12:00:00Z"));
    set_modified(&agent, instant("2026-09-01T12:00:00Z"));
    let mut probe = stale_probe();
    assert_eq!(probe.file(&agent, &[]), (false, None));

    let split = split_files_before_since(
        vec![live.clone(), agent.clone()],
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );

    assert_eq!(split.kept, [live, agent]);
}

#[test]
fn reads_no_stale_session_group_for_a_transcript_whose_tail_has_no_timestamps() {
    let old = record_at("2026-09-01T12:00:00Z");
    let fixture = fs_fixture!({
        "projects/p/live.jsonl": record_at("2026-09-21T12:00:00Z"),
        "projects/p/stale.jsonl": format!("{old}\n{}\n", trailer_without_timestamps()),
        "projects/p/stale/subagents/agent-a.jsonl": old.clone(),
        "projects/p/stale/subagents/agent-b.jsonl": old.clone(),
        "projects/p/stale/subagents/agent-c.jsonl": old,
    });
    let files = [
        "live.jsonl",
        "stale.jsonl",
        "stale/subagents/agent-a.jsonl",
        "stale/subagents/agent-b.jsonl",
        "stale/subagents/agent-c.jsonl",
    ]
    .map(|name| fixture.path(format!("projects/p/{name}")));
    set_modified(&files[0], instant("2026-09-21T12:00:00Z"));
    for stale in &files[1..] {
        set_modified(stale, instant("2026-09-01T12:00:00Z"));
    }
    for site in [super::ProbeSite::Walker, super::ProbeSite::Readers] {
        let parsed = std::sync::Mutex::new(Vec::new());

        super::read_files_since_at(
            site,
            false,
            super::prune_threshold(
                &shared_since(Some("20260920")),
                TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
            ),
            &[fixture.path("projects")],
            |visit| files.iter().cloned().for_each(visit),
            |file| parsed.lock().unwrap().push(file.clone()),
        );

        assert_eq!(parsed.into_inner().unwrap(), [files[0].clone()]);
    }
}

#[test]
fn readers_split_many_mixed_transcripts_like_the_walker() {
    let fixture = Fixture::new();
    let (live, old) = ("2026-09-21T12:00:00Z", "2026-09-01T12:00:00Z");
    let mut files = Vec::new();
    let mut expected_kept = Vec::new();
    for session in 0..80 {
        let (parent_contents, parent_written, keep_session) = match session % 4 {
            0 => (record_at(live), live, true),
            1 => (record_at(live), old, true),
            2 => (record_at(old), old, false),
            _ => ("not json".to_string(), old, false),
        };
        let parent = fixture.write_file(format!("projects/p/s{session}.jsonl"), parent_contents);
        let agent = fixture.write_file(
            format!("projects/p/s{session}/subagents/agent-a.jsonl"),
            record_at(old),
        );
        let missing = fixture.path(format!("projects/p/missing-{session}.jsonl"));
        set_modified(&parent, instant(parent_written));
        set_modified(&agent, instant(old));
        if keep_session {
            expected_kept.extend([parent.clone(), agent.clone()]);
        }
        expected_kept.push(missing.clone());
        files.extend([parent, agent, missing]);
    }

    let split = split_files_before_since(
        files,
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    );

    assert_eq!(split.kept, expected_kept);
}

#[test]
fn keeps_restored_progress_usage_by_its_inner_time() {
    let fixture = fs_fixture!({ "projects/p/.keep": "" });
    let old = record_at("2026-09-01T12:00:00Z");
    let recent = r#"{"timestamp":"2026-09-21T12:00:00Z","message":{"id":"m","usage":{"input_tokens":1,"output_tokens":2}}}"#;
    let wrapped = format!(
        r#"{{"sessionId":"p","timestamp":"2026-09-01T12:00:00Z","data":{{"message":{recent}}}}}"#
    );
    for (name, line) in [
        ("outer-older", wrapped.clone()),
        (
            "escaped",
            wrapped
                .replace("data", r"d\u0061ta")
                .replace("usage", r"us\u0061ge")
                .replace("timestamp", r"\u0074imestamp"),
        ),
        (
            "no-outer-time",
            format!(r#"{{"data":{{"message":{recent}}}}}"#),
        ),
    ] {
        let path = fixture.path(format!("projects/p/{name}.jsonl"));
        std::fs::write(&path, format!("{old}\n{line}\n")).unwrap();
        let split = stale_since_split(vec![path.clone()]);
        assert_eq!(split.kept, [path], "{name}");
    }
    let path = fixture.write_file(
        "projects/p/unrelated.jsonl",
        format!(r#"{{"timestamp":"2026-09-01T12:00:00Z","snapshot":{recent}}}"#),
    );
    assert_eq!(stale_since_split(vec![path.clone()]).pruned, [path]);
}

#[test]
fn a_stale_inner_message_cannot_hide_earlier_usage_by_key_order() {
    let fixture = fs_fixture!({ "projects/p/.keep": "" });
    let path = fixture.path("projects/p/progress.jsonl");
    let usage = record_at("2026-09-21T12:00:00Z");
    let trailer = trailer_without_timestamps();
    let timestamp = r#""timestamp":"2026-09-21T12:00:00Z""#;
    let data = r#""data":{"message":{"timestamp":"2026-09-01T12:00:00Z","message":{"id":"old","usage":{"input_tokens":1,"output_tokens":2}}}}"#;
    for fields in [format!("{timestamp},{data}"), format!("{data},{timestamp}")] {
        std::fs::write(&path, format!("{usage}\n{trailer}\n{{{fields}}}\n")).unwrap();
        let split = stale_since_split(vec![path.clone()]);
        assert_eq!(split.kept, std::slice::from_ref(&path), "{fields}");
    }
}

#[test]
fn keeps_whole_records_at_the_start_of_the_first_and_expanded_reads() {
    let fixture = fs_fixture!({ "projects/p/.keep": "" });
    let old = record_at("2026-09-01T12:00:00Z");
    let recent = record_at("2026-09-21T12:00:00Z");
    let first = super::TAIL_PROBE_BYTES as usize + 1;
    for total in [first, first * 3] {
        for newline in ["\n", "\r\n"] {
            let mut tail = format!("{recent}{newline}{old}{newline}");
            tail.push_str(&" ".repeat(total - tail.len()));
            let file = fixture.path("projects/p/boundary.jsonl");
            std::fs::write(&file, format!("{old}{newline}{tail}")).unwrap();
            let split = stale_since_split(vec![file.clone()]);
            assert_eq!(split.kept, [file], "tail={total}, delimiter={newline:?}");
        }
    }
}

#[test]
fn a_recent_progress_copy_does_not_revive_an_old_fork() {
    let fixture = fs_fixture!({ "projects/p/.keep": "" });
    let path = fixture.path("projects/p/child.jsonl");
    let now = TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis());
    let threshold = super::prune_threshold(&shared_since(Some("20260920")), now).unwrap();
    let wider = super::prune_threshold(&shared_since(Some("20260918")), now).unwrap();
    let inner = r#"{"timestamp":"2026-09-21T12:00:00Z","message":{"id":"m","usage":{"input_tokens":1,"output_tokens":2}}}"#;
    for (session, effective_id) in [(r#""sessionId":"explicit","#, "explicit"), ("", "child")] {
        for parent in ["other", effective_id] {
            let line = format!(
                r#"{{{session}"forkedFrom":{{"sessionId":"{parent}"}},"timestamp":"2026-09-01T12:00:00Z","data":{{"message":{inner}}}}}"#
            );
            std::fs::write(&path, line).unwrap();
            set_modified(&path, instant("2026-09-01T12:00:00Z"));
            for site in [super::ProbeSite::Walker, super::ProbeSite::Readers] {
                let split = super::read_files_since_at(
                    site,
                    true,
                    Some(threshold),
                    &[fixture.path("projects")],
                    |visit| visit(path.clone()),
                    |_| (),
                );
                assert_eq!(!split.kept.is_empty(), parent == effective_id, "{session}");
                if parent != effective_id {
                    assert_eq!(split.pruned.len(), 1);
                    assert!(wider.is_stale(split.pruned[0].1), "{session}");
                }
            }
        }
    }
}

#[test]
fn a_partial_first_record_is_judged_but_earlier_whole_records_are_not() {
    let fixture = fs_fixture!({ "projects/p/.keep": "" });
    let old = record_at("2026-09-01T12:00:00Z");
    let recent = record_at("2026-09-21T12:00:00Z");
    let size = super::TAIL_PROBE_BYTES as usize + 1;
    let path = fixture.path("projects/p/transcript.jsonl");
    for ending in ["\n", "\r\n"] {
        for cut in [0, 1, recent.len() / 2, recent.len() - 1] {
            let mut suffix = format!("{recent}{ending}{old}{ending}");
            suffix.push_str(&" ".repeat(size + cut - suffix.len()));
            std::fs::write(&path, format!("{old}{ending}{suffix}")).unwrap();
            let split = stale_since_split(vec![path.clone()]);
            assert_eq!(
                split.kept,
                std::slice::from_ref(&path),
                "{cut} bytes, {ending:?}"
            );
        }
        let older = format!("{old}{ending}");
        let outside = format!("{recent}{ending}{older}{}", " ".repeat(size - older.len()));
        std::fs::write(&path, outside).unwrap();
        let split = stale_since_split(vec![path.clone()]);
        assert_eq!(split.pruned, std::slice::from_ref(&path));
    }
}

#[test]
fn a_line_above_the_probe_limit_is_unjudged_even_if_its_start_is_in_the_next_read() {
    let fixture = fs_fixture!({ "projects/p/.keep": "" });
    let old = record_at("2026-09-01T12:00:00Z");
    let limit = super::PROBE_READ_LIMIT as usize;
    let path = fixture.path("projects/p/oversized.jsonl");
    for (length, keep) in [(limit, false), (limit + 1, true)] {
        let line = format!("{old}{}", " ".repeat(length - old.len()));
        std::fs::write(&path, format!("{old}\n{line}")).unwrap();
        let split = stale_since_split(vec![path.clone()]);
        assert_eq!(!split.kept.is_empty(), keep, "line has {length} bytes");
    }
}

#[test]
fn keeps_the_record_a_tail_starts_on_exactly() {
    let in_window = format!("{}\n", record_at("2026-09-21T12:00:00Z"));
    let old_line =
        |text: &str| format!(r#"{{"timestamp":"2026-09-01T12:00:00Z","text":"{text}"}}"#) + "\n";
    let padding = 16 * 1024 - in_window.len() - old_line("").len();
    let tail = in_window + &old_line(&"x".repeat(padding));
    assert_eq!(tail.len(), 16 * 1024);
    let fixture = fs_fixture!({
        "projects/p/restored.jsonl": old_line("") + &tail,
    });
    let restored = fixture.path("projects/p/restored.jsonl");

    let split = stale_since_split(vec![restored.clone()]);

    assert_eq!(split.kept, [restored]);
}

#[test]
fn reads_a_file_from_its_first_byte_as_whole_lines() {
    let fixture = fs_fixture!({ "projects/p/.keep": "" });
    let in_window = format!("{}\n", record_at("2026-09-21T12:00:00Z"));
    let old_line =
        |text: &str| format!(r#"{{"timestamp":"2026-09-01T12:00:00Z","text":"{text}"}}"#) + "\n";
    for len in [16 * 1024, 16 * 1024 + 1, 16 * 1024 + 2] {
        let padding = len - in_window.len() - old_line("").len();
        let content = in_window.clone() + &old_line(&"x".repeat(padding));
        assert_eq!(content.len(), len);
        let file = fixture.path(format!("projects/p/{len}.jsonl"));
        std::fs::write(&file, content).unwrap();

        let split = stale_since_split(vec![file.clone()]);

        assert_eq!(split.kept, [file], "{len} bytes");
    }
}

#[test]
fn walk_beside_hands_over_every_path_once_in_walk_order() {
    let batch = super::WALK_BATCH;
    let backlog = super::WALK_BACKLOG;
    for count in [
        0,
        1,
        batch - 1,
        batch,
        batch + 1,
        2 * batch,
        2 * batch + 1,
        backlog + batch + 1,
    ] {
        let walked = (0..count)
            .map(|index| PathBuf::from(format!("{index}.jsonl")))
            .collect::<Vec<_>>();
        for single_thread in [false, true] {
            let consumed = super::walk_beside(
                single_thread,
                |visit| walked.iter().cloned().for_each(visit),
                |files| {
                    let mut consumed = Vec::new();
                    files(&mut |file| consumed.push(file));
                    consumed
                },
            );
            assert_eq!(
                consumed, walked,
                "count {count}, single_thread {single_thread}"
            );
        }
    }
}

#[test]
fn parallel_probes_split_a_large_scan_like_the_serial_walk() {
    let fixture = Fixture::new();
    let mut files = Vec::new();
    for session in 0..514 / 2 {
        let parent = format!("projects/p/s{session}.jsonl");
        let agent = format!("projects/p/s{session}/subagents/agent-{session}.jsonl");
        let parent_written = if session % 2 == 0 {
            "2026-09-21T12:00:00Z"
        } else {
            "2026-09-01T12:00:00Z"
        };
        for (file, written) in [(parent, parent_written), (agent, "2026-09-01T12:00:00Z")] {
            fixture.write_file(&file, record_at("2026-09-01T12:00:00Z"));
            let file = fixture.root().join(file);
            set_modified(&file, instant(written));
            files.push(file);
        }
    }
    assert_eq!(files.len(), 514);
    let roots = [fixture.root().join("projects")];
    let threshold = super::prune_threshold(
        &shared_since(Some("20260920")),
        TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis()),
    )
    .unwrap();
    let split = |site, single_thread| {
        let mut result = super::read_files_since_at(
            site,
            single_thread,
            Some(threshold),
            &roots,
            |visit| files.iter().cloned().for_each(visit),
            |file| file.clone(),
        );
        result.kept.sort();
        result.pruned.sort();
        result
    };
    let serial = split(super::ProbeSite::Walker, true);
    assert_eq!(serial.kept.len(), files.len() / 2 + 1);
    assert!(serial.kept.iter().all(|(file, read)| file == read));
    for site in [super::ProbeSite::Readers, super::ProbeSite::BeforeRead] {
        let parallel = split(site, false);
        assert_eq!(parallel.kept, serial.kept);
        assert_eq!(parallel.pruned, serial.pruned);
    }
}

#[test]
fn widening_only_skips_probes_while_the_mtime_and_all_possible_records_are_stale() {
    let fixture = fs_fixture!({
        "projects/p/archived.jsonl": record_at("2026-09-01T12:00:00Z"),
        "projects/p/restored.jsonl": format!("{}\n{}\n",
            record_at("2026-09-16T00:00:00Z"),
            record_at("2026-09-01T12:00:00Z")
        ),
        "projects/p/escaped.jsonl": r#"{"\u0074imestamp":"2026-09-16T00:00:00Z"}"#,
        "projects/p/progress.jsonl": r#"{"timestamp":"2026-09-01T12:00:00Z","data":{"message":{"\u0074imestamp":"2026-09-16T00:00:00Z","message":{"id":"m","usage":{"input_tokens":1,"output_tokens":2}}}}}"#,
        "projects/p/nested.jsonl": r#"{"timestamp":"2026-09-01T12:00:00Z","entry":{"timestamp":"2026-09-16T00:00:00Z"}}"#,
    });
    let now = TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis());
    let since = |day| super::prune_threshold(&shared_since(Some(day)), now).unwrap();
    let wider = since("20260917");
    for (name, mtime, revive) in [
        ("archived", "2026-09-16T00:00:00Z", true),
        ("restored", "2026-09-01T12:00:00Z", true),
        ("escaped", "2026-09-01T12:00:00Z", true),
        ("progress", "2026-09-01T12:00:00Z", true),
        ("nested", "2026-09-01T12:00:00Z", false),
    ] {
        let path = fixture.path(format!("projects/p/{name}.jsonl"));
        set_modified(&path, instant(mtime));
        for site in [super::ProbeSite::Walker, super::ProbeSite::Readers] {
            let split = super::read_files_since_at(
                site,
                true,
                Some(since("20260920")),
                &[],
                |visit| visit(path.clone()),
                |_| (),
            );
            assert_eq!(split.pruned.len(), 1);
            assert!(since("20260918").is_stale(split.pruned[0].1));
            assert!(!wider.is_stale(split.pruned[0].1));
            let mut pending = split.pruned;
            set_modified(&path, instant("2026-09-24T00:00:00Z"));
            let skipped = super::widen(&mut pending, &[], true, Some(since("20260918")), |_| ());
            assert!(skipped.is_empty(), "{name}");
            assert_eq!(pending.len(), 1, "{name}");
            set_modified(&path, instant(mtime));
            let next = super::widen(&mut pending, &[], true, Some(wider), |_| ());
            assert_eq!(!next.is_empty(), revive, "{name}");
        }
    }
}

#[test]
fn widening_reconsiders_only_whole_sessions_within_reach() {
    let fixture = fs_fixture!({
        "projects/p/live.jsonl": record_at("2026-09-21T12:00:00Z"),
        "projects/p/parent.jsonl": record_at("2026-09-01T12:00:00Z"),
        "projects/p/parent/subagents/agent-x.jsonl": record_at("2026-09-16T12:00:00Z"),
        "projects/p/archive.jsonl": record_at("2026-09-02T12:00:00Z"),
    });
    let paths = ["live", "parent", "parent/subagents/agent-x", "archive"]
        .map(|name| fixture.path(format!("projects/p/{name}.jsonl")));
    for path in &paths {
        set_modified(path, instant("2026-09-01T12:00:00Z"));
    }
    let roots = [fixture.path("projects")];
    let now = TimestampMs::from_millis(instant("2026-09-24T00:00:00Z").millis());
    let since = |day| super::prune_threshold(&shared_since(Some(day)), now);
    for site in [super::ProbeSite::Walker, super::ProbeSite::Readers] {
        for (files, live) in [(&paths[..], 1), (&paths[1..], 0)] {
            let split = super::read_files_since_at(
                site,
                true,
                since("20260920"),
                &roots,
                |visit| files.iter().cloned().for_each(visit),
                |_| (),
            );
            assert_eq!(split.kept.len(), live);
            let mut pending = split.pruned;
            assert_eq!(pending.len(), 3);
            assert!(super::widen(&mut pending, &roots, true, since("20260918"), |_| ()).is_empty());
            let mut revived: Vec<_> =
                super::widen(&mut pending, &roots, true, since("20260917"), |_| ())
                    .into_iter()
                    .map(|(path, _)| path)
                    .collect();
            let mut expected = paths[1..3].to_vec();
            expected.sort();
            revived.sort();
            assert_eq!(revived, expected);
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].0, paths[3]);
            assert_eq!(
                super::widen(&mut pending, &roots, true, None, |_| ()).len(),
                1
            );
            assert!(pending.is_empty());
        }
    }
}
