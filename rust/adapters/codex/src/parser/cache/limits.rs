#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(fits =>
    ensures
        fits <==> (item_size > 0 && min_bytes > 0
            && count as int * item_size as int <= budget as int
            && count as int * min_bytes as int <= remaining as int),
))]
pub(crate) const fn fits_count(
    count: usize,
    item_size: usize,
    min_bytes: usize,
    budget: usize,
    remaining: usize,
) -> bool {
    if item_size == 0 || min_bytes == 0 {
        return false;
    }
    let Some(memory) = count.checked_mul(item_size) else {
        return false;
    };
    let Some(encoded) = count.checked_mul(min_bytes) else {
        return false;
    };
    memory <= budget && encoded <= remaining
}

#[cfg(test)]
mod tests {
    use super::fits_count;

    #[test]
    fn checks_both_limits_before_allocating_records() {
        assert!(fits_count(2, 4, 3, 8, 6));
        assert!(!fits_count(2, 4, 3, 7, 6));
        assert!(!fits_count(2, 4, 3, 8, 5));
        assert!(!fits_count(usize::MAX, 2, 1, usize::MAX, usize::MAX));
        assert!(!fits_count(usize::MAX, 1, 2, usize::MAX, usize::MAX));
        assert!(!fits_count(1, 0, 1, 4, 4));
        assert!(!fits_count(1, 1, 0, 4, 4));
    }
}
