use std::{collections::BTreeSet, path::Path, sync::Arc};

use ccusage_core::{
    Diagnostics, ReportWindow, Result, TimestampMs, UsageSummary, cli::SharedArgs,
    cost::PriceTable, fast::FxHashMap, format_rfc3339_millis, progress,
};
use jiff::tz::TimeZone;

use super::{
    ClaudeEntry, DisplayModels, accumulate::DailyAccumulator, match_report_files,
    read::read_usage_batch,
};
use crate::{
    MainThreadSessions, UsageLoadContext, extract_session_parts,
    load::{DedupedEntries, ReportSummaries, load_entries_with_mode, project_options},
    mirror_claims::read_claiming_files,
    retain_copied_entries,
};
use ccusage_adapter_common::source::LoadRequest;

#[derive(PartialEq)]
struct SessionProject {
    path: Arc<str>,
    session: Arc<str>,
    version: Option<Box<str>>,
}

type SessionEntry = ClaudeEntry<Arc<SessionProject>>;

fn read_session_file(
    path: &Path,
    projects_root: Option<&Path>,
    tz: &TimeZone,
    pricing: PriceTable<'_>,
    diagnostics: &Diagnostics,
) -> Vec<SessionEntry> {
    let (session, project) = extract_session_parts(path, projects_root);
    let mut metadata = Arc::new(SessionProject {
        path: project.into(),
        session: session.into(),
        version: None,
    });
    let mut models = DisplayModels::default();
    read_usage_batch(
        path,
        projects_root,
        tz,
        pricing,
        diagnostics,
        |entries, parsed, _| {
            if metadata.version.as_deref() != parsed.version.as_deref() {
                metadata = Arc::new(SessionProject {
                    path: Arc::clone(&metadata.path),
                    session: Arc::clone(&metadata.session),
                    version: parsed.version.as_deref().map(Box::from),
                });
            }
            parsed
                .into_report(&mut models, |_| Arc::clone(&metadata))
                .append_to(entries);
        },
    )
    .0
}

struct SessionGroup<'a> {
    project: &'a SessionProject,
    first: TimestampMs,
    last: TimestampMs,
    versions: BTreeSet<&'a str>,
    usage: DailyAccumulator,
}

impl SessionGroup<'_> {
    fn into_summary(self) -> UsageSummary {
        let mut summary = self.usage.into_summary();
        summary.session_id = Some(self.project.session.to_string());
        summary.project_path = Some(self.project.path.to_string());
        summary.first_activity = Some(format_rfc3339_millis(self.first));
        summary.last_activity = Some(format_rfc3339_millis(self.last));
        summary.versions = Some(self.versions.into_iter().map(str::to_owned).collect());
        summary
    }
}

#[cfg(test)]
pub(crate) fn load_session_rows(
    shared: &SharedArgs,
    project: Option<&str>,
) -> Result<Vec<UsageSummary>> {
    load_session_rows_with_diagnostics(shared, project).map(|(rows, _)| rows)
}

pub(crate) fn load_session_rows_with_diagnostics(
    shared: &SharedArgs,
    project: Option<&str>,
) -> Result<(Vec<UsageSummary>, Diagnostics)> {
    let diagnostics = Diagnostics::new("claude");
    let started = std::time::Instant::now();
    let mut batches = Vec::new();
    let entries =
        progress::track_usage_load(progress::UsageLoadAgent("Claude"), shared.json, || {
            read_sessions(&mut batches, shared, project_options(project), &diagnostics)
        })?;
    diagnostics.record_elapsed(started.elapsed());
    diagnostics.emit(shared.debug);
    Ok((
        summarize_sessions(entries.entries, &ReportWindow::from_shared(shared)),
        diagnostics,
    ))
}

fn read_sessions<'a>(
    batches: &'a mut Vec<Vec<SessionEntry>>,
    shared: &SharedArgs,
    options: ccusage_adapter_common::source::SourceOptions<'_>,
    diagnostics: &Diagnostics,
) -> Result<DedupedEntries<&'a SessionEntry>> {
    load_entries_with_mode(
        shared,
        options,
        true,
        diagnostics,
        shared.mode,
        read_session_file,
        |files| match_report_files(batches, files),
    )
}

