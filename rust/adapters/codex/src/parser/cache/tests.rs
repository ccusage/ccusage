use serde_json::json;

#[test]
fn cache_round_trip_preserves_every_usage_field_and_both_response_kinds() {
    use super::{
        CodexRawUsage, CodexReplayFilter, CodexServiceTier, CodexSessionMetadata,
        CodexTokenUsageEvent, ParentUsage, Recording, Rollout,
    };

    let activity = "2026-09-01T00:00:10.123+01:00";
    let timestamp = crate::parse_ts_timestamp(activity).unwrap();
    let event = CodexTokenUsageEvent {
        session_id: "session".into(),
        timestamp,
        last_activity: activity.into(),
        model: "gpt-5".into(),
        is_fallback_model: true,
        service_tier: Some(CodexServiceTier::Fast),
        input_tokens: 101,
        cached_input_tokens: 23,
        cache_creation_tokens: 17,
        output_tokens: 29,
        reasoning_output_tokens: 7,
        total_tokens: 130,
        response_id: None,
        record_response_id: Some("resp_1".into()),
    };
    let aliases: CodexRawUsage = serde_json::from_value(json!({
        "prompt_tokens": 101, "cache_read_input_tokens": 23, "cache_write_input_tokens": 17,
        "completion_tokens": 29, "reasoning_tokens": 7,
    }))
    .unwrap();
    assert_eq!(event.raw_usage(), aliases);
    let compaction = CodexTokenUsageEvent {
        response_id: Some("resp_2".into()),
        record_response_id: None,
        is_fallback_model: false,
        service_tier: None,
        ..event.clone()
    };
    let delta = CodexTokenUsageEvent {
        total_tokens: 0,
        record_response_id: None,
        ..event.clone()
    };
    let expected = [event, compaction, delta];
    let mut recording = Recording::default();
    for event in &expected {
        recording.event(event);
    }
    let rollout = Rollout {
        is_session_meta: true,
        session_id: Some("thread".into()),
        parent_id: None,
        lineage_parent_id: None,
        timestamp: Some(timestamp.as_millis()),
        spawned: false,
        compactions: vec![("resp_2".into(), timestamp.as_millis())],
        records: recording.records,
    };
    let bytes = rollout.encode().unwrap();
    let mut older_revision = bytes.clone();
    older_revision[0] ^= 1;
    assert!(Rollout::decode(&older_revision).is_none());
    let decoded: Rollout = Rollout::decode(&bytes).unwrap();
    assert!(decoded.valid());
    let mut actual = Vec::new();
    let mut metadata = CodexSessionMetadata::default();
    let mut history = None;
    let missing = decoded.replay(
        "session",
        &mut metadata,
        Some(ParentUsage::default()),
        &mut history,
        &mut CodexReplayFilter::new(None),
        &mut |event| actual.push(event),
    );
    assert_eq!(missing, None);
    assert_eq!(metadata.session_id(), Some("thread"));
    assert_eq!(metadata.timestamp, Some(timestamp));
    assert_eq!(history.unwrap().compactions["resp_2"], timestamp);
    assert_eq!(actual, expected);
}

#[test]
fn only_matching_fork_markers_can_be_replayed() {
    use super::{CodexForkReplay, matches_replay};

    let replay = Some(CodexForkReplay {
        parent_usage: &[],
        missing_parent: None,
        child_id: Some("child"),
        ends_at_usage_record: false,
    });
    assert!(matches_replay(true, Some("child"), false, replay));
    assert!(!matches_replay(true, Some("other"), false, replay));
    assert!(!matches_replay(true, Some("child"), true, replay));
    assert!(!matches_replay(true, Some("child"), false, None));
    assert!(!matches_replay(false, Some("child"), false, replay));
    assert!(matches_replay(false, Some("child"), false, None));
}

#[cfg(unix)]
mod deferred {
    use std::{fs, path::Path};

    use ccusage_core::{Diagnostics, SkipKind};
    use ccusage_test_support::Fixture;
    use serde_json::json;

    use super::super::{CodexForkReplay, DeferredForks, REPORT_BYTES};
    use crate::{
        parser::{
            RolloutReader, visit_codex_session_file_unless_fork,
            visit_codex_session_file_with_metadata,
        },
        test_support::token_count_line,
    };

