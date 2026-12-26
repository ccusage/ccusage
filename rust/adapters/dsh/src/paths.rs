use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use ccusage_adapter_common::roots::{self, RootsEnv};

use ccusage_adapter_common::{dedupe::dedupe_preferred, visit_file_candidates};

use crate::{Diagnostics, Result};

pub(super) const DSH_HOME_ENV: &str = "DSH_HOME";
const DSH_HOME_DIR_NAME: &str = ".dsh";
const DSH_SESSIONS_DIR_NAME: &str = "sessions";
const COMPRESSED_SUFFIX: &str = ".zstd";

fn roots() -> Vec<PathBuf> {
    roots::resolve(RootsEnv::List(DSH_HOME_ENV), || {
        crate::cli::home::home_dir()
            .map(|home| home.join(DSH_HOME_DIR_NAME))
            .into_iter()
            .collect()
    })
}

// NOTE(2026-11-16, #2112): DeepSeek Harness retains older immutable log generations after migrating a session. Only the newest generation should contribute usage.
pub(super) fn discover_session_files(diagnostics: &Diagnostics) -> Result<Vec<PathBuf>> {
    struct Generation {
        number: u32,
        order: usize,
        file: PathBuf,
        identity: PathBuf,
        owned: bool,
    }
    let sessions = roots()
        .into_iter()
        .map(|dir| dir.join(DSH_SESSIONS_DIR_NAME))
        .collect::<Vec<_>>();
    let mut newest = BTreeMap::<(usize, PathBuf), Generation>::new();
    let mut superseded = BTreeSet::new();
    let mut order = 0;
    let _ = visit_file_candidates(
        &sessions,
        &|_, path| session_generation(path).is_some(),
        &mut |entry| {
            let file = entry.path;
            let (Some(number), Some(dir)) = (session_generation(&file), file.parent()) else {
                return ControlFlow::Continue(());
            };
            order += 1;
            let owned = !entry.is_symlink;
            let key = (entry.root, dir.to_path_buf());
            let candidate = Generation {
                number,
                order,
                file,
                identity: entry.identity,
                owned,
            };
            if newest
                .get(&key)
                .is_none_or(|previous| previous.number < number)
            {
                if let Some(previous) = newest.insert(key, candidate)
                    && previous.owned
                {
                    superseded.insert(previous.identity);
                }
            } else if owned {
                superseded.insert(candidate.identity);
            }
            ControlFlow::Continue(())
        },
        diagnostics,
    );
    let owned_winners = newest
        .values()
        .filter(|log| log.owned)
        .map(|log| log.identity.clone())
        .collect::<BTreeSet<_>>();
    let superseded = superseded
        .into_iter()
        .filter(|identity| !owned_winners.contains(identity))
        .collect::<BTreeSet<_>>();
    // NOTE(2026-12-24, #2786): The newest generation can link to another root. Deduplicating before selection would revive the older file.
    let files = dedupe_preferred(
        newest
            .into_values()
            .filter(|log| !superseded.contains(&log.identity)),
        |log| log.identity.clone(),
        |next, old| next.order < old.order,
    );
    Ok(files.into_iter().map(|log| log.file).collect())
}

