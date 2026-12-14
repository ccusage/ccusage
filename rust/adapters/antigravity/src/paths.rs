use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use ccusage_adapter_common::roots::{self, RootsEnv};

use ccusage_adapter_common::{collect_files_with_extension, dir_entries};
use ccusage_core::{Diagnostics, cli::environment::Environment};

use crate::Result;

pub(super) const ANTIGRAVITY_DATA_DIR_ENV: &str = "ANTIGRAVITY_DATA_DIR";
const ORCA_USER_DATA_PATH_ENV: &str = "ORCA_USER_DATA_PATH";
const T3CODE_HOME_ENV: &str = "T3CODE_HOME";

#[derive(Clone, Copy)]
enum Base {
    Home,
    /// Orca's Electron user-data directory, which isolates each agent slot.
    OrcaData,
    /// T3 Code's state directory, which keeps one Antigravity ACP profile per provider instance.
    T3CodeHome,
}

/// Antigravity data roots, each holding a `conversations/` directory. A `*`
/// segment matches every immediate subdirectory.
const DEFAULT_LAYOUTS: [(Base, &str); 9] = [
    (Base::Home, ".gemini/antigravity"),
    (Base::Home, ".gemini/antigravity-cli"),
    (Base::Home, ".gemini/antigravity-ide"),
    (Base::Home, ".gemini/antigravity-backup"),
    (Base::Home, ".gemini/antigravity-acp"),
    (Base::Home, ".config/antigravity"),
    (Base::OrcaData, "agy-sessions/*"),
    (
        Base::T3CodeHome,
        "userdata/providers/antigravity/*/antigravity-acp",
    ),
    (
        Base::T3CodeHome,
        "dev/providers/antigravity/*/antigravity-acp",
    ),
];

impl Base {
    fn dirs(self, home: Option<&Path>, environment: &Environment) -> Vec<PathBuf> {
        match self {
            Self::Home => home.into_iter().map(Path::to_path_buf).collect(),
            Self::OrcaData => {
                let mut dirs = RootsEnv::Single(ORCA_USER_DATA_PATH_ENV)
                    .configured()
                    .unwrap_or_default();
                dirs.extend(
                    app_config_dirs(home, environment)
                        .into_iter()
                        .map(|dir| dir.join("orca")),
                );
                dirs
            }
            Self::T3CodeHome => {
                let mut dirs = RootsEnv::Single(T3CODE_HOME_ENV)
                    .configured()
                    .unwrap_or_default();
                dirs.extend(home.map(|home| home.join(".t3")));
                dirs
            }
        }
    }
}

