use std::{
    env, fs,
    fs::File,
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use ccusage_cli::{
    AgentCommand, AgentReportKind, ClaudeReport, Command, TelemetryAction, environment::Environment,
};
use ccusage_telemetry::{Ping, PingEvent};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::Result;

mod policy;
mod sender;
use policy::{Eligible, Permit, Plan};
pub(crate) use sender::{ApprovedPing, run_sender};

pub(crate) const ENDPOINT: Option<&str> = option_env!("CCUSAGE_TELEMETRY_ENDPOINT");
const DOCS_URL: &str = "https://ccusage.com/guide/telemetry";
const DISABLE_VARS: [&str; 2] = ["CCUSAGE_TELEMETRY_DISABLED", "DO_NOT_TRACK"];
const MAX_STATE_BYTES: u64 = 4096;

#[derive(Debug, Eq, PartialEq)]
enum Disabled {
    EnvVar(&'static str),
    Ci,
    Preference,
    NotConfigured,
}

#[derive(Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct State {
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    anonymous_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notified_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_sent_day: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_day: Option<u64>,
}

impl State {
    const fn plan(&mut self, eligible: Eligible, now: u64, can_notify: bool, debug: bool) -> Plan {
        policy::plan(
            eligible,
            self.enabled,
            debug,
            can_notify,
            &mut self.notified_at,
            &mut self.last_sent_day,
            now,
        )
    }
}

pub(crate) fn start(command: Option<&Command>) {
    let _ = send_daily_ping(command);
}

fn send_daily_ping(command: Option<&Command>) -> Option<()> {
    let eligible = policy::eligible(
        matches!(command, Some(Command::Telemetry(_))),
        command_offline(command),
        env_disabled(env_var).is_some(),
        ENDPOINT.is_some(),
    )?;
    let path = state_path()?;
    let debug = truthy(env_var("CCUSAGE_TELEMETRY_DEBUG").as_deref());
    let (permit, request) = reserve_ping(&path, eligible, command, debug, save_state)?;
    sender::spawn(permit, request).ok()
}

fn reserve_ping(
    path: &Path,
    eligible: Eligible,
    command: Option<&Command>,
    debug: bool,
    save: impl FnOnce(&Path, &State) -> io::Result<()>,
) -> Option<(Permit, sender::Request)> {
    let lock = StateLock::try_acquire(path).ok()?;
    let mut state = load_state(path).ok()?;
    // NOTE(2026-11-25): Statusline output is consumed by Claude Code and redrawn every few seconds, so a notice there is never read. Statusline sends without one; the statusline and telemetry guides disclose it instead.
    let can_notify = !is_statusline(command);
    // NOTE(2026-11-22): The first eligible invocation only shows the notice. This lets users opt out before a ping.
    let permit = match state.plan(eligible, unix_seconds(), can_notify, debug) {
        Plan::Skip => return None,
        Plan::Preview => {
            drop(lock);
            print_debug_payload(&state, command);
            return None;
        }
        Plan::Notice => {
            save(path, &state).ok()?;
            drop(lock);
            print_notice();
            return None;
        }
        Plan::Send(permit) => permit,
    };
    if state.anonymous_id.is_none() {
        state.anonymous_id = Some(new_anonymous_id()?);
    }
    let request = sender::Request::new(
        state.last_sent_day?,
        state.anonymous_id.as_deref()?,
        command_name(command),
    )?;
    state.pending_day = state.last_sent_day;
    save(path, &state).ok()?;
    Some((permit, request))
}

pub(crate) fn run(action: TelemetryAction) -> Result<()> {
    let path = state_path().ok_or_else(|| {
        ccusage_core::cli_error("Cannot locate a config directory for the telemetry setting")
    })?;
    let (state, notice) = update_setting(&path, action)?;
    if let Some(notice) = notice {
        ccusage_core::outln!("{notice}")?;
    }
    print_status(&state, &path)
}

fn update_setting(path: &Path, action: TelemetryAction) -> Result<(State, Option<&'static str>)> {
    let _lock = StateLock::acquire(path)?;
    let mut state = load_state(path)?;
    let notice = match action {
        TelemetryAction::Status => None,
        TelemetryAction::Enable => {
            state.enabled = Some(true);
            state.notified_at.get_or_insert_with(unix_seconds);
            save_state(path, &state)?;
            Some("Telemetry enabled.")
        }
        TelemetryAction::Disable => {
            state.enabled = Some(false);
            state.anonymous_id = None;
            state.last_sent_day = None;
            state.pending_day = None;
            save_state(path, &state)?;
            Some("Telemetry disabled.")
        }
    };
    Ok((state, notice))
}

fn print_status(state: &State, path: &Path) -> Result<()> {
    match effective_disabled(state, env_var) {
        None => ccusage_core::outln!("Status: enabled")?,
        Some(Disabled::EnvVar(name)) => ccusage_core::outln!("Status: disabled by {name}")?,
        Some(Disabled::Ci) => ccusage_core::outln!("Status: disabled in CI")?,
        Some(Disabled::Preference) => {
            ccusage_core::outln!("Status: disabled by `ccusage telemetry disable`")?
        }
        Some(Disabled::NotConfigured) => ccusage_core::outln!(
            "Status: off (this build has no telemetry endpoint and never sends data)"
        )?,
    }
    if let Some(id) = &state.anonymous_id {
        ccusage_core::outln!("Anonymous ID: {id}")?;
    }
    ccusage_core::outln!("Settings file: {}", path.display())?;
    ccusage_core::outln!("Learn more: {DOCS_URL}")?;
    Ok(())
}

fn print_notice() {
    ccusage_core::errln!(
        "ccusage will send minimal usage statistics on a later run: at most one ping per UTC day with \
         version, OS, CPU architecture, first command name, and a random installation ID. \
         Nothing from your agent logs is sent.\n\
         Opt out with `ccusage telemetry disable` or CCUSAGE_TELEMETRY_DISABLED=1. \
         Learn more: {DOCS_URL}\n"
    );
}

fn print_debug_payload(state: &State, command: Option<&Command>) {
    let id = state
        .anonymous_id
        .as_deref()
        .unwrap_or("<generated on first send>");
    if let Ok(body) = serde_json::to_string_pretty(&payload(id, command_name(command))) {
        ccusage_core::errln!(
            "[telemetry] would send to {}:",
            ENDPOINT.unwrap_or("<no endpoint>")
        );
        ccusage_core::errln!("{body}");
    }
}

fn payload(anonymous_id: &str, command: String) -> Ping {
    Ping {
        event: PingEvent::CliDailyActive,
        anonymous_id: anonymous_id.to_string(),
        version: env!("CCUSAGE_VERSION").to_string(),
        os: env::consts::OS.to_string(),
        arch: env::consts::ARCH.to_string(),
        command,
    }
}

fn command_name(command: Option<&Command>) -> String {
    let (agent, report) = match command {
        None => (None, "daily"),
        Some(Command::All(args)) => (None, report_name(args.kind)),
        Some(Command::Claude { report, .. }) => (
            Some("claude"),
            match report {
                ClaudeReport::Daily(_) => "daily",
                ClaudeReport::Monthly(_) => "monthly",
                ClaudeReport::Weekly(_) => "weekly",
                ClaudeReport::Session(_) => "session",
                ClaudeReport::Blocks(_) => "blocks",
            },
        ),
        Some(Command::Statusline(_)) => (None, "statusline"),
        Some(Command::Telemetry(_)) => (None, "telemetry"),
        Some(Command::Agent(agent, AgentCommand::Report(args))) => {
            (Some(agent.spec().name), report_name(args.kind))
        }
        Some(Command::Agent(agent, AgentCommand::Statusline(_))) => {
            (Some(agent.spec().name), "statusline")
        }
    };
    match agent {
        Some(agent) => format!("{agent} {report}"),
        None => report.to_string(),
    }
}

fn report_name(kind: AgentReportKind) -> &'static str {
    match kind {
        AgentReportKind::Daily => "daily",
        AgentReportKind::Weekly => "weekly",
        AgentReportKind::Monthly => "monthly",
        AgentReportKind::Session => "session",
    }
}

