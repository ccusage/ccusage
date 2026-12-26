use std::path::PathBuf;

use ccusage_adapter_common::roots::{self, RootsEnv};

use crate::Result;

const PI_AGENT_DIR_ENV: &str = "PI_AGENT_DIR";

fn configured(raw: &str) -> Option<Vec<PathBuf>> {
    let home = crate::cli::home::home_dir();
    crate::cli::home::parse_paths(raw.as_ref(), Some(','), home.as_deref())
}

fn directories(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()) && path.is_dir())
        .collect()
}

pub fn paths(sessions_path: Option<&str>, agent_dir: Option<&str>) -> Result<Vec<PathBuf>> {
    let stores = sessions_path.and_then(configured);
    let agents = agent_dir.and_then(configured);
    if stores.is_some() || agents.is_some() {
        let agent_stores = agents
            .into_iter()
            .flatten()
            .map(|agent| agent.join("sessions"));
        return Ok(directories(
            stores.into_iter().flatten().chain(agent_stores),
        ));
    }
    let candidates: Vec<PathBuf> = RootsEnv::List(PI_AGENT_DIR_ENV)
        .configured()
        .unwrap_or_else(|| {
            roots::default_candidates(false, || {
                crate::cli::home::home_dir()
                    .map(|home| home.join(".pi/agent/sessions"))
                    .into_iter()
                    .collect()
            })
        });
    Ok(directories(candidates))
}

pub fn named_store_paths(raw: &str) -> Result<Vec<PathBuf>> {
    Ok(directories(configured(raw).unwrap_or_default()))
}

#[derive(Eq, Hash, PartialEq)]
pub enum TranscriptId {
    #[cfg(unix)]
    File(u64, u64),
    #[cfg(windows)]
    File(file_id::FileId),
    Path(PathBuf),
}

pub(super) fn transcript(file: &std::path::Path) -> TranscriptId {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(stat) = ccusage_core::profiler::metadata(file)
            && stat.ino() != 0
        {
            return TranscriptId::File(stat.dev(), stat.ino());
        }
    }
    #[cfg(windows)]
    {
        ccusage_core::profiler::count("io.open", 1);
        if let Ok(id) = file_id::get_high_res_file_id(file) {
            return TranscriptId::File(id);
        }
    }
    TranscriptId::Path(ccusage_core::cli::home::path_identity(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::{Environment, fs_fixture};

    #[test]
    fn default_store_keeps_a_project_named_sessions() {
        let fixture = fs_fixture!({});
        let store = fixture.create_dir_all(".pi/agent/sessions");
        fixture.create_dir_all(".pi/agent/sessions/sessions");
        fixture.create_dir_all(".pi/agent/sessions/another-project");
        ccusage_test_support::Environment::with_vars([
            ("HOME", Some(fixture.root().into())),
            (PI_AGENT_DIR_ENV, None),
        ])
        .run(|| {
            assert_eq!(paths(None, None).unwrap(), vec![store]);
        })
    }

    #[test]
    fn named_store_path_expands_home_directory() {
        let fixture = fs_fixture!({});
        let store = fixture.create_dir_all(".omp/agent/sessions");
        Environment::with_var("HOME", fixture.root()).run(|| {
            let paths = named_store_paths("~/.omp/agent/sessions").unwrap();

            assert_eq!(paths, vec![store]);
        })
    }

    #[test]
    fn explicit_paths_keep_a_project_named_sessions() {
        let fixture = fs_fixture!({});
        let store = fixture.create_dir_all("pi-store");
        fixture.create_dir_all("pi-store/sessions");
        fixture.create_dir_all("pi-store/another-project");
        let raw = store.display().to_string();

        assert_eq!(paths(Some(&raw), None).unwrap(), vec![store.clone()]);
        assert_eq!(named_store_paths(&raw).unwrap(), vec![store.clone()]);
        Environment::with_var(PI_AGENT_DIR_ENV, &raw).run(|| {
            assert_eq!(paths(None, None).unwrap(), vec![store]);
        })
    }

    #[test]
    fn agent_directory_option_reads_each_sessions_store() {
        let fixture = fs_fixture!({});
        let agent = fixture.create_dir_all(".pi/agent");
        let sessions = fixture.create_dir_all(".pi/agent/sessions");
        let other = fixture.create_dir_all("other-store");
        let without_sessions = fixture.create_dir_all("empty-agent");
        let agents = format!("{},{}", agent.display(), without_sessions.display());
        Environment::with_vars([
            ("HOME", Some(fixture.root().into())),
            (PI_AGENT_DIR_ENV, Some(other.clone().into())),
        ])
        .run(|| {
            assert_eq!(paths(None, Some(&agents)).unwrap(), vec![sessions.clone()]);
            assert_eq!(
                paths(None, Some("~/.pi/agent")).unwrap(),
                vec![sessions.clone()]
            );
            assert_eq!(
                paths(Some(&other.display().to_string()), Some(&agents)).unwrap(),
                vec![other.clone(), sessions]
            );
        })
    }

    #[test]
    fn named_store_path_matches_pi_path_list_semantics() {
        let fixture = fs_fixture!({});
        let first = fixture.create_dir_all("first/sessions");
        let second = fixture.create_dir_all("second/sessions");
        let missing = fixture.path("missing/sessions");

        let raw = format!(
            " {}, {}, {}, {} ",
            first.display(),
            second.display(),
            first.display(),
            missing.display()
        );
        let paths = named_store_paths(&raw).unwrap();

        assert_eq!(paths, vec![first, second]);
    }

    #[test]
    fn configured_and_environment_paths_expand_home() {
        let fixture = fs_fixture!({});
        let store = fixture.create_dir_all(".pi/agent/sessions/project-a");
        let store = store.parent().unwrap().to_path_buf();
        ccusage_test_support::Environment::with_vars([
            ("HOME", Some(fixture.root().into())),
            (PI_AGENT_DIR_ENV, Some(" ~/.pi/agent/sessions ".into())),
        ])
        .run(|| {
            assert_eq!(paths(None, None).unwrap(), vec![store.clone()]);
            assert_eq!(
                paths(Some(" , , "), Some(" , ")).unwrap(),
                vec![store.clone()]
            );
            assert_eq!(
                paths(Some("~/.pi/agent/sessions"), None).unwrap(),
                vec![store]
            );
        })
    }
}