/// Every platform's per-user application config directory; the ones that do
/// not exist on this machine are dropped by root resolution.
fn app_config_dirs(home: Option<&Path>, environment: &Environment) -> Vec<PathBuf> {
    let variable = |name| {
        environment
            .var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let mut dirs = Vec::new();
    dirs.extend(home.map(|home| home.join("Library/Application Support")));
    dirs.extend(variable("XDG_CONFIG_HOME").or_else(|| home.map(|home| home.join(".config"))));
    dirs.extend(variable("APPDATA"));
    dirs
}

fn expand_layout(base: PathBuf, pattern: &str, diagnostics: &Diagnostics) -> Vec<PathBuf> {
    pattern
        .split('/')
        .fold(vec![base], |dirs, segment| match segment {
            "*" => dirs
                .into_iter()
                .filter(|dir| dir.is_dir())
                .flat_map(|dir| dir_entries(&dir, diagnostics))
                .map(|(path, _)| path)
                .filter(|path| path.is_dir())
                .collect(),
            segment => dirs.into_iter().map(|dir| dir.join(segment)).collect(),
        })
}

fn default_conversation_dirs(diagnostics: &Diagnostics) -> Vec<PathBuf> {
    let environment = Environment::current();
    let home = crate::cli::home::home_dir();
    DEFAULT_LAYOUTS
        .into_iter()
        .flat_map(|(base, pattern)| {
            base.dirs(home.as_deref(), &environment)
                .into_iter()
                .flat_map(move |base| expand_layout(base, pattern, diagnostics))
        })
        .map(|root| root.join("conversations"))
        .collect()
}

fn conversation_dirs(diagnostics: &Diagnostics, debug: bool) -> Vec<PathBuf> {
    roots::directories(
        RootsEnv::List(ANTIGRAVITY_DATA_DIR_ENV)
            .configured()
            .map(|paths| {
                paths
                    .into_iter()
                    .map(custom_conversation_dir)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| {
                roots::default_candidates(debug, || default_conversation_dirs(diagnostics))
            }),
    )
}

fn custom_conversation_dir(root: PathBuf) -> PathBuf {
    let nested = root.join("conversations");
    if nested.is_dir() { nested } else { root }
}

pub(super) fn conversation_db_paths(
    diagnostics: &Diagnostics,
    debug: bool,
) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for dir in conversation_dirs(diagnostics, debug) {
        let mut files = Vec::new();
        collect_files_with_extension(&dir, "db", &mut files, diagnostics);
        for path in files {
            let canonical_path = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.insert(canonical_path) {
                paths.push(path);
            }
        }
    }
    paths.sort();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use ccusage_test_support::{Environment, fs_fixture};

    use super::*;

    fn default_environment<const N: usize>(
        fixture: &ccusage_test_support::Fixture,
        overrides: [(&'static str, PathBuf); N],
    ) -> Environment {
        let mut vars = vec![
            (ANTIGRAVITY_DATA_DIR_ENV, None),
            ("ORCA_USER_DATA_PATH", None),
            ("T3CODE_HOME", None),
            ("XDG_CONFIG_HOME", None),
            ("APPDATA", None),
            ("HOME", Some(OsString::from(fixture.root()))),
            ("USERPROFILE", Some(OsString::from(fixture.root()))),
        ];
        for (name, value) in overrides {
            vars.retain(|(existing, _)| *existing != name);
            vars.push((name, Some(value.into_os_string())));
        }
        Environment::with_vars(vars)
    }

    #[test]
    fn discovers_orca_agy_session_conversations_in_platform_data_directories() {
        let fixture = fs_fixture!({
            "Library/Application Support/orca/agy-sessions/mac/conversations/mac.db": "",
            ".config/orca/agy-sessions/linux/conversations/linux.db": "",
            "AppData/Roaming/orca/agy-sessions/windows/conversations/windows.db": "",
            "Library/Application Support/orca/agy-sessions/mac/conversation_summaries.db": "",
            "Library/Application Support/orca/agy-sessions/mac/brain/other.db": "",
            "Library/Application Support/orca/agy-sessions/stray.db": "",
            "Library/Application Support/orca/agy-sessions/broken/conversations": "",
        });
        default_environment(&fixture, [("APPDATA", fixture.path("AppData/Roaming"))]).run(|| {
            let diagnostics = Diagnostics::new("antigravity");
            assert_eq!(
                conversation_db_paths(&diagnostics, false).unwrap(),
                vec![
                    fixture.path(".config/orca/agy-sessions/linux/conversations/linux.db"),
                    fixture
                        .path("AppData/Roaming/orca/agy-sessions/windows/conversations/windows.db"),
                    fixture.path(
                        "Library/Application Support/orca/agy-sessions/mac/conversations/mac.db"
                    ),
                ]
            );
            assert_eq!(diagnostics.skipped(ccusage_core::SkipKind::Unreadable), 0);
        })
    }

    #[test]
    fn discovers_orca_agy_sessions_in_xdg_config_home_and_orca_user_data_path() {
        let fixture = fs_fixture!({
            "xdg/orca/agy-sessions/slot/conversations/xdg.db": "",
            "orca-dev/agy-sessions/slot/conversations/custom.db": "",
            ".config/orca/agy-sessions/slot/conversations/ignored.db": "",
        });
        default_environment(
            &fixture,
            [
                ("XDG_CONFIG_HOME", fixture.path("xdg")),
                ("ORCA_USER_DATA_PATH", fixture.path("orca-dev")),
            ],
        )
        .run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![
                    fixture.path("orca-dev/agy-sessions/slot/conversations/custom.db"),
                    fixture.path("xdg/orca/agy-sessions/slot/conversations/xdg.db"),
                ]
            );
        })
    }

    #[test]
    fn discovers_t3code_antigravity_acp_profile_conversations() {
        let fixture = fs_fixture!({
            ".t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/a.db": "",
            ".t3/userdata/providers/antigravity/profile/antigravity-acp/conversation_summaries.db": "",
            ".t3/dev/providers/antigravity/dev-profile/antigravity-acp/conversations/dev.db": "",
            ".t3/userdata/providers/codex/profile/antigravity-acp/conversations/other.db": "",
            "t3-home/userdata/providers/antigravity/custom/antigravity-acp/conversations/custom.db": "",
        });
        default_environment(&fixture, [("T3CODE_HOME", fixture.path("t3-home"))]).run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![
                    fixture.path(
                        ".t3/dev/providers/antigravity/dev-profile/antigravity-acp/conversations/dev.db"
                    ),
                    fixture.path(
                        ".t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/a.db"
                    ),
                    fixture.path(
                        "t3-home/userdata/providers/antigravity/custom/antigravity-acp/conversations/custom.db"
                    ),
                ]
            );
        })
    }

    #[cfg(unix)]
    #[test]
    fn reads_a_conversation_directory_reached_through_several_roots_once() {
        let fixture = fs_fixture!({
            ".gemini/antigravity-cli/conversations/session.db": "",
            ".t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/t3.db": "",
        });
        let slot = fixture.create_dir_all("Library/Application Support/orca/agy-sessions/slot");
        std::os::unix::fs::symlink(
            fixture.path(".gemini/antigravity-cli/conversations"),
            slot.join("conversations"),
        )
        .unwrap();
        default_environment(&fixture, [("T3CODE_HOME", fixture.path(".t3/."))]).run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![
                    fixture.path(".gemini/antigravity-cli/conversations/session.db"),
                    fixture.path(
                        ".t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/t3.db"
                    ),
                ]
            );
        })
    }

    #[test]
    fn data_dir_override_replaces_every_default_layout() {
        let fixture = fs_fixture!({
            "custom/conversations/custom.db": "",
            ".gemini/antigravity-cli/conversations/default.db": "",
            "Library/Application Support/orca/agy-sessions/slot/conversations/orca.db": "",
            ".t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/t3.db": "",
        });
        default_environment(
            &fixture,
            [(ANTIGRAVITY_DATA_DIR_ENV, fixture.path("custom"))],
        )
        .run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![fixture.path("custom/conversations/custom.db")]
            );
        })
    }

    #[test]
    fn discovers_databases_from_independent_roots() {
        let fixture = fs_fixture!({
            ".gemini/antigravity/conversations/ide.db": "",
            ".gemini/antigravity-cli/conversations/cli.db": "",
            ".gemini/antigravity-ide/conversations/ide-alt.db": "",
            ".gemini/antigravity-backup/conversations/backup.db": "",
            ".gemini/antigravity-acp/conversations/acp.db": "",
            ".config/antigravity/conversations/config.db": "",
        });
        default_environment(&fixture, []).run(|| {
            let paths = conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap();

            assert_eq!(paths.len(), 6);
            assert!(paths.iter().all(|path| path.extension().unwrap() == "db"));
        })
    }

    #[test]
    fn accepts_conversation_directory_and_parent_directory_overrides() {
        let fixture = fs_fixture!({
            "parent/conversations/parent.db": "",
            "direct/conversation.db": "",
        });
        let override_value = format!(
            "{},{}",
            fixture.path("parent").display(),
            fixture.path("direct").display()
        );
        Environment::with_vars([(
            ANTIGRAVITY_DATA_DIR_ENV,
            Some(OsString::from(override_value)),
        )])
        .run(|| {
            let paths = conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap();

            assert_eq!(
                paths,
                vec![
                    fixture.path("direct/conversation.db"),
                    fixture.path("parent/conversations/parent.db"),
                ]
            );
        })
    }

    #[test]
    fn deduplicates_canonicalized_override_aliases() {
        let fixture = fs_fixture!({
            "conversations/session.db": "",
        });
        let override_value = format!(
            "{},{}",
            fixture.root().display(),
            fixture.path("conversations/..").display()
        );
        Environment::with_vars([(
            ANTIGRAVITY_DATA_DIR_ENV,
            Some(OsString::from(override_value)),
        )])
        .run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![fixture.path("conversations/session.db")]
            );
        })
    }

    #[test]
    fn skips_default_roots_without_a_conversations_directory() {
        let fixture = fs_fixture!({
            ".gemini/antigravity-cli/conversation_summaries.db": "",
            ".gemini/antigravity-cli/conversations/session.db": "",
            ".gemini/antigravity/conversation_summaries.db": "",
        });
        default_environment(&fixture, []).run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![fixture.path(".gemini/antigravity-cli/conversations/session.db")]
            );
        })
    }
}