fn command_offline(command: Option<&Command>) -> bool {
    if let Some(Command::Statusline(args)) = command {
        return args.offline_selected;
    }
    command
        .and_then(Command::shared)
        .is_some_and(|args| args.offline_selected)
}

fn is_statusline(command: Option<&Command>) -> bool {
    matches!(
        command,
        Some(Command::Statusline(_) | Command::Agent(_, AgentCommand::Statusline(_)))
    )
}

fn effective_disabled(state: &State, lookup: impl Fn(&str) -> Option<String>) -> Option<Disabled> {
    env_disabled(lookup)
        .or_else(|| (state.enabled == Some(false)).then_some(Disabled::Preference))
        .or_else(|| ENDPOINT.is_none().then_some(Disabled::NotConfigured))
}

fn env_disabled(lookup: impl Fn(&str) -> Option<String>) -> Option<Disabled> {
    DISABLE_VARS
        .into_iter()
        .find(|name| truthy(lookup(name).as_deref()))
        .map(Disabled::EnvVar)
        .or_else(|| truthy(lookup("CI").as_deref()).then_some(Disabled::Ci))
}

fn truthy(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        let value = value.trim();
        !value.is_empty() && value != "0" && !value.eq_ignore_ascii_case("false")
    })
}

fn env_var(name: &str) -> Option<String> {
    Environment::current().var(name).ok()
}

