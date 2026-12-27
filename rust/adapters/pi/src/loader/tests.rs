use super::*;
use crate::cli::{CostMode, SharedArgs};
use ccusage_adapter_common::source::SourceOptions;
use ccusage_core::{Diagnostics, PricingMap, SkipKind};
use ccusage_test_support::Fixture;
use serde_json::json;
use std::path::Path;

#[test]
fn only_cycle_members_lose_their_inferred_parent() {
    let mut links = HashMap::new();
    for (child, parent_index) in [(0, 1), (1, 2), (2, 1), (3, 3), (4, 5), (7, 8)] {
        links.insert(
            child,
            ParentReplay {
                parent_index,
                fork_timestamp: crate::TimestampMs::UNIX_EPOCH,
            },
        );
    }
    let invalid = HashSet::from([5, 6]);
    let states = resolve_lineages(&links, &invalid);
    assert_eq!(states[&0], Lineage::Invalid);
    assert_eq!(states[&1], Lineage::Cycle);
    assert_eq!(states[&2], Lineage::Cycle);
    assert_eq!(states[&3], Lineage::Cycle);
    assert_eq!(states[&4], Lineage::Invalid);
    assert_eq!(states[&5], Lineage::Invalid);
    assert_eq!(states[&6], Lineage::Invalid);
    assert_eq!(states[&7], Lineage::Valid);
    assert_eq!(states[&8], Lineage::Valid);

    links.remove(&1);
    let refreshed = resolve_lineages(&links, &invalid);
    assert_eq!(refreshed[&0], Lineage::Valid);
    assert_eq!(refreshed[&2], Lineage::Valid);
    assert_eq!(refreshed[&3], Lineage::Cycle);
}

fn load_default(
    shared: &SharedArgs,
    path: PathBuf,
    pricing: Option<&PricingMap>,
) -> Vec<LoadedEntry> {
    load_default_with_diagnostics(shared, path, pricing).0
}

fn load_default_with_diagnostics(
    shared: &SharedArgs,
    path: PathBuf,
    pricing: Option<&PricingMap>,
) -> (Vec<LoadedEntry>, Diagnostics) {
    ccusage_test_support::install_pricing_snapshots();
    ccusage_adapter_common::testing::load_entries(
        &crate::SOURCE,
        shared,
        SourceOptions {
            pi_path: path.to_str(),
            ..SourceOptions::default()
        },
        pricing,
    )
    .unwrap()
}

fn load_store(shared: &SharedArgs, paths: Vec<PathBuf>) -> Vec<LoadedEntry> {
    ccusage_test_support::install_pricing_snapshots();
    ccusage_adapter_common::testing::load_entries(
        &crate::Store::named("omp", paths),
        shared,
        SourceOptions::default(),
        None,
    )
    .unwrap()
    .0
}

#[test]
fn default_store_uses_its_root_for_project_names() {
    let fixture = ccusage_test_support::fs_fixture!({});
    fixture.write_file(
        "sessions/outer/pi-data/project-a/agent_session-a.jsonl",
        usage_line("2026-01-02T00:00:00.000Z", 10, 1, 0, 0),
    );
    let entries = load_default(
        &SharedArgs::default(),
        fixture.path("sessions/outer/pi-data"),
        None,
    );
    assert_eq!(entries.len(), 1);
    assert_eq!(&*entries[0].project, "project-a");
}

#[test]
fn keeps_distinct_textual_timestamps_in_the_same_millisecond() {
    let fixture = Fixture::new();
    let utc = usage_line("2026-01-02T00:00:00.000Z", 10, 1, 0, 0);
    let offset = usage_line("2026-01-02T01:00:00.000+01:00", 10, 1, 0, 0);
    fixture.write_file(
        "sessions/project/agent_session.jsonl",
        [utc.as_str(), &offset, &utc].join("\n"),
    );
    let entries = load_default(&SharedArgs::default(), fixture.path("sessions"), None);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].timestamp, entries[1].timestamp);
}

#[test]
fn tied_timestamps_are_ordered_by_usage_identity() {
    let fixture = ccusage_test_support::fs_fixture!({});
    let timestamp = "2026-01-02T00:00:00.000Z";
    fixture.write_file(
        "data/project/agent_session.jsonl",
        [
            usage_line(timestamp, 20, 1, 0, 0),
            usage_line(timestamp, 10, 1, 0, 0),
        ]
        .join("\n"),
    );
    let entries = load_default(&SharedArgs::default(), fixture.path("data"), None);
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>(),
        [10, 20],
    );
}

fn session_line(id: &str, timestamp: &str, parent: Option<&Path>) -> String {
    let mut line = json!({
        "type": "session",
        "id": id,
        "timestamp": timestamp,
    });
    if let Some(parent) = parent {
        line["parentSession"] = json!(parent.to_string_lossy().to_string());
    }
    line.to_string()
}

fn usage_line_with_model_and_total(
    timestamp: &str,
    model: &str,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    total_tokens: u64,
) -> String {
    json!({
        "type": "message",
        "timestamp": timestamp,
        "message": {
            "role": "assistant",
            "model": model,
            "usage": {
                "input": input,
                "output": output,
                "cacheRead": cache_read,
                "cacheWrite": cache_write,
                "totalTokens": total_tokens,
            },
        },
    })
    .to_string()
}

fn usage_line(
    timestamp: &str,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
) -> String {
    usage_line_with_model_and_total(
        timestamp,
        "gpt-5",
        input,
        output,
        cache_read,
        cache_write,
        input + output + cache_read + cache_write,
    )
}

fn linked_usage_line(id: &str, parent_id: Option<&str>, timestamp: &str, input: u64) -> String {
    linked_usage_line_with_cost(id, parent_id, timestamp, input, None)
}

fn linked_usage_line_with_cost(
    id: &str,
    parent_id: Option<&str>,
    timestamp: &str,
    input: u64,
    display_cost: Option<f64>,
) -> String {
    let mut line = json!({
        "type": "message",
        "id": id,
        "timestamp": timestamp,
        "message": {
            "role": "assistant",
            "model": "gpt-5",
            "usage": {
                "input": input,
                "output": 10,
                "cacheRead": 20,
                "cacheWrite": 3,
                "totalTokens": input + 33,
            },
        },
    });
    line["parentId"] = parent_id.map_or(serde_json::Value::Null, |parent_id| json!(parent_id));
    if let Some(display_cost) = display_cost {
        line["message"]["usage"]["cost"] = json!({"total": display_cost});
    }
    line.to_string()
}

fn usage_line_with_display_cost(timestamp: &str, display_cost: f64) -> String {
    json!({
        "type": "message",
        "timestamp": timestamp,
        "message": {
            "role": "assistant",
            "model": "gpt-5",
            "usage": {
                "input": 10,
                "output": 20,
                "cacheRead": 30,
                "cacheWrite": 40,
                "totalTokens": 100,
                "cost": {"total": display_cost},
            },
        },
    })
    .to_string()
}

#[test]
fn skips_replayed_parent_prefix_but_keeps_child_usage() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
            usage_line("2026-01-03T00:00:00.000Z", 200, 20, 30, 4),
            usage_line("2026-01-04T00:00:00.000Z", 50, 5, 6, 1),
        ]
        .join("\n"),
    );
    let _child_a = fixture.write_file(
        "sessions/project-a/child-a.jsonl",
        [
            session_line("child-a", "2026-01-03T00:00:00.000Z", Some(&parent)),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
            usage_line("2026-01-03T00:00:00.000Z", 200, 20, 30, 4),
            usage_line("2026-01-04T00:00:00.000Z", 50, 5, 6, 1),
        ]
        .join("\n"),
    );
    let _child_b = fixture.write_file(
        "sessions/project-a/child-b.jsonl",
        [
            session_line("child-b", "2026-01-03T00:00:00.000Z", Some(&parent)),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
            usage_line("2026-01-03T00:00:00.000Z", 200, 20, 30, 999),
            usage_line("2026-01-03T01:00:00.000Z", 70, 7, 8, 2),
        ]
        .join("\n"),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 6, "single_thread={single_thread}");
        let child_a_entries = entries
            .iter()
            .filter(|entry| entry.session_id.as_ref() == "child-a")
            .collect::<Vec<_>>();
        assert_eq!(child_a_entries.len(), 1, "single_thread={single_thread}");
        assert_eq!(
            child_a_entries[0].usage.input_tokens, 50,
            "single_thread={single_thread}"
        );
        let child_b_entries = entries
            .iter()
            .filter(|entry| entry.session_id.as_ref() == "child-b")
            .collect::<Vec<_>>();
        assert_eq!(child_b_entries.len(), 2, "single_thread={single_thread}");
        assert_eq!(
            child_b_entries[0].usage.cache_creation_input_tokens, 999,
            "single_thread={single_thread}"
        );
    }
}

fn omp_title_line() -> String {
    json!({
        "type": "title",
        "v": 1,
        "title": "repro",
        "updatedAt": "2026-01-01T10:00:00.000Z",
        "pad": "        ",
    })
    .to_string()
}

fn omp_session_line(id: &str, timestamp: &str, parent_id: Option<&str>) -> String {
    omp_session_value(id, timestamp, parent_id).to_string()
}

fn omp_session_value(id: &str, timestamp: &str, parent_id: Option<&str>) -> serde_json::Value {
    let mut line = json!({
        "type": "session",
        "version": 3,
        "id": id,
        "timestamp": timestamp,
        "cwd": "/work",
    });
    if let Some(parent_id) = parent_id {
        line["parentSession"] = json!(parent_id);
    }
    line
}

fn omp_user_line(id: &str, parent_id: Option<&str>, timestamp: &str) -> String {
    let mut line = json!({
        "type": "message",
        "id": id,
        "timestamp": timestamp,
        "message": {"role": "user", "content": "hello"},
    });
    line["parentId"] = parent_id.map_or(serde_json::Value::Null, |parent_id| json!(parent_id));
    line.to_string()
}

#[test]
fn skips_omp_fork_copies_when_a_title_line_precedes_the_header_and_the_parent_is_a_session_id() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
        [
            omp_title_line(),
            omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/--other--/2026-01-01T11-00-00-000Z_fork.jsonl",
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
            omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
            linked_usage_line("b1", Some("u2"), "2026-01-01T11:00:05.000Z", 200),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/--other--/2026-01-01T12-00-00-000Z_chain.jsonl",
        [
            omp_title_line(),
            omp_session_line("chain", "2026-01-01T12:00:00.000Z", Some("fork")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
            omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
            linked_usage_line("b1", Some("u2"), "2026-01-01T11:00:05.000Z", 200),
            omp_user_line("u3", Some("b1"), "2026-01-01T12:00:01.000Z"),
            linked_usage_line("c1", Some("u3"), "2026-01-01T12:00:05.000Z", 300),
        ]
        .join("\n"),
    );

    fixture.write_file(
        "store/--other--/2026-01-01T13-00-00-000Z_header-first.jsonl",
        [
            omp_session_line("header-first", "2026-01-01T13:00:00.000Z", Some("parent")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
            omp_user_line("u4", Some("a1"), "2026-01-01T13:00:01.000Z"),
            linked_usage_line("d1", Some("u4"), "2026-01-01T13:00:05.000Z", 400),
        ]
        .join("\n"),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let stores = [
            ("pi", load_default(&shared, store.clone(), None)),
            ("omp", load_store(&shared, vec![store.clone()])),
        ];
        for (store_name, entries) in stores {
            assert_eq!(
                entries
                    .iter()
                    .map(|entry| (entry.session_id.as_ref(), entry.usage.input_tokens))
                    .collect::<Vec<_>>(),
                [
                    ("parent", 1000),
                    ("fork", 200),
                    ("chain", 300),
                    ("header-first", 400),
                ],
                "store={store_name} single_thread={single_thread}"
            );
        }
    }
}

#[test]
fn fails_open_when_two_sessions_share_the_parent_session_id() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    fixture.write_file(
        "store/--work--/2026-01-01T09-00-00-000Z_first.jsonl",
        [
            omp_title_line(),
            omp_session_line("shared", "2026-01-01T09:00:00.000Z", None),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_second.jsonl",
        [
            omp_title_line(),
            omp_session_line("shared", "2026-01-01T10:00:00.000Z", None),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/--other--/2026-01-01T11-00-00-000Z_fork.jsonl",
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("shared")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
            omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
            linked_usage_line("b1", Some("u2"), "2026-01-01T11:00:05.000Z", 200),
        ]
        .join("\n"),
    );

    let shared = SharedArgs {
        mode: CostMode::Display,
        ..SharedArgs::default()
    };
    let entries = load_store(&shared, vec![store]);

    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.session_id.as_ref() == "fork")
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>(),
        [1000, 200]
    );
}

#[test]
fn resolves_a_parent_session_id_when_overlapping_roots_discover_the_parent_twice() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
        [
            omp_title_line(),
            omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/--other--/2026-01-01T11-00-00-000Z_fork.jsonl",
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
            omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
            linked_usage_line("b1", Some("u2"), "2026-01-01T11:00:05.000Z", 200),
        ]
        .join("\n"),
    );

    let entries = load_store(
        &SharedArgs::default(),
        vec![store.clone(), store.join("--work--")],
    );

    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.session_id.as_ref() == "fork")
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>(),
        [200]
    );
}

fn tan_fork_boundary_line(id: &str, parent_id: &str, timestamp: &str) -> String {
    json!({
        "type": "custom",
        "customType": "tan-fork-boundary",
        "id": id,
        "parentId": parent_id,
        "timestamp": timestamp,
    })
    .to_string()
}

fn tan_clone_lines(id: &str, inherited_through: Option<&str>, own_turn: (&str, u64)) -> String {
    let (timestamp, input) = own_turn;
    let mut header = omp_session_value(id, "2026-01-01T11:00:00.000Z", Some("parent"));
    if let Some(inherited_through) = inherited_through {
        header["inheritedThroughEntryId"] = json!(inherited_through);
    }
    [
        omp_title_line(),
        header.to_string(),
        omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
        linked_usage_line_with_cost(
            "a1",
            Some("u1"),
            "2026-01-01T10:00:05.000Z",
            1000,
            Some(0.0),
        ),
        tan_fork_boundary_line("t1", "a1", "2026-01-01T11:00:00.000Z"),
        omp_user_line("u2", Some("t1"), timestamp),
        linked_usage_line_with_cost("b1", Some("u2"), timestamp, input, Some(0.25)),
    ]
    .join("\n")
}

fn write_paid_omp_parent(fixture: &Fixture) {
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
        [
            omp_title_line(),
            omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line_with_cost(
                "a1",
                Some("u1"),
                "2026-01-01T10:00:05.000Z",
                1000,
                Some(0.5),
            ),
        ]
        .join("\n"),
    );
}

fn sessions_and_inputs(entries: &[LoadedEntry]) -> Vec<(&str, u64)> {
    let mut sessions = entries
        .iter()
        .map(|entry| (entry.session_id.as_ref(), entry.usage.input_tokens))
        .collect::<Vec<_>>();
    sessions.sort_unstable();
    sessions
}

#[test]
fn skips_zero_cost_tan_clone_copies_of_paid_parent_calls() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    write_paid_omp_parent(&fixture);
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent/marked.jsonl",
        tan_clone_lines("marked", Some("a1"), ("2026-01-01T11:00:05.000Z", 200)),
    );
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent/legacy.jsonl",
        tan_clone_lines("legacy", None, ("2026-01-01T12:00:05.000Z", 300)),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        for single_thread in [true, false] {
            let shared = SharedArgs {
                mode,
                single_thread,
                ..SharedArgs::default()
            };
            let stores = [
                ("pi", load_default(&shared, store.clone(), None)),
                ("omp", load_store(&shared, vec![store.clone()])),
            ];
            for (store_name, entries) in stores {
                assert_eq!(
                    sessions_and_inputs(&entries),
                    [("legacy", 300), ("marked", 200), ("parent", 1000)],
                    "store={store_name} mode={mode:?} single_thread={single_thread}"
                );
            }
        }
    }
}

const ARTIFACT_PARENT: &str = "store/--work--/2026-01-01T10-00-00-000Z_parent";

fn subagent_lines(id: &str, parent_session: &str) -> String {
    let mut header = omp_session_value(id, "2026-01-01T10:01:00.000Z", None);
    header["parentSession"] = json!(parent_session);
    [
        omp_title_line(),
        header.to_string(),
        omp_user_line("s1", None, "2026-01-01T10:01:01.000Z"),
        linked_usage_line("s2", Some("s1"), "2026-01-01T10:01:05.000Z", 777),
    ]
    .join("\n")
}

fn write_omp_parent_with_artifacts(fixture: &Fixture) {
    write_paid_omp_parent(fixture);
    let parent_path = fixture.path(format!("{ARTIFACT_PARENT}.jsonl"));
    fixture.write_file(
        format!("{ARTIFACT_PARENT}/0-Task.jsonl"),
        subagent_lines("subagent", &parent_path.to_string_lossy()),
    );
    fixture.write_file(
        format!("{ARTIFACT_PARENT}/tan.jsonl"),
        tan_clone_lines("tan", Some("a1"), ("2026-01-01T11:00:05.000Z", 200)),
    );
}

fn write_omp_fork_with_copied_artifacts(fixture: &Fixture, fork_file: &str) {
    fixture.write_file(
        format!("{fork_file}.jsonl"),
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T12:00:00.000Z", Some("parent")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line_with_cost(
                "a1",
                Some("u1"),
                "2026-01-01T10:00:05.000Z",
                1000,
                Some(0.5),
            ),
        ]
        .join("\n"),
    );
    for name in ["0-Task.jsonl", "tan.jsonl"] {
        let copied =
            std::fs::read_to_string(fixture.path(format!("{ARTIFACT_PARENT}/{name}"))).unwrap();
        fixture.write_file(format!("{fork_file}/{name}"), copied);
    }
}

fn projects_sessions_and_inputs(entries: &[LoadedEntry]) -> Vec<(&str, &str, u64)> {
    let mut rows = entries
        .iter()
        .map(|entry| {
            (
                entry.project.as_ref(),
                entry.session_id.as_ref(),
                entry.usage.input_tokens,
            )
        })
        .collect::<Vec<_>>();
    rows.sort_unstable();
    rows
}