    fn write_child(path: &Path, input: u64, more: &str) {
        let count = |second, tokens| {
            token_count_line(
                &format!("2026-09-01T00:00:{second:02}Z"),
                "gpt-5",
                json!({"input_tokens":tokens, "total_tokens":tokens}),
            )
        };
        let mut events = [
            r#"{"type":"session_meta","payload":{"id":"child","forked_from_id":"parent"}}"#
                .to_owned(),
            count(1, 13),
            r#"{"type":"token_usage_record","payload":{"thread_id":"parent"}}"#.to_owned(),
            count(2, 7),
            r#"{"type":"token_usage_record","payload":{"thread_id":"child"}}"#.to_owned(),
            count(3, input),
        ]
        .join("\n");
        events.push('\n');
        events.push_str(more);
        fs::write(
            path,
            zstd::stream::encode_all(events.as_bytes(), 1).unwrap(),
        )
        .unwrap();
    }

    fn discover(path: &Path, forks: &DeferredForks, diagnostics: &Diagnostics) {
        let meta = visit_codex_session_file_unless_fork(
            path.parent().unwrap(),
            path,
            |_| panic!("a fork emitted usage before parent selection"),
            RolloutReader {
                diagnostics,
                cache: None,
            },
            forks.file(7),
        )
        .unwrap();
        assert!(meta.is_fork());
        assert!(diagnostics.is_empty());
    }

    fn resolve(path: &Path, forks: &DeferredForks, diagnostics: &Diagnostics) -> Vec<u64> {
        let mut tokens = Vec::new();
        let fork = CodexForkReplay {
            parent_usage: &[],
            missing_parent: Some("parent"),
            child_id: Some("child"),
            ends_at_usage_record: false,
        };
        visit_codex_session_file_with_metadata(
            path.parent().unwrap(),
            path,
            Some(fork),
            |event| {
                assert_eq!(event.session_id, "child");
                tokens.push(event.input_tokens);
            },
            RolloutReader {
                diagnostics,
                cache: None,
            },
            forks.file(7),
        )
        .unwrap();
        tokens
    }

    #[test]
    fn fork_recording_rejects_an_oversized_marker_before_copying_it() {
        use super::super::{CodexOwnershipMarker, FORK_BYTES, Recording};

        let oversized = "x".repeat(FORK_BYTES);
        let mut recording = Recording::for_fork();
        recording.marker(CodexOwnershipMarker::UsageRecord, Some(&oversized));
        assert!(recording.too_large());
        assert_eq!(recording.records.capacity(), 0);

        let mut persistent = Recording::default();
        persistent.marker(CodexOwnershipMarker::UsageRecord, Some(&oversized));
        assert_eq!(persistent.records.len(), 1);
    }

    #[test]
    fn concurrent_reservations_are_bounded_and_cancelled_on_drop() {
        use super::super::FORK_BYTES;

        let forks = DeferredForks::default();
        let pending: Vec<_> = (0..REPORT_BYTES / FORK_BYTES)
            .map(|i| forks.file(i).reserve(42).unwrap())
            .collect();
        assert!(forks.file(20).reserve(42).is_none());
        drop(pending);
        assert_eq!(forks.lock().bytes, 0);
        assert!(forks.file(20).reserve(42).is_some());
    }

    #[test]
    fn highly_compressible_forks_fall_back_without_losing_later_events() {
        let fixture = Fixture::new();
        let path = fixture.path("child.jsonl.zst");
        let mut extra = format!("{{\"padding\":\"{}\"}}\n", "a".repeat(8 << 20));
        extra.push_str(&token_count_line(
            "2026-09-01T00:00:04Z",
            "gpt-5",
            json!({"input_tokens":29, "total_tokens":29}),
        ));
        write_child(&path, 17, &extra);
        let forks = DeferredForks::default();
        let diagnostics = Diagnostics::new("codex");
        discover(&path, &forks, &diagnostics);
        assert!(forks.lock().files.is_empty());
        assert_eq!(forks.lock().bytes, 0);
        assert_eq!(resolve(&path, &forks, &diagnostics), [13, 17, 29]);
        assert_eq!(diagnostics.skipped(SkipKind::MissingForkParent), 1);
    }

