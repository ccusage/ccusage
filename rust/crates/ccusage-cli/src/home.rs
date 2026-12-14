use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use crate::environment::Environment;

pub fn home_dir() -> Option<PathBuf> {
    home_dir_in(&Environment::current())
}

pub fn home_dir_in(environment: &Environment) -> Option<PathBuf> {
    home_dir_from_env(
        cfg!(windows),
        environment.var_os("HOME"),
        environment.var_os("USERPROFILE"),
        environment.var_os("HOMEDRIVE"),
        environment.var_os("HOMEPATH"),
    )
}

/// `$XDG_CONFIG_HOME`, or `~/.config` when it is unset or empty.
pub fn config_home_in(environment: &Environment) -> Option<PathBuf> {
    non_empty_path(environment.var_os("XDG_CONFIG_HOME"))
        .or_else(|| home_dir_in(environment).map(|home| home.join(".config")))
}

/// Per-user application config directories of every platform: macOS
/// `~/Library/Application Support`, the XDG config home, and Windows roaming
/// `AppData`. Callers probe all of them, so most will not exist.
pub fn app_config_dirs_in(environment: &Environment) -> Vec<PathBuf> {
    let home = home_dir_in(environment);
    let roaming_app_data = non_empty_path(environment.var_os("APPDATA")).or_else(|| {
        non_empty_path(environment.var_os("USERPROFILE"))
            .or_else(|| home.clone())
            .map(|profile| profile.join("AppData/Roaming"))
    });
    home.map(|home| home.join("Library/Application Support"))
        .into_iter()
        .chain(config_home_in(environment))
        .chain(roaming_app_data)
        .collect()
}