#[test]
fn counts_artifact_transcripts_copied_by_an_omp_fork_into_another_project_once() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    write_omp_parent_with_artifacts(&fixture);
    write_omp_fork_with_copied_artifacts(
        &fixture,
        "store/--elsewhere--/2026-01-01T12-00-00-000Z_fork",
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        for single_thread in [true, false] {
            let shared = SharedArgs {
                mode,
                single_thread,
                ..SharedArgs::default()
            };
            let stores = [
                ("pi", load_default(&shared, store.clone(), None)),
                ("omp", load_store(&shared, vec![store.clone()])),
            ];
            for (store_name, entries) in stores {
                assert_eq!(
                    projects_sessions_and_inputs(&entries),
                    [
                        ("--work--", "0-Task", 777),
                        ("--work--", "parent", 1000),
                        ("--work--", "tan", 200),
                    ],
                    "store={store_name} mode={mode:?} single_thread={single_thread}"
                );
            }
        }
    }
}

#[test]
fn counts_artifact_transcripts_copied_by_an_omp_fork_in_the_same_project_once() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    write_omp_parent_with_artifacts(&fixture);
    write_omp_fork_with_copied_artifacts(&fixture, "store/--work--/2026-01-01T12-00-00-000Z_fork");

    let entries = load_store(&SharedArgs::default(), vec![store]);

    assert_eq!(
        projects_sessions_and_inputs(&entries),
        [
            ("--work--", "0-Task", 777),
            ("--work--", "parent", 1000),
            ("--work--", "tan", 200),
        ]
    );
}

#[test]
fn keeps_distinct_subagent_sessions_that_share_a_file_name_and_usage() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    write_omp_parent_with_artifacts(&fixture);
    let other_parent = "store/--elsewhere--/2026-01-01T12-00-00-000Z_other";
    fixture.write_file(
        format!("{other_parent}.jsonl"),
        [
            omp_title_line(),
            omp_session_line("other", "2026-01-01T12:00:00.000Z", None),
        ]
        .join("\n"),
    );
    let other_parent_path = fixture.path(format!("{other_parent}.jsonl"));
    fixture.write_file(
        format!("{other_parent}/0-Task.jsonl"),
        subagent_lines("other-subagent", &other_parent_path.to_string_lossy()),
    );

    let entries = load_store(&SharedArgs::default(), vec![store]);

    assert_eq!(
        projects_sessions_and_inputs(&entries),
        [
            ("--elsewhere--", "0-Task", 777),
            ("--work--", "0-Task", 777),
            ("--work--", "parent", 1000),
            ("--work--", "tan", 200),
        ]
    );
}

const ARTIFACT_FORK: &str = "store/--elsewhere--/2026-01-01T12-00-00-000Z_fork";

fn write_owner(fixture: &Fixture, file: &str, id: &str, hour: u8, parent: Option<&str>) {
    let parent = parent.map(|name| fixture.path(format!("store/{name}.jsonl")));
    fixture.write_file(
        format!("store/{file}.jsonl"),
        session_line(
            id,
            &format!("2026-01-01T{hour:02}:00:00Z"),
            parent.as_deref(),
        ),
    );
}

fn write_task(fixture: &Fixture, owner: &str, inputs: &[u64]) {
    let mut lines = vec![session_line("task", "2026-01-01T08:00:00Z", None)];
    for (index, &input) in inputs.iter().enumerate() {
        let parent = index.checked_sub(1).map(|id| id.to_string());
        lines.push(linked_usage_line(
            &index.to_string(),
            parent.as_deref(),
            "2026-01-01T08:00:01Z",
            input,
        ));
    }
    fixture.write_file(format!("store/{owner}/task.jsonl"), lines.join("\n"));
}

fn assert_tasks(fixture: &Fixture, expected: &[(&str, &str, u64)]) {
    for single_thread in [true, false] {
        let shared = SharedArgs {
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_store(&shared, vec![fixture.path("store")]);
        assert_eq!(projects_sessions_and_inputs(&entries), expected);
    }
}

#[cfg(unix)]
#[test]
fn linked_owners_and_artifacts_keep_the_fork_directory_relationship() {
    for relative in [
        "work/p.jsonl",
        "other/f.jsonl",
        "work/p",
        "other/f",
        "work/p/task.jsonl",
        "other/f/task.jsonl",
    ] {
        for physical in ["elsewhere", "store/aaa"] {
            let fixture = Fixture::new();
            write_owner(&fixture, "work/p", "p", 6, None);
            write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
            write_task(&fixture, "work/p", &[100]);
            write_task(&fixture, "other/f", &[100, 200]);
            let original = fixture.path(format!("store/{relative}"));
            let target = fixture
                .create_dir_all(physical)
                .join(original.file_name().unwrap());
            std::fs::rename(&original, &target).unwrap();
            std::os::unix::fs::symlink(&target, &original).unwrap();
            for single_thread in [true, false] {
                let shared = SharedArgs {
                    single_thread,
                    ..SharedArgs::default()
                };
                let mut rows = load_store(&shared, vec![fixture.path("store")])
                    .into_iter()
                    .map(|row| row.usage.input_tokens)
                    .collect::<Vec<_>>();
                rows.sort_unstable();
                assert_eq!(rows, [100, 200], "{relative}, {physical}, {single_thread}");
            }
        }
    }
}

#[test]
fn retained_hard_link_names_do_not_hide_an_artifact_owner() {
    for relative in [
        "work/p.jsonl",
        "other/f.jsonl",
        "work/p/task.jsonl",
        "other/f/task.jsonl",
    ] {
        let fixture = Fixture::new();
        write_owner(&fixture, "work/p", "p", 6, None);
        write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
        write_task(&fixture, "work/p", &[100]);
        write_task(&fixture, "other/f", &[100, 200]);
        let primary = fixture.path(format!("store/{relative}"));
        let link = fixture.create_dir_all("store/aaa").join("retained.jsonl");
        std::fs::hard_link(&primary, link).unwrap();
        let entries = load_store(&SharedArgs::default(), vec![fixture.path("store")]);
        let mut rows = entries
            .iter()
            .map(|row| row.usage.input_tokens)
            .collect::<Vec<_>>();
        rows.sort_unstable();
        assert_eq!(rows, [100, 200], "{relative}");
    }
}

#[cfg(unix)]
#[test]
fn a_shorter_route_to_a_pair_can_allow_a_back_edge_on_one_side() {
    use std::os::unix::fs::symlink;

    for (via, direct) in [("z", "a"), ("a", "z")] {
        for (cyclic, ordinary) in [("work/p", "other/f"), ("other/f", "work/p")] {
            let fixture = Fixture::new();
            write_owner(&fixture, "work/p", "p", 6, None);
            write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
            write_task(&fixture, &format!("{cyclic}/{via}"), &[100]);
            write_task(&fixture, &format!("{ordinary}/{direct}/back"), &[100]);
            for owner in [cyclic, ordinary] {
                let first = fixture.create_dir_all(format!("store/{owner}/{via}"));
                let second = fixture.create_dir_all(format!("store/{owner}/{direct}"));
                symlink(&second, first.join("k")).unwrap();
                if owner == cyclic {
                    symlink(&first, second.join("back")).unwrap();
                }
            }
            let entries = load_store(&SharedArgs::default(), vec![fixture.path("store")]);
            let total = entries
                .iter()
                .map(|entry| entry.usage.input_tokens)
                .sum::<u64>();
            assert_eq!(total, 100, "{cyclic} via {via}");
        }
    }
}

#[test]
fn converging_links_share_work_while_the_same_ancestor_blocks_a_cycle() {
    let mut visits = 0;
    let levels = 12;
    store::walk_routes(
        std::iter::once((0, 0)),
        PartialEq::eq,
        |&(depth, branch), next| {
            visits += 1;
            if depth == levels {
                next.insert((0, 0));
            } else if branch == 0 {
                next.extend([(depth, 1), (depth, 2)]);
            } else {
                next.insert((depth + 1, 0));
            }
        },
    );
    assert_eq!(visits, 3 * levels + 1);
}

#[test]
fn converging_links_do_not_revisit_each_combination_of_return_paths() {
    let levels = 16;
    for offset in [0, 3 * levels + 1] {
        let comparisons = std::cell::Cell::new(0);
        let mut visited = std::collections::BTreeSet::new();
        store::walk_routes(
            std::iter::once((0, 0)),
            |(a, b), (x, y)| {
                comparisons.set(comparisons.get() + 1);
                a == x || b == y
            },
            |&(copy, original), next| {
                assert!(visited.insert((copy, original)));
                if copy != original {
                    return;
                }
                if copy == 3 * levels {
                    for level in 0..levels {
                        for branch in [3 * level + 1, 3 * level + 2] {
                            next.insert((branch, branch + offset));
                        }
                    }
                } else if copy % 3 == 0 {
                    next.extend([(copy + 1, copy + 1), (copy + 2, copy + 2)]);
                } else {
                    let junction = (copy / 3 + 1) * 3;
                    next.insert((junction, junction));
                }
            },
        );
        let expected = if offset == 0 {
            3 * levels + 1
        } else {
            5 * levels + 1
        };
        assert_eq!(visited.len(), expected);
        assert!(comparisons.get() < 4 * expected * expected);
    }
}

#[test]
fn a_return_to_shared_directories_needs_a_route_around_each_conflict() {
    use std::collections::{BTreeMap, BTreeSet};

    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    enum Dir {
        Start,
        Bypass,
        Other,
        Gate,
        Junction(usize),
        Branch(usize, bool),
        Shortcut(usize, bool),
        Return,
        End,
        Loop,
        Exit,
    }
    use Dir::{Branch, Bypass, End, Exit, Gate, Junction, Loop, Other, Return, Shortcut, Start};

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Layout {
        OneGate,
        TwoGates,
        CyclicBypass,
        EarlyReturn,
    }
    use Layout::{CyclicBypass, EarlyReturn, OneGate, TwoGates};

    let levels = 12;
    let same = |dir| (dir, dir);
    let first = same(Junction(0));
    let last = same(Junction(levels));
    let turn = (Other, Return);
    let target = (Gate, End);
    for layout in [OneGate, TwoGates, EarlyReturn, CyclicBypass] {
        let mut edges = BTreeMap::<_, BTreeSet<_>>::new();
        let mut link = |from, to| {
            edges.entry(from).or_default().insert(to);
        };
        link(same(Start), same(Gate));
        link(same(Bypass), first);
        let entry = if layout == EarlyReturn { turn } else { first };
        link(same(Gate), entry);
        if layout != OneGate {
            link(same(Start), same(Other));
            link(same(Other), entry);
        }
        match layout {
            OneGate => link(last, target),
            EarlyReturn => {
                link(turn, first);
                link(last, target);
            }
            TwoGates | CyclicBypass => {
                link(last, turn);
                link(turn, target);
            }
        }
        if layout == CyclicBypass {
            link(same(Start), same(Loop));
            link(same(Loop), (Loop, Exit));
            link(same(Other), (Loop, Exit));
            link((Loop, Exit), first);
        }
        for i in 0..levels {
            for side in [false, true] {
                let branch = Branch(i, side);
                link(same(Junction(i)), same(branch));
                link(same(branch), same(Junction(i + 1)));
                let shortcut = (branch, Shortcut(i, side));
                if layout == OneGate {
                    link(same(Gate), shortcut);
                    link(shortcut, same(Junction(i)));
                } else {
                    link(same(Other), shortcut);
                    link(shortcut, entry);
                }
            }
        }
        for bypass in [false, true] {
            let comparisons = std::cell::Cell::new(0);
            let mut visited = BTreeSet::new();
            store::walk_routes(
                std::iter::once(same(Start)),
                |(a, b), (x, y)| {
                    comparisons.set(comparisons.get() + 1);
                    a == x || b == y
                },
                |&pair, next| {
                    assert!(visited.insert(pair));
                    if bypass && pair == same(Start) {
                        next.insert(same(Bypass));
                    }
                    if let Some(children) = edges.get(&pair) {
                        next.extend(children);
                    }
                },
            );
            assert_eq!(visited.contains(&target), bypass, "{layout:?}");
            assert!(
                comparisons.get() < 4 * visited.len() * visited.len(),
                "{layout:?} with bypass {bypass} took {} comparisons",
                comparisons.get()
            );
        }
    }
}

#[test]
fn a_shared_root_keeps_parent_order_when_a_longer_route_reaches_the_same_pair() {
    let mut visits = Vec::new();
    store::walk_routes(
        [(0, 0), (1, 2)].into_iter(),
        |(a, b), (x, y)| a == x || b == y,
        |&pair, next| {
            visits.push(pair);
            match pair {
                (1, 2) => next.extend([(0, 0)]),
                (0, 0) => next.extend([(5, 2), (6, 6)]),
                (6, 6) => next.extend([(3, 1)]),
                (3, 1) => next.extend([(5, 2)]),
                (5, 2) => next.extend([(2, 6), (3, 3)]),
                _ => {}
            }
        },
    );
    assert_eq!(
        visits,
        [(1, 2), (0, 0), (6, 6), (3, 1), (5, 2), (2, 6), (3, 3)]
    );
}

#[test]
fn a_shared_junction_keeps_the_only_prefix_that_avoids_both_cycles() {
    let mut visited = std::collections::BTreeSet::new();
    store::walk_routes(
        [(0, 10), (1, 11)].into_iter(),
        |(a, b), (x, y)| a == x || b == y,
        |&pair, next| {
            visited.insert(pair);
            match pair {
                (0, 10) | (1, 11) => next.extend([(2, 13)]),
                (2, 13) => next.extend([(1, 12), (3, 10)]),
                (3, 10) => next.extend([(1, 12)]),
                _ => {}
            }
        },
    );
    assert!(visited.contains(&(1, 12)));
}

#[cfg(unix)]
#[test]
fn a_directory_cycle_cannot_create_a_matching_artifact_path() {
    for (cyclic, ordinary) in [("work/p", "other/f"), ("other/f", "work/p")] {
        let fixture = Fixture::new();
        write_owner(&fixture, "work/p", "p", 6, None);
        write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
        write_task(&fixture, cyclic, &[100]);
        write_task(&fixture, &format!("{ordinary}/step/back"), &[100]);
        let dir = fixture.path(format!("store/{cyclic}"));
        let middle = fixture.create_dir_all("middle");
        std::os::unix::fs::symlink(&middle, dir.join("step")).unwrap();
        std::os::unix::fs::symlink(&dir, middle.join("back")).unwrap();
        let entries = load_store(&SharedArgs::default(), vec![fixture.path("store")]);
        let total = entries
            .iter()
            .map(|entry| entry.usage.input_tokens)
            .sum::<u64>();
        assert_eq!(total, 200, "cycle under {cyclic}");
    }
}

#[cfg(unix)]
#[test]
fn nested_directory_links_preserve_the_relative_artifact_path() {
    use std::os::unix::fs::symlink;

    for copied in [100, 102] {
        let fixture = Fixture::new();
        write_owner(&fixture, "work/p", "p", 6, None);
        write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
        write_task(&fixture, "work/p/step/next", &[100]);
        write_task(&fixture, "other/f/step/next", &[copied, 200]);
        for (owner, alias) in [("other/f", "aaa"), ("work/p", "bbb")] {
            let dir = fixture.path(format!("store/{owner}"));
            let outside = fixture.create_dir_all(alias);
            for (from, target) in [
                (dir.join("step/next"), "inner"),
                (dir.join("step"), "middle"),
                (dir, "outer"),
            ] {
                let to = outside.join(target);
                std::fs::rename(&from, &to).unwrap();
                symlink(&to, &from).unwrap();
            }
            symlink(
                outside.join("outer"),
                fixture.path(format!("store/{alias}")),
            )
            .unwrap();
        }
        let entries = load_store(&SharedArgs::default(), vec![fixture.path("store")]);
        let mut rows = entries
            .iter()
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>();
        rows.sort_unstable();
        if copied == 100 {
            assert_eq!(rows, [100, 200]);
        } else {
            assert_eq!(rows, [100, 102, 200]);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_linked_file_inside_a_linked_copy_directory_keeps_its_owner() {
    use std::os::unix::fs::symlink;

    for hard_link in [false, true] {
        let fixture = Fixture::new();
        write_owner(&fixture, "work/p", "p", 6, None);
        write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
        write_task(&fixture, "work/p", &[100]);
        write_task(&fixture, "other/f", &[100, 200]);
        let directory = fixture.path("store/other/f");
        let file = directory.join("task.jsonl");
        let name = fixture.create_dir_all("store/aaa").join("early.jsonl");
        if hard_link {
            std::fs::hard_link(&file, &name).unwrap();
        } else {
            std::fs::rename(&file, &name).unwrap();
            symlink(&name, &file).unwrap();
        }
        let target = fixture.path("store/linked");
        std::fs::rename(&directory, &target).unwrap();
        symlink(&target, &directory).unwrap();
        let entries = load_store(&SharedArgs::default(), vec![fixture.path("store")]);
        let mut rows = entries
            .iter()
            .map(|row| row.usage.input_tokens)
            .collect::<Vec<_>>();
        rows.sort_unstable();
        assert_eq!(rows, [100, 200], "hard_link={hard_link}");
    }
}

#[test]
fn a_nested_artifact_can_replay_more_than_the_nearest_fork_copied() {
    let fixture = Fixture::new();
    write_owner(&fixture, "work/p", "p", 6, None);
    write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
    for root in ["work/p", "other/f"] {
        write_owner(&fixture, &format!("{root}/b"), "b", 7, None);
        write_owner(&fixture, &format!("{root}/a"), "a", 9, Some("work/p/b"));
        write_task(&fixture, &format!("{root}/b"), &[100]);
        write_task(&fixture, &format!("{root}/a"), &[100, 200]);
    }
    assert_tasks(&fixture, &[("work", "task", 100), ("work", "task", 200)]);
}

#[test]
fn copied_artifacts_only_disambiguate_their_own_parent_id() {
    let fixture = Fixture::new();
    write_owner(&fixture, "work/p", "p", 6, None);
    write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
    let inherited = linked_usage_line("one", None, "2026-01-01T08:00:01Z", 100);
    let parent = [
        omp_session_line("b", "2026-01-01T07:00:00Z", None),
        inherited.clone(),
    ]
    .join("\n");
    let child = [
        omp_session_line("a", "2026-01-01T09:00:00Z", Some("b")),
        inherited,
        linked_usage_line("two", Some("one"), "2026-01-01T10:00:01Z", 200),
    ]
    .join("\n");
    for root in ["work/p", "other/f"] {
        fixture.write_file(format!("store/{root}/b.jsonl"), &parent);
        fixture.write_file(format!("store/{root}/a.jsonl"), &child);
    }
    assert_tasks(&fixture, &[("work", "a", 200), ("work", "b", 100)]);
    fixture.write_file("store/third/b.jsonl", &parent);
    assert_tasks(
        &fixture,
        &[
            ("third", "b", 100),
            ("work", "a", 100),
            ("work", "a", 200),
            ("work", "b", 100),
        ],
    );
}

fn since_january_tenth(single_thread: bool) -> SharedArgs {
    SharedArgs {
        single_thread,
        since: Some("20990110".parse().unwrap()),
        timezone: Some(ccusage_core::cli::ReportTimezone::UTC),
        clock: ccusage_core::cli::ReportClock::Fixed(
            ccusage_test_support::instant("2099-12-31T00:00:00Z").into(),
        ),
        ..SharedArgs::default()
    }
}

#[test]
fn an_older_copy_does_not_make_a_resumed_parent_ambiguous() {
    let old = linked_usage_line("old", None, "2026-01-01T08:00:01Z", 50);
    assert_resumed_parent(
        &old,
        &old,
        &[("work", "a", 200), ("work", "b", 50), ("work", "b", 100)],
    );
}

#[test]
fn a_copy_of_only_unreported_usage_still_identifies_the_resumed_parent() {
    let old = [
        omp_user_line("root", None, "2026-01-01T08:00:00Z"),
        zero_token_assistant_line(
            "old",
            "root",
            "2026-01-01T08:00:01Z",
            json!({"input": 0.15}),
        ),
    ]
    .join("\n");
    assert_resumed_parent(&old, &old, &[("work", "a", 200), ("work", "b", 100)]);
}

#[test]
fn a_shared_header_without_usage_does_not_identify_the_parent() {
    let old = omp_user_line("old", None, "2026-01-01T08:00:00Z");
    assert_resumed_parent(
        &old,
        &old,
        &[("work", "a", 100), ("work", "a", 200), ("work", "b", 100)],
    );
}

fn assert_ambiguous_suffix(tail: &str) {
    let old = linked_usage_line("old", None, "2026-01-01T08:00:01Z", 50);
    assert_resumed_parent(
        &old,
        &format!("{old}\n{tail}"),
        &[
            ("work", "a", 50),
            ("work", "a", 100),
            ("work", "a", 200),
            ("work", "b", 50),
            ("work", "b", 100),
        ],
    );
}

#[test]
fn an_unmatched_unreported_suffix_keeps_the_parent_id_ambiguous() {
    let tail =
        zero_token_assistant_line("extra", "old", "2026-01-01T08:02:00Z", json!({"total": 0}));
    assert_ambiguous_suffix(&tail);
}

#[test]
fn rejected_usage_after_a_matched_prefix_keeps_the_parent_id_ambiguous() {
    let line = linked_usage_line("extra", Some("old"), "2026-01-01T08:02:00Z", 51);
    let mut bad: serde_json::Value = serde_json::from_str(&line).unwrap();
    bad["message"]["usage"] = serde_json::Value::Null;
    for rejected in [
        bad.to_string(),
        line.replace("\"usage\":", "\"usage\":{},\"usage\":"),
        line.replace("08:02:00Z", "invalid"),
        line.replace("\"input\":51", &format!("\"input\":{}", u64::MAX)),
        line.replace("\"input\":51", "\"input\":51,\"input\":1"),
        r#"{"type":" message ","id":"extra","parentId":"old","message":{"role":" assistant ","model":"a","model":"b","usage":{}}}"#.to_owned(),
        line.replace(
            "\"type\":\"message\"",
            "\"type\":\"message\",\"type\":\"custom\"",
        ),
        line.replace(
            "\"role\":\"assistant\"",
            "\"role\":\"assistant\",\"role\":\"user\"",
        ),
        line[..line.len() - 1].to_owned(),
        r#"{"type":"message","id":"extra","parentId":"old","message":{"role":"assi"#.to_owned(),
        "{\"type\":\"message\",\n".to_owned(),
    ] {
        assert_ne!(line, rejected);
        assert_ambiguous_suffix(&rejected);
    }
}

#[test]
fn non_usage_records_matching_the_prefilter_do_not_hide_a_complete_copy() {
    let old = linked_usage_line("old", None, "2026-01-01T08:00:01Z", 50);
    for extra in [
        r#"{"type":"custom","id":"extra","parentId":"old","message":"assistant"}"#,
        r#"{"type":"message","id":"extra","parentId":"old","message":{"role":"user","model":"assistant","model":"usage"}}"#,
        r#"{"type":"custom","id":"extra","parentId":"old","message":"usage"}"#,
        r#"{"type":"custom","id":"extra","parentId":"old","message":"assistant","message":"usage"}"#,
        r#"{"type":"custom","purpose":"one","purpose":"two"}"#,
        r#"{"type":"model_usage","id":"extra","parentId":"old"}"#,
        " \t\r\n ",
    ] {
        assert_resumed_parent(
            &old,
            &format!("{old}\n{extra}"),
            &[("work", "a", 200), ("work", "b", 50), ("work", "b", 100)],
        );
    }
}

#[test]
fn resolving_an_ambiguous_id_must_not_invalidate_its_own_evidence() {
    for parent in [None, Some("b")] {
        let fixture = Fixture::new();
        fixture.write_file(
            "store/work/p.jsonl",
            omp_session_line("p", "2026-01-01T06:00:00Z", parent),
        );
        write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
        let old = [
            omp_user_line("start", None, "2026-01-01T07:01:00Z"),
            zero_token_assistant_line("zero", "start", "2026-01-01T07:02:00Z", json!({"total":0})),
        ]
        .join("\n");
        let history = omp_session_line("b", "2026-01-01T07:00:00Z", Some("p"));
        let recent = linked_usage_line("one", Some("zero"), "2026-01-01T13:01:00Z", 80);
        fixture.write_file("store/other/f/b.jsonl", format!("{history}\n{old}"));
        fixture.write_file(
            "store/work/p/b.jsonl",
            format!("{history}\n{old}\n{recent}"),
        );
        fixture.write_file(
            "store/work/a.jsonl",
            [
                omp_session_line("a", "2026-01-01T14:00:00Z", Some("b")),
                old,
                recent,
                linked_usage_line("two", Some("one"), "2026-01-01T15:00:00Z", 120),
            ]
            .join("\n"),
        );
        for owner in ["work/p", "other/f"] {
            write_task(&fixture, owner, &[100]);
        }
        for single_thread in [true, false] {
            let shared = SharedArgs {
                single_thread,
                ..SharedArgs::default()
            };
            let entries = load_store(&shared, vec![fixture.path("store")]);
            assert_eq!(
                projects_sessions_and_inputs(&entries),
                [("work", "a", 120), ("work", "b", 80), ("work", "task", 100)],
                "{parent:?}, single_thread={single_thread}"
            );
        }
    }
}

fn assert_resumed_parent(old: &str, copied: &str, expected: &[(&str, &str, u64)]) {
    let fixture = Fixture::new();
    write_owner(&fixture, "work/p", "p", 6, None);
    write_owner(&fixture, "other/f", "f", 12, Some("work/p"));
    let header = omp_session_line("b", "2026-01-01T07:00:00Z", None);
    let recent = linked_usage_line("one", Some("old"), "2099-01-11T08:00:01Z", 100);
    let copy = fixture.write_file("store/other/f/b.jsonl", format!("{header}\n{copied}"));
    let original = fixture.write_file("store/work/p/b.jsonl", format!("{header}\n{old}\n{recent}"));
    let child = fixture.write_file(
        "store/work/p/a.jsonl",
        [
            omp_session_line("a", "2099-01-11T09:00:00Z", Some("b")),
            old.to_owned(),
            recent,
            linked_usage_line("two", Some("one"), "2099-01-11T10:00:01Z", 200),
        ]
        .join("\n"),
    );
    let fresh = ccusage_test_support::instant("2099-01-11T12:00:00Z");
    let stale = ccusage_test_support::instant("2026-01-01T12:00:00Z");
    ccusage_test_support::set_modified(&child, fresh);
    ccusage_test_support::set_modified(&original, fresh);
    for single_thread in [true, false] {
        for mode in [CostMode::Display, CostMode::Auto] {
            let shared = SharedArgs {
                mode,
                ..since_january_tenth(single_thread)
            };
            for modified in [fresh, stale] {
                ccusage_test_support::set_modified(&copy, modified);
                let entries = load_store(&shared, vec![fixture.path("store")]);
                assert_eq!(
                    projects_sessions_and_inputs(&entries),
                    expected,
                    "{mode:?}, {modified:?}, single_thread={single_thread}"
                );
            }
        }
    }
}

#[test]
fn a_pruned_original_keeps_zero_token_replay_signatures_when_omp_fills_the_cost() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "store/work/p.jsonl",
        session_line("p", "2099-01-11T06:00:00Z", None),
    );
    fixture.write_file(
        "store/other/f.jsonl",
        session_line("f", "2099-01-11T12:00:00Z", Some(&parent)),
    );
    let task = |cost| {
        [
            omp_session_line("task", "2099-01-11T07:00:00Z", None),
            omp_user_line("s1", None, "2099-01-11T07:00:01Z"),
            zero_token_assistant_line("s2", "s1", "2099-01-11T08:00:00Z", cost),
        ]
        .join("\n")
    };
    let original = fixture.write_file("store/work/p/task.jsonl", task(json!({"input": 0.15})));
    let copy = fixture.write_file(
        "store/other/f/task.jsonl",
        task(json!({"input": 0.15, "total": 0.15})),
    );
    let fresh = ccusage_test_support::instant("2099-01-12T15:00:00Z");
    let stale = ccusage_test_support::instant("2098-12-01T01:00:00Z");
    ccusage_test_support::set_modified(&copy, fresh);
    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            ..since_january_tenth(single_thread)
        };
        for modified in [fresh, stale] {
            ccusage_test_support::set_modified(&original, modified);
            let entries = load_store(&shared, vec![fixture.path("store")]);
            assert!(
                entries.is_empty(),
                "{modified:?}, single_thread={single_thread}"
            );
        }
    }
}

