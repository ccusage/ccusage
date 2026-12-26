#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Eligible(());

#[cfg_attr(verus_keep_ghost, verus_spec(grant =>
    ensures grant.is_some() == (!control && !offline && !disabled && configured),
))]
pub(crate) const fn eligible(
    control: bool,
    offline: bool,
    disabled: bool,
    configured: bool,
) -> Option<Eligible> {
    if control || offline || disabled || !configured {
        None
    } else {
        Some(Eligible(()))
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Permit(());

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Plan {
    Skip,
    Preview,
    Notice,
    Send(Permit),
}

#[cfg_attr(verus_keep_ghost, verus_spec(action =>
    ensures
        enabled == Some(false) ==> action == Plan::Skip,
        action == Plan::Preview <==> (enabled != Some(false) && debug),
        action == Plan::Notice <==>
            (enabled != Some(false) && !debug && can_notify && old(notified_at).is_none()),
        action == Plan::Send(Permit(())) <==>
            (enabled != Some(false) && !debug && (!can_notify || old(notified_at).is_some())
                && (old(last_day).is_none() || old(last_day).unwrap() < now / 86_400)),
        *final(notified_at) == (if action == Plan::Notice { Some(now) } else { *old(notified_at) }),
        action == Plan::Send(Permit(())) ==> *final(last_day) == Some(now / 86_400),
        action != Plan::Send(Permit(())) ==> *final(last_day) == *old(last_day),
        old(last_day).is_some() ==> final(last_day).is_some()
            && old(last_day).unwrap() <= final(last_day).unwrap(),
))]
pub(crate) const fn plan(
    _eligible: Eligible,
    enabled: Option<bool>,
    debug: bool,
    can_notify: bool,
    notified_at: &mut Option<u64>,
    last_day: &mut Option<u64>,
    now: u64,
) -> Plan {
    if let Some(false) = enabled {
        return Plan::Skip;
    }
    if debug {
        return Plan::Preview;
    }
    if can_notify && notified_at.is_none() {
        *notified_at = Some(now);
        return Plan::Notice;
    }
    let today = now / 86_400;
    match *last_day {
        Some(previous) if previous >= today => Plan::Skip,
        _ => {
            *last_day = Some(today);
            Plan::Send(Permit(()))
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Claim(());

#[cfg_attr(verus_keep_ghost, verus_spec(grant =>
    ensures
        grant.is_some() <==> (enabled != Some(false) && same_id && requested == now / 86_400
            && reserved == Some(requested) && *old(pending) == Some(requested)),
        grant.is_some() ==> final(pending).is_none(),
        grant.is_none() ==> *final(pending) == *old(pending),
))]
pub(crate) const fn claim(
    _eligible: Eligible,
    enabled: Option<bool>,
    same_id: bool,
    requested: u64,
    now: u64,
    reserved: Option<u64>,
    pending: &mut Option<u64>,
) -> Option<Claim> {
    if matches!(enabled, Some(false)) || !same_id || requested != now / 86_400 {
        return None;
    }
    let (Some(last), Some(waiting)) = (reserved, *pending) else {
        return None;
    };
    if last != requested || waiting != requested {
        return None;
    }
    *pending = None;
    Some(Claim(()))
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid =>
    ensures valid <==> id.len() == 32 && forall |k: int| 0 <= k < id.len() ==>
        b'0' <= #[trigger] id[k] <= b'9' || b'a' <= id[k] <= b'f',
))]
pub(crate) const fn valid_id(id: &[u8]) -> bool {
    if id.len() != 32 {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= id.len(),
            forall |k: int| 0 <= k < i ==> b'0' <= #[trigger] id[k] <= b'9' || b'a' <= id[k] <= b'f',
        decreases id.len() - i,
    ))]
    while i < id.len() {
        let b = id[i];
        if !(b'0' <= b && b <= b'9' || b'a' <= b && b <= b'f') {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Sender {
    Normal,
    Ignore,
    Receive(Eligible),
}

#[cfg_attr(verus_keep_ghost, verus_spec(route =>
    ensures
        route == Sender::Normal <==> !marked || !dedicated,
        route == Sender::Ignore <==> marked && dedicated && (disabled || debug || !configured),
        route == Sender::Receive(Eligible(())) <==> marked && dedicated && !disabled && !debug && configured,
))]
pub(crate) const fn sender(
    marked: bool,
    dedicated: bool,
    disabled: bool,
    debug: bool,
    configured: bool,
) -> Sender {
    if !marked || !dedicated {
        return Sender::Normal;
    }
    match eligible(false, false, disabled || debug, configured) {
        Some(access) => Sender::Receive(access),
        None => Sender::Ignore,
    }
}
