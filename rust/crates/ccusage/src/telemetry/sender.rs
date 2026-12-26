use std::{
    env,
    ffi::OsStr,
    io::{self, Read, Write},
    path::Path,
    process::Stdio,
};

use ccusage_cli::{AGENTS, AgentReportKind};
use ccusage_effects::{Effect, Handler};
use ccusage_telemetry::Ping;
use serde::{Deserialize, Serialize};

use super::{
    ENDPOINT, Eligible, State, StateLock, env_disabled, env_var, load_state, payload, policy,
    reservation::ReservedPing, save_state, state_path, truthy, unix_seconds,
};

const SENDER_VAR: &str = "CCUSAGE_TELEMETRY_SENDER";
const SENDER_FLAG: &str = "--ccusage-telemetry-sender";
const MAX_REQUEST_BYTES: u64 = 256;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    day: u64,
    id: String,
    command: String,
}

impl Request {
    pub(super) fn new(day: u64, id: &str, command: String) -> Option<Self> {
        let request = Self {
            day,
            id: id.to_owned(),
            command,
        };
        request.valid().then_some(request)
    }

    fn valid(&self) -> bool {
        policy::valid_id(self.id.as_bytes())
            && match self.command.split_once(' ') {
                None => {
                    self.command == "statusline"
                        || AgentReportKind::from_name(&self.command).is_some()
                }
                Some((agent, kind)) => AGENTS
                    .iter()
                    .any(|spec| spec.name == agent && spec.accepts(kind)),
            }
    }

    fn read(input: impl Read) -> Option<Self> {
        let text = ccusage_core::bounded::read_bounded_string(input, MAX_REQUEST_BYTES).ok()??;
        let request: Self = serde_json::from_str(&text).ok()?;
        request.valid().then_some(request)
    }
}

pub(crate) struct ApprovedPing {
    _claim: policy::Claim,
    payload: Ping,
}

impl Effect for ApprovedPing {
    type Output = io::Result<()>;
}

impl ApprovedPing {
    pub(crate) fn into_payload(self) -> Ping {
        self.payload
    }
}

fn route(
    lookup: impl Fn(&str) -> Option<String>,
    has_sender_flag: impl FnOnce() -> bool,
    configured: bool,
) -> policy::Sender {
    let marked = lookup(SENDER_VAR).as_deref() == Some("1");
    let dedicated = marked && has_sender_flag();
    policy::sender(
        marked,
        dedicated,
        dedicated && env_disabled(&lookup).is_some(),
        dedicated && truthy(lookup("CCUSAGE_TELEMETRY_DEBUG").as_deref()),
        configured,
    )
}

pub(crate) fn run_sender(sender: &impl Handler<ApprovedPing>) -> bool {
    match route(
        env_var,
        || env::args_os().skip(1).eq([OsStr::new(SENDER_FLAG)]),
        ENDPOINT.is_some(),
    ) {
        policy::Sender::Normal => false,
        policy::Sender::Ignore => true,
        policy::Sender::Receive(eligible) => {
            if let Some(request) = Request::read(io::stdin().lock())
                && let Some(path) = state_path()
                && let Some(ping) = claim_ping(&path, eligible, request, unix_seconds, save_state)
            {
                let _ = sender.handle(ping);
            }
            true
        }
    }
}

fn claim_ping(
    path: &Path,
    eligible: Eligible,
    request: Request,
    now: impl FnOnce() -> u64,
    save: impl FnOnce(&StateLock, &State) -> io::Result<()>,
) -> Option<ApprovedPing> {
    // NOTE(2026-12-25): The foreground command has already reserved this day. A detached sender that skips a busy lock would lose the only claim.
    let lock = StateLock::acquire(path).ok()?;
    let mut state = load_state(lock.path()).ok()?;
    let claim = policy::claim(
        eligible,
        state.enabled,
        state.anonymous_id.as_deref() == Some(request.id.as_str()),
        request.day,
        now(),
        state.last_sent_day,
        &mut state.pending_day,
    )?;
    save(&lock, &state).ok()?;
    Some(ApprovedPing {
        _claim: claim,
        payload: payload(&request.id, request.command),
    })
}

pub(super) struct Launcher;

// NOTE(2026-11-25): A sender thread dies when the command exits, and statusline exits within milliseconds. A detached process lets the request finish without delaying any command.
impl Handler<ReservedPing> for Launcher {
    fn handle(&self, ping: ReservedPing) -> io::Result<()> {
        let body = ping.into_body()?;
        let mut command = std::process::Command::new(env::current_exe()?);
        command
            .arg(SENDER_FLAG)
            .env(SENDER_VAR, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        detach(&mut command);
        let mut child = command.spawn()?;
        let written = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("sender stdin is unavailable"))
            .and_then(|mut stdin| stdin.write_all(&body));
        ccusage_core::parallel::spawn_worker(move || child.wait());
        written
    }
}

