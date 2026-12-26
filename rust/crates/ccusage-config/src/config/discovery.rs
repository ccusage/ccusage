use std::{
    io,
    path::{Path, PathBuf},
};

use ccusage_effects::{Effect, Handler};
use serde_json::Value;

use ccusage_cli::{command_has_flag, command_tokens};

use super::{ConfigCommand, config_error, pi_stores::parse_named_pi_stores};

pub(super) const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

pub(super) enum ConfigRequest {
    Explicit(PathBuf),
    Discover(Vec<PathBuf>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    Explicit(PathBuf),
    Discovered(PathBuf),
}

impl Origin {
    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Explicit(path) | Self::Discovered(path) => path,
        }
    }
}

type Selection = Result<Option<(Origin, crate::layers::ConfigFile)>, (Origin, String)>;

impl Effect for ConfigRequest {
    type Output = (Selection, Vec<String>);
}

pub(super) struct ConfigFiles;

impl Handler<ConfigRequest> for ConfigFiles {
    fn handle(&self, request: ConfigRequest) -> (Selection, Vec<String>) {
        let mut warnings = Vec::new();
        let selected = match request {
            ConfigRequest::Explicit(path) => load([Origin::Explicit(path)], &mut warnings),
            ConfigRequest::Discover(paths) => {
                load(paths.into_iter().map(Origin::Discovered), &mut warnings)
            }
        };
        (selected, warnings)
    }
}

fn load(paths: impl IntoIterator<Item = Origin>, warnings: &mut Vec<String>) -> Selection {
    for origin in paths {
        match read_candidate(&origin, warnings) {
            Ok(Some(file)) => return Ok(Some((origin, file))),
            Ok(None) => continue,
            Err(error) => return Err((origin, error)),
        }
    }
    Ok(None)
}

fn read_candidate(
    origin: &Origin,
    warnings: &mut Vec<String>,
) -> Result<Option<crate::layers::ConfigFile>, String> {
    let path = origin.path();
    let explicit = matches!(origin, Origin::Explicit(_));
    let invalid = |error: &str| config_error(format!("{}: {error}", path.display()));
    let content = match read_config(path) {
        Ok(content) => content,
        Err(error) if !explicit && error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(invalid(&error.to_string())),
    };
    let value = serde_json::from_str::<Value>(&content)
        .map_err(|error| error.to_string())
        .and_then(|value| {
            if value.is_object() {
                Ok(value)
            } else {
                Err("$: expected an object".to_string())
            }
        });
    let mut file = match (origin, value) {
        (Origin::Explicit(_), Ok(value)) => crate::layers::ConfigFile::parse(value),
        (Origin::Discovered(_), Ok(value)) => crate::layers::ConfigFile::parse_discovered(value),
        (Origin::Explicit(_), Err(error)) => return Err(invalid(&error)),
        (Origin::Discovered(_), Err(error)) => {
            warnings.push(invalid(&error));
            return Ok(None);
        }
    }
    .map_err(|error| invalid(&error))?;
    for layer in file.layers.values_mut() {
        if let Some(error) = &mut layer.date_error {
            *error = invalid(error);
        }
    }
    match parse_named_pi_stores(&file.value) {
        Ok(stores) => file.pi_stores = stores,
        Err(error) => {
            let detail = error
                .strip_prefix("Invalid ccusage config: ")
                .unwrap_or(&error);
            if explicit {
                return Err(invalid(detail));
            }
            file.pi_stores_error = Some(invalid(detail));
        }
    }
    warnings.extend(
        file.warnings
            .drain(..)
            .map(|warning| format!("{}: {warning}", path.display())),
    );
    Ok(Some(file))
}

fn read_config(path: &Path) -> io::Result<String> {
    let file = ccusage_core::state_file::open_config(path)?;
    ccusage_core::bounded::read_bounded_string(file, MAX_CONFIG_BYTES)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("config file exceeds {MAX_CONFIG_BYTES} bytes"),
        )
    })
}

pub(super) fn discover_config_paths(cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(cwd) = cwd {
        paths.push(cwd.join(".ccusage").join("ccusage.json"));
    }
    paths.extend(
        ccusage_cli::home::claude_config_dirs()
            .into_dirs()
            .into_iter()
            .map(|dir| dir.join("ccusage.json")),
    );
    paths
}

pub(super) fn scan_config_path(args: &[String]) -> Option<PathBuf> {
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if let Some((flag, value)) = arg.split_once('=') {
            if flag == "--config" && !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        } else if arg == "--config" {
            return args.get(index + 1).map(PathBuf::from);
        }
        index += 1;
    }
    None
}

pub(super) fn detect_config_command(args: &[String]) -> ConfigCommand {
    let tokens = command_tokens(args);
    let Some(first) = tokens.first() else {
        return ConfigCommand {
            raw: "daily".to_string(),
            agent: None,
            report: "daily".to_string(),
        };
    };
    if let Some((agent, report)) = ccusage_cli::AgentId::from_colon_command(first) {
        return ConfigCommand {
            raw: format!("{} {report}", agent.spec().name),
            agent: Some(agent.spec().name.to_string()),
            report: report.to_string(),
        };
    }
    if is_agent_command(first) {
        let report = tokens
            .get(1)
            .filter(|token| is_report_command(token))
            .cloned()
            .unwrap_or_else(|| "daily".to_string());
        return ConfigCommand {
            raw: format!("{first} {report}"),
            agent: Some(first.clone()),
            report,
        };
    }
    if first == "blocks" || (first == "session" && command_has_flag(args, &["--id", "-i"])) {
        return ConfigCommand {
            raw: format!("claude {first}"),
            agent: Some("claude".to_string()),
            report: first.clone(),
        };
    }
    ConfigCommand {
        raw: first.clone(),
        agent: None,
        report: first.clone(),
    }
}

fn is_agent_command(command: &str) -> bool {
    ccusage_cli::BUILT_IN_AGENT_NAMES.contains(&command)
}

fn is_report_command(command: &str) -> bool {
    matches!(
        command,
        "daily" | "monthly" | "weekly" | "session" | "blocks" | "statusline"
    )
}
