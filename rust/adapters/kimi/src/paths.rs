use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{Arc, OnceLock},
};

use ccusage_adapter_common::roots::{self, RootsEnv};

use ccusage_adapter_common::{DirectoryMatch, collect_layout_files};
use ccusage_core::Diagnostics;

use crate::Result;

pub(super) const KIMI_DATA_DIR_ENV: &str = "KIMI_DATA_DIR";
const KIMI_SESSIONS_DIR_NAME: &str = "sessions";
const KIMI_WIRE_FILE_NAME: &str = "wire.jsonl";

fn paths() -> Result<Vec<PathBuf>> {
    Ok(roots::resolve(RootsEnv::List(KIMI_DATA_DIR_ENV), || {
        crate::cli::home::home_dir()
            .into_iter()
            .flat_map(|home| [".kimi", ".kimi-code"].map(|path| home.join(path)))
            .collect()
    }))
}

pub(super) fn discover_wire_files(diagnostics: &Diagnostics) -> Result<Vec<WireFile>> {
    let sessions = paths()?
        .into_iter()
        .map(|path| path.join(KIMI_SESSIONS_DIR_NAME))
        .collect::<Vec<_>>();
    let groups = collect_layout_files(
        &sessions,
        &|_, relative| {
            if relative.components().count() <= 4 {
                DirectoryMatch::ByDepth
            } else {
                DirectoryMatch::Skip
            }
        },
        &|i, path| is_kimi_wire_file(&sessions[i], path),
        diagnostics,
    );
    let mut files = sessions
        .iter()
        .zip(groups)
        .flat_map(|(dir, paths)| WireFile::from_paths(dir, paths))
        .collect::<Vec<_>>();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

// NOTE(2026-07-09, #1362): Kimi CLI writes `sessions/<group>/<session>/wire.jsonl`. Kimi Code adds an `agents/<agent>` level under the session, so discovery accepts both depths.
fn is_kimi_wire_file(sessions_path: &Path, file_path: &Path) -> bool {
    file_path
        .file_name()
        .is_some_and(|name| name == KIMI_WIRE_FILE_NAME)
        && file_path.strip_prefix(sessions_path).is_ok_and(|relative| {
            matches!(
                relative
                    .components()
                    .filter(|component| matches!(component, Component::Normal(_)))
                    .count(),
                3 | 5
            )
        })
}

#[derive(Debug)]
pub(super) struct WireConfig {
    pub(super) root: Option<PathBuf>,
    pub(super) model: OnceLock<String>,
}

#[derive(Debug)]
pub(super) struct WireFile {
    path: PathBuf,
    pub(super) session_id: String,
    pub(super) config: Arc<WireConfig>,
}

impl AsRef<Path> for WireFile {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl WireFile {
    pub(super) fn from_paths(sessions: &Path, paths: Vec<PathBuf>) -> Vec<Self> {
        let mut configs = HashMap::new();
        paths
            .into_iter()
            .filter_map(|path| {
                if path
                    .file_name()
                    .is_none_or(|name| name != KIMI_WIRE_FILE_NAME)
                {
                    return None;
                }
                let parent = path.parent();
                let relative = path.strip_prefix(sessions).ok()?;
                let session = if relative.components().count() == 5
                    && relative.iter().nth(2).is_some_and(|name| name == "agents")
                {
                    parent.and_then(Path::parent).and_then(Path::parent)
                } else {
                    parent
                };
                let root = session
                    .and_then(Path::parent)
                    .and_then(Path::parent)
                    .and_then(Path::parent)
                    .map(Path::to_path_buf);
                let session_id = session
                    .and_then(Path::file_name)
                    .and_then(|name| name.to_str())
                    .filter(|name| !name.is_empty())
                    .unwrap_or("unknown")
                    .to_string();
                let config = Arc::clone(configs.entry(root.clone()).or_insert_with(|| {
                    Arc::new(WireConfig {
                        root,
                        model: OnceLock::new(),
                    })
                }));
                Some(Self {
                    path,
                    session_id,
                    config,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_named_agents_is_not_a_nested_agent_directory() {
        let fixture = fs_fixture!({
            "sessions/agents/task/wire.jsonl": "{}\n",
            "sessions/ws/sessions/agents/worker/wire.jsonl": "{}\n",
        });
        Environment::with_var(KIMI_DATA_DIR_ENV, fixture.root()).run(|| {
            let files = discover_wire_files(&Diagnostics::new("kimi")).unwrap();
            assert_eq!(files.len(), 2);
            assert_eq!(files[0].session_id, "task");
            assert_eq!(files[1].session_id, "sessions");
            for file in files {
                assert_eq!(file.config.root.as_deref(), Some(fixture.root()));
            }
        })
    }

    #[test]
    fn configured_roots_ignore_unrelated_sessions_ancestors() {
        let fixture = fs_fixture!({
            "backup/sessions/kimi/sessions/wire.jsonl": "{}\n",
            "backup/sessions/kimi/sessions/group/session/wire.jsonl": "{}\n",
        });
        Environment::with_var(KIMI_DATA_DIR_ENV, fixture.path("backup/sessions/kimi")).run(|| {
            let files = discover_wire_files(&Diagnostics::new("kimi")).unwrap();
            assert_eq!(
                files
                    .iter()
                    .map(|file| file.path.clone())
                    .collect::<Vec<_>>(),
                vec![fixture.path("backup/sessions/kimi/sessions/group/session/wire.jsonl")]
            );
        })
    }
    use ccusage_test_support::{Environment, fs_fixture};

    #[cfg(unix)]
    #[test]
    fn a_group_link_can_expose_a_wire_file_at_a_supported_depth() {
        let fixture = fs_fixture!({
            "sessions/backup/project/s/wire.jsonl": "{}\n",
            "sessions/loose/wire.jsonl": "{}\n",
        });
        std::os::unix::fs::symlink(
            fixture.path("sessions/backup/project"),
            fixture.path("sessions/p"),
        )
        .unwrap();
        std::os::unix::fs::symlink(fixture.path("sessions"), fixture.path("sessions/cycle"))
            .unwrap();
        Environment::with_var(KIMI_DATA_DIR_ENV, fixture.root()).run(|| {
            let files = discover_wire_files(&Diagnostics::new("kimi")).unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].path, fixture.path("sessions/p/s/wire.jsonl"));
        })
    }

    #[test]
    fn discovers_wire_jsonl_files_under_sessions_group_session() {
        let fixture = fs_fixture!({
            "sessions/group/session/wire.jsonl": "{}\n",
            "sessions/group/session/other.jsonl": "{}\n",
            "sessions/nested/path/session/wire.jsonl": "{}\n",
        });
        Environment::with_var(KIMI_DATA_DIR_ENV, fixture.root()).run(|| {
            let files = discover_wire_files(&Diagnostics::new("kimi"))
                .unwrap()
                .into_iter()
                .map(|file| file.path)
                .collect::<Vec<_>>();

            assert_eq!(
                files,
                vec![fixture.path("sessions/group/session/wire.jsonl")]
            );
        })
    }

    #[test]
    fn discovers_both_old_and_new_layouts_and_skips_non_wire_files() {
        let fixture = fs_fixture!({
            "sessions/ws/session-c/agents/agent-1/wire.jsonl": "{}\n",
            "sessions/ws/session-c/agents/agent-1/other.jsonl": "{}\n",
            "sessions/group/session-d/wire.jsonl": "{}\n",
        });
        Environment::with_var(KIMI_DATA_DIR_ENV, fixture.root()).run(|| {
            let files = discover_wire_files(&Diagnostics::new("kimi"))
                .unwrap()
                .into_iter()
                .map(|file| file.path)
                .collect::<Vec<_>>();

            assert_eq!(
                files,
                vec![
                    fixture.path("sessions/group/session-d/wire.jsonl"),
                    fixture.path("sessions/ws/session-c/agents/agent-1/wire.jsonl"),
                ]
            );
        })
    }
}