pub(crate) fn load_session_summaries(
    request: &LoadRequest<'_>,
    shared: &SharedArgs,
    joint_project: Option<&str>,
    diagnostics: &Diagnostics,
    requested: impl FnOnce() -> bool,
) -> Result<ReportSummaries> {
    let mut batches = Vec::new();
    let mut sessions = MainThreadSessions::new();
    let mut loaded =
        request
            .progress
            .run(progress::UsageLoadAgent("Claude"), shared.json, || {
                let Some(project) = joint_project else {
                    return read_sessions(&mut batches, shared, request.options, diagnostics);
                };
                let context = UsageLoadContext::new(shared);
                let files = read_claiming_files(shared, project, diagnostics, |path, root| {
                    read_session_file(
                        path,
                        root,
                        context.window().timezone(),
                        context.table(),
                        diagnostics,
                    )
                })?;
                sessions = files.sessions;
                let (entries, copies) = match_report_files(&mut batches, files.report);
                let detected = !entries.is_empty() || files.pruned_usage;
                Ok(DedupedEntries {
                    entries,
                    copies,
                    detected,
                })
            })?;
    if requested() {
        retain_copied_entries(
            &mut loaded.entries,
            &mut loaded.copies,
            &ReportWindow::from_shared(shared),
            |entry| entry.date,
        );
        sessions.extend(loaded.main_thread_sessions());
    }
    let mut summaries =
        summarize_sessions(loaded.entries, &ReportWindow::from_shared(request.shared));
    summaries.sort_unstable_by(|a, b| {
        (&a.project_path, &a.session_id).cmp(&(&b.project_path, &b.session_id))
    });
    Ok(ReportSummaries {
        summaries,
        detected: loaded.detected,
        sessions,
    })
}

fn summarize_sessions(entries: Vec<&SessionEntry>, window: &ReportWindow) -> Vec<UsageSummary> {
    let mut groups = Vec::new();
    let mut indexes = FxHashMap::default();
    for entry in entries {
        if !window.contains_entry_date(entry.date) {
            continue;
        }
        let project = &entry.project;
        let timestamp = entry.key.timestamp;
        let key = (project.path.as_ref(), project.session.as_ref());
        let index = *indexes.entry(key).or_insert_with(|| {
            let index = groups.len();
            groups.push(SessionGroup {
                project,
                first: timestamp,
                last: timestamp,
                versions: BTreeSet::new(),
                usage: DailyAccumulator::default(),
            });
            index
        });
        let group = &mut groups[index];
        group.first = group.first.min(timestamp);
        group.last = group.last.max(timestamp);
        if let Some(version) = project.version.as_deref() {
            group.versions.insert(version);
        }
        group.usage.add_entry(entry);
    }
    groups.into_iter().map(SessionGroup::into_summary).collect()
}

#[cfg(test)]
mod tests {
    use ccusage_core::cli::CostMode;
    use ccusage_test_support::{Environment, fs_fixture};

    use super::*;