#[test]
fn a_live_fork_can_need_several_generations_of_pruned_copy_owners() {
    let fixture = Fixture::new();
    let fresh = ccusage_test_support::instant("2099-01-11T15:00:00Z");
    let stale = ccusage_test_support::instant("2026-01-01T16:00:00Z");
    let recent = linked_usage_line("new", Some("old"), "2099-01-11T08:00:01Z", 100);
    for (project, modified) in [("work", fresh), ("cold", stale)] {
        let write = |path: &str, body: &str, time| {
            let path = fixture.write_file(format!("store/{project}/{path}.jsonl"), body);
            ccusage_test_support::set_modified(&path, time);
        };
        let mut source = "p0".to_owned();
        write(
            &source,
            &omp_session_line(&format!("{project}-0"), "2026-01-01T00:00:00Z", None),
            stale,
        );
        let old = linked_usage_line("old", None, "2026-01-01T06:01:00Z", 5);
        for level in 1..=3 {
            let id = format!("{project}-{level}");
            let owner = format!("f{level}");
            let parent = format!("{project}-{}", level - 1);
            let hour = level * 2;
            let fork_time = format!("2026-01-01T{:02}:00:00Z", hour + 1);
            write(
                &owner,
                &omp_session_line(&owner, &fork_time, Some(&parent)),
                stale,
            );
            let header = omp_session_line(&id, &format!("2026-01-01T{hour:02}:00:00Z"), None);
            let usage = linked_usage_line("old", None, &format!("2026-01-01T{hour:02}:01:00Z"), 5);
            let history = format!("{header}\n{usage}");
            write(&format!("{owner}/p{level}"), &history, stale);
            source.push_str(&format!("/p{level}"));
            if level == 3 {
                write(&source, &format!("{history}\n{recent}"), modified);
            } else {
                write(&source, &history, stale);
            }
        }
        let child = omp_session_line(
            &format!("{project}-a"),
            "2099-01-11T09:00:00Z",
            Some(&format!("{project}-3")),
        );
        write("a", &format!("{child}\n{old}\n{recent}"), modified);
    }

    for single_thread in [true, false] {
        let entries = load_store(
            &since_january_tenth(single_thread),
            vec![fixture.path("store")],
        );
        assert_eq!(
            projects_sessions_and_inputs(&entries),
            [
                ("work", "p1", 5),
                ("work", "p2", 5),
                ("work", "p3", 5),
                ("work", "p3", 100),
            ]
        );
    }
}

#[test]
fn a_pruned_fork_owner_can_identify_a_live_nested_copy() {
    let fixture = Fixture::new();
    let p = fixture.write_file(
        "store/work/p.jsonl",
        session_line("p", "2099-01-11T06:00:00Z", None),
    );
    fixture.write_file(
        "store/other/f.jsonl",
        session_line("f", "2099-01-11T12:00:00Z", Some(&p)),
    );
    let b = [
        omp_session_line("b", "2099-01-11T07:00:00Z", None),
        linked_usage_line("old", None, "2099-01-11T08:00:00Z", 50),
    ]
    .join("\n");
    let original = fixture.write_file("store/work/p/b.jsonl", &b);
    let copy = fixture.write_file("store/other/f/b.jsonl", &b);
    let owner = fixture.write_file(
        "store/third/a.jsonl",
        [
            omp_session_line("a", "2099-01-11T11:00:00Z", Some("b")),
            linked_usage_line("old", None, "2099-01-11T08:00:00Z", 50),
        ]
        .join("\n"),
    );
    let task = [
        omp_session_line("task", "2099-01-11T08:30:00Z", None),
        linked_usage_line("one", None, "2099-01-11T09:00:00Z", 100),
    ]
    .join("\n");
    let fresh = ccusage_test_support::instant("2099-01-11T15:00:00Z");
    let stale = ccusage_test_support::instant("2026-01-01T00:00:00Z");
    ccusage_test_support::set_modified(&original, fresh);
    for dir in ["work/p/b", "third/a"] {
        let nested = fixture.write_file(format!("store/{dir}/sub/task.jsonl"), &task);
        ccusage_test_support::set_modified(&nested, fresh);
    }
    for single_thread in [true, false] {
        let shared = since_january_tenth(single_thread);
        for owner_time in [fresh, stale] {
            ccusage_test_support::set_modified(&owner, owner_time);
            for copy_time in [fresh, stale] {
                ccusage_test_support::set_modified(&copy, copy_time);
                let entries = load_store(&shared, vec![fixture.path("store")]);
                assert_eq!(
                    projects_sessions_and_inputs(&entries),
                    [("work", "b", 50), ("work", "task", 100)],
                    "{owner_time:?}, {copy_time:?}, single_thread={single_thread}"
                );
            }
        }
    }
}

#[test]
fn restoring_an_ancestor_reconsiders_its_ambiguous_parent_id() {
    let fixture = Fixture::new();
    let p = fixture.write_file(
        "store/work/p.jsonl",
        session_line("p", "2099-01-11T06:00:00Z", None),
    );
    fixture.write_file(
        "store/other/f.jsonl",
        session_line("f", "2099-01-11T12:00:00Z", Some(&p)),
    );
    let call = linked_usage_line("one", None, "2099-01-11T08:00:01Z", 100);
    let b = [
        omp_session_line("b", "2099-01-11T07:00:00Z", None),
        call.clone(),
    ]
    .join("\n");
    let original = fixture.write_file("store/work/p/b.jsonl", &b);
    let copy = fixture.write_file("store/other/f/b.jsonl", &b);
    let a = fixture.write_file(
        "store/work/a.jsonl",
        [
            omp_session_line("a", "2099-01-11T09:00:00Z", Some("b")),
            call.clone(),
        ]
        .join("\n"),
    );
    let x = [
        session_line("x", "2099-01-11T10:00:00Z", Some(&a)),
        call,
        linked_usage_line("two", Some("one"), "2099-01-11T11:00:01Z", 300),
    ]
    .join("\n");
    let x_original = fixture.write_file("store/work/p/x.jsonl", &x);
    let x_copy = fixture.write_file("store/other/f/x.jsonl", &x);
    for file in [&copy, &a, &x_original] {
        ccusage_test_support::set_modified(
            file,
            ccusage_test_support::instant("2026-01-01T12:00:00Z"),
        );
    }
    for file in [&original, &x_copy] {
        ccusage_test_support::set_modified(
            file,
            ccusage_test_support::instant("2099-01-11T12:00:00Z"),
        );
    }
    for single_thread in [true, false] {
        let shared = since_january_tenth(single_thread);
        let entries = load_store(&shared, vec![fixture.path("store")]);
        assert_eq!(
            projects_sessions_and_inputs(&entries),
            [("work", "b", 100), ("work", "x", 300)]
        );
    }
}

#[test]
fn an_inferred_fork_can_invalidate_the_copy_that_identified_another_parent() {
    let fixture = Fixture::new();
    write_owner(&fixture, "second/b", "b", 6, None);
    write_owner(&fixture, "first/a", "a", 12, Some("second/b"));
    write_owner(&fixture, "third/c", "c", 16, Some("first/a"));
    let owner = [
        omp_session_line("n", "2026-01-01T07:00:00Z", None),
        linked_usage_line("owner", None, "2026-01-01T07:01:00Z", 10),
    ]
    .join("\n");
    for dir in ["first/a", "third/c"] {
        fixture.write_file(format!("store/{dir}/n.jsonl"), &owner);
    }
    fixture.write_file(
        "store/second/b/n.jsonl",
        omp_session_line("m", "2026-01-01T11:00:00Z", Some("n")),
    );
    for dir in ["first/a/n", "second/b/n"] {
        write_task(&fixture, dir, &[100]);
    }
    fixture.write_file(
        "store/work/next.jsonl",
        [
            omp_session_line("next", "2026-01-01T15:00:00Z", Some("task")),
            linked_usage_line("0", None, "2026-01-01T08:00:01Z", 100),
        ]
        .join("\n"),
    );
    assert_tasks(
        &fixture,
        &[
            ("first", "n", 10),
            ("first", "task", 100),
            ("second", "task", 100),
            ("work", "next", 100),
        ],
    );
}