pub fn path_identity(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

pub fn parse_paths(
    raw: &OsStr,
    separator: Option<char>,
    home: Option<&Path>,
) -> Option<Vec<PathBuf>> {
    let entries = path_entries(raw, separator);
    if entries.is_empty() {
        return None;
    }
    Some(
        entries
            .into_iter()
            .filter_map(|entry| expand_home(entry, home))
            .collect(),
    )
}

fn path_entries(raw: &OsStr, separator: Option<char>) -> Vec<&OsStr> {
    let Some(raw) = raw.to_str() else {
        return native_path_entries(raw, separator);
    };
    raw.split(|ch| separator == Some(ch))
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(OsStr::new)
        .collect()
}

#[cfg(unix)]
fn native_path_entries(raw: &OsStr, separator: Option<char>) -> Vec<&OsStr> {
    use std::os::unix::ffi::OsStrExt;

    let separator = separator.and_then(|ch| u8::try_from(ch).ok());
    raw.as_bytes()
        .split(|byte| separator == Some(*byte))
        .map(<[u8]>::trim_ascii)
        .filter(|entry| !entry.is_empty())
        .map(OsStr::from_bytes)
        .collect()
}

#[cfg(not(unix))]
fn native_path_entries(raw: &OsStr, separator: Option<char>) -> Vec<&OsStr> {
    if separator.is_some() {
        Vec::new()
    } else {
        vec![raw]
    }
}

// NOTE(2026-12-14, #2727): T3 Code's expandHomePath expands `~\` as well as `~/` on every platform. Windows users write either form in data-dir variables, so both must resolve against the home directory.
fn expand_home(entry: &OsStr, home: Option<&Path>) -> Option<PathBuf> {
    match entry.as_encoded_bytes() {
        b"~" => home.map(Path::to_path_buf),
        [b'~', b'/' | b'\\', ..] => home.map(|home| home.join(home_relative(entry))),
        _ => Some(PathBuf::from(entry)),
    }
}

#[cfg(unix)]
fn home_relative(entry: &OsStr) -> &Path {
    use std::os::unix::ffi::OsStrExt;

    let rest = &entry.as_bytes()[2..];
    let start = rest
        .iter()
        .position(|byte| *byte != b'/')
        .unwrap_or(rest.len());
    Path::new(OsStr::from_bytes(&rest[start..]))
}

#[cfg(not(unix))]
fn home_relative(entry: &OsStr) -> &Path {
    Path::new(entry).strip_prefix("~").unwrap_or(Path::new(""))
}

/// The Claude Code directories that hold both the usage logs and the user's
/// `ccusage.json`, in priority order.
pub enum ClaudeConfigDirs {
    Env { value: String, dirs: Vec<PathBuf> },
    Default(Vec<PathBuf>),
    NoHome,
}

impl ClaudeConfigDirs {
    pub fn into_dirs(self) -> Vec<PathBuf> {
        match self {
            Self::Env { dirs, .. } | Self::Default(dirs) => dirs,
            Self::NoHome => Vec::new(),
        }
    }
}

pub fn claude_config_dirs() -> ClaudeConfigDirs {
    let environment = Environment::current();
    claude_config_dirs_from(
        environment.var("CLAUDE_CONFIG_DIR").ok(),
        environment.var_os("XDG_CONFIG_HOME"),
        home_dir_in(&environment),
    )
}

fn claude_config_dirs_from(
    claude_config_dir: Option<String>,
    xdg_config_home: Option<OsString>,
    home: Option<PathBuf>,
) -> ClaudeConfigDirs {
    if let Some(value) = claude_config_dir
        && let Some(paths) = parse_paths(value.as_ref(), Some(','), home.as_deref())
    {
        let mut dirs = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for path in paths {
            let dir = normalize_claude_config_dir(path);
            let identity = path_identity(&dir);
            if seen.insert(identity) {
                dirs.push(dir);
            }
        }
        return ClaudeConfigDirs::Env { value, dirs };
    }
    let Some(home) = home else {
        return ClaudeConfigDirs::NoHome;
    };
    let config_home = non_empty_path(xdg_config_home).unwrap_or_else(|| home.join(".config"));
    ClaudeConfigDirs::Default(vec![config_home.join("claude"), home.join(".claude")])
}

// NOTE(2026-11-16, #2107): Users can point CLAUDE_CONFIG_DIR at the projects directory itself. Resolve its parent before searching for ccusage.json.
fn normalize_claude_config_dir(path: PathBuf) -> PathBuf {
    if path.file_name().is_some_and(|name| name == "projects") && path.is_dir() {
        return path.parent().map(Path::to_path_buf).unwrap_or(path);
    }
    path
}

// NOTE(2026-12-14, #2727): On Windows, Node's os.homedir(), Rust's std::env::home_dir() and Python's Path.home() read USERPROFILE and ignore HOME. The tools ccusage reads therefore keep their data under USERPROFILE even when a shell such as MSYS sets HOME elsewhere.
fn home_dir_from_env(
    windows: bool,
    home: Option<OsString>,
    user_profile: Option<OsString>,
    home_drive: Option<OsString>,
    home_path: Option<OsString>,
) -> Option<PathBuf> {
    let (first, second) = if windows {
        (user_profile, home)
    } else {
        (home, user_profile)
    };
    if let Some(path) = non_empty_path(first).or_else(|| non_empty_path(second)) {
        return Some(path);
    }
    let mut drive = home_drive?;
    let path = home_path?;
    if drive.is_empty() || path.is_empty() {
        return None;
    }
    drive.push(path);
    Some(PathBuf::from(drive))
}

fn non_empty_path(path: Option<OsString>) -> Option<PathBuf> {
    let path = path?;
    (!path.is_empty()).then(|| PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn non_utf8_path_lists_split_into_native_paths() {
        use std::os::unix::ffi::OsStrExt;

        let raw = OsStr::from_bytes(b" ~/one , ~/two\xff , /absolute ");
        assert_eq!(
            parse_paths(raw, Some(','), Some(Path::new("/home/user"))),
            Some(vec![
                PathBuf::from("/home/user/one"),
                PathBuf::from("/home/user").join(OsStr::from_bytes(b"two\xff")),
                PathBuf::from("/absolute"),
            ])
        );
        assert_eq!(
            parse_paths(raw, Some(','), None),
            Some(vec![PathBuf::from("/absolute")])
        );
        assert_eq!(
            parse_paths(OsStr::from_bytes(b"opencode-\xff"), Some(','), None),
            Some(vec![PathBuf::from(OsStr::from_bytes(b"opencode-\xff"))])
        );
        assert_eq!(
            parse_paths(OsStr::from_bytes(b" , "), Some(','), None),
            None
        );
    }

    #[test]
    fn expands_tilde_followed_by_a_backslash() {
        assert_eq!(
            parse_paths(
                OsStr::new(r"~\t3-custom"),
                None,
                Some(Path::new("/home/user"))
            ),
            Some(vec![PathBuf::from("/home/user/t3-custom")])
        );
    }

    #[test]
    fn unresolved_canonical_identity_keeps_the_given_path() {
        let path = Path::new("/ccusage-missing-canonical-root/./store");
        assert_eq!(path_identity(path), path);
    }

    #[test]
    fn prefers_home_over_user_profile_outside_windows() {
        let path = home_dir_from_env(
            false,
            Some(OsString::from("/home/user")),
            Some(OsString::from("C:\\Users\\runner")),
            None,
            None,
        );
        assert_eq!(path, Some(PathBuf::from("/home/user")));
    }

    #[test]
    fn prefers_user_profile_over_home_on_windows() {
        let path = home_dir_from_env(
            true,
            Some(OsString::from("D:\\msys\\home\\runner")),
            Some(OsString::from("C:\\Users\\runner")),
            None,
            None,
        );
        assert_eq!(path, Some(PathBuf::from("C:\\Users\\runner")));
    }

    #[test]
    fn falls_back_to_home_on_windows_without_user_profile() {
        let path = home_dir_from_env(
            true,
            Some(OsString::from("D:\\msys\\home\\runner")),
            None,
            None,
            None,
        );
        assert_eq!(path, Some(PathBuf::from("D:\\msys\\home\\runner")));
    }

    #[test]
    fn falls_back_to_windows_user_profile_without_home() {
        let path = home_dir_from_env(
            false,
            None,
            Some(OsString::from("C:\\Users\\runner")),
            None,
            None,
        );
        assert_eq!(path, Some(PathBuf::from("C:\\Users\\runner")));
    }

    #[test]
    fn falls_back_to_windows_home_drive_and_path() {
        let path = home_dir_from_env(
            true,
            None,
            None,
            Some(OsString::from("C:")),
            Some(OsString::from("\\Users\\runner")),
        );
        assert_eq!(path, Some(PathBuf::from("C:\\Users\\runner")));
    }

    fn dirs(resolved: ClaudeConfigDirs) -> Vec<PathBuf> {
        resolved.into_dirs()
    }

    #[test]
    fn claude_dirs_default_to_xdg_config_home_then_dot_claude() {
        let resolved = claude_config_dirs_from(
            None,
            Some(OsString::from("/custom/xdg")),
            Some(PathBuf::from("/home/user")),
        );
        assert_eq!(
            dirs(resolved),
            [
                PathBuf::from("/custom/xdg/claude"),
                PathBuf::from("/home/user/.claude"),
            ]
        );
    }

    #[test]
    fn claude_dirs_treat_unset_or_empty_xdg_config_home_as_dot_config() {
        for xdg_config_home in [None, Some(OsString::new())] {
            let resolved =
                claude_config_dirs_from(None, xdg_config_home, Some(PathBuf::from("/home/user")));
            assert_eq!(
                dirs(resolved),
                [
                    PathBuf::from("/home/user/.config/claude"),
                    PathBuf::from("/home/user/.claude"),
                ]
            );
        }
    }

    #[test]
    fn claude_dirs_without_home_or_env_are_reported_as_no_home() {
        let resolved = claude_config_dirs_from(None, Some(OsString::from("/custom/xdg")), None);
        assert!(matches!(resolved, ClaudeConfigDirs::NoHome));
    }

    #[test]
    fn blank_claude_directories_use_defaults() {
        for value in ["", "  ", " , , "] {
            let resolved = claude_config_dirs_from(
                Some(value.to_string()),
                None,
                Some(PathBuf::from("/home/user")),
            );
            assert_eq!(
                dirs(resolved),
                [
                    PathBuf::from("/home/user/.config/claude"),
                    PathBuf::from("/home/user/.claude"),
                ]
            );
        }
    }

    #[test]
    fn claude_dirs_expand_tilde_in_each_comma_separated_env_entry() {
        let resolved = claude_config_dirs_from(
            Some(" ~/.config/claude , ~ ,, /abs/claude, ~/.config/claude".to_string()),
            Some(OsString::from("/ignored")),
            Some(PathBuf::from("/home/user")),
        );
        assert_eq!(
            dirs(resolved),
            [
                PathBuf::from("/home/user/.config/claude"),
                PathBuf::from("/home/user"),
                PathBuf::from("/abs/claude"),
            ]
        );
    }

    #[test]
    fn claude_dirs_keep_env_entries_that_only_look_like_tilde_paths() {
        let resolved = claude_config_dirs_from(
            Some("~user/claude,foo~/claude".to_string()),
            None,
            Some(PathBuf::from("/home/user")),
        );
        assert_eq!(
            dirs(resolved),
            [PathBuf::from("~user/claude"), PathBuf::from("foo~/claude")]
        );
    }
}
