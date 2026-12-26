use std::path::{Component, Path, PathBuf};

use ccusage_core::cli::environment::Environment;

use ccusage_adapter_common::{
    DirectoryMatch, collect_layout_files,
    roots::{self, RootsEnv},
};

use crate::Result;
use ccusage_core::Diagnostics;

pub(super) const CLINE_DATA_DIR_ENV: &str = "CLINE_DATA_DIR";
const CLINE_EXTENSION_ID: &str = "saoudrizwan.claude-dev";
const EDITORS: [&str; 5] = ["Code", "Code - Insiders", "Cursor", "Windsurf", "VSCodium"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceKind {
    Extension,
    Cli,
    CliTask,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SourceFile {
    pub path: PathBuf,
    pub kind: SourceKind,
    pub session_id: String,
}

pub(super) fn discover_files(diagnostics: &Diagnostics) -> Result<Vec<SourceFile>> {
    let roots = data_roots()?;
    let mut dirs = Vec::new();
    let mut bases = Vec::new();
    for root in &roots {
        for layout in ["data/sessions", "data/tasks", "sessions", "tasks"] {
            dirs.push(root.join(layout));
            bases.push(root);
        }
    }
    let groups = collect_layout_files(
        &dirs,
        &|i, relative| match relative.components().count() {
            0 => DirectoryMatch::ByDepth,
            1 if dirs[i].ends_with("sessions") => DirectoryMatch::ByName,
            1 => DirectoryMatch::ByDepth,
            _ => DirectoryMatch::Skip,
        },
        &|i, path| classify_file(bases[i], path).is_some(),
        diagnostics,
    );
    let mut files = Vec::new();
    for (root, paths) in bases.into_iter().zip(groups) {
        for path in paths {
            let Some((kind, session_id)) = classify_file(root, &path) else {
                continue;
            };
            files.push(SourceFile {
                path,
                kind,
                session_id,
            });
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

fn data_roots() -> Result<Vec<PathBuf>> {
    Ok(roots::resolve(
        RootsEnv::List(CLINE_DATA_DIR_ENV),
        default_roots,
    ))
}

fn default_roots() -> Vec<PathBuf> {
    let environment = Environment::current();
    let mut roots = Vec::new();
    roots.extend(crate::cli::home::home_dir_in(&environment).map(|home| home.join(".cline")));
    for config_dir in crate::cli::home::app_config_dirs_in(&environment) {
        for editor in EDITORS {
            roots.push(
                config_dir
                    .join(editor)
                    .join("User/globalStorage")
                    .join(CLINE_EXTENSION_ID),
            );
        }
    }
    roots
}

fn classify_file(root: &Path, path: &Path) -> Option<(SourceKind, String)> {
    let components = path
        .strip_prefix(root)
        .ok()?
        .components()
        .filter_map(|component| match component {
            Component::Normal(value) => value.to_str(),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => None,
        })
        .collect::<Vec<_>>();

    match components.as_slice() {
        ["tasks", session_id, "ui_messages.json"] if !session_id.is_empty() => {
            Some((SourceKind::Extension, (*session_id).to_string()))
        }
        // NOTE(2026-11-10, Cline CLI 2.8, #1977): Older Cline CLI releases stored task transcripts under data/tasks. Those files use the extension's ui_messages.json format.
        ["data", "tasks", session_id, "ui_messages.json"] if !session_id.is_empty() => {
            Some((SourceKind::CliTask, (*session_id).to_string()))
        }
        ["data", "sessions", session_id, filename] if is_cli_session_file(session_id, filename) => {
            Some((SourceKind::Cli, (*session_id).to_string()))
        }
        ["sessions", session_id, filename] if is_cli_session_file(session_id, filename) => {
            Some((SourceKind::Cli, (*session_id).to_string()))
        }
        _ => None,
    }
}

fn is_cli_session_file(session_id: &str, filename: &str) -> bool {
    !session_id.is_empty() && filename == format!("{session_id}.messages.json")
}

impl AsRef<Path> for SourceFile {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::{Environment, fs_fixture, read_fixture_dir};

    #[cfg(unix)]
    #[test]
    fn diagnosed_discovery_keeps_healthy_tasks_when_a_sibling_is_unreadable() {
        use std::{fs, os::unix::fs::PermissionsExt};

        let fixture = fs_fixture!({
            "tasks/blocked/ui_messages.json": "[]",
            "tasks/healthy/ui_messages.json": "[]",
        });
        Environment::with_var(CLINE_DATA_DIR_ENV, fixture.root()).run(|| {
            let blocked = fixture.path("tasks/blocked");
            fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
            let denied = read_fixture_dir(&blocked).is_err();
            let diagnostics = Diagnostics::new("cline");
            let files = discover_files(&diagnostics);
            fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
            let files = files.unwrap();
            if !denied {
                return;
            }

            assert_eq!(files.len(), 1);
            assert_eq!(files[0].session_id, "healthy");
            assert_eq!(diagnostics.skipped(ccusage_core::SkipKind::Unreadable), 1);
        })
    }

    #[cfg(unix)]
    #[test]
    fn a_session_alias_must_match_the_message_filename_before_deduplication() {
        let fixture = fs_fixture!({
            "sessions/backup/s.messages.json": "{}",
        });
        std::os::unix::fs::symlink(fixture.path("sessions/backup"), fixture.path("sessions/s"))
            .unwrap();
        Environment::with_var(CLINE_DATA_DIR_ENV, fixture.root()).run(|| {
            let files = discover_files(&Diagnostics::new("cline")).unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].path, fixture.path("sessions/s/s.messages.json"));
        })
    }

    #[cfg(unix)]
    #[test]
    fn original_task_owns_its_session_across_roots_and_layouts() {
        use std::os::unix::fs::symlink;

        let fixture = fs_fixture!({
            "owner/tasks/real/ui_messages.json": "[]",
            "owner/tasks/copy/ui_messages.json": "[]",
        });
        let owner = fixture.path("owner");
        let linked = fixture.path("linked");
        let original = owner.join("tasks/real/ui_messages.json");
        let tasks = fixture.create_dir_all("linked/tasks");
        symlink(owner.join("tasks/real"), tasks.join("alias")).unwrap();
        let cli = fixture.create_dir_all("owner/data/sessions/alias");
        symlink(&original, cli.join("alias.messages.json")).unwrap();
        for roots in [[&linked, &owner], [&owner, &linked]] {
            let configured = format!("{},{}", roots[0].display(), roots[1].display());
            Environment::with_var(CLINE_DATA_DIR_ENV, configured).run(|| {
                let files = discover_files(&Diagnostics::new("cline")).unwrap();
                assert_eq!(files.len(), 2);
                assert_eq!(files[0].session_id, "copy");
                assert_eq!(files[1].path, original);
                assert_eq!(files[1].kind, SourceKind::Extension);
                assert_eq!(files[1].session_id, "real");
            });
        }
    }

    #[test]
    fn discovers_extension_cli_task_and_both_cli_session_layouts_from_configured_roots() {
        let extension = fs_fixture!({
            "tasks/task-a/ui_messages.json": "[]",
            "tasks/nested/task-b/ui_messages.json": "[]",
            "tasks/task-c/other.json": "{}",
        });
        let cli_root = fs_fixture!({
            "data/sessions/cli-a/cli-a.messages.json": "{}",
            "data/sessions/cli-b/another.messages.json": "{}",
        });
        let cli_data = fs_fixture!({
            "sessions/cli-c/cli-c.messages.json": "{}",
        });
        let legacy_cli_tasks = fs_fixture!({
            "data/tasks/cli-task-a/ui_messages.json": "[]",
        });
        let configured = format!(
            "{},{},{},{}",
            extension.root().display(),
            cli_root.root().display(),
            cli_data.root().display(),
            legacy_cli_tasks.root().display()
        );
        Environment::with_var(CLINE_DATA_DIR_ENV, configured).run(|| {
            let files = discover_files(&Diagnostics::new("cline")).unwrap();

            let mut expected = vec![
                SourceFile {
                    path: cli_root.path("data/sessions/cli-a/cli-a.messages.json"),
                    kind: SourceKind::Cli,
                    session_id: "cli-a".to_string(),
                },
                SourceFile {
                    path: cli_data.path("sessions/cli-c/cli-c.messages.json"),
                    kind: SourceKind::Cli,
                    session_id: "cli-c".to_string(),
                },
                SourceFile {
                    path: legacy_cli_tasks.path("data/tasks/cli-task-a/ui_messages.json"),
                    kind: SourceKind::CliTask,
                    session_id: "cli-task-a".to_string(),
                },
                SourceFile {
                    path: extension.path("tasks/task-a/ui_messages.json"),
                    kind: SourceKind::Extension,
                    session_id: "task-a".to_string(),
                },
            ];
            expected.sort_by(|left, right| left.path.cmp(&right.path));
            assert_eq!(files, expected);
        })
    }

    #[test]
    fn configured_roots_replace_defaults_and_alias_roots_are_deduplicated() {
        let fixture = fs_fixture!({
            "tasks/task-a/ui_messages.json": "[]",
        });
        let configured = format!("{},{}", fixture.root().display(), fixture.root().display());
        Environment::with_var(CLINE_DATA_DIR_ENV, configured).run(|| {
            let files = discover_files(&Diagnostics::new("cline")).unwrap();

            assert_eq!(files.len(), 1);
            assert_eq!(files[0].session_id, "task-a");
        })
    }

    #[test]
    fn empty_configured_roots_fall_back_to_default_discovery() {
        let fixture = fs_fixture!({
            ".cline/tasks/task-a/ui_messages.json": "[]",
        });
        ccusage_test_support::Environment::with_vars([
            (CLINE_DATA_DIR_ENV, Some(" , ".into())),
            ("HOME", Some(fixture.root().into())),
            ("USERPROFILE", None),
            ("APPDATA", None),
            ("XDG_CONFIG_HOME", None),
        ])
        .run(|| {
            let files = discover_files(&Diagnostics::new("cline")).unwrap();

            assert_eq!(files.len(), 1);
            assert_eq!(files[0].session_id, "task-a");
        })
    }

    #[test]
    fn default_roots_cover_supported_editors_and_cline_cli() {
        ccusage_test_support::Environment::with_vars([
            ("HOME", Some("/tmp/cline-home".into())),
            ("APPDATA", Some("/tmp/cline-appdata".into())),
            ("XDG_CONFIG_HOME", Some("/tmp/cline-config".into())),
            ("USERPROFILE", None),
        ])
        .run(|| {
            let roots = default_roots();

            for editor in EDITORS {
                assert!(
                    roots.contains(
                        &PathBuf::from("/tmp/cline-home/Library/Application Support")
                            .join(editor)
                            .join("User/globalStorage")
                            .join(CLINE_EXTENSION_ID)
                    )
                );
                assert!(
                    roots.contains(
                        &PathBuf::from("/tmp/cline-config")
                            .join(editor)
                            .join("User/globalStorage")
                            .join(CLINE_EXTENSION_ID)
                    )
                );
                assert!(
                    roots.contains(
                        &PathBuf::from("/tmp/cline-appdata")
                            .join(editor)
                            .join("User/globalStorage")
                            .join(CLINE_EXTENSION_ID)
                    )
                );
            }
            assert!(roots.contains(&PathBuf::from("/tmp/cline-home/.cline")));
        })
    }

    #[test]
    fn uses_windows_roaming_storage_when_appdata_is_unset() {
        ccusage_test_support::Environment::with_vars([
            ("HOME", Some("/tmp/cline-home".into())),
            ("USERPROFILE", Some("/tmp/cline-profile".into())),
            ("APPDATA", None),
            ("XDG_CONFIG_HOME", None),
        ])
        .run(|| {
            let roots = default_roots();

            assert!(
                roots.contains(
                    &PathBuf::from("/tmp/cline-profile/AppData/Roaming/Code/User/globalStorage")
                        .join(CLINE_EXTENSION_ID)
                )
            );
        })
    }
}