    #[test]
    fn discovery_defers_markers_and_missing_parent_warnings_until_replay() {
        let fixture = Fixture::new();
        let path = fixture.path("child.jsonl.zst");
        write_child(&path, 17, "");
        let forks = DeferredForks::default();
        let diagnostics = Diagnostics::new("codex");
        discover(&path, &forks, &diagnostics);
        assert_eq!(forks.lock().files.len(), 1);
        assert_eq!(resolve(&path, &forks, &diagnostics), [13, 17]);
        assert_eq!(diagnostics.skipped(SkipKind::MissingForkParent), 1);
        assert!(forks.lock().files.is_empty());
    }

    #[test]
    fn discovery_does_not_publish_partial_events_or_repeat_diagnostics() {
        let fixture = Fixture::new();
        let path = fixture.path("child.jsonl.zst");
        let marker = "{\"type\":\"token_usage_record\",\"payload\":{\"thread_id\":\"child\"}}\n";
        let bad = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"usage\":\n";
        for (extra, invalid) in [(bad.to_owned(), 1), (marker.repeat(16_384), 0)] {
            write_child(&path, 17, &extra);
            let forks = DeferredForks::default();
            let diagnostics = Diagnostics::new("codex");
            discover(&path, &forks, &diagnostics);
            assert!(forks.lock().files.is_empty());
            assert_eq!(resolve(&path, &forks, &diagnostics), [13, 17]);
            assert_eq!(diagnostics.skipped(SkipKind::InvalidData), invalid);
            assert_eq!(diagnostics.skipped(SkipKind::MissingForkParent), 1);
        }
    }

    #[test]
    fn changed_or_unretained_forks_are_read_from_source() {
        let fixture = Fixture::new();
        let path = fixture.path("child.jsonl.zst");
        for full in [false, true] {
            write_child(&path, 17, "");
            let forks = DeferredForks::default();
            let diagnostics = Diagnostics::new("codex");
            if full {
                forks.lock().bytes = REPORT_BYTES;
            }
            discover(&path, &forks, &diagnostics);
            assert_eq!(forks.lock().files.is_empty(), full);
            write_child(&path, 31_337, "{}\n");
            assert_eq!(resolve(&path, &forks, &diagnostics), [13, 31_337]);
            assert_eq!(diagnostics.skipped(SkipKind::MissingForkParent), 1);
        }
    }
}

#[cfg(unix)]
mod persisted {
    use std::{fs, path::Path};

    use ccusage_adapter_common::file_cache::{FileCache, open_source};
    use ccusage_test_support::{Environment, Fixture};
    use serde_json::json;

    use super::super::{Lookup, SCHEMA};
    use crate::{
        cli::{AgentReportKind, SharedArgs},
        test_support::{load_groups_from_directory, token_count_line},
    };

    fn write_archive(dir: &Path, id: &str, data: &str) -> std::path::PathBuf {
        let path = dir.join(format!("{id}.jsonl.zst"));
        fs::write(&path, zstd::stream::encode_all(data.as_bytes(), 1).unwrap()).unwrap();
        path
    }

    fn count(seconds: u8, input: u64) -> String {
        token_count_line(
            &format!("2026-09-01T00:00:{seconds:02}Z"),
            "gpt-5",
            json!({"input_tokens":input,"total_tokens":input}),
        )
    }

    fn child_tokens(dir: &Path, single_thread: bool) -> u64 {
        load_groups_from_directory(
            dir,
            &SharedArgs {
                single_thread,
                ..Default::default()
            },
            AgentReportKind::Session,
        )
        .unwrap()["child"]
            .input_tokens
    }