#[test]
fn nested_artifact_cycles_cannot_erase_both_projects() {
    let fixture = Fixture::new();
    write_owner(&fixture, "second/b", "b", 6, None);
    write_owner(&fixture, "first/a", "a", 9, Some("second/b"));
    write_owner(&fixture, "first/a/n", "n1", 7, None);
    write_owner(&fixture, "second/b/n", "n2", 12, Some("first/a/n"));
    for owner in ["first/a/n", "second/b/n"] {
        write_task(&fixture, owner, &[100]);
    }
    assert_tasks(&fixture, &[("first", "task", 100), ("second", "task", 100)]);
}

#[test]
fn an_unrelated_nested_session_with_the_same_header_and_usage_still_counts() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    let original = subagent_lines("same", "unknown");
    let other = original.replace("\"s2\"", "\"other-entry\"");
    fixture.write_file("store/--a--/run-1/session.jsonl", &original);
    fixture.write_file("store/--b--/run-1/session.jsonl", &other);
    for single_thread in [true, false] {
        let shared = SharedArgs {
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_store(&shared, vec![store.clone()]);
        assert_eq!(
            projects_sessions_and_inputs(&entries),
            [("--a--", "session", 777), ("--b--", "session", 777),]
        );
    }
}

#[test]
fn an_independent_call_in_a_copied_artifact_keeps_its_journal_id() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    write_omp_parent_with_artifacts(&fixture);
    write_omp_fork_with_copied_artifacts(&fixture, ARTIFACT_FORK);
    let path = fixture.path(format!("{ARTIFACT_FORK}/0-Task.jsonl"));
    let copied = std::fs::read_to_string(&path).unwrap();
    let own = linked_usage_line("s3", Some("s2"), "2026-01-01T10:01:05.000Z", 777);
    std::fs::write(path, format!("{copied}\n{own}")).unwrap();
    for single_thread in [true, false] {
        let shared = SharedArgs {
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_store(&shared, vec![store.clone()]);
        assert_eq!(
            projects_sessions_and_inputs(&entries),
            [
                ("--elsewhere--", "0-Task", 777),
                ("--work--", "0-Task", 777),
                ("--work--", "parent", 1000),
                ("--work--", "tan", 200),
            ]
        );
    }
}

#[test]
fn copied_tan_with_a_relative_parent_keeps_only_the_divergent_suffix() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    write_omp_parent_with_artifacts(&fixture);
    let tan = tan_clone_lines("tan", Some("a1"), ("2026-01-01T11:00:05.000Z", 200))
        .replace("\"parent\"", "\"../2026-01-01T10-00-00-000Z_parent.jsonl\"");
    fixture.write_file(format!("{ARTIFACT_PARENT}/tan.jsonl"), &tan);
    write_omp_fork_with_copied_artifacts(&fixture, ARTIFACT_FORK);
    let own = linked_usage_line("c1", Some("b1"), "2026-01-01T12:01:05.000Z", 333);
    fixture.write_file(
        format!("{ARTIFACT_FORK}/tan.jsonl"),
        format!("{tan}\n{own}"),
    );
    for single_thread in [true, false] {
        let shared = SharedArgs {
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_store(&shared, vec![store.clone()]);
        assert_eq!(
            projects_sessions_and_inputs(&entries),
            [
                ("--elsewhere--", "tan", 333),
                ("--work--", "0-Task", 777),
                ("--work--", "parent", 1000),
                ("--work--", "tan", 200),
            ]
        );
    }
}

#[test]
fn a_newer_copy_does_not_move_a_restored_artifact_to_the_forks_project() {
    assert_restored_project(&["/0-Task.jsonl"]);
}

#[test]
fn a_restored_tan_artifact_still_suppresses_its_pruned_parents_calls() {
    assert_restored_project(&[".jsonl", "/tan.jsonl"]);
    assert_restored_project(&[".jsonl", "/0-Task.jsonl", "/tan.jsonl"]);
}

fn assert_restored_project(pruned: &[&str]) {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    write_omp_parent_with_artifacts(&fixture);
    write_omp_fork_with_copied_artifacts(&fixture, ARTIFACT_FORK);
    for owner in [ARTIFACT_PARENT, ARTIFACT_FORK] {
        for suffix in [".jsonl", "/0-Task.jsonl", "/tan.jsonl"] {
            let path = fixture.path(format!("{owner}{suffix}"));
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, text.replace("\"2026-01-01T", "\"2099-01-12T")).unwrap();
            let modified = if owner == ARTIFACT_PARENT && pruned.contains(&suffix) {
                "2098-12-01T01:00:00Z"
            } else {
                "2099-01-12T15:00:00Z"
            };
            ccusage_test_support::set_modified(&path, ccusage_test_support::instant(modified));
        }
    }
    for single_thread in [true, false] {
        let shared = since_january_tenth(single_thread);
        let entries = load_store(&shared, vec![store.clone()]);
        assert_eq!(
            projects_sessions_and_inputs(&entries),
            [
                ("--work--", "0-Task", 777),
                ("--work--", "parent", 1000),
                ("--work--", "tan", 200),
            ]
        );
    }
}

#[test]
fn keeps_zero_cost_fork_copies_without_a_valid_tan_marker() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    write_paid_omp_parent(&fixture);
    fixture.write_file(
        "store/--work--/2026-01-01T11-00-00-000Z_plain.jsonl",
        [
            omp_title_line(),
            omp_session_line("plain", "2026-01-01T11:00:00.000Z", Some("parent")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line_with_cost(
                "a1",
                Some("u1"),
                "2026-01-01T10:00:05.000Z",
                1000,
                Some(0.0),
            ),
            omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
            linked_usage_line_with_cost(
                "b1",
                Some("u2"),
                "2026-01-01T11:00:05.000Z",
                200,
                Some(0.25),
            ),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent/dangling.jsonl",
        tan_clone_lines(
            "dangling",
            Some("missing"),
            ("2026-01-01T12:00:05.000Z", 300),
        ),
    );

    for mode in [CostMode::Display, CostMode::Auto] {
        for single_thread in [true, false] {
            let shared = SharedArgs {
                mode,
                single_thread,
                ..SharedArgs::default()
            };
            assert_eq!(
                sessions_and_inputs(&load_store(&shared, vec![store.clone()])),
                [
                    ("dangling", 300),
                    ("dangling", 1000),
                    ("parent", 1000),
                    ("plain", 200),
                    ("plain", 1000),
                ],
                "mode={mode:?} single_thread={single_thread}"
            );
        }
    }
}

fn branched_omp_parent_entries(paid: bool) -> Vec<String> {
    let cost = |paid_cost: f64| Some(if paid { paid_cost } else { 0.0 });
    vec![
        omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
        linked_usage_line_with_cost(
            "a1",
            Some("u1"),
            "2026-01-01T10:00:05.000Z",
            1000,
            cost(0.5),
        ),
        omp_user_line("u2", Some("a1"), "2026-01-01T10:01:01.000Z"),
        linked_usage_line_with_cost(
            "a2",
            Some("u2"),
            "2026-01-01T10:01:05.000Z",
            2000,
            cost(0.2),
        ),
        omp_user_line("u3", Some("a1"), "2026-01-01T10:02:01.000Z"),
        linked_usage_line_with_cost(
            "a3",
            Some("u3"),
            "2026-01-01T10:02:05.000Z",
            3000,
            cost(0.3),
        ),
    ]
}

fn full_copy_omp_fork_lines(
    header: serde_json::Value,
    paid: bool,
    own_turn: (&str, u64),
) -> String {
    let (timestamp, input) = own_turn;
    let mut lines = vec![omp_title_line(), header.to_string()];
    lines.extend(branched_omp_parent_entries(paid));
    if !paid {
        lines.push(tan_fork_boundary_line(
            "t1",
            "a3",
            "2026-01-01T11:00:00.000Z",
        ));
    }
    lines.extend([
        omp_user_line("u4", Some(if paid { "a3" } else { "t1" }), timestamp),
        linked_usage_line_with_cost("b1", Some("u4"), timestamp, input, Some(0.25)),
    ]);
    lines.join("\n")
}

#[test]
fn skips_full_omp_fork_copies_of_a_parent_with_an_abandoned_branch() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
        [
            omp_title_line(),
            omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
        ]
        .into_iter()
        .chain(branched_omp_parent_entries(true))
        .collect::<Vec<_>>()
        .join("\n"),
    );
    fixture.write_file(
        "store/--other--/2026-01-01T11-00-00-000Z_fork.jsonl",
        full_copy_omp_fork_lines(
            omp_session_value("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
            true,
            ("2026-01-01T11:00:05.000Z", 400),
        ),
    );
    let mut marked = omp_session_value("marked", "2026-01-01T11:00:00.000Z", Some("parent"));
    marked["inheritedThroughEntryId"] = json!("a3");
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent/marked.jsonl",
        full_copy_omp_fork_lines(marked, false, ("2026-01-01T12:00:05.000Z", 500)),
    );
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent/legacy.jsonl",
        full_copy_omp_fork_lines(
            omp_session_value("legacy", "2026-01-01T11:00:00.000Z", Some("parent")),
            false,
            ("2026-01-01T13:00:05.000Z", 600),
        ),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        for single_thread in [true, false] {
            let shared = SharedArgs {
                mode,
                single_thread,
                ..SharedArgs::default()
            };
            let stores = [
                ("pi", load_default(&shared, store.clone(), None)),
                ("omp", load_store(&shared, vec![store.clone()])),
            ];
            for (store_name, entries) in stores {
                assert_eq!(
                    sessions_and_inputs(&entries),
                    [
                        ("fork", 400),
                        ("legacy", 600),
                        ("marked", 500),
                        ("parent", 1000),
                        ("parent", 2000),
                        ("parent", 3000),
                    ],
                    "store={store_name} mode={mode:?} single_thread={single_thread}"
                );
            }
        }
    }
}

#[test]
fn skips_the_copied_active_parent_branch_after_an_abandoned_sibling() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            linked_usage_line("a", None, "2026-01-02T10:00:00.000Z", 100),
            linked_usage_line("x", Some("a"), "2026-01-02T11:00:00.000Z", 200),
            linked_usage_line("y", Some("a"), "2026-01-02T12:00:00.000Z", 300),
            linked_usage_line("z", Some("y"), "2026-01-02T13:00:00.000Z", 400),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            linked_usage_line("a", None, "2026-01-02T10:00:00.000Z", 100),
            linked_usage_line("y", Some("a"), "2026-01-02T12:00:00.000Z", 300),
            linked_usage_line("z", Some("y"), "2026-01-02T13:00:00.000Z", 400),
            linked_usage_line("child-only", Some("z"), "2026-01-03T01:00:00.000Z", 500),
        ]
        .join("\n"),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 5, "single_thread={single_thread}");
        assert!(entries.iter().any(|entry| {
            entry.session_id.as_ref() == "root" && entry.usage.input_tokens == 200
        }));
        let child_entries = entries
            .iter()
            .filter(|entry| entry.session_id.as_ref() == "child")
            .collect::<Vec<_>>();
        assert_eq!(child_entries.len(), 1, "single_thread={single_thread}");
        assert_eq!(
            child_entries[0].usage.input_tokens, 500,
            "single_thread={single_thread}"
        );
    }
}

#[test]
fn skips_copied_branch_when_parent_has_multiple_disconnected_roots() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            linked_usage_line("unrelated-root", None, "2026-01-02T09:00:00.000Z", 50),
            linked_usage_line("active-root", None, "2026-01-02T10:00:00.000Z", 100),
            linked_usage_line(
                "active-leaf",
                Some("active-root"),
                "2026-01-02T11:00:00.000Z",
                200,
            ),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            linked_usage_line("active-root", None, "2026-01-02T10:00:00.000Z", 100),
            linked_usage_line(
                "active-leaf",
                Some("active-root"),
                "2026-01-02T11:00:00.000Z",
                200,
            ),
            linked_usage_line(
                "child-only",
                Some("active-leaf"),
                "2026-01-03T01:00:00.000Z",
                300,
            ),
        ]
        .join("\n"),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 4, "single_thread={single_thread}");
        assert!(entries.iter().any(|entry| {
            entry.session_id.as_ref() == "root" && entry.usage.input_tokens == 50
        }));
        let child_entries = entries
            .iter()
            .filter(|entry| entry.session_id.as_ref() == "child")
            .collect::<Vec<_>>();
        assert_eq!(child_entries.len(), 1, "single_thread={single_thread}");
        assert_eq!(
            child_entries[0].usage.input_tokens, 300,
            "single_thread={single_thread}"
        );
    }
}

#[test]
fn fails_open_for_missing_malformed_and_unrelated_same_token_sessions() {
    let fixture = Fixture::new();
    let missing_parent = fixture.path("sessions/project-a/missing.jsonl");
    let malformed_parent = fixture.path("sessions/project-a/malformed-parent.jsonl");
    let outside_parent = fixture.write_file(
        "outside/root.jsonl",
        [
            session_line("outside", "2026-01-01T00:00:00.000Z", None),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/missing-child.jsonl",
        [
            session_line(
                "missing-child",
                "2026-01-03T00:00:00.000Z",
                Some(&missing_parent),
            ),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/outside-parent-child.jsonl",
        [
            session_line(
                "outside-parent-child",
                "2026-01-03T00:00:00.000Z",
                Some(&outside_parent),
            ),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/malformed-parent.jsonl",
        [
            "not json".to_string(),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/malformed-parent-child.jsonl",
        [
            session_line(
                "malformed-parent-child",
                "2026-01-03T00:00:00.000Z",
                Some(&malformed_parent),
            ),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/malformed-parent-grandchild.jsonl",
        [
            session_line(
                "malformed-parent-grandchild",
                "2026-01-04T00:00:00.000Z",
                Some(&fixture.path("sessions/project-a/malformed-parent-child.jsonl")),
            ),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/malformed-child.jsonl",
        [
            "not json".to_string(),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/regular-a.jsonl",
        usage_line("2026-01-02T11:00:00.000Z", 100, 10, 20, 3),
    );
    fixture.write_file(
        "sessions/project-a/regular-b.jsonl",
        usage_line("2026-01-02T11:00:00.000Z", 100, 10, 20, 3),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 8, "single_thread={single_thread}");
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.session_id.as_ref() == "missing-child")
                .count(),
            1,
            "single_thread={single_thread}"
        );
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.session_id.as_ref() == "outside-parent-child")
                .count(),
            1,
            "single_thread={single_thread}"
        );
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.session_id.as_ref() == "regular-a")
                .count(),
            1,
            "single_thread={single_thread}"
        );
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.session_id.as_ref() == "regular-b")
                .count(),
            1,
            "single_thread={single_thread}"
        );
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.session_id.as_ref() == "malformed-parent-grandchild")
                .count(),
            1,
            "single_thread={single_thread}"
        );
    }
}

#[test]
fn suppresses_fork_of_fork_copies_when_an_older_ancestor_is_missing() {
    // NOTE(2026-12-05, #2634): The root session is gone, so its fork cannot suppress what it replayed. The fork's own child still replays the fork in full, and matching it needs only the fork's records.
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    fixture.write_file(
        "store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("archived-root")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
            omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
            linked_usage_line("b1", Some("u2"), "2026-01-01T11:00:05.000Z", 200),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/--other--/2026-01-01T12-00-00-000Z_chain.jsonl",
        [
            omp_title_line(),
            omp_session_line("chain", "2026-01-01T12:00:00.000Z", Some("fork")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line("a1", Some("u1"), "2026-01-01T10:00:05.000Z", 1000),
            omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
            linked_usage_line("b1", Some("u2"), "2026-01-01T11:00:05.000Z", 200),
            omp_user_line("u3", Some("b1"), "2026-01-01T12:00:01.000Z"),
            linked_usage_line("c1", Some("u3"), "2026-01-01T12:00:05.000Z", 300),
        ]
        .join("\n"),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_store(&shared, vec![store.clone()]);

        assert_eq!(
            sessions_and_inputs(&entries),
            [("chain", 300), ("fork", 200), ("fork", 1000)],
            "single_thread={single_thread}"
        );
    }
}

#[test]
fn keeps_copied_usage_when_journal_links_cycle_or_point_outside_the_file() {
    let fixture = Fixture::new();
    let parent = fixture.path("sessions/project/agent_parent.jsonl");
    let usage = linked_usage_line("root", None, "2026-01-02T10:00:00.000Z", 12);
    let start = session_line("parent", "2026-01-02T09:00:00.000Z", None);
    fixture.write_file(&parent, [start.as_str(), &usage].join("\n"));
    for (child, next) in [("valid", "root"), ("cycle", "a"), ("broken", "missing")] {
        fixture.write_file(
            format!("sessions/project/agent_{child}.jsonl"),
            [
                session_line(child, "2026-01-02T11:00:00.000Z", Some(&parent)),
                usage.clone(),
                omp_user_line("a", Some("b"), "2026-01-02T11:01:00.000Z"),
                omp_user_line("b", Some(next), "2026-01-02T11:02:00.000Z"),
            ]
            .join("\n"),
        );
    }

    let entries = load_default(&SharedArgs::default(), fixture.path("sessions"), None);
    assert_eq!(
        sessions_and_inputs(&entries),
        [("broken", 12), ("cycle", 12), ("parent", 12)],
    );
}

#[test]
fn fails_open_for_self_referential_and_cyclic_sessions() {
    let fixture = Fixture::new();
    let self_path = fixture.path("sessions/project-a/self.jsonl");
    let cycle_a = fixture.path("sessions/project-a/cycle-a.jsonl");
    let cycle_b = fixture.path("sessions/project-a/cycle-b.jsonl");
    fixture.write_file(
        "sessions/project-a/self.jsonl",
        [
            session_line("self", "2026-01-03T00:00:00.000Z", Some(&self_path)),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/cycle-a.jsonl",
        [
            session_line("cycle-a", "2026-01-03T00:00:00.000Z", Some(&cycle_b)),
            usage_line("2026-01-02T10:00:00.000Z", 200, 20, 30, 4),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/cycle-b.jsonl",
        [
            session_line("cycle-b", "2026-01-03T00:00:00.000Z", Some(&cycle_a)),
            usage_line("2026-01-02T10:00:00.000Z", 200, 20, 30, 4),
        ]
        .join("\n"),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 3, "single_thread={single_thread}");
    }
}

#[test]
fn uses_raw_parent_stream_for_nested_forks() {
    let fixture = Fixture::new();
    let root = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
            usage_line("2026-01-02T11:00:00.000Z", 200, 20, 30, 4),
        ]
        .join("\n"),
    );
    let child = fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&root)),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
            usage_line("2026-01-02T11:00:00.000Z", 200, 20, 30, 4),
            usage_line("2026-01-03T01:00:00.000Z", 300, 30, 40, 5),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/grandchild.jsonl",
        [
            session_line("grandchild", "2026-01-04T00:00:00.000Z", Some(&child)),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
            usage_line("2026-01-02T11:00:00.000Z", 200, 20, 30, 4),
            usage_line("2026-01-03T01:00:00.000Z", 300, 30, 40, 5),
            usage_line("2026-01-04T01:00:00.000Z", 400, 40, 50, 6),
        ]
        .join("\n"),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 4, "single_thread={single_thread}");
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.session_id.as_ref() == "child")
                .count(),
            1,
            "single_thread={single_thread}"
        );
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.session_id.as_ref() == "grandchild")
                .count(),
            1,
            "single_thread={single_thread}"
        );
        assert_eq!(
            entries
                .iter()
                .find(|entry| entry.session_id.as_ref() == "grandchild")
                .unwrap()
                .usage
                .input_tokens,
            400,
            "single_thread={single_thread}"
        );
    }
}

