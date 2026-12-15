use std::{
    collections::HashSet,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use ccusage_adapter_common::roots::{self, RootsEnv};

use ccusage_adapter_common::{collect_files_with_extension, dir_entries};
use ccusage_core::{Diagnostics, Skip, SkipKind, cli::environment::Environment};

use crate::{Result, cli::home};

pub(super) const ANTIGRAVITY_DATA_DIR_ENV: &str = "ANTIGRAVITY_DATA_DIR";
const ORCA_USER_DATA_PATH_ENV: &str = "ORCA_USER_DATA_PATH";
const T3CODE_HOME_ENV: &str = "T3CODE_HOME";

#[derive(Clone, Copy)]
enum Base {
    Home,
    // NOTE(2026-12-14, #2727): Orca and T3 Code resolve `~` with Node's os.homedir(), which reads USERPROFILE and ignores HOME on Windows. Their home-based layouts must follow it, or a shell such as MSYS that sets a different HOME hides their data.
    NodeHome,
    ConfigHome,
    OrcaData,
    T3CodeHome,
}

const DEFAULT_LAYOUTS: [(Base, &str); 12] = [
    (Base::Home, ".gemini/antigravity"),
    (Base::Home, ".gemini/antigravity-cli"),
    (Base::Home, ".gemini/antigravity-ide"),
    (Base::Home, ".gemini/antigravity-backup"),
    (Base::Home, ".gemini/antigravity-acp"),
    // NOTE(2026-12-14, #2727): T3 Code reads ~/.config/antigravity under Node's home whatever XDG_CONFIG_HOME says, while ccusage read it under HOME before. Any of these roots can hold conversations, so all three are scanned and canonical dedupe merges the ones that coincide.
    (Base::Home, ".config/antigravity"),
    (Base::NodeHome, ".config/antigravity"),
    (Base::ConfigHome, "antigravity"),
    (Base::OrcaData, "agy-sessions/*"),
    // NOTE(2026-12-14, #2721): Orca on Windows keeps Antigravity slots under ~/.gemini/sessions when its user data is on another drive than ~/.gemini. Its antigravitySessionSlotRoots reads both parents, so slots here would otherwise be missed.
    (Base::NodeHome, ".gemini/sessions/*"),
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
    fn dirs(self, environment: &Environment) -> Vec<PathBuf> {
        match self {
            Self::Home => home::home_dir_in(environment).into_iter().collect(),
            Self::NodeHome => home::node_home_dir_in(environment).into_iter().collect(),
            Self::ConfigHome => home::config_home_in(environment).into_iter().collect(),
            Self::OrcaData => RootsEnv::Single(ORCA_USER_DATA_PATH_ENV)
                .configured()
                .unwrap_or_default()
                .into_iter()
                .chain(
                    home::app_config_dirs_in(environment)
                        .into_iter()
                        .map(|dir| dir.join("orca")),
                )
                .collect(),
            Self::T3CodeHome => {
                let home = home::node_home_dir_in(environment);
                t3code_home_override(environment, home.as_deref())
                    .into_iter()
                    .chain(home.map(|home| home.join(".t3")))
                    .collect()
            }
        }
    }
}

// NOTE(2026-12-14, #2727): T3 Code's expandHomePath expands `~\` as well as `~/` on every platform. The shared parser keeps `~\` literal for every other variable, so only T3CODE_HOME rewrites it first.
fn t3code_home_override(environment: &Environment, home: Option<&Path>) -> Option<PathBuf> {
    let raw = environment.var_os(T3CODE_HOME_ENV)?;
    let raw = match raw
        .to_str()
        .and_then(|value| value.trim_start().strip_prefix(r"~\"))
    {
        Some(rest) => OsString::from(format!("~/{rest}")),
        None => raw,
    };
    home::parse_paths(&raw, None, home)?.into_iter().next()
}

fn expand_layout(bases: Vec<PathBuf>, pattern: &str, diagnostics: &Diagnostics) -> Vec<PathBuf> {
    pattern
        .split('/')
        .fold(bases, |dirs, segment| match segment {
            "*" => {
                let mut seen = HashSet::new();
                dirs.into_iter()
                    .filter(|dir| is_dir(dir, diagnostics) && seen.insert(home::path_identity(dir)))
                    .flat_map(|dir| dir_entries(&dir, diagnostics))
                    .filter(|(path, file_type)| {
                        file_type.is_dir() || (file_type.is_symlink() && is_dir(path, diagnostics))
                    })
                    .map(|(path, _)| path)
                    .collect()
            }
            segment => dirs.into_iter().map(|dir| dir.join(segment)).collect(),
        })
}

fn is_dir(path: &Path, diagnostics: &Diagnostics) -> bool {
    fs::metadata(path).map_or_else(
        |error| {
            record_unreadable(path, &error, diagnostics);
            false
        },
        |metadata| metadata.is_dir(),
    )
}

fn record_unreadable(path: &Path, error: &io::Error, diagnostics: &Diagnostics) {
    if !matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) {
        diagnostics.record(Skip::unit(
            path,
            SkipKind::Unreadable,
            format_args!("cannot read directory: {error}"),
        ));
    }
}

fn default_conversation_dirs(diagnostics: &Diagnostics) -> Vec<PathBuf> {
    let environment = Environment::current();
    DEFAULT_LAYOUTS
        .into_iter()
        .flat_map(|(base, pattern)| expand_layout(base.dirs(&environment), pattern, diagnostics))
        .map(|root| root.join("conversations"))
        .collect()
}

fn conversation_dirs(diagnostics: &Diagnostics, debug: bool) -> Vec<PathBuf> {
    roots::directories_with(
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
        |path, error| record_unreadable(path, &error, diagnostics),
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
            "Library/Application Support/orca/agy-sessions/conversations-is-a-file/conversations": "",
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
    fn discovers_orca_agy_sessions_in_roaming_app_data_when_appdata_is_unset() {
        let fixture = fs_fixture!({
            "profile/AppData/Roaming/orca/agy-sessions/slot/conversations/windows.db": "",
        });
        default_environment(&fixture, [("USERPROFILE", fixture.path("profile"))]).run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![fixture.path(
                    "profile/AppData/Roaming/orca/agy-sessions/slot/conversations/windows.db"
                )]
            );
        })
    }

    #[test]
    fn discovers_orca_cross_drive_session_slots_under_gemini_sessions() {
        let fixture = fs_fixture!({
            ".gemini/sessions/slot/conversations/cross-drive.db": "",
            ".gemini/sessions/slot/conversation_summaries.db": "",
        });
        default_environment(&fixture, []).run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![fixture.path(".gemini/sessions/slot/conversations/cross-drive.db")]
            );
        })
    }

    fn home_and_user_profile_fixture() -> ccusage_test_support::Fixture {
        fs_fixture!({
            "home/.config/antigravity/conversations/home.db": "",
            "home/.gemini/sessions/slot/conversations/home.db": "",
            "home/.t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/home.db": "",
            "profile/.config/antigravity/conversations/profile.db": "",
            "profile/.gemini/sessions/slot/conversations/profile.db": "",
            "profile/.t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/profile.db": "",
            "xdg/antigravity/conversations/xdg.db": "",
        })
    }

    #[cfg(windows)]
    #[test]
    fn node_home_layouts_follow_user_profile_and_the_config_root_reads_both_homes_on_windows() {
        let fixture = home_and_user_profile_fixture();
        default_environment(
            &fixture,
            [
                ("HOME", fixture.path("home")),
                ("USERPROFILE", fixture.path("profile")),
                ("XDG_CONFIG_HOME", fixture.path("xdg")),
            ],
        )
        .run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![
                    fixture.path("home/.config/antigravity/conversations/home.db"),
                    fixture.path("profile/.config/antigravity/conversations/profile.db"),
                    fixture.path("profile/.gemini/sessions/slot/conversations/profile.db"),
                    fixture.path(
                        "profile/.t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/profile.db"
                    ),
                    fixture.path("xdg/antigravity/conversations/xdg.db"),
                ]
            );
        })
    }

    #[cfg(not(windows))]
    #[test]
    fn home_layouts_follow_home_over_user_profile_outside_windows() {
        let fixture = home_and_user_profile_fixture();
        default_environment(
            &fixture,
            [
                ("HOME", fixture.path("home")),
                ("USERPROFILE", fixture.path("profile")),
                ("XDG_CONFIG_HOME", fixture.path("xdg")),
            ],
        )
        .run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![
                    fixture.path("home/.config/antigravity/conversations/home.db"),
                    fixture.path("home/.gemini/sessions/slot/conversations/home.db"),
                    fixture.path(
                        "home/.t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/home.db"
                    ),
                    fixture.path("xdg/antigravity/conversations/xdg.db"),
                ]
            );
        })
    }

    #[test]
    fn antigravity_config_root_reads_xdg_config_home_and_home_config() {
        let fixture = fs_fixture!({
            "xdg/antigravity/conversations/xdg.db": "",
            ".config/antigravity/conversations/home.db": "",
        });
        default_environment(&fixture, [("XDG_CONFIG_HOME", fixture.path("xdg"))]).run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![
                    fixture.path(".config/antigravity/conversations/home.db"),
                    fixture.path("xdg/antigravity/conversations/xdg.db"),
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

    #[test]
    fn t3code_home_expands_a_backslash_tilde_against_the_home_directory() {
        let fixture = fs_fixture!({
            "t3-custom/userdata/providers/antigravity/profile/antigravity-acp/conversations/custom.db": "",
        });
        Environment::with_vars([
            (ANTIGRAVITY_DATA_DIR_ENV, None),
            ("ORCA_USER_DATA_PATH", None),
            ("XDG_CONFIG_HOME", None),
            ("APPDATA", None),
            ("HOME", Some(OsString::from(fixture.root()))),
            ("USERPROFILE", Some(OsString::from(fixture.root()))),
            ("T3CODE_HOME", Some(OsString::from(r"~\t3-custom"))),
        ])
        .run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![fixture.path(
                    "t3-custom/userdata/providers/antigravity/profile/antigravity-acp/conversations/custom.db"
                )]
            );
        })
    }

    #[test]
    fn data_dir_override_keeps_a_backslash_tilde_literal() {
        let fixture = fs_fixture!({
            "custom/conversations/custom.db": "",
        });
        Environment::with_vars([
            ("HOME", Some(OsString::from(fixture.root()))),
            ("USERPROFILE", Some(OsString::from(fixture.root()))),
            (ANTIGRAVITY_DATA_DIR_ENV, Some(OsString::from(r"~\custom"))),
        ])
        .run(|| {
            assert!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false)
                    .unwrap()
                    .is_empty()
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

    #[cfg(unix)]
    #[test]
    fn wildcard_follows_slot_links_to_directories_only() {
        let fixture = fs_fixture!({
            "elsewhere/slot/conversations/linked.db": "",
            "elsewhere/not-a-slot": "",
        });
        let slots = fixture.create_dir_all(".gemini/sessions");
        std::os::unix::fs::symlink(fixture.path("elsewhere/slot"), slots.join("linked")).unwrap();
        std::os::unix::fs::symlink(fixture.path("elsewhere/not-a-slot"), slots.join("file"))
            .unwrap();
        default_environment(&fixture, []).run(|| {
            assert_eq!(
                conversation_db_paths(&Diagnostics::new("antigravity"), false).unwrap(),
                vec![fixture.path(".gemini/sessions/linked/conversations/linked.db")]
            );
        })
    }

    #[cfg(unix)]
    #[test]
    fn reports_default_directories_whose_metadata_is_denied() {
        use std::os::unix::fs::PermissionsExt;

        struct Case {
            name: &'static str,
            blocked: &'static str,
            mode: u32,
            denied_probe: &'static str,
            setup: fn(&ccusage_test_support::Fixture),
        }

        let cases = [
            Case {
                name: "wildcard parent below an unsearchable directory",
                blocked: ".t3/userdata",
                mode: 0o000,
                denied_probe: ".t3/userdata/providers",
                setup: |fixture| {
                    fixture.create_dir_all(
                        ".t3/userdata/providers/antigravity/profile/antigravity-acp/conversations",
                    );
                },
            },
            Case {
                name: "slot link into an unsearchable directory",
                blocked: "elsewhere",
                mode: 0o000,
                denied_probe: "elsewhere/slot",
                setup: |fixture| {
                    fixture.create_dir_all("elsewhere/slot/conversations");
                    let slots = fixture.create_dir_all(".gemini/sessions");
                    std::os::unix::fs::symlink(
                        fixture.path("elsewhere/slot"),
                        slots.join("linked"),
                    )
                    .unwrap();
                },
            },
            Case {
                name: "slot listed in a readable but unsearchable directory",
                blocked: ".config/orca/agy-sessions",
                mode: 0o400,
                denied_probe: ".config/orca/agy-sessions/slot",
                setup: |fixture| {
                    fixture.create_dir_all(".config/orca/agy-sessions/slot/conversations");
                },
            },
        ];

        for case in cases {
            let fixture = fs_fixture!({
                ".gemini/antigravity-cli/conversations/healthy.db": "",
            });
            (case.setup)(&fixture);
            let blocked = fixture.path(case.blocked);
            fs::set_permissions(&blocked, fs::Permissions::from_mode(case.mode)).unwrap();
            let denied = fs::metadata(fixture.path(case.denied_probe)).is_err();
            let diagnostics = Diagnostics::new("antigravity");
            let paths = default_environment(&fixture, [])
                .run(|| conversation_db_paths(&diagnostics, false));
            fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
            if !denied {
                continue;
            }

            assert_eq!(
                paths.unwrap(),
                vec![fixture.path(".gemini/antigravity-cli/conversations/healthy.db")],
                "{}",
                case.name
            );
            assert_eq!(
                diagnostics.skipped(ccusage_core::SkipKind::Unreadable),
                1,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn enumerates_a_wildcard_parent_reached_through_several_roots_once() {
        let fixture = fs_fixture!({
            ".t3/userdata/providers/antigravity/profile/antigravity-acp/conversations/t3.db": "",
        });
        let slot = fixture
            .path(".t3/userdata/providers/antigravity/profile/antigravity-acp/conversations");
        default_environment(&fixture, [("T3CODE_HOME", fixture.path(".t3"))]).run(|| {
            assert_eq!(
                default_conversation_dirs(&Diagnostics::new("antigravity"))
                    .into_iter()
                    .filter(|dir| *dir == slot)
                    .count(),
                1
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