#[cfg(unix)]
fn detach(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(windows)]
fn detach(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(not(any(unix, windows)))]
fn detach(_command: &mut std::process::Command) {}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::Fixture;
    use serde_json::json;

    const ELIGIBLE: Eligible = policy::eligible(false, false, false, true).unwrap();
    const DAY: u64 = 20_000;
    const NOW: u64 = DAY * 86_400;
    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn request() -> Request {
        Request::new(DAY, ID, "claude blocks".to_owned()).unwrap()
    }

    fn reserved() -> State {
        State {
            enabled: Some(true),
            anonymous_id: Some(ID.to_owned()),
            last_sent_day: Some(DAY),
            pending_day: Some(DAY),
            ..State::default()
        }
    }

    #[test]
    fn the_sender_only_accepts_bounded_requests_with_known_labels() {
        for agent in AGENTS {
            for report in ["daily", "weekly", "monthly", "session"] {
                let label = format!("{} {report}", agent.name);
                let request = Request::new(u64::MAX, ID, label.clone()).unwrap();
                let bytes = serde_json::to_vec(&request).unwrap();
                assert_eq!(Request::read(&bytes[..]).unwrap().command, label);
            }
        }
        for label in ["statusline", "codex statusline", "claude blocks", "daily"] {
            assert!(Request::new(DAY, ID, label.to_owned()).is_some());
        }
        for label in [
            "pi blocks",
            "daily --json",
            "telemetry",
            "custom daily",
            "claude daily ",
            "",
        ] {
            let bytes = json!({"day":DAY, "id":ID, "command":label}).to_string();
            assert!(Request::read(bytes.as_bytes()).is_none());
        }
        let mut input = serde_json::to_vec(&request()).unwrap();
        input.resize(MAX_REQUEST_BYTES as usize, b' ');
        assert!(Request::read(&input[..]).is_some());
        input.push(b' ');
        assert!(Request::read(&input[..]).is_none());
        for bad in [
            json!({"day":DAY, "id":ID, "command":"daily", "extra":"injected"}),
            json!({"day":DAY, "id":ID.to_uppercase(), "command":"daily"}),
            json!({"day":DAY, "id":"bad", "command":"daily"}),
            json!({"day":-1, "id":ID, "command":"daily"}),
        ] {
            assert!(Request::read(bad.to_string().as_bytes()).is_none());
        }
    }

    #[test]
    fn the_sender_marker_and_dedicated_invocation_are_both_required() {
        for (marker, dedicated) in [(None, true), (Some("true"), true), (Some("1"), false)] {
            let action = route(
                |key| {
                    if key == SENDER_VAR {
                        marker.map(str::to_owned)
                    } else {
                        None
                    }
                },
                || dedicated,
                true,
            );
            assert!(matches!(action, policy::Sender::Normal));
        }
    }

    #[test]
    fn each_opt_out_prevents_a_configured_sender_from_reading_stdin() {
        let configured = |flag: &str| {
            route(
                |key| (key == SENDER_VAR || key == flag).then(|| "1".to_owned()),
                || true,
                true,
            )
        };
        assert!(matches!(configured(""), policy::Sender::Receive(_)));
        for name in [
            "CCUSAGE_TELEMETRY_DISABLED",
            "DO_NOT_TRACK",
            "CI",
            "CCUSAGE_TELEMETRY_DEBUG",
        ] {
            assert!(matches!(configured(name), policy::Sender::Ignore), "{name}");
        }
    }

    #[test]
    fn detached_senders_share_one_claim_even_under_contention() {
        let fixture = Fixture::new();
        let path = fixture.path("state.json");
        save_state(&StateLock::acquire(&path).unwrap(), &reserved()).unwrap();
        let held = StateLock::acquire(&path).unwrap();
        let ready = std::sync::Barrier::new(5);
        let sent = std::thread::scope(|scope| {
            let senders = (0..4)
                .map(|_| {
                    ccusage_core::parallel::spawn_scoped_worker(scope, || {
                        ready.wait();
                        claim_ping(&path, ELIGIBLE, request(), || NOW, save_state).is_some()
                    })
                })
                .collect::<Vec<_>>();
            ready.wait();
            drop(held);
            senders
                .into_iter()
                .map(|sender| sender.join().unwrap())
                .filter(|sent| *sent)
                .count()
        });
        assert_eq!(sent, 1);
        assert_eq!(load_state(&path).unwrap().pending_day, None);
    }

    #[test]
    fn a_saved_claim_can_only_be_used_once() {
        let fixture = Fixture::new();
        let path = fixture.path("state.json");
        save_state(&StateLock::acquire(&path).unwrap(), &reserved()).unwrap();
        assert!(
            claim_ping(
                &path,
                ELIGIBLE,
                request(),
                || NOW,
                |_, _| Err(io::ErrorKind::StorageFull.into())
            )
            .is_none()
        );
        assert_eq!(load_state(&path).unwrap(), reserved());
        let ping = claim_ping(&path, ELIGIBLE, request(), || NOW, save_state)
            .unwrap()
            .into_payload();
        assert_eq!(ping.anonymous_id, ID);
        assert_eq!(ping.command, "claude blocks");
        assert_eq!(
            load_state(&path).unwrap(),
            State {
                pending_day: None,
                ..reserved()
            }
        );
        assert!(claim_ping(&path, ELIGIBLE, request(), || NOW, save_state).is_none());
    }

    #[test]
    fn revoked_unknown_or_expired_requests_leave_the_reservation_untouched() {
        let fixture = Fixture::new();
        let path = fixture.path("state.json");
        for (state, clock) in [
            (State::default(), NOW),
            (
                State {
                    enabled: Some(false),
                    ..reserved()
                },
                NOW,
            ),
            (
                State {
                    anonymous_id: Some("a".repeat(32)),
                    ..reserved()
                },
                NOW,
            ),
            (
                State {
                    pending_day: Some(DAY - 1),
                    ..reserved()
                },
                NOW,
            ),
            (
                State {
                    last_sent_day: None,
                    ..reserved()
                },
                NOW,
            ),
            (
                State {
                    last_sent_day: Some(DAY + 1),
                    ..reserved()
                },
                NOW,
            ),
            (reserved(), NOW - 1),
            (reserved(), NOW + 86_400),
        ] {
            save_state(&StateLock::acquire(&path).unwrap(), &state).unwrap();
            assert!(
                claim_ping(
                    &path,
                    ELIGIBLE,
                    request(),
                    || clock,
                    |_, _| panic!("unexpected save")
                )
                .is_none()
            );
            assert_eq!(load_state(&path).unwrap(), state);
        }
    }
}