#[test]
fn reads_only_the_header_of_a_session_last_changed_before_since() {
    let fixture = Fixture::new();
    let root = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2098-12-01T00:00:00.000Z", None),
            usage_line("2098-12-01T01:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    let child = fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2099-01-09T12:00:00.000Z", Some(&root)),
            usage_line("2098-12-01T01:00:00.000Z", 100, 10, 20, 3),
            usage_line("2099-01-09T12:00:00.000Z", 300, 30, 40, 5),
        ]
        .join("\n"),
    );
    let grandchild = fixture.write_file(
        "sessions/project-a/grandchild.jsonl",
        [
            session_line("grandchild", "2099-01-11T00:00:00.000Z", Some(&child)),
            usage_line("2098-12-01T01:00:00.000Z", 100, 10, 20, 3),
            usage_line("2099-01-09T12:00:00.000Z", 300, 30, 40, 5),
            usage_line("2099-01-11T01:00:00.000Z", 400, 40, 50, 6),
        ]
        .join("\n"),
    );
    for (file, modified) in [
        (&root, "2099-01-05T00:00:00Z"),
        (&child, "2099-01-09T12:00:00Z"),
        (&grandchild, "2099-01-11T02:00:00Z"),
    ] {
        ccusage_test_support::set_modified(file, ccusage_test_support::instant(modified));
    }
    let shared = SharedArgs {
        mode: CostMode::Display,
        since: Some("20990110".parse().unwrap()),
        timezone: Some(ccusage_core::cli::ReportTimezone::UTC),
        clock: ccusage_core::cli::ReportClock::Fixed(
            ccusage_test_support::instant("2099-12-31T00:00:00Z").into(),
        ),
        ..SharedArgs::default()
    };

    let entries = load_default(&shared, fixture.path("sessions"), None);

    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.session_id.as_ref(), entry.usage.input_tokens))
            .collect::<Vec<_>>(),
        [("child", 100), ("child", 300), ("grandchild", 400)]
    );
}

#[test]
fn compares_every_effective_usage_field_before_suppressing_replay() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line_with_model_and_total(
                "2026-01-02T10:00:00.000Z",
                "gpt-5",
                10,
                20,
                30,
                40,
                100,
            ),
        ]
        .join("\n"),
    );
    let variants = [
        ("input", "gpt-5", 11, 20, 30, 40, 101),
        ("output", "gpt-5", 10, 21, 30, 40, 101),
        ("cache-read", "gpt-5", 10, 20, 31, 40, 101),
        ("cache-write", "gpt-5", 10, 20, 30, 41, 101),
        ("model", "gpt-5-mini", 10, 20, 30, 40, 100),
        ("total-fallback", "gpt-5", 10, 20, 30, 40, 110),
    ];
    for (name, model, input, output, cache_read, cache_write, total_tokens) in variants {
        fixture.write_file(
            format!("sessions/project-a/child-{name}.jsonl"),
            [
                session_line(name, "2026-01-03T00:00:00.000Z", Some(&parent)),
                usage_line_with_model_and_total(
                    "2026-01-02T10:00:00.000Z",
                    model,
                    input,
                    output,
                    cache_read,
                    cache_write,
                    total_tokens,
                ),
                usage_line("2026-01-03T01:00:00.000Z", 1, 2, 3, 4),
            ]
            .join("\n"),
        );
    }

    let shared = SharedArgs {
        mode: CostMode::Display,
        single_thread: false,
        ..SharedArgs::default()
    };
    let entries = load_default(&shared, fixture.path("sessions"), None);

    assert_eq!(entries.len(), 1 + variants.len() * 2);
    for (name, ..) in variants {
        let session_id = format!("child-{name}");
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.session_id.as_ref() == session_id)
                .count(),
            2,
            "variant={name}"
        );
    }
}

#[test]
fn keeps_child_usage_when_display_cost_differs() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line_with_display_cost("2026-01-02T10:00:00.000Z", 1.0),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            usage_line_with_display_cost("2026-01-02T10:00:00.000Z", 2.0),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 2, "mode={mode:?}");
        assert_eq!(
            entries
                .iter()
                .find(|entry| entry.session_id.as_ref() == "child")
                .unwrap()
                .cost,
            2.0,
            "mode={mode:?}"
        );
    }
}

#[test]
fn ignores_stored_display_cost_when_calculating_replay_identity() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line_with_display_cost("2026-01-02T10:00:00.000Z", 1.0),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            usage_line_with_display_cost("2026-01-02T10:00:00.000Z", 2.0),
        ]
        .join("\n"),
    );
    let shared = SharedArgs {
        mode: CostMode::Calculate,
        ..SharedArgs::default()
    };
    let entries = load_default(&shared, fixture.path("sessions"), None);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].session_id.as_ref(), "root");
}

#[test]
fn treats_signed_zero_display_costs_as_equal_replay_identity() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line_with_display_cost("2026-01-02T10:00:00.000Z", 0.0),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            usage_line_with_display_cost("2026-01-02T10:00:00.000Z", -0.0),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 1, "mode={mode:?}");
        assert_eq!(entries[0].session_id.as_ref(), "root", "mode={mode:?}");
    }
}

#[test]
fn treats_missing_and_zero_display_costs_as_equal_replay_identity() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line_with_model_and_total(
                "2026-01-02T10:00:00.000Z",
                "gpt-5",
                10,
                20,
                30,
                40,
                100,
            ),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            usage_line_with_display_cost("2026-01-02T10:00:00.000Z", 0.0),
        ]
        .join("\n"),
    );
    let shared = SharedArgs {
        mode: CostMode::Display,
        ..SharedArgs::default()
    };
    let entries = load_default(&shared, fixture.path("sessions"), None);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].session_id.as_ref(), "root");
}

#[test]
fn dedupes_replay_when_raw_total_underreports_billable_usage() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line_with_model_and_total(
                "2026-01-02T10:00:00.000Z",
                "gpt-5",
                10,
                20,
                30,
                40,
                100,
            ),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            usage_line_with_model_and_total(
                "2026-01-02T10:00:00.000Z",
                "gpt-5",
                10,
                20,
                30,
                40,
                99,
            ),
            usage_line("2026-01-03T01:00:00.000Z", 1, 2, 3, 4),
        ]
        .join("\n"),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 2, "single_thread={single_thread}");
        let child_entries = entries
            .iter()
            .filter(|entry| entry.session_id.as_ref() == "child")
            .collect::<Vec<_>>();
        assert_eq!(child_entries.len(), 1, "single_thread={single_thread}");
        assert_eq!(
            child_entries[0].usage.input_tokens, 1,
            "single_thread={single_thread}"
        );
    }
}

#[test]
fn matches_parent_files_across_multiple_paths_of_one_named_store() {
    let fixture = Fixture::new();
    let first_store = fixture.create_dir_all("first");
    let second_store = fixture.create_dir_all("second");
    let parent = fixture.write_file(
        "first/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "second/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
            usage_line("2026-01-03T01:00:00.000Z", 50, 5, 6, 1),
        ]
        .join("\n"),
    );

    let shared = SharedArgs {
        mode: CostMode::Display,
        single_thread: false,
        ..SharedArgs::default()
    };
    let entries = load_store(&shared, vec![first_store, second_store]);

    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.session_id.as_ref() == "child")
            .count(),
        1
    );
    assert_eq!(entries[1].model.as_deref(), Some("[omp] gpt-5"));
}