fn state_path() -> Option<PathBuf> {
    state_path_under(
        Environment::current()
            .var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from),
        ccusage_cli::home::home_dir(),
    )
}

fn state_path_under(xdg_config_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg_config_home
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.filter(|path| path.is_absolute())
                .map(|home| home.join(".config"))
        })
        .map(|base| base.join("ccusage").join("telemetry.json"))
}

// NOTE(2026-11-22): Read errors are not the default state. Do not silently re-enable telemetry.
fn load_state(path: &Path) -> io::Result<State> {
    let file = match ccusage_core::state_file::open_config(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // NOTE(2026-12-25): A missing symlink target could contain an opt-out. Only a missing directory entry permits the default.
            if path
                .symlink_metadata()
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
            {
                return Ok(State::default());
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "cannot resolve telemetry settings at {}. Check the link target",
                    path.display()
                ),
            ));
        }
        Err(error) => return Err(error),
    };
    let contents =
        ccusage_core::bounded::read_bounded_string(file, MAX_STATE_BYTES)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "telemetry state is too large")
        })?;
    serde_json::from_str(&contents)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

struct StateLock(File);

impl StateLock {
    fn acquire(path: &Path) -> io::Result<Self> {
        Self::open(path, File::lock)
    }

    fn try_acquire(path: &Path) -> io::Result<Self> {
        Self::open(path, |file| match file.try_lock() {
            Ok(()) => Ok(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                Err(io::Error::from(io::ErrorKind::WouldBlock))
            }
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        })
    }

    fn open(path: &Path, lock: fn(&File) -> io::Result<()>) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock_path = path.with_extension("lock");
        let file = ccusage_core::state_file::open_for_lock(&lock_path)?;
        lock(&file)?;
        Ok(Self(file))
    }
}

impl Drop for StateLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn save_state(path: &Path, state: &State) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(state)?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "telemetry state is too large",
        ));
    }
    match path.symlink_metadata() {
        Ok(meta) if meta.is_symlink() => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "telemetry settings at {} are managed by a symlink. Edit the target directly",
                    path.display()
                ),
            ));
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    ccusage_core::write_atomically(path, &bytes)
}

