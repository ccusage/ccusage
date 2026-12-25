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
