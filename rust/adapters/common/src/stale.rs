use std::{hash::Hash, path::Path};

use ccusage_core::{Diagnostics, PruneBefore, ReportWindow, cli::SharedArgs, fast::FxHashSet};

use crate::timestamps::changed_before;

/// The logs a report can leave unread because they were last changed before its window.
// NOTE(2026-11-23, #2531): A log records only timestamps at or before its last change, so one last changed more than a day before a past `--since` holds no usage in the window, the day being a reserve for clocks that disagree. A skipped log still detects the source.
#[derive(Clone, Copy)]
pub struct StaleLogs<'a> {
    cutoff: Option<PruneBefore>,
    diagnostics: &'a Diagnostics,
}

impl<'a> StaleLogs<'a> {
    pub fn new(shared: &SharedArgs, window: &ReportWindow, diagnostics: &'a Diagnostics) -> Self {
        Self {
            cutoff: window.prune_before(shared.clock.now().into()),
            diagnostics,
        }
    }

    pub(crate) fn is_stale_file(&self, path: &Path) -> bool {
        let stale = self
            .cutoff
            .is_some_and(|cutoff| changed_before(path, cutoff));
        if stale {
            self.diagnostics.skip_stale(path);
        }
        stale
    }

    /// Drops the stale logs among ones that cannot change what another log counts.
    pub fn retain_files<T: AsRef<Path>>(&self, files: &mut Vec<T>) {
        files.retain(|file| !self.is_stale_file(file.as_ref()));
    }

    /// Drops a log only when every log sharing its key is stale, for logs that can hold copies of one record.
    pub fn retain_file_groups<T: AsRef<Path>, K: Eq + Hash>(
        &self,
        files: &mut Vec<T>,
        key: impl Fn(&T) -> K,
    ) {
        self.retain_groups(files, key, changed_before);
    }

    /// [`Self::retain_file_groups`] for SQLite databases.
    #[cfg(feature = "sqlite")]
    pub fn retain_database_groups<T: AsRef<Path>, K: Eq + Hash>(
        &self,
        databases: &mut Vec<T>,
        key: impl Fn(&T) -> K,
    ) {
        self.retain_groups(databases, key, crate::sqlite::changed_before);
    }

    fn retain_groups<T: AsRef<Path>, K: Eq + Hash>(
        &self,
        units: &mut Vec<T>,
        key: impl Fn(&T) -> K,
        stale: fn(&Path, PruneBefore) -> bool,
    ) {
        let Some(cutoff) = self.cutoff else {
            return;
        };
        let fresh = units
            .iter()
            .filter(|unit| !stale(unit.as_ref(), cutoff))
            .map(&key)
            .collect::<FxHashSet<_>>();
        units.retain(|unit| {
            let kept = fresh.contains(&key(unit));
            if !kept {
                self.diagnostics.skip_stale(unit.as_ref());
            }
            kept
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ccusage_core::{
        Diagnostics, ReportWindow,
        cli::{ReportClock, ReportTimezone, SharedArgs},
    };
    use ccusage_test_support::{Fixture, instant, set_modified};

    use super::StaleLogs;

    fn shared(since: Option<&str>, until: Option<&str>) -> SharedArgs {
        SharedArgs {
            since: since.map(|date| date.parse().unwrap()),
            until: until.map(|date| date.parse().unwrap()),
            timezone: Some(ReportTimezone::UTC),
            clock: ReportClock::Fixed(instant("2099-07-01T00:00:00Z").into()),
            ..SharedArgs::default()
        }
    }

    fn logs(fixture: &Fixture, logs: &[(&str, &str)]) -> Vec<PathBuf> {
        logs.iter()
            .map(|(name, modified)| {
                let path = fixture.write_file(name, "{}\n");
                set_modified(&path, instant(modified));
                path
            })
            .collect()
    }

    const OLD: &str = "2099-05-01T00:00:00Z";
    const NEW: &str = "2099-06-02T00:00:00Z";

    #[test]
    fn keeps_every_log_that_shares_a_key_with_a_fresh_one() {
        let fixture = Fixture::new();
        let mut files = logs(
            &fixture,
            &[("a/x", OLD), ("b/x", NEW), ("a/y", OLD), ("a/z", NEW)],
        );
        let shared = shared(Some("20990601"), None);
        let diagnostics = Diagnostics::new("test");
        StaleLogs::new(&shared, &ReportWindow::from_shared(&shared), &diagnostics)
            .retain_file_groups(&mut files, |file| file.file_name().unwrap().to_owned());

        assert_eq!(
            files,
            [
                fixture.path("a/x"),
                fixture.path("b/x"),
                fixture.path("a/z")
            ]
        );
        assert!(diagnostics.skipped_stale());
    }

    #[test]
    fn reads_everything_without_a_since_date() {
        for shared in [shared(None, None), shared(None, Some("20990601"))] {
            let fixture = Fixture::new();
            let mut files = logs(&fixture, &[("a", OLD)]);
            let diagnostics = Diagnostics::new("test");
            let stale = StaleLogs::new(&shared, &ReportWindow::from_shared(&shared), &diagnostics);
            stale.retain_files(&mut files);
            stale.retain_file_groups(&mut files, |_| ());

            assert_eq!(files.len(), 1);
            assert!(!diagnostics.skipped_stale());
        }
    }
}