    #[test]
    fn cached_compressed_child_rechecks_ownership_against_the_current_parent() {
        ccusage_test_support::install_pricing_snapshots();
        let fixture = Fixture::new();
        let dir = fixture.create_dir_all("sessions");
        let parent = |input| {
            let header = r#"{"type":"session_meta","payload":{"id":"parent","base_instructions":"private"}}"#;
            write_archive(&dir, "parent", &format!("{header}\n{}", count(1, input)))
        };
        let parent_path = parent(13);
        let records = [
            r#"{"timestamp":"2026-09-01T00:00:02Z","type":"session_meta","payload":{"id":"child","forked_from_id":"parent"}}"#.to_string(),
            r#"{"type":"token_usage_record","payload":{"thread_id":""}}"#.to_string(),
            r#"{"type":"token_usage_record","payload":{"thread_id":"  "}}"#.to_string(),
            count(3, 13),
            r#"{"type":"token_usage_record","payload":{"thread_id":"parent"}}"#.to_string(),
            count(4, 7),
            r#"{"type":"token_usage_record","payload":{"thread_id":"child"}}"#.to_string(),
            count(5, 17),
        ];
        let child = write_archive(&dir, "child", &records.join("\n"));
        let index = fixture.create_dir_all("index").canonicalize().unwrap();
        Environment::with_var("CCUSAGE_INDEX_DIR", index).run(|| {
            assert_eq!(child_tokens(&dir, true), 17);
            let cache = FileCache::from_env().unwrap();
            for path in [&child, &parent_path] {
                assert!(matches!(Lookup::open(Some(&cache), path), Lookup::Hit(..)));
            }
            let payload = cache
                .entry(&parent_path, SCHEMA)
                .unwrap()
                .load(&mut open_source(&parent_path).unwrap())
                .unwrap();
            assert!(!payload.windows(7).any(|bytes| bytes == b"private"));
            assert_eq!(child_tokens(&dir, false), 17);
            parent(16);
            assert_eq!(child_tokens(&dir, true), 30);
            fs::remove_file(parent_path).unwrap();
            assert_eq!(child_tokens(&dir, false), 30);
        });
    }

    #[test]
    fn warm_large_parent_survives_eviction_of_ordinary_rollouts() {
        use crate::{
            parser::{DeferredForks, RolloutReader, visit_codex_session_file_unless_fork},
            replay::{CodexSessionMetadata, ParentUsage, ReplayHistories},
        };
        use std::io::Write;

        let fixture = Fixture::new();
        let dir = fixture.create_dir_all("sessions");
        let parent = write_archive(
            &dir,
            "parent",
            &[
                r#"{"type":"session_meta","payload":{"id":"parent"}}"#,
                &count(2, 13),
            ]
            .join("\n"),
        );
        let mut archive = fs::OpenOptions::new().append(true).open(&parent).unwrap();
        let padding = 16_u32 << 20;
        archive.write_all(&0x184D_2A5F_u32.to_le_bytes()).unwrap();
        archive.write_all(&padding.to_le_bytes()).unwrap();
        archive
            .set_len(archive.metadata().unwrap().len() + u64::from(padding))
            .unwrap();
        drop(archive);
        let index = fixture.create_dir_all("index").canonicalize().unwrap();
        Environment::with_var("CCUSAGE_INDEX_DIR", index).run(|| {
            let cache = FileCache::from_env().unwrap();
            let diagnostics = ccusage_core::Diagnostics::new("codex");
            let load = || {
                visit_codex_session_file_unless_fork(
                    &dir,
                    &parent,
                    |_| {},
                    RolloutReader {
                        diagnostics: &diagnostics,
                        cache: Some(&cache),
                    },
                    DeferredForks::default().file(0),
                )
                .unwrap()
            };
            let cold = load();
            assert!(matches!(
                Lookup::open(Some(&cache), &parent),
                Lookup::Hit(..)
            ));
            for mut meta in [cold, load()] {
                let mut histories = ReplayHistories::default();
                histories.observe(0, &mut meta);
                let mut other = ParentUsage::default();
                other
                    .compactions
                    .insert("x".repeat(4 << 20), crate::TimestampMs::UNIX_EPOCH);
                histories.observe(
                    1,
                    &mut CodexSessionMetadata {
                        session_id: Some("other".into()),
                        history: Some(Box::new(other)),
                        ..Default::default()
                    },
                );
                histories.observe(
                    2,
                    &mut CodexSessionMetadata {
                        parent_id: Some("parent".into()),
                        ..Default::default()
                    },
                );
                assert!(histories.finish().contains_key(&0));
            }
        });
    }