fn new_anonymous_id() -> Option<String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ccusage_test_support::fs_fixture;
    use serde_json::json;

    use super::*;

    const SECONDS_PER_DAY: u64 = 86_400;
    const ELIGIBLE: Eligible = policy::eligible(false, false, false, true).unwrap();

    fn lookup(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let vars = vars
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect::<HashMap<_, _>>();
        move |name| vars.get(name).cloned()
    }

    #[test]
    fn environment_opt_outs_win_in_documented_order() {
        assert_eq!(env_disabled(lookup(&[])), None);
        assert_eq!(
            env_disabled(lookup(&[("DO_NOT_TRACK", "1"), ("CI", "true")])),
            Some(Disabled::EnvVar("DO_NOT_TRACK"))
        );
        assert_eq!(
            env_disabled(lookup(&[
                ("CCUSAGE_TELEMETRY_DISABLED", "yes"),
                ("DO_NOT_TRACK", "1")
            ])),
            Some(Disabled::EnvVar("CCUSAGE_TELEMETRY_DISABLED"))
        );
        assert_eq!(env_disabled(lookup(&[("CI", "1")])), Some(Disabled::Ci));
    }

    #[test]
    fn empty_zero_and_false_do_not_count_as_set() {
        for value in ["", " ", "0", "false", "FALSE"] {
            assert_eq!(
                env_disabled(lookup(&[("DO_NOT_TRACK", value), ("CI", value)])),
                None,
                "{value:?}"
            );
        }
    }

    #[test]
    fn stored_preference_disables_after_the_environment() {
        let state = State {
            enabled: Some(false),
            ..State::default()
        };

        assert_eq!(
            effective_disabled(&state, lookup(&[])),
            Some(Disabled::Preference)
        );
        assert_eq!(
            effective_disabled(&state, lookup(&[("CI", "true")])),
            Some(Disabled::Ci)
        );
    }

    #[test]
    fn first_run_only_notifies_then_sends_on_the_following_run() {
        let mut state = State::default();
        let day = 20_000 * SECONDS_PER_DAY;

        assert!(matches!(
            state.plan(ELIGIBLE, day + 10, true, false),
            Plan::Notice
        ));
        assert_eq!(state.notified_at, Some(day + 10));
        assert_eq!(state.last_sent_day, None);
        assert!(matches!(
            state.plan(ELIGIBLE, day + 3_600, true, false),
            Plan::Send(_)
        ));
        assert!(matches!(
            state.plan(ELIGIBLE, day + SECONDS_PER_DAY, true, false),
            Plan::Send(_)
        ));
        assert_eq!(state.last_sent_day, Some(20_001));
    }

    #[test]
    fn statusline_sends_once_a_day_without_a_notice() {
        let mut state = State::default();
        let day = 20_000 * SECONDS_PER_DAY;

        assert!(matches!(
            state.plan(ELIGIBLE, day, false, false),
            Plan::Send(_)
        ));
        assert!(matches!(
            state.plan(ELIGIBLE, day + 5, false, false),
            Plan::Skip
        ));
        assert_eq!(state.notified_at, None);
        assert!(matches!(
            state.plan(ELIGIBLE, day + 60, true, false),
            Plan::Notice
        ));
    }

    #[test]
    fn clock_rollback_cannot_reopen_a_day_already_reserved() {
        let mut state = State::default();
        let day = 20_000 * SECONDS_PER_DAY;
        assert!(matches!(
            state.plan(ELIGIBLE, day, false, false),
            Plan::Send(_)
        ));
        for now in [day - 1, day, day + SECONDS_PER_DAY - 1] {
            assert!(matches!(
                state.plan(ELIGIBLE, now, false, false),
                Plan::Skip
            ));
            assert_eq!(state.last_sent_day, Some(20_000));
        }
        assert!(matches!(
            state.plan(ELIGIBLE, day + SECONDS_PER_DAY, false, false),
            Plan::Send(_)
        ));
    }

    #[test]
    fn disabled_and_debug_plans_leave_the_state_untouched() {
        const SKIP: Plan = policy::plan(
            ELIGIBLE,
            Some(false),
            true,
            true,
            &mut None,
            &mut None,
            u64::MAX,
        );
        assert!(matches!(SKIP, Plan::Skip));
        let mut state = State::default();
        assert!(matches!(
            state.plan(ELIGIBLE, u64::MAX, false, true),
            Plan::Preview
        ));
        assert_eq!(state, State::default());
        state.enabled = Some(false);
        assert!(matches!(
            state.plan(ELIGIBLE, u64::MAX, false, false),
            Plan::Skip
        ));
        assert_eq!(
            state,
            State {
                enabled: Some(false),
                ..State::default()
            }
        );
    }

    #[test]
    fn a_sender_requires_a_persisted_reservation_under_the_lock() {
        let fixture = fs_fixture!({});
        let path = fixture.path("telemetry.json");
        let initial = State {
            notified_at: Some(1),
            anonymous_id: Some("a".repeat(32)),
            ..State::default()
        };
        save_state(&path, &initial).unwrap();
        let held = StateLock::acquire(&path).unwrap();
        assert!(reserve_ping(&path, ELIGIBLE, None, false, save_state).is_none());
        drop(held);
        let disk_full = |_: &Path, _: &State| Err(io::ErrorKind::StorageFull.into());
        assert!(reserve_ping(&path, ELIGIBLE, None, false, disk_full).is_none());
        assert_eq!(load_state(&path).unwrap(), initial);

        let (_, request) = reserve_ping(&path, ELIGIBLE, None, false, save_state).unwrap();
        let _lock = StateLock::try_acquire(&path).unwrap();
        let saved = load_state(&path).unwrap();
        assert!(saved.last_sent_day.is_some());
        assert_eq!(saved.pending_day, saved.last_sent_day);
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({
                "id": "a".repeat(32), "day": saved.last_sent_day, "command": "daily"
            })
        );
    }

    #[test]
    fn payload_carries_only_the_documented_fields() {
        let body = serde_json::to_value(payload("abc", command_name(None))).unwrap();

        assert_eq!(
            body,
            json!({
                "event": "cli_daily_active",
                "anonymousId": "abc",
                "version": env!("CCUSAGE_VERSION"),
                "os": env::consts::OS,
                "arch": env::consts::ARCH,
                "command": "daily",
            })
        );
    }

    #[test]
    fn command_names_match_what_the_user_typed() {
        let agent_args = |kind| ccusage_cli::AgentCommandArgs {
            shared: ccusage_cli::SharedArgs::default(),
            kind,
            session_id: None,
            sections: None,
            by_agent: false,
            options: ccusage_cli::AgentOptions::default(),
            include_claude_agent: false,
            start_of_week: ccusage_cli::WeekDay::Monday,
            sources: Default::default(),
        };

        assert_eq!(
            command_name(Some(&Command::All(agent_args(AgentReportKind::Monthly)))),
            "monthly"
        );
        assert_eq!(
            command_name(Some(&Command::agent_report(
                ccusage_cli::StandardAgent::Codex,
                agent_args(AgentReportKind::Session)
            ))),
            "codex session"
        );
        assert_eq!(
            command_name(Some(&Command::claude_report(ClaudeReport::Monthly(
                ccusage_cli::SharedArgs::default()
            )))),
            "claude monthly"
        );
    }

    #[test]
    fn anonymous_ids_are_random_hex() {
        let first = new_anonymous_id().unwrap();
        let second = new_anonymous_id().unwrap();

        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    #[test]
    fn state_path_prefers_absolute_xdg_then_home() {
        let fixture = fs_fixture!({});
        let xdg = fixture.path("xdg");
        let home = fixture.path("home");
        assert_eq!(
            state_path_under(Some(xdg.clone()), Some(home.clone())),
            Some(xdg.join("ccusage").join("telemetry.json"))
        );
        assert_eq!(
            state_path_under(Some("relative".into()), Some(home.clone())),
            Some(home.join(".config").join("ccusage").join("telemetry.json"))
        );
        assert_eq!(state_path_under(None, None), None);
    }

    #[test]
    fn state_round_trips_and_tolerates_a_corrupt_file() {
        let fixture = fs_fixture!({ "corrupt.json": "{not json" });
        let path = fixture.path("nested/telemetry.json");
        let state = State {
            enabled: Some(true),
            anonymous_id: Some("abc".to_string()),
            notified_at: Some(1),
            last_sent_day: Some(2),
            pending_day: None,
        };

        save_state(&path, &state).unwrap();

        assert_eq!(load_state(&path).unwrap(), state);
        assert_eq!(
            load_state(&fixture.path("corrupt.json"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            load_state(&fixture.path("missing.json")).unwrap(),
            State::default()
        );
    }

    #[test]
    fn oversized_state_is_rejected_instead_of_becoming_a_default() {
        let fixture = fs_fixture!({});
        let path = fixture.path("oversized.json");
        let mut content = String::from(r#"{"enabled":false}"#);
        content.push_str(&" ".repeat(MAX_STATE_BYTES as usize - content.len()));
        fs::write(&path, &content).unwrap();
        assert_eq!(load_state(&path).unwrap().enabled, Some(false));
        let oversized = State {
            anonymous_id: Some("a".repeat(MAX_STATE_BYTES as usize)),
            ..State::default()
        };
        assert!(save_state(&path, &oversized).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
        content.push(' ');
        fs::write(&path, content).unwrap();

        assert_eq!(
            load_state(&path)
                .expect_err("oversized state must fail closed")
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[cfg(unix)]
    #[test]
    fn linked_settings_preserve_opt_out_and_a_missing_target_fails_closed() {
        use std::os::unix::fs::symlink;

        let fixture = fs_fixture!({});
        let state_path = fixture.path("telemetry.json");
        let target = fixture.path("managed.json");
        assert!(load_state(&state_path).is_ok());
        symlink(&target, &state_path).unwrap();
        assert!(load_state(&state_path).is_err());
        fs::write(&target, r#"{"enabled":false}"#).unwrap();
        let (state, _) = update_setting(&state_path, TelemetryAction::Status).unwrap();
        assert_eq!(state.enabled, Some(false));
        assert!(state_path.is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn a_managed_settings_link_survives_updates_and_send_reservations() {
        use std::os::unix::fs::symlink;

        let fixture = fs_fixture!({});
        let settings = fixture.path("telemetry.json");
        let target = fixture.path("managed.json");
        let content = r#"{"enabled":true,"notifiedAt":1}"#;
        fs::write(&target, content).unwrap();
        symlink(&target, &settings).unwrap();
        assert!(reserve_ping(&settings, ELIGIBLE, None, false, save_state).is_none());
        assert!(settings.is_symlink());
        let error = update_setting(&settings, TelemetryAction::Disable).unwrap_err();
        assert!(error.to_string().contains("telemetry.json"));
        assert_eq!(fs::read_link(&settings).unwrap(), target);
        assert_eq!(fs::read_to_string(target).unwrap(), content);
    }

    #[cfg(unix)]
    #[test]
    fn fifo_state_and_lock_paths_are_rejected_without_waiting() {
        ccusage_test_support::without_fifo_peer(|| {
            let fixture = fs_fixture!({});
            let state_path = fixture.path("telemetry.json");
            ccusage_test_support::make_fifo(&state_path);
            assert!(
                load_state(&state_path).is_err(),
                "a FIFO is not a missing state file"
            );

            let lock_path = fixture.path("telemetry.lock");
            ccusage_test_support::make_fifo(&lock_path);
            assert!(
                StateLock::acquire(&state_path).is_err(),
                "a FIFO is not a lock file"
            );
        });
    }

    #[test]
    fn offline_commands_never_enter_the_send_plan() {
        let mut shared = ccusage_cli::SharedArgs::default();
        shared.select_offline(true);
        let args = ccusage_cli::AgentCommandArgs {
            shared,
            kind: AgentReportKind::Daily,
            session_id: None,
            sections: None,
            by_agent: false,
            options: ccusage_cli::AgentOptions::default(),
            include_claude_agent: false,
            start_of_week: ccusage_cli::WeekDay::Monday,
            sources: Default::default(),
        };

        assert!(command_offline(Some(&Command::agent_report(
            ccusage_cli::StandardAgent::Codex,
            args
        ))));
    }

    #[test]
    fn statusline_offline_blocks_only_when_the_user_selects_it() {
        let mut statusline = ccusage_cli::StatuslineArgs::default();
        assert!(statusline.offline);
        assert!(!command_offline(Some(&Command::Statusline(
            statusline.clone()
        ))));

        statusline.select_offline(true);
        assert!(command_offline(Some(&Command::Statusline(statusline))));
    }

    #[test]
    fn state_lock_serializes_writers() {
        let fixture = fs_fixture!({});
        let path = fixture.path("telemetry.json");
        let first = StateLock::acquire(&path).unwrap();
        let (attempted, waiting) = std::sync::mpsc::channel();
        let second_path = path.clone();
        let second = ccusage_core::parallel::spawn_worker(move || {
            attempted.send(()).unwrap();
            StateLock::try_acquire(&second_path)
        });
        waiting.recv().unwrap();
        let error = match second.join().unwrap() {
            Ok(_) => panic!("a second telemetry state lock was acquired"),
            Err(error) => error,
        };
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        drop(first);
        assert!(StateLock::try_acquire(&path).is_ok());
    }
}