fn session_generation(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    let name = name.strip_suffix(COMPRESSED_SUFFIX).unwrap_or(name);
    let stem = name.strip_prefix("session")?.strip_suffix(".jsonl")?;
    if stem.is_empty() {
        return Some(0);
    }
    let digits = stem.strip_prefix(".v")?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

pub(super) fn is_compressed(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(COMPRESSED_SUFFIX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::{Environment, fs_fixture};

    #[test]
    fn parses_session_generations_from_file_names() {
        assert_eq!(session_generation(Path::new("a/session.jsonl")), Some(0));
        assert_eq!(session_generation(Path::new("a/session.v4.jsonl")), Some(4));
        assert_eq!(
            session_generation(Path::new("a/session.v12.jsonl.zstd")),
            Some(12)
        );
        assert_eq!(session_generation(Path::new("a/session.lock")), None);
        assert_eq!(session_generation(Path::new("a/session.v.jsonl")), None);
        assert_eq!(session_generation(Path::new("a/session.vx.jsonl")), None);
        assert_eq!(session_generation(Path::new("a/other.jsonl")), None);
    }

    #[test]
    fn discovers_only_the_newest_generation_per_session_directory() {
        let fixture = fs_fixture!({
            "sessions/--home-u-proj--/s1/session.v3.jsonl.zstd": "",
            "sessions/--home-u-proj--/s1/session.v4.jsonl.zstd": "",
            "sessions/--home-u-proj--/s1/session.lock": "",
            "sessions/--home-u-proj--/s2/session.jsonl": "",
            "sessions/_no-cwd/s3/session.v4.jsonl": "",
            "sessions/_no-cwd/s3/notes.jsonl": "",
        });
        Environment::with_var(DSH_HOME_ENV, fixture.root()).run(|| {
            assert_eq!(
                discover_session_files(&Diagnostics::new("dsh")).unwrap(),
                vec![
                    fixture.path("sessions/--home-u-proj--/s1/session.v4.jsonl.zstd"),
                    fixture.path("sessions/--home-u-proj--/s2/session.jsonl"),
                    fixture.path("sessions/_no-cwd/s3/session.v4.jsonl"),
                ]
            );
        })
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_newest_generation_does_not_revive_older_history() {
        let fixture = fs_fixture!({
            "first/sessions/p/a/session.v4.jsonl": "",
            "second/sessions/p/b/session.v3.jsonl": "",
        });
        let target = fixture.path("first/sessions/p/a/session.v4.jsonl");
        std::os::unix::fs::symlink(
            &target,
            fixture.path("second/sessions/p/b/session.v4.jsonl"),
        )
        .unwrap();
        for (a, b) in [("first", "second"), ("second", "first")] {
            let roots = format!(
                "{},{}",
                fixture.path(a).display(),
                fixture.path(b).display()
            );
            Environment::with_var(DSH_HOME_ENV, &roots).run(|| {
                let files = discover_session_files(&Diagnostics::new("dsh")).unwrap();
                assert_eq!(files.as_slice(), std::slice::from_ref(&target));
            });
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_alias_does_not_revive_a_generation_superseded_in_its_session_directory() {
        let fixture = fs_fixture!({
            "first/sessions/p/a/session.v3.jsonl": "",
            "first/sessions/p/a/session.v4.jsonl": "",
        });
        fixture.create_dir_all("second/sessions/p/b");
        std::os::unix::fs::symlink(
            fixture.path("first/sessions/p/a/session.v3.jsonl"),
            fixture.path("second/sessions/p/b/session.v3.jsonl"),
        )
        .unwrap();
        let target = fixture.path("first/sessions/p/a/session.v4.jsonl");
        for (a, b) in [("first", "second"), ("second", "first")] {
            let roots = format!(
                "{},{}",
                fixture.path(a).display(),
                fixture.path(b).display()
            );
            Environment::with_var(DSH_HOME_ENV, &roots).run(|| {
                let files = discover_session_files(&Diagnostics::new("dsh")).unwrap();
                assert_eq!(files.as_slice(), std::slice::from_ref(&target));
            });
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_owned_newest_generation_survives_a_lower_generation_alias_elsewhere() {
        let fixture = fs_fixture!({
            "sessions/p/a/session.v4.jsonl": "",
            "sessions/p/b/session.v4.jsonl": "",
        });
        let owned = fixture.path("sessions/p/a/session.v4.jsonl");
        let other = fixture.path("sessions/p/b/session.v4.jsonl");
        std::os::unix::fs::symlink(&owned, fixture.path("sessions/p/b/session.v3.jsonl")).unwrap();
        Environment::with_var(DSH_HOME_ENV, fixture.root()).run(|| {
            assert_eq!(
                discover_session_files(&Diagnostics::new("dsh")).unwrap(),
                vec![owned, other]
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn an_owned_newest_generation_survives_a_lower_generation_alias_in_another_root() {
        let fixture = fs_fixture!({ "first/sessions/p/a/session.v4.jsonl": "" });
        fixture.create_dir_all("second/sessions/p/b");
        let owned = fixture.path("first/sessions/p/a/session.v4.jsonl");
        std::os::unix::fs::symlink(&owned, fixture.path("second/sessions/p/b/session.v3.jsonl"))
            .unwrap();
        for (a, b) in [("first", "second"), ("second", "first")] {
            let roots = format!(
                "{},{}",
                fixture.path(a).display(),
                fixture.path(b).display()
            );
            Environment::with_var(DSH_HOME_ENV, &roots).run(|| {
                let files = discover_session_files(&Diagnostics::new("dsh")).unwrap();
                assert_eq!(files.as_slice(), std::slice::from_ref(&owned));
            });
        }
    }

    #[test]
    fn reads_every_root_listed_in_dsh_home() {
        let first = fs_fixture!({ "sessions/p/a/session.v4.jsonl": "" });
        let second = fs_fixture!({ "sessions/p/b/session.v4.jsonl": "" });
        let value = format!(
            "{}, ,{},/missing/dsh-home",
            first.root().display(),
            second.root().display()
        );
        Environment::with_var(DSH_HOME_ENV, &value).run(|| {
            assert_eq!(
                discover_session_files(&Diagnostics::new("dsh")).unwrap(),
                vec![
                    first.path("sessions/p/a/session.v4.jsonl"),
                    second.path("sessions/p/b/session.v4.jsonl"),
                ]
            );
        })
    }
}
