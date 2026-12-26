use std::{io, path::Path};

use ccusage_cli::Command;
use ccusage_effects::{Effect, Handler};

use super::{
    Eligible, Plan, State, StateLock, command_name, is_statusline, load_state, new_anonymous_id,
    policy::Permit, print_debug_payload, print_notice, save_state, sender, unix_seconds,
};

pub(super) struct ReservedPing {
    _permit: Permit,
    request: sender::Request,
}

impl Effect for ReservedPing {
    type Output = io::Result<()>;
}

impl ReservedPing {
    pub(super) fn into_body(self) -> io::Result<Vec<u8>> {
        Ok(serde_json::to_vec(&self.request)?)
    }
}

pub(super) fn launch_if_reserved(
    path: &Path,
    eligible: Eligible,
    command: Option<&Command>,
    debug: bool,
    launcher: &impl Handler<ReservedPing>,
) -> io::Result<()> {
    if let Some(ping) = reserve_ping(path, eligible, command, debug, save_state) {
        launcher.handle(ping)?;
    }
    Ok(())
}

fn reserve_ping(
    path: &Path,
    eligible: Eligible,
    command: Option<&Command>,
    debug: bool,
    save: impl FnOnce(&StateLock, &State) -> io::Result<()>,
) -> Option<ReservedPing> {
    let lock = StateLock::try_acquire(path).ok()?;
    let mut state = load_state(lock.path()).ok()?;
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
            save(&lock, &state).ok()?;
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
    save(&lock, &state).ok()?;
    Some(ReservedPing {
        _permit: permit,
        request,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::fs_fixture;
    use serde_json::json;

    const ELIGIBLE: Eligible = super::super::policy::eligible(false, false, false, true).unwrap();

    #[test]
    fn a_sender_requires_a_persisted_reservation_under_the_lock() {
        let fixture = fs_fixture!({});
        let path = fixture.path("telemetry.json");
        let initial = State {
            notified_at: Some(1),
            anonymous_id: Some("a".repeat(32)),
            ..State::default()
        };
        save_state(&StateLock::acquire(&path).unwrap(), &initial).unwrap();
        let held = StateLock::acquire(&path).unwrap();
        assert!(reserve_ping(&path, ELIGIBLE, None, false, save_state).is_none());
        drop(held);
        let disk_full = |_: &StateLock, _: &State| Err(io::ErrorKind::StorageFull.into());
        assert!(reserve_ping(&path, ELIGIBLE, None, false, disk_full).is_none());
        assert_eq!(load_state(&path).unwrap(), initial);

        let ping = reserve_ping(&path, ELIGIBLE, None, false, save_state).unwrap();
        let _lock = StateLock::try_acquire(&path).unwrap();
        let saved = load_state(&path).unwrap();
        assert!(saved.last_sent_day.is_some());
        assert_eq!(saved.pending_day, saved.last_sent_day);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&ping.into_body().unwrap()).unwrap(),
            json!({
                "id": "a".repeat(32), "day": saved.last_sent_day, "command": "daily"
            })
        );
    }

    #[test]
    fn a_failed_launch_does_not_allow_a_second_attempt() {
        let fixture = fs_fixture!({});
        let path = fixture.path("telemetry.json");
        let initial = State {
            notified_at: Some(1),
            anonymous_id: Some("a".repeat(32)),
            ..State::default()
        };
        save_state(&StateLock::acquire(&path).unwrap(), &initial).unwrap();
        let launcher = |ping: ReservedPing| -> io::Result<()> {
            let _lock = StateLock::try_acquire(&path).unwrap();
            let saved = load_state(&path).unwrap();
            let body: serde_json::Value = serde_json::from_slice(&ping.into_body()?).unwrap();
            assert_eq!(body["day"], saved.pending_day.unwrap());
            Err(io::ErrorKind::BrokenPipe.into())
        };
        assert_eq!(
            launch_if_reserved(&path, ELIGIBLE, None, false, &launcher)
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        let mut after = load_state(&path).unwrap();
        assert_eq!(after.pending_day, after.last_sent_day);
        let now = after.last_sent_day.unwrap() * 86_400;
        assert!(matches!(after.plan(ELIGIBLE, now, true, false), Plan::Skip));
    }
}