#[test]
fn skips_subagent_artifact_transcripts_but_keeps_fresh_context_child_sessions() {
    let fixture = Fixture::new();
    fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/root/subagent-artifacts/run1_agent_0_transcript.jsonl",
        usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
    );
    fixture.write_file(
        "sessions/project-a/subagent-artifacts/other_transcript.jsonl",
        usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
    );
    fixture.write_file(
        "sessions/project-a/root/run-abc/run-0/session.jsonl",
        usage_line("2026-01-03T01:00:00.000Z", 50, 5, 6, 1),
    );

    for single_thread in [true, false] {
        let shared = SharedArgs {
            mode: CostMode::Display,
            single_thread,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);

        assert_eq!(entries.len(), 2, "single_thread={single_thread}");
        assert!(
            entries.iter().any(|entry| entry.usage.input_tokens == 100),
            "single_thread={single_thread}"
        );
        assert!(
            entries.iter().any(|entry| entry.usage.input_tokens == 50),
            "single_thread={single_thread}"
        );
        assert!(
            !entries
                .iter()
                .any(|entry| entry.session_id.as_ref().contains("transcript")),
            "single_thread={single_thread}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_store_charges_a_linked_transcript_to_its_ordinary_root_once() {
    use std::os::unix::fs::symlink;

    let shared = SharedArgs::default();
    for directory in [false, true] {
        let fixture = Fixture::new();
        let log = fixture.write_file(
            "primary/project-a/session.jsonl",
            usage_line("2026-01-02T10:00:00.000Z", 100, 1, 0, 0),
        );
        let primary = fixture.path("primary");
        let other = fixture.create_dir_all("other");
        if directory {
            symlink(log.parent().unwrap(), other.join("project-b")).unwrap();
        } else {
            symlink(&log, other.join("alias.jsonl")).unwrap();
        }
        for roots in [[&primary, &other], [&other, &primary]] {
            let list = format!("{},{}", roots[0].display(), roots[1].display());
            for entries in [
                load_default(&shared, list.into(), None),
                load_store(&shared, roots.map(Clone::clone).into()),
            ] {
                assert_eq!(entries.len(), 1, "roots={roots:?}, directory={directory}");
                assert_eq!(entries[0].usage.input_tokens, 100);
                assert_eq!(&*entries[0].project, "project-a");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn configured_root_aliases_remain_available_for_absolute_fork_references() {
    let fixture = Fixture::new();
    let agent = fixture.create_dir_all("real");
    let sessions = fixture.create_dir_all("real/sessions");
    let alias = fixture.path("alias");
    std::os::unix::fs::symlink(&agent, &alias).unwrap();
    let replay = usage_line("2026-01-02T10:00:00.000Z", 100, 10, 0, 0);
    fixture.write_file(
        "real/sessions/parent.jsonl",
        [
            session_line("parent", "2026-01-01T00:00:00.000Z", None),
            replay.clone(),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "real/sessions/child.jsonl",
        [
            session_line(
                "child",
                "2026-01-03T00:00:00.000Z",
                Some(&alias.join("sessions/parent.jsonl")),
            ),
            replay,
            usage_line("2026-01-04T00:00:00.000Z", 200, 10, 0, 0),
        ]
        .join("\n"),
    );

    let linked = alias.join("sessions");
    for roots in [
        vec![&sessions, &linked],
        vec![&linked, &sessions],
        vec![&sessions],
    ] {
        let paths = roots
            .iter()
            .map(|root| root.display().to_string())
            .collect::<Vec<_>>()
            .join(",");
        let agents = roots
            .iter()
            .map(|root| root.parent().unwrap().display().to_string())
            .collect::<Vec<_>>()
            .join(",");
        for dirs in [
            paths::paths(Some(&paths), None).unwrap(),
            paths::paths(None, Some(&agents)).unwrap(),
            paths::named_store_paths(&paths).unwrap(),
        ] {
            let store = StoreFiles::discover(dirs.clone(), &Diagnostics::new("omp"));
            assert_eq!(store.files.len(), 2);
            assert!(
                store.files.iter().all(|path| path.starts_with(&sessions)),
                "{paths}"
            );
            let entries = load_store(&SharedArgs::default(), dirs);
            let input: u64 = entries.iter().map(|entry| entry.usage.input_tokens).sum();
            assert_eq!(
                input,
                if roots.len() == 2 { 300 } else { 400 },
                "paths={paths}"
            );
        }
    }
}

#[test]
fn a_working_directory_match_must_agree_with_each_child_location() {
    let store = StoreFiles::discover(Vec::new(), &Diagnostics::new("pi"));
    let parent = Path::new("parent.jsonl");
    let child = Path::new("other/child.jsonl");
    let other = store.replay_path(Path::new("other/parent.jsonl"));
    let same = Path::new("child.jsonl");
    let mut paths = ReplayPaths::new(&store);
    paths.by_path = HashMap::from([(store.replay_path(parent), 0), (other.clone(), 1)]);
    for routes in [[child, same], [same, child]] {
        assert_eq!(
            paths.resolve_parent(parent, routes.into_iter()),
            ParentMatch::Ambiguous
        );
    }
    paths.by_path.insert(other, 0);
    assert_eq!(
        paths.resolve_parent(parent, [child].into_iter()),
        ParentMatch::Unique(0)
    );
}

#[cfg(unix)]
#[test]
fn relative_fork_parents_use_all_discovered_child_locations() {
    for hard_link in [true, false] {
        let fixture = Fixture::new();
        let left = fixture.create_dir_all("left");
        let right = fixture.create_dir_all("right");
        let replay = usage_line("2026-01-02T10:00:00.000Z", 100, 10, 0, 0);
        let parent = [
            session_line("parent", "2026-01-01T00:00:00.000Z", None),
            replay.clone(),
        ]
        .join("\n");
        fixture.write_file("left/parent.jsonl", &parent);
        let child = [
            session_line(
                "child",
                "2026-01-03T00:00:00.000Z",
                Some(Path::new("parent.jsonl")),
            ),
            replay,
            usage_line("2026-01-04T00:00:00.000Z", 200, 10, 0, 0),
        ]
        .join("\n");
        if hard_link {
            let file = fixture.write_file("left/child.jsonl", &child);
            std::fs::hard_link(file, right.join("child.jsonl")).unwrap();
        } else {
            let file = fixture.write_file("right/child.jsonl", &child);
            std::os::unix::fs::symlink(file, left.join("child.jsonl")).unwrap();
        }
        for ambiguous in [false, true] {
            if ambiguous {
                fixture.write_file(
                    "right/parent.jsonl",
                    [
                        session_line("other", "2026-01-01T00:00:00.000Z", None),
                        usage_line("2026-01-02T09:00:00.000Z", 75, 8, 0, 0),
                    ]
                    .join("\n"),
                );
            }
            for roots in [[&left, &right], [&right, &left]] {
                let entries = load_store(&SharedArgs::default(), roots.map(Clone::clone).into());
                let input: u64 = entries.iter().map(|entry| entry.usage.input_tokens).sum();
                assert_eq!(
                    input,
                    if ambiguous { 475 } else { 300 },
                    "roots={roots:?}, hard_link={hard_link}, ambiguous={ambiguous}"
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn a_link_back_to_the_child_directory_cannot_supply_a_relative_parent() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let dir = fixture.create_dir_all("store/work");
    let middle = fixture.create_dir_all("other");
    symlink(&middle, dir.join("next")).unwrap();
    symlink(&dir, middle.join("back")).unwrap();
    let replay = usage_line("2026-01-02T10:00:00.000Z", 100, 10, 0, 0);
    fixture.write_file(
        "store/work/parent.jsonl",
        [
            session_line("parent", "2026-01-01T00:00:00.000Z", None),
            replay.clone(),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/work/child.jsonl",
        [
            session_line(
                "child",
                "2026-01-03T00:00:00.000Z",
                Some(Path::new("../../parent.jsonl")),
            ),
            replay,
        ]
        .join("\n"),
    );
    let entries = load_store(&SharedArgs::default(), vec![fixture.path("store")]);
    assert_eq!(entries.len(), 2);
}

#[cfg(unix)]
#[test]
fn relative_parents_can_reach_either_side_of_nested_directory_links() {
    use std::os::unix::fs::symlink;

    for (owner, other) in [("a", "b"), ("b", "a")] {
        let fixture = Fixture::new();
        let root = fixture.create_dir_all("sessions");
        let first = fixture.create_dir_all("external/first");
        let second = fixture.create_dir_all("external/second");
        for dir in ["a", "b"] {
            let dir = fixture.create_dir_all(format!("sessions/{dir}"));
            symlink(&first, dir.join("link")).unwrap();
        }
        symlink(&second, first.join("next")).unwrap();
        symlink(&first, second.join("back")).unwrap();
        let replay = usage_line("2026-01-02T10:00:00.000Z", 100, 10, 0, 0);
        fixture.write_file(
            format!("sessions/{owner}/parent.jsonl"),
            [
                session_line("parent", "2026-01-01T00:00:00.000Z", None),
                replay.clone(),
            ]
            .join("\n"),
        );
        fixture.write_file(
            "external/second/child.jsonl",
            [
                session_line(
                    "child",
                    "2026-01-03T00:00:00.000Z",
                    Some(Path::new("../../parent.jsonl")),
                ),
                replay,
                usage_line("2026-01-04T00:00:00.000Z", 200, 10, 0, 0),
            ]
            .join("\n"),
        );
        let total = || {
            load_store(&SharedArgs::default(), vec![root.clone()])
                .iter()
                .map(|entry| entry.usage.input_tokens)
                .sum::<u64>()
        };
        assert_eq!(total(), 300, "sole parent in {owner}");
        fixture.write_file(
            format!("sessions/{other}/parent.jsonl"),
            [
                session_line("other", "2026-01-01T00:00:00.000Z", None),
                usage_line("2026-01-02T09:00:00.000Z", 75, 8, 0, 0),
            ]
            .join("\n"),
        );
        assert_eq!(total(), 475, "conflicting parent in {other}");
    }
}

#[cfg(unix)]
#[test]
fn replay_resolves_nested_directory_aliases_under_an_unvisited_spelling() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let root = fixture.create_dir_all("sessions");
    let direct = fixture.create_dir_all("sessions/real");
    let nested = fixture.create_dir_all("external");
    symlink(&direct, root.join("alias")).unwrap();
    symlink(&nested, direct.join("next")).unwrap();
    symlink(&root, direct.join("back")).unwrap();
    let replay = usage_line("2026-01-02T10:00:00.000Z", 100, 10, 0, 0);
    fixture.write_file(
        "external/parent.jsonl",
        [
            session_line("parent", "2026-01-01T00:00:00.000Z", None),
            replay.clone(),
        ]
        .join("\n"),
    );
    for reference in [
        "alias/next/parent.jsonl",
        "unused/../alias/./next/parent.jsonl",
        "alias/back/alias/next/parent.jsonl",
    ] {
        fixture.write_file(
            "sessions/child.jsonl",
            [
                session_line(
                    "child",
                    "2026-01-03T00:00:00.000Z",
                    Some(&root.join(reference)),
                ),
                replay.clone(),
                usage_line("2026-01-04T00:00:00.000Z", 200, 10, 0, 0),
            ]
            .join("\n"),
        );
        let entries = load_store(&SharedArgs::default(), vec![root.clone()]);
        let input: u64 = entries.iter().map(|entry| entry.usage.input_tokens).sum();
        assert_eq!(input, 300, "reference={reference:?}");
    }
}

#[cfg(unix)]
#[test]
fn hard_links_keep_the_ordinary_roots_project_in_both_orders() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let root = fixture.create_dir_all("ordinary");
    let file = fixture.write_file(
        "ordinary/original/session.jsonl",
        usage_line("2026-01-01T10:00:00Z", 100, 10, 0, 0),
    );
    let alias = fixture
        .create_dir_all("external/alias")
        .join("session.jsonl");
    std::fs::hard_link(&file, &alias).unwrap();
    let linked = fixture.path("linked");
    symlink(fixture.path("external"), &linked).unwrap();
    for roots in [[&linked, &root], [&root, &linked]] {
        let entries = load_store(&SharedArgs::default(), roots.map(Clone::clone).into());
        assert_eq!(entries.len(), 1);
        assert_eq!(&*entries[0].project, "original");
    }
}

#[cfg(unix)]
#[test]
fn hard_linked_parents_keep_one_owner_and_all_replay_paths() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let left = fixture.create_dir_all("left");
    let right = fixture.create_dir_all("right");
    let replay = usage_line("2026-01-02T10:00:00.000Z", 100, 10, 0, 0);
    let parent = fixture.write_file(
        "left/project-a/parent.jsonl",
        [
            session_line("parent", "2026-01-01T00:00:00.000Z", None),
            replay.clone(),
        ]
        .join("\n"),
    );
    let alias = fixture.create_dir_all("right/project-b").join("copy.jsonl");
    std::fs::hard_link(&parent, &alias).unwrap();
    let via_link = left.join("linked.jsonl");
    symlink(&alias, &via_link).unwrap();
    for (reference, expected) in [
        (parent, 300),
        (alias, 300),
        (via_link, 300),
        (PathBuf::from("parent"), 300),
        (PathBuf::from("unknown"), 400),
    ] {
        fixture.write_file(
            "right/child.jsonl",
            [
                session_line("child", "2026-01-03T00:00:00.000Z", Some(&reference)),
                replay.clone(),
                usage_line("2026-01-04T00:00:00.000Z", 200, 10, 0, 0),
            ]
            .join("\n"),
        );
        for roots in [[&left, &right], [&right, &left]] {
            let entries = load_store(&SharedArgs::default(), roots.map(Clone::clone).into());
            let input: u64 = entries.iter().map(|entry| entry.usage.input_tokens).sum();
            assert_eq!(input, expected, "roots={roots:?}, reference={reference:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn replay_matches_the_parent_when_discovery_keeps_a_different_route() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let root = fixture.create_dir_all("sessions");
    let replay = usage_line("2026-01-02T10:00:00.000Z", 100, 10, 0, 0);
    let parent = fixture.write_file(
        "external/parent.jsonl",
        [
            session_line("parent", "2026-01-01T00:00:00.000Z", None),
            replay.clone(),
        ]
        .join("\n"),
    );
    let alias = root.join("a.jsonl");
    symlink(&parent, &alias).unwrap();
    symlink("external", fixture.path("public")).unwrap();
    symlink("../public/parent.jsonl", root.join("other.jsonl")).unwrap();
    symlink(fixture.path("external"), root.join("z-run")).unwrap();
    symlink(fixture.path("external"), root.join("zz")).unwrap();

    for (reference, expected) in [
        (alias, 300),
        (parent, 300),
        (fixture.path("public/parent.jsonl"), 300),
        (PathBuf::from("../a.jsonl"), 300),
        (PathBuf::from("../zz/parent.jsonl"), 300),
        (PathBuf::from("../unknown.jsonl"), 400),
    ] {
        fixture.write_file(
            "external/child.jsonl",
            [
                session_line("child", "2026-01-03T00:00:00.000Z", Some(&reference)),
                replay.clone(),
                usage_line("2026-01-04T00:00:00.000Z", 200, 10, 0, 0),
            ]
            .join("\n"),
        );
        let shared = SharedArgs::default();
        for entries in [
            load_default(&shared, root.clone(), None),
            load_store(&shared, vec![root.clone()]),
        ] {
            let input: u64 = entries.iter().map(|entry| entry.usage.input_tokens).sum();
            assert_eq!(input, expected, "reference={reference:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_linked_store_root_cannot_expose_a_debug_directory() {
    for suffix in ["", "nested"] {
        let fixture = Fixture::new();
        let debug = fixture.create_dir_all("external/subagent-artifacts");
        let alias = fixture.path("store");
        std::os::unix::fs::symlink(&debug, &alias).unwrap();
        fixture.write_file(
            Path::new("external/subagent-artifacts")
                .join(suffix)
                .join("debug.jsonl"),
            usage_line("2026-01-02T10:00:00.000Z", 400, 1, 0, 0),
        );
        let shared = SharedArgs::default();
        let root = alias.join(suffix);
        assert!(load_default(&shared, root.clone(), None).is_empty());
        assert!(load_store(&shared, vec![root.clone()]).is_empty());
        fixture.write_file(
            "primary/usage.jsonl",
            usage_line("2026-01-02T11:00:00.000Z", 100, 1, 0, 0),
        );
        let primary = fixture.path("primary-link");
        std::os::unix::fs::symlink(fixture.path("primary"), &primary).unwrap();
        for dirs in [[&root, &primary], [&primary, &root]] {
            let entries = load_store(&shared, dirs.map(Clone::clone).into());
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].usage.input_tokens, 100);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_linked_session_directory_takes_precedence_over_debug_aliases() {
    use std::os::unix::fs::symlink;

    for directory in [true, false] {
        for name in ["run-abc", "z-run"] {
            let fixture = Fixture::new();
            fixture.write_file(
                "external/primary/session.jsonl",
                usage_line("2026-01-02T10:00:00.000Z", 100, 1, 0, 0),
            );
            let project = fixture.create_dir_all("sessions/project");
            let primary = fixture.path("external/primary");
            symlink(&primary, project.join(name)).unwrap();
            let ignored = project.join("subagent-artifacts");
            if directory {
                symlink(&primary, ignored).unwrap();
            } else {
                std::fs::create_dir(&ignored).unwrap();
                symlink(primary.join("session.jsonl"), ignored.join("copy.jsonl")).unwrap();
            }
            let shared = SharedArgs::default();
            for entries in [
                load_default(&shared, fixture.path("sessions"), None),
                load_store(&shared, vec![fixture.path("sessions")]),
            ] {
                assert_eq!(entries.len(), 1, "directory={directory}, route={name}");
                assert_eq!(entries[0].usage.input_tokens, 100);
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn ignored_links_own_debug_transcripts_before_other_links_in_either_order() {
    use std::os::unix::fs::symlink;

    for directory in [true, false] {
        for name in ["a", "z"] {
            let fixture = Fixture::new();
            let debug = "external/debug.jsonl";
            fixture.write_file(debug, usage_line("2026-01-02T10:00:00.000Z", 400, 1, 0, 0));
            fixture.write_file(
                "sessions/project/primary.jsonl",
                usage_line("2026-01-03T10:00:00.000Z", 100, 1, 0, 0),
            );
            let link = format!("sessions/project/{name}.jsonl");
            symlink(fixture.path(debug), fixture.path(&link)).unwrap();
            let ignored = fixture.path("sessions/project/subagent-artifacts");
            if directory {
                symlink(fixture.path("external"), ignored).unwrap();
            } else {
                std::fs::create_dir(&ignored).unwrap();
                symlink(fixture.path(debug), ignored.join("debug.jsonl")).unwrap();
                symlink(
                    fixture.path("sessions/project/primary.jsonl"),
                    ignored.join("copy.jsonl"),
                )
                .unwrap();
            }
            let shared = SharedArgs::default();
            for entries in [
                load_default(&shared, fixture.path("sessions"), None),
                load_store(&shared, vec![fixture.path("sessions")]),
            ] {
                assert_eq!(entries.len(), 1, "directory={directory}, alias={name}");
                assert_eq!(entries[0].usage.input_tokens, 100);
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn a_link_outside_the_artifacts_directory_cannot_reintroduce_debug_usage() {
    let fixture = Fixture::new();
    let debug = "sessions/project/subagent-artifacts/debug.jsonl";
    fixture.write_file(
        debug,
        usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
    );
    std::os::unix::fs::symlink(
        fixture.path(debug),
        fixture.path("sessions/project/alias.jsonl"),
    )
    .unwrap();
    let shared = SharedArgs::default();
    assert!(load_default(&shared, fixture.path("sessions"), None).is_empty());
    assert!(load_store(&shared, vec![fixture.path("sessions")]).is_empty());
}

#[test]
fn skips_subagent_artifact_transcripts_for_named_stores() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    fixture.write_file(
        "store/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/project-a/root/subagent-artifacts/run1_agent_0_transcript.jsonl",
        usage_line("2026-01-02T10:00:00.000Z", 100, 10, 20, 3),
    );

    let shared = SharedArgs {
        mode: CostMode::Display,
        single_thread: false,
        ..SharedArgs::default()
    };
    let entries = load_store(&shared, vec![store]);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].usage.input_tokens, 100);
}

#[test]
fn detects_subagent_artifact_path_segments() {
    assert!(is_subagent_artifact_transcript(Path::new(
        "sessions/project-a/root/subagent-artifacts/run1_agent_0_transcript.jsonl"
    )));
    assert!(!is_subagent_artifact_transcript(Path::new(
        "sessions/project-a/root/run-abc/run-0/session.jsonl"
    )));
    assert!(!is_subagent_artifact_transcript(Path::new(
        "sessions/project-a/root.jsonl"
    )));
}

#[derive(Clone, Copy, Debug)]
enum SideUsage {
    OmpModelUsage,
    PiUsageEntry,
    ToolResult,
    Compaction,
    BranchSummary,
}

const SIDE_USAGE_CARRIERS: [SideUsage; 5] = [
    SideUsage::OmpModelUsage,
    SideUsage::PiUsageEntry,
    SideUsage::ToolResult,
    SideUsage::Compaction,
    SideUsage::BranchSummary,
];

fn linked_side_usage_line(
    carrier: SideUsage,
    id: &str,
    parent_id: &str,
    timestamp: &str,
    input: u64,
    display_cost: f64,
) -> String {
    let usage = json!({
        "input": input,
        "output": 5,
        "cacheRead": 0,
        "cacheWrite": 0,
        "totalTokens": input + 5,
        "cost": {"total": display_cost},
    });
    let mut line = match carrier {
        SideUsage::OmpModelUsage => json!({
            "type": "model_usage",
            "purpose": "title",
            "role": "tiny",
            "api": "openai-responses",
            "provider": "openai",
            "model": "gpt-5-mini",
            "stopReason": "stop",
        }),
        SideUsage::PiUsageEntry => json!({
            "type": "usage",
            "kind": "cache_warm",
            "provider": "openai",
            "model": "gpt-5-mini",
        }),
        SideUsage::ToolResult => json!({
            "type": "message",
            "message": {
                "role": "toolResult",
                "toolCallId": "call-1",
                "toolName": "advisor",
                "content": [],
                "isError": false,
            },
        }),
        SideUsage::Compaction => json!({
            "type": "compaction",
            "summary": "compacted",
            "firstKeptEntryId": parent_id,
            "tokensBefore": 1000,
        }),
        SideUsage::BranchSummary => json!({
            "type": "branch_summary",
            "fromId": parent_id,
            "summary": "abandoned",
        }),
    };
    line["id"] = json!(id);
    line["parentId"] = json!(parent_id);
    line["timestamp"] = json!(timestamp);
    match carrier {
        SideUsage::ToolResult => line["message"]["usage"] = usage,
        SideUsage::OmpModelUsage
        | SideUsage::PiUsageEntry
        | SideUsage::Compaction
        | SideUsage::BranchSummary => line["usage"] = usage,
    }
    line.to_string()
}

fn omp_parent_with_side_usage(carrier: SideUsage, cost: f64) -> [String; 5] {
    [
        omp_title_line(),
        omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
        omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
        linked_usage_line_with_cost(
            "a1",
            Some("u1"),
            "2026-01-01T10:00:05.000Z",
            1000,
            Some(cost * 2.0),
        ),
        linked_side_usage_line(carrier, "m1", "u1", "2026-01-01T10:00:06.000Z", 50, cost),
    ]
}

#[test]
fn counts_side_usage_beside_assistant_messages_and_skips_its_fork_copies() {
    for carrier in SIDE_USAGE_CARRIERS {
        let fixture = Fixture::new();
        let store = fixture.create_dir_all("store");
        let parent = omp_parent_with_side_usage(carrier, 0.25);
        fixture.write_file(
            "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
            parent.join("\n"),
        );
        fixture.write_file(
            "store/--other--/2026-01-01T11-00-00-000Z_fork.jsonl",
            [
                omp_title_line(),
                omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
                parent[2].clone(),
                parent[3].clone(),
                parent[4].clone(),
                omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
                linked_side_usage_line(carrier, "m2", "u2", "2026-01-01T11:00:02.000Z", 60, 0.125),
                linked_usage_line_with_cost(
                    "b1",
                    Some("u2"),
                    "2026-01-01T11:00:05.000Z",
                    200,
                    Some(0.5),
                ),
            ]
            .join("\n"),
        );
        let mut tan_header = omp_session_value("tan", "2026-01-01T12:00:00.000Z", Some("parent"));
        tan_header["inheritedThroughEntryId"] = json!("m1");
        let zeroed = omp_parent_with_side_usage(carrier, 0.0);
        fixture.write_file(
            "store/--work--/2026-01-01T10-00-00-000Z_parent/tan.jsonl",
            [
                omp_title_line(),
                tan_header.to_string(),
                zeroed[2].clone(),
                zeroed[3].clone(),
                zeroed[4].clone(),
                omp_user_line("u3", Some("m1"), "2026-01-01T12:00:01.000Z"),
                linked_side_usage_line(carrier, "m3", "u3", "2026-01-01T12:00:02.000Z", 70, 0.0625),
            ]
            .join("\n"),
        );

        for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
            for single_thread in [true, false] {
                let shared = SharedArgs {
                    mode,
                    single_thread,
                    ..SharedArgs::default()
                };
                let stores = [
                    ("pi", load_default(&shared, store.clone(), None)),
                    ("omp", load_store(&shared, vec![store.clone()])),
                ];
                for (store_name, entries) in stores {
                    assert_eq!(
                        sessions_and_inputs(&entries),
                        [
                            ("fork", 60),
                            ("fork", 200),
                            ("parent", 50),
                            ("parent", 1000),
                            ("tan", 70),
                        ],
                        "carrier={carrier:?} store={store_name} mode={mode:?} single_thread={single_thread}"
                    );
                }
            }
        }
    }
}

#[test]
fn skips_a_pi_fork_of_a_branch_the_parent_has_since_left() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            linked_usage_line("a", None, "2026-01-02T10:00:00.000Z", 100),
            linked_side_usage_line(
                SideUsage::PiUsageEntry,
                "x",
                "a",
                "2026-01-02T11:00:00.000Z",
                50,
                0.01,
            ),
            linked_usage_line("y", Some("a"), "2026-01-02T12:00:00.000Z", 300),
            linked_side_usage_line(
                SideUsage::PiUsageEntry,
                "s",
                "y",
                "2026-01-02T12:30:00.000Z",
                60,
                0.02,
            ),
            linked_usage_line("z", Some("x"), "2026-01-02T13:00:00.000Z", 400),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            linked_usage_line("a", None, "2026-01-02T10:00:00.000Z", 100),
            linked_usage_line("y", Some("a"), "2026-01-02T12:00:00.000Z", 300),
            linked_side_usage_line(
                SideUsage::PiUsageEntry,
                "s",
                "y",
                "2026-01-02T12:30:00.000Z",
                60,
                0.02,
            ),
            linked_usage_line("child-only", Some("s"), "2026-01-03T01:00:00.000Z", 500),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        for single_thread in [true, false] {
            let shared = SharedArgs {
                mode,
                single_thread,
                ..SharedArgs::default()
            };
            assert_eq!(
                sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
                [
                    ("child", 500),
                    ("root", 50),
                    ("root", 60),
                    ("root", 100),
                    ("root", 300),
                    ("root", 400),
                ],
                "mode={mode:?} single_thread={single_thread}"
            );
        }
    }
}

#[test]
fn counts_identical_usage_entries_written_in_the_same_millisecond() {
    let fixture = Fixture::new();
    let timestamp = "2026-01-02T10:00:00.000Z";
    fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            linked_usage_line("a", None, "2026-01-02T09:00:00.000Z", 100),
            linked_side_usage_line(SideUsage::PiUsageEntry, "w1", "a", timestamp, 50, 0.01),
            linked_side_usage_line(SideUsage::PiUsageEntry, "w2", "w1", timestamp, 50, 0.01),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [("root", 50), ("root", 50), ("root", 100)],
            "mode={mode:?}"
        );
    }
}

#[test]
fn collapses_identical_usage_without_entry_ids() {
    let fixture = Fixture::new();
    let timestamp = "2026-01-02T10:00:00.000Z";
    fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            usage_line(timestamp, 50, 5, 0, 0),
            usage_line(timestamp, 50, 5, 0, 0),
        ]
        .join("\n"),
    );

    let entries = load_default(&SharedArgs::default(), fixture.path("sessions"), None);

    assert_eq!(sessions_and_inputs(&entries), [("root", 50)]);
}

#[test]
fn dedupes_a_migrated_copy_with_entry_ids_against_its_copy_without_them() {
    let fixture = Fixture::new();
    let timestamp = "2026-01-02T10:00:00.000Z";
    let with_id = |id: &str, parent: Option<&str>| {
        let mut line: serde_json::Value =
            serde_json::from_str(&usage_line(timestamp, 50, 5, 0, 0)).unwrap();
        line["id"] = json!(id);
        line["parentId"] = json!(parent);
        line.to_string()
    };
    fixture.write_file(
        "sessions/project-a/2026-01-02T09-00-00-000Z_shared.jsonl",
        [
            session_line("shared", "2026-01-02T09:00:00.000Z", None),
            usage_line(timestamp, 50, 5, 0, 0),
            usage_line("2026-01-02T11:00:00.000Z", 70, 5, 0, 0),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/2026-01-02T12-00-00-000Z_shared.jsonl",
        [
            session_line("shared", "2026-01-02T09:00:00.000Z", None),
            with_id("e1", None),
            usage_line("2026-01-02T11:00:00.000Z", 70, 5, 0, 0),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-b/2026-01-02T09-00-00-000Z_split.jsonl",
        [
            session_line("split", "2026-01-02T09:00:00.000Z", None),
            usage_line(timestamp, 50, 5, 0, 0),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-b/2026-01-02T12-00-00-000Z_split.jsonl",
        [
            session_line("split", "2026-01-02T09:00:00.000Z", None),
            with_id("s1", None),
            with_id("s2", Some("s1")),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [("shared", 50), ("shared", 70), ("split", 50), ("split", 50)],
            "mode={mode:?}"
        );
    }
}

#[test]
fn keeps_a_distinct_call_without_an_entry_id_beside_a_migrated_copy_of_its_journal() {
    let fixture = Fixture::new();
    let timestamp = "2026-01-02T10:00:00.000Z";
    let with_id = |id: &str, parent: Option<&str>| {
        let mut line: serde_json::Value =
            serde_json::from_str(&usage_line(timestamp, 50, 5, 0, 0)).unwrap();
        line["id"] = json!(id);
        line["parentId"] = json!(parent);
        line.to_string()
    };
    let write_session = |project: &str, session: &str, older: &[String], newer: &[String]| {
        for (file, lines) in [
            ("2026-01-02T09-00-00-000Z", older),
            ("2026-01-02T12-00-00-000Z", newer),
        ] {
            fixture.write_file(
                format!("sessions/{project}/{file}_{session}.jsonl"),
                [session_line(session, "2026-01-02T09:00:00.000Z", None)]
                    .into_iter()
                    .chain(lines.iter().cloned())
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
    };
    let without_id = usage_line(timestamp, 50, 5, 0, 0);
    write_session(
        "project-a",
        "partial",
        &[with_id("e1", None), without_id.clone()],
        &[with_id("e1", None)],
    );
    write_session(
        "project-b",
        "migrated",
        &[with_id("e1", None), without_id.clone()],
        &[with_id("e1", None), with_id("e2", Some("e1"))],
    );
    write_session("project-c", "legacy", &[without_id], &[with_id("x1", None)]);

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [
                ("legacy", 50),
                ("migrated", 50),
                ("migrated", 50),
                ("partial", 50),
                ("partial", 50),
            ],
            "mode={mode:?}"
        );
    }
}

#[test]
fn compares_anonymous_calls_against_the_union_of_ids_across_journal_copies() {
    let fixture = Fixture::new();
    let timestamp = "2026-01-02T10:00:00.000Z";
    let anonymous = usage_line(timestamp, 50, 10, 20, 3);
    let a = linked_usage_line("a", None, timestamp, 50);
    let b = linked_usage_line("b", None, timestamp, 50);
    let (a, b, anonymous) = (a.as_str(), b.as_str(), anonymous.as_str());
    for (session, tail) in [("split", a), ("complete", b)] {
        for (file, lines) in [
            ("older", [a, anonymous, a].join("\n")),
            ("middle", [b, anonymous].join("\n")),
            ("newer", [a, anonymous, tail, anonymous].join("\n")),
        ] {
            fixture.write_file(format!("sessions/project/{file}_{session}.jsonl"), lines);
        }
    }
    let entries = load_default(&SharedArgs::default(), fixture.path("sessions"), None);
    assert_eq!(
        sessions_and_inputs(&entries),
        [
            ("complete", 50),
            ("complete", 50),
            ("complete", 50),
            ("split", 50),
            ("split", 50)
        ],
    );
}

#[test]
fn keeps_distinct_carriers_of_identical_usage_without_entry_ids() {
    let fixture = Fixture::new();
    let unlinked = |carrier| {
        let mut line: serde_json::Value = serde_json::from_str(&linked_side_usage_line(
            carrier,
            "unused",
            "unused",
            "2026-01-02T10:00:00.000Z",
            50,
            0.01,
        ))
        .unwrap();
        let object = line.as_object_mut().unwrap();
        object.remove("id");
        object.remove("parentId");
        line.to_string()
    };
    fixture.write_file(
        "sessions/project-a/root.jsonl",
        SIDE_USAGE_CARRIERS
            .into_iter()
            .map(unlinked)
            .chain([unlinked(SideUsage::ToolResult)])
            .collect::<Vec<_>>()
            .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [("root", 50); 5],
            "mode={mode:?}"
        );
    }
}

#[test]
fn keeps_new_fork_usage_that_matches_an_uncopied_parent_entry_by_position() {
    let fixture = Fixture::new();
    let fork_timestamp = "2026-01-03T00:00:00.000Z";
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            linked_usage_line("a", None, "2026-01-02T10:00:00.000Z", 100),
            linked_usage_line("b", Some("a"), fork_timestamp, 50),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", fork_timestamp, Some(&parent)),
            linked_usage_line("a", None, "2026-01-02T10:00:00.000Z", 100),
            linked_usage_line("c", Some("a"), fork_timestamp, 50),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [("child", 50), ("root", 50), ("root", 100)],
            "mode={mode:?}"
        );
    }
}

#[test]
fn keeps_fork_usage_of_another_carrier_that_matches_a_parent_entry_by_position() {
    let fixture = Fixture::new();
    let unlinked = |carrier| {
        let mut line: serde_json::Value = serde_json::from_str(&linked_side_usage_line(
            carrier,
            "unused",
            "unused",
            "2026-01-02T10:00:00.000Z",
            50,
            0.01,
        ))
        .unwrap();
        let object = line.as_object_mut().unwrap();
        object.remove("id");
        object.remove("parentId");
        line.to_string()
    };
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            unlinked(SideUsage::OmpModelUsage),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", "2026-01-03T00:00:00.000Z", Some(&parent)),
            unlinked(SideUsage::PiUsageEntry),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [("child", 50), ("root", 50)],
            "mode={mode:?}"
        );
    }
}

#[test]
fn keeps_new_fork_usage_when_the_fork_shares_only_entries_without_usage() {
    let fixture = Fixture::new();
    let fork_timestamp = "2026-01-03T00:00:00.000Z";
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [
            session_line("root", "2026-01-01T00:00:00.000Z", None),
            omp_user_line("u", None, "2026-01-02T10:00:00.000Z"),
            linked_usage_line("b", Some("u"), fork_timestamp, 50),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [
            session_line("child", fork_timestamp, Some(&parent)),
            omp_user_line("u", None, "2026-01-02T10:00:00.000Z"),
            linked_usage_line("c", Some("u"), fork_timestamp, 50),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [("child", 50), ("root", 50)],
            "mode={mode:?}"
        );
    }
}

fn unlinked_usage_entry_line(timestamp: &str, input: u64, display_cost: f64) -> String {
    json!({
        "type": "usage",
        "kind": "cache_warm",
        "provider": "openai",
        "model": "gpt-5-mini",
        "timestamp": timestamp,
        "usage": {
            "input": input,
            "output": 0,
            "cacheRead": 0,
            "cacheWrite": 0,
            "totalTokens": input,
            "cost": {"total": display_cost},
        },
    })
    .to_string()
}

#[test]
fn skips_legacy_tan_copies_after_a_zero_token_call_whose_cost_the_clone_reset() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "sessions/project-a/parent.jsonl",
        [
            session_line("parent", "2026-01-01T10:00:00.000Z", None),
            usage_line_with_display_cost("2026-01-01T10:00:05.000Z", 0.2),
            unlinked_usage_entry_line("2026-01-01T10:00:06.000Z", 0, 0.1),
            usage_line_with_model_and_total("2026-01-01T10:00:07.000Z", "gpt-5", 200, 0, 0, 0, 200),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/tan.jsonl",
        [
            session_line("tan", "2026-01-01T11:00:00.000Z", Some(&parent)),
            usage_line_with_display_cost("2026-01-01T10:00:05.000Z", 0.0),
            unlinked_usage_entry_line("2026-01-01T10:00:06.000Z", 0, 0.0),
            usage_line_with_model_and_total(
                "2026-01-01T10:00:07.000Z",
                "gpt-5",
                200,
                0,
                0,
                0,
                200,
            ),
            json!({"type": "custom", "customType": "tan-fork-boundary", "timestamp": "2026-01-01T11:00:00.000Z"})
                .to_string(),
            usage_line_with_model_and_total(
                "2026-01-01T11:00:05.000Z",
                "gpt-5",
                300,
                0,
                0,
                0,
                300,
            ),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        let entries = load_default(&shared, fixture.path("sessions"), None);
        assert_eq!(
            sessions_and_inputs(&entries)
                .into_iter()
                .filter(|(session, _)| *session == "tan")
                .collect::<Vec<_>>(),
            [("tan", 300)],
            "mode={mode:?}"
        );
    }
}

fn zero_token_assistant_line(
    id: &str,
    parent_id: &str,
    timestamp: &str,
    cost: serde_json::Value,
) -> String {
    json!({
        "type": "message",
        "id": id,
        "parentId": parent_id,
        "timestamp": timestamp,
        "message": {
            "role": "assistant",
            "model": "gpt-5",
            "usage": {
                "input": 0,
                "output": 0,
                "cacheRead": 0,
                "cacheWrite": 0,
                "totalTokens": 0,
                "cost": cost,
            },
        },
    })
    .to_string()
}

#[test]
fn skips_an_omp_fork_copy_whose_missing_cost_total_omp_filled() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    let components = json!({"input": 0.15, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0});
    let mut filled = components.clone();
    filled["total"] = json!(0.15);
    let history = |zero_token_cost: serde_json::Value| {
        [
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line_with_cost(
                "a1",
                Some("u1"),
                "2026-01-01T10:00:05.000Z",
                50,
                Some(0.12),
            ),
            zero_token_assistant_line("z1", "a1", "2026-01-01T10:00:06.000Z", zero_token_cost),
            linked_usage_line_with_cost(
                "a2",
                Some("z1"),
                "2026-01-01T10:00:07.000Z",
                100,
                Some(0.1),
            ),
        ]
    };
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
        [
            omp_title_line(),
            omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
        ]
        .into_iter()
        .chain(history(components))
        .collect::<Vec<_>>()
        .join("\n"),
    );
    fixture.write_file(
        "store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
        ]
        .into_iter()
        .chain(history(filled))
        .chain([
            omp_user_line("u2", Some("a2"), "2026-01-01T11:00:01.000Z"),
            linked_usage_line_with_cost(
                "b1",
                Some("u2"),
                "2026-01-01T11:00:05.000Z",
                200,
                Some(0.25),
            ),
        ])
        .collect::<Vec<_>>()
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        let entries = load_store(&shared, vec![store.clone()]);
        assert_eq!(
            sessions_and_inputs(&entries)
                .into_iter()
                .filter(|(session, _)| *session == "fork")
                .collect::<Vec<_>>(),
            [("fork", 200)],
            "mode={mode:?}"
        );
    }
    let entries = load_store(
        &SharedArgs {
            mode: CostMode::Display,
            ..SharedArgs::default()
        },
        vec![store],
    );
    let total_cost = entries.iter().map(|entry| entry.cost).sum::<f64>();
    assert!((total_cost - 0.47).abs() < 1e-9, "total_cost={total_cost}");
}

#[test]
fn skips_an_omp_fork_copy_whose_missing_total_tokens_omp_filled_with_orchestration() {
    for (label, parent_total, omit_cache_write, output, fork_total, expected_total) in [
        ("missing", None, false, 10_u64, 154_u64, 330_u64),
        (
            "incomplete_null",
            Some(serde_json::Value::Null),
            true,
            10,
            154,
            330,
        ),
        ("zero_output", None, false, 0, 144, 320),
    ] {
        let fixture = Fixture::new();
        let store = fixture.create_dir_all("store");
        let assistant_line = |total_tokens: Option<serde_json::Value>, drop_cache_write: bool| {
            let mut usage = json!({
                "input": 100,
                "output": output,
                "cacheRead": 0,
                "cacheWrite": 0,
                "orchestration": {"input": 40, "output": 4, "cacheRead": 0},
                "cost": {"input": 0.001, "output": 0.001, "cacheRead": 0, "cacheWrite": 0, "total": 0.002},
            });
            if drop_cache_write {
                usage.as_object_mut().unwrap().remove("cacheWrite");
            }
            if let Some(total_tokens) = total_tokens {
                usage["totalTokens"] = total_tokens;
            }
            [
                omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
                json!({
                    "type": "message",
                    "id": "a1",
                    "parentId": "u1",
                    "timestamp": "2026-01-01T10:00:05.000Z",
                    "message": {"role": "assistant", "model": "gpt-5", "usage": usage},
                })
                .to_string(),
            ]
        };
        fixture.write_file(
            "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
            [
                omp_title_line(),
                omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
            ]
            .into_iter()
            .chain(assistant_line(parent_total, omit_cache_write))
            .collect::<Vec<_>>()
            .join("\n"),
        );
        fixture.write_file(
            "store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
            [
                omp_title_line(),
                omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
            ]
            .into_iter()
            .chain(assistant_line(Some(json!(fork_total)), false))
            .chain([
                omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
                json!({
                    "type": "message",
                    "id": "b1",
                    "parentId": "u2",
                    "timestamp": "2026-01-01T11:00:05.000Z",
                    "message": {
                        "role": "assistant",
                        "model": "gpt-5",
                        "usage": {
                            "input": 200,
                            "output": 20,
                            "cacheRead": 0,
                            "cacheWrite": 0,
                            "totalTokens": 220,
                            "cost": {"input": 0.002, "output": 0.002, "cacheRead": 0, "cacheWrite": 0, "total": 0.004},
                        },
                    },
                })
                .to_string(),
            ])
            .collect::<Vec<_>>()
            .join("\n"),
        );

        let entries = load_store(
            &SharedArgs {
                offline: true,
                ..SharedArgs::default()
            },
            vec![store],
        );
        assert_eq!(
            sessions_and_inputs(&entries),
            [("fork", 200), ("parent", 100)],
            "case={label}"
        );
        let total_tokens = entries
            .iter()
            .map(|entry| {
                ccusage_core::total_usage_tokens(entry.usage)
                    .saturating_add(entry.extra_total_tokens)
            })
            .sum::<u64>();
        assert_eq!(total_tokens, expected_total, "case={label}");
    }
}

#[test]
fn complete_null_total_tokens_stays_unfilled_including_discarded_turn_replacement() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    let usage = json!({
        "input": 100,
        "output": 10,
        "cacheRead": 0,
        "cacheWrite": 0,
        "totalTokens": null,
        "orchestration": {"input": 40, "output": 4, "cacheRead": 0},
        "cost": {"input": 0.001, "output": 0.001, "cacheRead": 0, "cacheWrite": 0, "total": 0.002},
    });
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
        [
            omp_title_line(),
            omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            json!({
                "type": "model_usage",
                "id": "m1",
                "parentId": "u1",
                "timestamp": "2026-01-01T10:00:05.000Z",
                "purpose": "discarded-turn",
                "model": "gpt-5",
                "usage": usage,
            })
            .to_string(),
            json!({
                "type": "branch_summary",
                "id": "bs1",
                "parentId": "u1",
                "timestamp": "2026-01-01T10:00:06.000Z",
                "details": {"kind": "discarded-entry-branch", "discardedEntryId": "a1"},
            })
            .to_string(),
        ]
        .join("\n"),
    );
    fixture.write_file(
        "store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            json!({
                "type": "message",
                "id": "a1",
                "parentId": "u1",
                "timestamp": "2026-01-01T10:00:05.000Z",
                "message": {"role": "assistant", "model": "gpt-5", "usage": usage},
            })
            .to_string(),
            omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
            json!({
                "type": "message",
                "id": "b1",
                "parentId": "u2",
                "timestamp": "2026-01-01T11:00:05.000Z",
                "message": {
                    "role": "assistant",
                    "model": "gpt-5",
                    "usage": {
                        "input": 200,
                        "output": 20,
                        "cacheRead": 0,
                        "cacheWrite": 0,
                        "totalTokens": 220,
                        "cost": {"input": 0.002, "output": 0.002, "cacheRead": 0, "cacheWrite": 0, "total": 0.004},
                    },
                },
            })
            .to_string(),
        ]
        .join("\n"),
    );

    let entries = load_store(
        &SharedArgs {
            offline: true,
            ..SharedArgs::default()
        },
        vec![store],
    );
    assert_eq!(
        sessions_and_inputs(&entries),
        [("fork", 200), ("parent", 100)]
    );
}

#[test]
fn skips_omp_fork_copies_with_mixed_valid_invalid_negative_and_fractional_orchestration() {
    for (label, orchestration, fork_total) in [
        (
            "string_output",
            json!({"input": 40, "output": "bad", "cacheRead": 0}),
            json!("150bad"),
        ),
        (
            "negative_output",
            json!({"input": 40, "output": -10, "cacheRead": 0}),
            json!(140),
        ),
        (
            "fractional_output",
            json!({"input": 40, "output": 1.5, "cacheRead": 0}),
            json!(151.5),
        ),
    ] {
        let fixture = Fixture::new();
        let store = fixture.create_dir_all("store");
        let assistant_line = |total_tokens: Option<serde_json::Value>| {
            let mut usage = json!({
                "input": 100,
                "output": 10,
                "cacheRead": 0,
                "cacheWrite": 0,
                "orchestration": orchestration,
                "cost": {"input": 0.001, "output": 0.001, "cacheRead": 0, "cacheWrite": 0, "total": 0.002},
            });
            if let Some(total_tokens) = total_tokens {
                usage["totalTokens"] = total_tokens;
            }
            [
                omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
                json!({
                    "type": "message",
                    "id": "a1",
                    "parentId": "u1",
                    "timestamp": "2026-01-01T10:00:05.000Z",
                    "message": {"role": "assistant", "model": "gpt-5", "usage": usage},
                })
                .to_string(),
            ]
        };
        fixture.write_file(
            "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
            [
                omp_title_line(),
                omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
            ]
            .into_iter()
            .chain(assistant_line(None))
            .collect::<Vec<_>>()
            .join("\n"),
        );
        fixture.write_file(
            "store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
            [
                omp_title_line(),
                omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
            ]
            .into_iter()
            .chain(assistant_line(Some(fork_total)))
            .chain([
                omp_user_line("u2", Some("a1"), "2026-01-01T11:00:01.000Z"),
                json!({
                    "type": "message",
                    "id": "b1",
                    "parentId": "u2",
                    "timestamp": "2026-01-01T11:00:05.000Z",
                    "message": {
                        "role": "assistant",
                        "model": "gpt-5",
                        "usage": {
                            "input": 200,
                            "output": 20,
                            "cacheRead": 0,
                            "cacheWrite": 0,
                            "totalTokens": 220,
                            "cost": {"input": 0.002, "output": 0.002, "cacheRead": 0, "cacheWrite": 0, "total": 0.004},
                        },
                    },
                })
                .to_string(),
            ])
            .collect::<Vec<_>>()
            .join("\n"),
        );

        let entries = load_store(
            &SharedArgs {
                offline: true,
                ..SharedArgs::default()
            },
            vec![store],
        );
        assert_eq!(
            sessions_and_inputs(&entries),
            [("fork", 200), ("parent", 100)],
            "case={label}"
        );
    }
}

#[test]
fn explicit_zero_or_invalid_total_tokens_does_not_fill_orchestration_tokens() {
    for (label, parent_total) in [
        ("zero", json!(0)),
        ("invalid", json!("bad")),
        ("complete_null", serde_json::Value::Null),
    ] {
        let fixture = Fixture::new();
        let store = fixture.create_dir_all("store");
        let assistant_line = |total_tokens: serde_json::Value| {
            [
                omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
                json!({
                    "type": "message",
                    "id": "a1",
                    "parentId": "u1",
                    "timestamp": "2026-01-01T10:00:05.000Z",
                    "message": {
                        "role": "assistant",
                        "model": "gpt-5",
                        "usage": {
                            "input": 100,
                            "output": 10,
                            "cacheRead": 0,
                            "cacheWrite": 0,
                            "totalTokens": total_tokens,
                            "orchestration": {"input": 40, "output": 4, "cacheRead": 0},
                            "cost": {"input": 0.001, "output": 0.001, "cacheRead": 0, "cacheWrite": 0, "total": 0.002},
                        },
                    },
                })
                .to_string(),
            ]
        };
        fixture.write_file(
            "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
            [
                omp_title_line(),
                omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
            ]
            .into_iter()
            .chain(assistant_line(parent_total))
            .collect::<Vec<_>>()
            .join("\n"),
        );
        fixture.write_file(
            "store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
            [
                omp_title_line(),
                omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
            ]
            .into_iter()
            .chain(assistant_line(json!(154)))
            .collect::<Vec<_>>()
            .join("\n"),
        );

        let entries = load_store(
            &SharedArgs {
                offline: true,
                ..SharedArgs::default()
            },
            vec![store],
        );
        assert_eq!(
            sessions_and_inputs(&entries),
            [("fork", 100), ("parent", 100)],
            "case={label}"
        );
    }
}

fn assistant_line_with_cost_text(
    id: &str,
    parent_id: &str,
    timestamp: &str,
    input: u64,
    cost_text: &str,
) -> String {
    json!({
        "type": "message",
        "id": id,
        "parentId": parent_id,
        "timestamp": timestamp,
        "message": {
            "role": "assistant",
            "model": "gpt-5",
            "usage": {
                "input": input,
                "output": 0,
                "cacheRead": 0,
                "cacheWrite": 0,
                "totalTokens": input,
                "cost": "COST",
            },
        },
    })
    .to_string()
    .replace(r#""COST""#, cost_text)
}

fn assert_fork_counts_only_its_own_calls_after_omp_fills_a_total(
    costed_input: u64,
    parent_cost: &str,
    copied_cost: &str,
    fork_inputs: &[(&str, u64)],
) {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    let history = |cost: &str| {
        [
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            assistant_line_with_cost_text(
                "c1",
                "u1",
                "2026-01-01T10:00:05.000Z",
                costed_input,
                cost,
            ),
            linked_usage_line_with_cost(
                "a2",
                Some("c1"),
                "2026-01-01T10:00:07.000Z",
                100,
                Some(0.1),
            ),
        ]
    };
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
        [
            omp_title_line(),
            omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
        ]
        .into_iter()
        .chain(history(parent_cost))
        .collect::<Vec<_>>()
        .join("\n"),
    );
    let fork_calls = fork_inputs.iter().enumerate().map(|(index, (_, input))| {
        linked_usage_line_with_cost(
            &format!("b{index}"),
            Some("a2"),
            "2026-01-01T11:00:05.000Z",
            *input,
            Some(0.25),
        )
    });
    fixture.write_file(
        "store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
        ]
        .into_iter()
        .chain(history(copied_cost))
        .chain(fork_calls)
        .collect::<Vec<_>>()
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_store(&shared, vec![store.clone()]))
                .into_iter()
                .filter(|(session, _)| *session == "fork")
                .collect::<Vec<_>>(),
            fork_inputs,
            "mode={mode:?}"
        );
    }
}

