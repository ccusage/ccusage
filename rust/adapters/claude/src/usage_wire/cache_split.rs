#[cfg(verus_keep_ghost)]
use vstd::prelude::{SpecAdd, SpecOrd, verus_spec};

#[cfg_attr(verus_keep_ghost, verus_spec(parts =>
    ensures
        parts.0 + parts.1 == total,
        hour <= total ==> parts.1 == hour,
        hour > total ==> parts.1 == total,
))]
pub(crate) const fn split_cache_creation(total: u64, hour: u64) -> (u64, u64) {
    let one_hour = if hour > total { total } else { hour };
    (total - one_hour, one_hour)
}