    #[test]
    fn warm_parent_retains_compactions_covered_by_a_snapshot() {
        ccusage_test_support::install_pricing_snapshots();
        let fixture = Fixture::new();
        let record = r#"{"timestamp":"2026-09-01T00:00:01Z","type":"token_usage_record","payload":{"response_id":"resp_1","usage":{"input_tokens":13,"total_tokens":13}}}"#;
        let compacted = r#"{"type":"compacted","payload":{"compaction_response_id":"resp_1"}}"#;
        let dir = fixture.create_dir_all("sessions");
        let parent = write_archive(
            &dir,
            "parent",
            &[
                r#"{"type":"session_meta","payload":{"id":"parent"}}"#,
                record,
                &count(2, 13),
                compacted,
            ]
            .join("\n"),
        );
        let records = [
            r#"{"timestamp":"2026-09-01T00:00:03Z","type":"session_meta","payload":{"id":"child","forked_from_id":"parent"}}"#,
            record,
            compacted,
            &count(4, 17),
        ];
        let plain = fixture.write_file("sessions/child.jsonl", records.join("\n"));
        let load = || child_tokens(&fixture.path("sessions"), true);
        assert_eq!(load(), 17);
        let index = fixture.create_dir_all("index").canonicalize().unwrap();
        Environment::with_var("CCUSAGE_INDEX_DIR", index).run(|| {
            assert_eq!(load(), 17);
            let cache = FileCache::from_env().unwrap();
            assert!(matches!(
                Lookup::open(Some(&cache), &parent),
                Lookup::Hit(..)
            ));
            assert!(matches!(Lookup::open(Some(&cache), &plain), Lookup::Direct));
            assert_eq!(load(), 17);
        });
    }

    #[test]
    fn interrupted_frames_and_file_dated_events_are_never_published() {
        ccusage_test_support::install_pricing_snapshots();
        let fixture = Fixture::new();
        let dir = fixture.create_dir_all("sessions");
        let torn_path = dir.join("torn.jsonl.zst");
        let mut frame =
            zstd::stream::encode_all(format!("{}\n", count(1, 11)).as_bytes(), 1).unwrap();
        frame.extend_from_within(..frame.len() / 2);
        fs::write(&torn_path, frame).unwrap();
        let headless = write_archive(&dir, "exec", r#"{"usage":{"input_tokens":12}}"#);
        let index = fixture.create_dir_all("index").canonicalize().unwrap();
        Environment::with_var("CCUSAGE_INDEX_DIR", index).run(|| {
            let groups =
                load_groups_from_directory(&dir, &SharedArgs::default(), AgentReportKind::Session)
                    .unwrap();
            assert_eq!(groups["torn"].input_tokens, 11);
            assert_eq!(groups["exec"].input_tokens, 12);
            let cache = FileCache::from_env().unwrap();
            for path in [&torn_path, &headless] {
                assert!(!matches!(Lookup::open(Some(&cache), path), Lookup::Hit(..)));
            }
        });
    }
}

#[test]
fn wire_rejects_truncation_trailing_bytes_bad_tags_and_unbounded_counts() {
    use super::{CodexOwnershipMarker, Record, Rollout};

    let rollout = Rollout {
        is_session_meta: false,
        session_id: None,
        parent_id: None,
        lineage_parent_id: None,
        timestamp: None,
        spawned: true,
        compactions: vec![],
        records: vec![Record::Marker(CodexOwnershipMarker::ThreadSettings, None)],
    };
    let bytes = rollout.encode().unwrap();
    assert!(matches!(
        Rollout::decode(&bytes).unwrap().records.as_slice(),
        [Record::Marker(CodexOwnershipMarker::ThreadSettings, None)]
    ));
    for end in 0..bytes.len() {
        assert!(Rollout::decode(&bytes[..end]).is_none());
    }
    let mut extra = bytes.clone();
    extra.push(0);
    assert!(Rollout::decode(&extra).is_none());
    let mut corrupt = bytes.clone();
    let marker = bytes.len() - 3;
    corrupt[marker] = 255;
    assert!(Rollout::decode(&corrupt).is_none());
    let mut corrupt = bytes.clone();
    corrupt[marker - 4..marker].fill(255);
    assert!(Rollout::decode(&corrupt).is_none());
    let mut corrupt = bytes;
    corrupt[marker + 1..].fill(255);
    assert!(Rollout::decode(&corrupt).is_none());
}
