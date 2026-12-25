#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok <==> id.len() != 0 && forall |k: int| 0 <= k < id.len() ==>
        id[k] != b'/' && id[k] != b'\\' && id[k] != b':' && id[k] != 0,
))]
pub(crate) const fn session_name(id: &[u8]) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= id.len(),
            forall |k: int| 0 <= k < i ==>
                id[k] != b'/' && id[k] != b'\\' && id[k] != b':' && id[k] != 0,
        decreases id.len() - i,
    ))]
    while i < id.len() {
        let byte = id[i];
        if byte == b'/' || byte == b'\\' || byte == b':' || byte == 0 {
            return false;
        }
        i += 1;
    }
    i > 0
}

#[cfg(test)]
mod tests {
    use super::session_name;

    #[test]
    fn only_single_nonempty_names_can_select_cache_files() {
        for accepted in ["session", "a-b.c", "記録"] {
            assert!(session_name(accepted.as_bytes()));
        }
        for rejected in ["", "../name", r"..\name", "/absolute", "a:b", "a\0b"] {
            assert!(!session_name(rejected.as_bytes()));
        }
    }
}
