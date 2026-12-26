#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(size =>
    ensures
        size.is_some() <==> (source == recorded && header <= entry
            && entry as int <= header as int + limit as int),
        forall |n: u64| size == Some(n) ==> (n <= limit && n as int + header as int == entry as int),
))]
pub(crate) const fn payload_size(
    source: u64,
    recorded: u64,
    entry: u64,
    header: u64,
    limit: u64,
) -> Option<u64> {
    if source != recorded || entry < header {
        return None;
    }
    let payload = entry - header;
    if payload <= limit {
        Some(payload)
    } else {
        None
    }
}
