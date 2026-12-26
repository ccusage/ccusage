use std::path::PathBuf;

use ccusage_adapter_common::roots::{self, RootsEnv};

use crate::Result;
use ccusage_adapter_common::collect_files_in_roots;
use ccusage_core::Diagnostics;

pub(super) const DROID_SESSIONS_DIR_ENV: &str = "DROID_SESSIONS_DIR";

// NOTE(2026-05-19, #1028): Factory Droid stores cumulative session counters in .settings.json snapshots alongside its JSONL transcripts. Read the snapshots as the source of token totals.
pub(super) fn discover_settings_files(diagnostics: &Diagnostics) -> Result<Vec<PathBuf>> {
    Ok(collect_files_in_roots(
        &droid_session_paths()?,
        &|_, path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".settings.json"))
        },
        diagnostics,
    ))
}

fn droid_session_paths() -> Result<Vec<PathBuf>> {
    Ok(roots::resolve(
        RootsEnv::List(DROID_SESSIONS_DIR_ENV),
        || {
            crate::cli::home::home_dir()
                .into_iter()
                .flat_map(|home| [".factory/sessions"].map(|path| home.join(path)))
                .collect()
        },
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use ccusage_test_support::{Environment, fs_fixture};
    use std::os::unix::fs::symlink;

    #[test]
    fn a_json_file_is_only_eligible_via_its_settings_alias() {
        let fixture = fs_fixture!({"other.json": "{}"});
        let snapshot = fixture.path("session.settings.json");
        symlink(fixture.path("other.json"), &snapshot).unwrap();
        Environment::with_var(DROID_SESSIONS_DIR_ENV, fixture.root()).run(|| {
            assert_eq!(
                discover_settings_files(&Diagnostics::new("droid")).unwrap(),
                [snapshot]
            );
        })
    }

    #[test]
    fn linked_settings_keep_the_original_session_id_in_both_root_orders() {
        let fixture = fs_fixture!({
            "main/current.settings.json": "{}",
            "backup/independent.settings.json": "{}",
        });
        let original = fixture.path("main/current.settings.json");
        let backup = fixture.path("backup");
        let main = fixture.path("main");
        symlink(&original, backup.join("alias.settings.json")).unwrap();
        for (first, second) in [(&main, &backup), (&backup, &main)] {
            let roots = format!("{},{}", first.display(), second.display());
            Environment::with_var(DROID_SESSIONS_DIR_ENV, roots).run(|| {
                let mut files = discover_settings_files(&Diagnostics::new("droid")).unwrap();
                files.sort();
                assert_eq!(
                    files,
                    [backup.join("independent.settings.json"), original.clone()]
                );
            });
        }
    }
}
