#[cfg(verus_keep_ghost)]
use vstd::prelude::{verus_spec, verus_verify};

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Refresh(());

#[cfg_attr(verus_keep_ghost, verus_spec(access =>
    ensures access.is_some() == !offline,
))]
pub(crate) const fn refresh_access(offline: bool) -> Option<Refresh> {
    if offline { None } else { Some(Refresh(())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_online_reports_receive_refresh_access() {
        const OFFLINE: Option<Refresh> = refresh_access(true);
        const ONLINE: Option<Refresh> = refresh_access(false);
        assert!(OFFLINE.is_none());
        assert!(ONLINE.is_some());
    }
}
