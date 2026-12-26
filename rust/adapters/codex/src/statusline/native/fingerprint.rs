use std::{
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use ccusage_adapter_common::units::UnitError;
use ccusage_core::{Diagnostics, SkipKind, cli::DateBound};
use jiff::tz::TimeZone;

use crate::{CodexServiceTier, paths::CodexUsageFileGroup, speed::CodexSpeedPolicy};

#[derive(PartialEq, Eq)]
pub(super) struct Fingerprint {
    today: DateBound,
    timezone: TimeZone,
    speed: CodexSpeedPolicy,
    files: Vec<RolloutStamp>,
}

#[derive(PartialEq, Eq)]
struct RolloutStamp {
    path: PathBuf,
    tier: Option<CodexServiceTier>,
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(unix)]
    changed: (i64, i64),
    #[cfg(not(unix))]
    created: Option<SystemTime>,
}

impl RolloutStamp {
    fn read(path: &Path, tier: Option<CodexServiceTier>) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;

        let metadata = ccusage_core::profiler::metadata(path)?;
        Ok(Self {
            path: path.to_owned(),
            tier,
            len: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            #[cfg(not(unix))]
            created: metadata.created().ok(),
        })
    }
}

impl Fingerprint {
    pub(super) fn capture(
        today: DateBound,
        timezone: TimeZone,
        speed: CodexSpeedPolicy,
        groups: &[CodexUsageFileGroup],
        diagnostics: &Diagnostics,
    ) -> Option<Self> {
        let mut files = Vec::new();
        let mut complete = true;
        for group in groups {
            for path in &group.files {
                match RolloutStamp::read(path, group.source.configured_tier) {
                    Ok(stamp) => files.push(stamp),
                    Err(error) => {
                        complete = false;
                        UnitError::from(error).record(path, diagnostics);
                    }
                }
            }
        }
        if !complete {
            return None;
        }
        Some(Self {
            today,
            timezone,
            speed,
            files,
        })
    }
}

pub(super) fn read_succeeded(diagnostics: &Diagnostics) -> bool {
    [
        SkipKind::Unreadable,
        SkipKind::ReadInterrupted,
        SkipKind::UnreadableForkParent,
    ]
    .into_iter()
    .all(|kind| diagnostics.skipped(kind) == 0)
}

#[cfg(test)]
mod tests {
    use ccusage_core::Skip;
    use ccusage_test_support::Fixture;

    use super::*;
    use crate::paths::CodexUsageSource;

    #[test]
    #[cfg(unix)]
    fn an_unresolved_link_does_not_disable_reuse_and_its_target_is_discovered_later() {
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new();
        fixture.write_file("sessions/rollout-1.jsonl", "{}");
        symlink(
            fixture.path("target"),
            fixture.path("sessions/rollout-2.jsonl"),
        )
        .unwrap();
        let source = CodexUsageSource::new(fixture.path("sessions"), fixture.root().to_owned());
        let scan = || {
            let diagnostics = Diagnostics::new("codex");
            let groups = crate::paths::collect_deduped_codex_usage_files(
                std::slice::from_ref(&source),
                &diagnostics,
            );
            let stamp = Fingerprint::capture(
                "20260912".parse().unwrap(),
                TimeZone::UTC,
                CodexSpeedPolicy::Auto,
                &groups,
                &diagnostics,
            );
            (stamp, diagnostics.skipped(SkipKind::Unreadable))
        };
        let (first, warnings) = scan();
        assert_eq!(warnings, 1);
        assert!(first.is_some());
        assert!(scan().0 == first);
        fixture.write_file("target", "{}");
        let (repaired, warnings) = scan();
        assert_eq!(warnings, 0);
        assert!(repaired.is_some() && repaired != first);
    }

    #[test]
    fn incomplete_file_lists_cannot_match_a_shorter_scan() {
        let fixture = Fixture::new();
        let file = fixture.write_file("rollout.jsonl", "{}");
        let mut group = CodexUsageFileGroup {
            source: CodexUsageSource::new(fixture.path("sessions"), fixture.root().to_owned()),
            files: vec![file],
        };
        let diagnostics = Diagnostics::new("codex");
        let capture = |group: &CodexUsageFileGroup| {
            Fingerprint::capture(
                "20260912".parse().unwrap(),
                TimeZone::UTC,
                CodexSpeedPolicy::Auto,
                std::slice::from_ref(group),
                &diagnostics,
            )
        };
        let first = capture(&group);
        assert!(first.is_some());
        assert!(first == capture(&group));
        group.files.push(fixture.path("removed.jsonl"));
        assert!(capture(&group).is_none());
    }

    #[test]
    fn transient_read_failures_prevent_reuse_but_stable_parse_warnings_do_not() {
        for kind in [
            SkipKind::Unreadable,
            SkipKind::ReadInterrupted,
            SkipKind::UnreadableForkParent,
            SkipKind::InvalidData,
        ] {
            let diagnostics = Diagnostics::new("codex");
            diagnostics.record(Skip::unit(Path::new("rollout.jsonl"), kind, "fixture"));
            assert_eq!(read_succeeded(&diagnostics), kind == SkipKind::InvalidData);
        }
    }
}