#[test]
fn skips_omp_fork_copies_whose_filled_total_needs_a_correctly_rounded_parse() {
    assert_fork_counts_only_its_own_calls_after_omp_fills_a_total(
        0,
        r#"{"input":0.000125,"output":0.00007000000000000001}"#,
        r#"{"input":0.000125,"output":0.00007000000000000001,"cacheRead":0,"cacheWrite":0,"total":0.00019500000000000002}"#,
        &[],
    );
}

#[test]
fn skips_omp_fork_copies_whose_filled_total_sums_several_components() {
    assert_fork_counts_only_its_own_calls_after_omp_fills_a_total(
        40,
        r#"{"input":0.015234000000000001,"output":0.00876,"cacheRead":0.020243399999999998,"cacheWrite":0.0052987500000000005}"#,
        r#"{"input":0.015234000000000001,"output":0.00876,"cacheRead":0.020243399999999998,"cacheWrite":0.0052987500000000005,"total":0.049536149999999994}"#,
        &[("fork", 200)],
    );
}

fn usage_less_assistant_line(id: &str, parent_id: &str, timestamp: &str) -> String {
    json!({
        "type": "message",
        "id": id,
        "parentId": parent_id,
        "timestamp": timestamp,
        "message": {"role": "assistant", "model": "gpt-5", "stopReason": "aborted"},
    })
    .to_string()
}