    #[test]
    fn packing_stops_at_a_version_change_in_the_same_session() {
        let record = |version: Option<&str>, id: &str| {
            let mut row = serde_json::json!({
                "timestamp": "2026-08-14T03:00:00Z",
                "sessionId": "recorded",
                "requestId": id,
                "message": {"id": id, "model": "one", "usage": {"input_tokens": 10, "output_tokens": 1}}
            });
            if let Some(version) = version {
                row["version"] = version.into();
            }
            row.to_string()
        };
        let fixture = fs_fixture!({
            "projects/test/chat.jsonl": [
                record(Some("1.0.0"), "m"),
                record(Some("1.0.0"), "m"),
                record(None, "m"),
                record(Some("2.0.0"), "m"),
                record(Some("2.0.0"), "n"),
            ].join("\n"),
        });
        let shared = SharedArgs {
            mode: CostMode::Display,
            ..SharedArgs::default()
        };
        let context = crate::UsageLoadContext::new(&shared);
        let records = read_session_file(
            &fixture.path("projects/test/chat.jsonl"),
            Some(&fixture.path("projects")),
            &TimeZone::UTC,
            context.table(),
            &Diagnostics::new("claude"),
        );
        assert_eq!(records.len(), 4);
        assert_eq!(records[0].repeats, 1);
        assert_eq!(records[0].project.version.as_deref(), Some("1.0.0"));
        assert_eq!(records[1].project.version, None);
        assert_eq!(records[2].project.version.as_deref(), Some("2.0.0"));

        let rows = Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root())
            .run(|| load_session_rows(&shared, None).unwrap());
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.session_id.as_deref(), Some("chat"));
        assert_eq!((row.input_tokens, row.output_tokens), (20, 2));
        assert_eq!(
            row.versions.as_ref().unwrap().as_slice(),
            ["1.0.0", "2.0.0"]
        );
    }

    #[test]
    fn sessions_exclude_versions_and_activity_outside_the_report_window() {
        let fixture = fs_fixture!({
            "projects/test/chat.jsonl": [
                r#"{"timestamp":"2026-08-13T23:59:59Z","version":"1.0.0","message":{"id":"before","usage":{"input_tokens":99,"output_tokens":1}}}"#,
                r#"{"timestamp":"2026-08-14T00:00:00Z","message":{"id":"inside","usage":{"input_tokens":12,"output_tokens":3}}}"#,
                r#"{"timestamp":"2026-08-15T00:00:00Z","version":"2.0.0","message":{"id":"after","usage":{"input_tokens":101,"output_tokens":1}}}"#,
            ].join("\n"),
        });
        let shared = SharedArgs {
            mode: CostMode::Display,
            timezone: Some(ccusage_core::cli::ReportTimezone::UTC),
            since: Some("20260814".parse().unwrap()),
            until: Some("20260814".parse().unwrap()),
            ..SharedArgs::default()
        };
        let rows = Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root())
            .run(|| load_session_rows(&shared, None).unwrap());
        let [row] = rows.as_slice() else {
            panic!("expected only the matching session");
        };
        assert_eq!((row.input_tokens, row.output_tokens), (12, 3));
        assert!(row.versions.as_ref().unwrap().is_empty());
        assert_eq!(
            row.first_activity.as_deref(),
            Some("2026-08-14T00:00:00.000Z")
        );
        assert_eq!(row.last_activity, row.first_activity);
    }

    #[test]
    fn session_groups_follow_paths_across_recorded_ids_and_versions() {
        let fixture = fs_fixture!({
            "projects/first/chat.jsonl": [
                r#"{"timestamp":"2026-08-14T03:00:00Z","sessionId":"a","version":"2.0.0","message":{"id":"m1","model":"one","usage":{"input_tokens":10,"output_tokens":1}}}"#,
                r#"{"timestamp":"2026-08-14T01:00:00Z","sessionId":"b","version":"1.0.0","message":{"id":"m2","model":"two","usage":{"input_tokens":20,"output_tokens":1}}}"#,
                r#"{"timestamp":"2026-08-14T02:00:00Z","message":{"id":"m3","model":"one","usage":{"input_tokens":30,"output_tokens":1}}}"#,
            ].join("\n"),
            "projects/second/chat.jsonl": r#"{"timestamp":"2026-08-14T02:00:00Z","sessionId":"a","message":{"id":"m4","usage":{"input_tokens":50,"output_tokens":1}}}"#,
        });
        let shared = SharedArgs {
            mode: CostMode::Display,
            ..SharedArgs::default()
        };
        let rows = Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root())
            .run(|| load_session_rows(&shared, None).unwrap());
        assert_eq!(rows.len(), 2);
        let row = rows
            .iter()
            .find(|row| row.project_path.as_deref() == Some("first"))
            .unwrap();
        assert_eq!(row.session_id.as_deref(), Some("chat"));
        assert_eq!(row.input_tokens, 60);
        assert_eq!(row.models_used, ["one", "two"]);
        assert_eq!(
            row.versions.as_ref().unwrap().as_slice(),
            ["1.0.0", "2.0.0"]
        );
        assert_eq!(
            row.first_activity.as_deref(),
            Some("2026-08-14T01:00:00.000Z")
        );
        assert_eq!(
            row.last_activity.as_deref(),
            Some("2026-08-14T03:00:00.000Z")
        );
    }
}