#[test]
fn skips_omp_fork_copies_after_an_assistant_message_without_usage() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    let zeroed_usage = json!({
        "input": 0,
        "output": 0,
        "cacheRead": 0,
        "cacheWrite": 0,
        "total": 0,
    });
    let history = |aborted: String| {
        [
            omp_user_line("u1", None, "2026-01-01T10:00:01.000Z"),
            linked_usage_line_with_cost(
                "a1",
                Some("u1"),
                "2026-01-01T10:00:05.000Z",
                50,
                Some(0.12),
            ),
            aborted,
            linked_usage_line_with_cost(
                "a2",
                Some("z1"),
                "2026-01-01T10:00:07.000Z",
                100,
                Some(0.1),
            ),
        ]
    };
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
        [
            omp_title_line(),
            omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
        ]
        .into_iter()
        .chain(history(usage_less_assistant_line(
            "z1",
            "a1",
            "2026-01-01T10:00:06.000Z",
        )))
        .collect::<Vec<_>>()
        .join("\n"),
    );
    fixture.write_file(
        "store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
        ]
        .into_iter()
        .chain(history(zero_token_assistant_line(
            "z1",
            "a1",
            "2026-01-01T10:00:06.000Z",
            zeroed_usage,
        )))
        .chain([
            omp_user_line("u2", Some("a2"), "2026-01-01T11:00:01.000Z"),
            linked_usage_line_with_cost(
                "b1",
                Some("u2"),
                "2026-01-01T11:00:05.000Z",
                200,
                Some(0.25),
            ),
        ])
        .collect::<Vec<_>>()
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_store(&shared, vec![store.clone()])),
            [("fork", 200), ("parent", 50), ("parent", 100)],
            "mode={mode:?}"
        );
    }
}

#[test]
fn skips_fork_copies_whose_entry_ids_were_assigned_apart_from_the_parent() {
    let fixture = Fixture::new();
    let history = |first: &str, second: &str| {
        [
            linked_usage_line(first, None, "2026-01-02T10:00:00.000Z", 1000),
            linked_usage_line(second, Some(first), "2026-01-02T11:00:00.000Z", 2000),
        ]
    };
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [session_line("root", "2026-01-01T00:00:00.000Z", None)]
            .into_iter()
            .chain(history("p1", "p2"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [session_line(
            "child",
            "2026-01-03T00:00:00.000Z",
            Some(&parent),
        )]
        .into_iter()
        .chain(history("c1", "c2"))
        .chain([linked_usage_line(
            "c3",
            Some("c2"),
            "2026-01-03T01:00:00.000Z",
            500,
        )])
        .collect::<Vec<_>>()
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [("child", 500), ("root", 1000), ("root", 2000)],
            "mode={mode:?}"
        );
    }
}

#[test]
fn skips_fork_copies_whose_entry_ids_collide_with_other_parent_entries() {
    let fixture = Fixture::new();
    let history = |first: &str, second: &str| {
        [
            linked_usage_line(first, None, "2026-01-02T10:00:00.000Z", 1000),
            linked_usage_line(second, Some(first), "2026-01-02T11:00:00.000Z", 2000),
        ]
    };
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [session_line("root", "2026-01-01T00:00:00.000Z", None)]
            .into_iter()
            .chain(history("00000001", "00000002"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [session_line(
            "child",
            "2026-01-03T00:00:00.000Z",
            Some(&parent),
        )]
        .into_iter()
        .chain(history("00000002", "00000003"))
        .chain([linked_usage_line(
            "00000004",
            Some("00000003"),
            "2026-01-03T01:00:00.000Z",
            500,
        )])
        .collect::<Vec<_>>()
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [("child", 500), ("root", 1000), ("root", 2000)],
            "mode={mode:?}"
        );
    }
}

#[test]
fn counts_fork_copies_whose_migration_reused_only_the_root_entry_id() {
    let fixture = Fixture::new();
    let history = |first: &str, second: &str| {
        [
            omp_user_line("r", None, "2026-01-02T09:00:00.000Z"),
            linked_usage_line(first, Some("r"), "2026-01-02T10:00:00.000Z", 1000),
            linked_usage_line(second, Some(first), "2026-01-02T11:00:00.000Z", 2000),
        ]
    };
    let parent = fixture.write_file(
        "sessions/project-a/root.jsonl",
        [session_line("root", "2026-01-01T00:00:00.000Z", None)]
            .into_iter()
            .chain(history("p1", "p2"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    fixture.write_file(
        "sessions/project-a/child.jsonl",
        [session_line(
            "child",
            "2026-01-03T00:00:00.000Z",
            Some(&parent),
        )]
        .into_iter()
        .chain(history("c1", "c2"))
        .chain([linked_usage_line(
            "c3",
            Some("c2"),
            "2026-01-03T01:00:00.000Z",
            500,
        )])
        .collect::<Vec<_>>()
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_default(&shared, fixture.path("sessions"), None)),
            [
                ("child", 500),
                ("child", 1000),
                ("child", 2000),
                ("root", 1000),
                ("root", 2000)
            ],
            "mode={mode:?}"
        );
    }
}

fn discarded_turn_usage_lines(turn: &str, id: &str) -> [String; 2] {
    let turn: serde_json::Value = serde_json::from_str(turn).unwrap();
    let parent_id = turn["parentId"].clone();
    let replacement = json!({
        "type": "model_usage",
        "id": id,
        "parentId": parent_id,
        "timestamp": turn["timestamp"],
        "activeLeafId": parent_id,
        "purpose": "discarded-turn",
        "api": "openai-responses",
        "provider": "openai",
        "model": turn["message"]["model"],
        "usage": turn["message"]["usage"],
        "stopReason": "stop",
    });
    let marker = json!({
        "type": "branch_summary",
        "id": format!("{id}-marker"),
        "parentId": parent_id,
        "timestamp": "2026-01-01T12:00:00.000Z",
        "fromId": parent_id,
        "summary": "",
        "details": {"kind": "discarded-entry-branch", "discardedEntryId": turn["id"]},
    });
    [replacement.to_string(), marker.to_string()]
}

#[test]
fn skips_a_fork_copy_of_a_turn_the_parent_discarded_and_rejournaled() {
    let fixture = Fixture::new();
    let store = fixture.create_dir_all("store");
    let user = omp_user_line("u1", None, "2026-01-01T10:00:01.000Z");
    let first = linked_usage_line_with_cost(
        "a1",
        Some("u1"),
        "2026-01-01T10:00:05.000Z",
        1000,
        Some(0.2),
    );
    let discarded =
        linked_usage_line_with_cost("t1", Some("a1"), "2026-01-01T10:00:07.000Z", 100, Some(0.1));
    let side = linked_side_usage_line(
        SideUsage::OmpModelUsage,
        "m1",
        "u1",
        "2026-01-01T10:00:08.000Z",
        50,
        0.05,
    );
    fixture.write_file(
        "store/--work--/2026-01-01T10-00-00-000Z_parent.jsonl",
        [
            omp_title_line(),
            omp_session_line("parent", "2026-01-01T10:00:00.000Z", None),
            user.clone(),
            first.clone(),
            side.clone(),
        ]
        .into_iter()
        .chain(discarded_turn_usage_lines(&discarded, "r1"))
        .collect::<Vec<_>>()
        .join("\n"),
    );
    fixture.write_file(
        "store/--work--/2026-01-01T11-00-00-000Z_fork.jsonl",
        [
            omp_title_line(),
            omp_session_line("fork", "2026-01-01T11:00:00.000Z", Some("parent")),
            user,
            first,
            discarded,
            side,
            linked_usage_line_with_cost(
                "b1",
                Some("t1"),
                "2026-01-01T11:00:05.000Z",
                300,
                Some(0.3),
            ),
        ]
        .join("\n"),
    );

    for mode in [CostMode::Display, CostMode::Auto, CostMode::Calculate] {
        let shared = SharedArgs {
            mode,
            ..SharedArgs::default()
        };
        assert_eq!(
            sessions_and_inputs(&load_store(&shared, vec![store.clone()])),
            [
                ("fork", 300),
                ("parent", 50),
                ("parent", 100),
                ("parent", 1000)
            ],
            "mode={mode:?}"
        );
    }
}

fn usage_line_with_cost_text(timestamp: &str, input: u64, cost_text: &str) -> String {
    json!({
        "type": "message",
        "timestamp": timestamp,
        "message": {
            "role": "assistant",
            "model": "gpt-5",
            "usage": {
                "input": input,
                "output": 0,
                "cacheRead": 0,
                "cacheWrite": 0,
                "totalTokens": input,
                "cost": "COST",
            },
        },
    })
    .to_string()
    .replace(r#""COST""#, cost_text)
}

#[test]
fn skips_usage_whose_cost_number_overflows_f64_as_invalid_data() {
    for overflowing_cost in [
        r#"{"total":1e400}"#,
        r#"{"total":-1e400}"#,
        r#"{"input":1e400,"output":0.5}"#,
    ] {
        let fixture = ccusage_test_support::fs_fixture!({});
        fixture.write_file(
            "sessions/project-a/agent_session-a.jsonl",
            [
                usage_line_with_cost_text("2026-01-02T00:00:00.000Z", 100, r#"{"total":0.25}"#),
                usage_line_with_cost_text("2026-01-02T00:00:01.000Z", 200, overflowing_cost),
            ]
            .join("\n"),
        );

        for mode in [CostMode::Display, CostMode::Auto] {
            let shared = SharedArgs {
                mode,
                ..SharedArgs::default()
            };
            let (entries, diagnostics) =
                load_default_with_diagnostics(&shared, fixture.path("sessions"), None);
            let context = format!("cost={overflowing_cost} mode={mode:?}");

            assert_eq!(
                entries
                    .iter()
                    .map(|entry| (entry.usage.input_tokens, entry.cost))
                    .collect::<Vec<_>>(),
                [(100, 0.25)],
                "{context}"
            );
            assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 1, "{context}");
        }
    }
}
