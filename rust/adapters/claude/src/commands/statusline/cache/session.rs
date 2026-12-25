#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok <==> id.len() != 0 && forall |k: int| 0 <= k < id.len() ==>
        id[k] != b'/' && id[k] != b'\\' && id[k] != b':' && id[k] >= 0x20 && id[k] != 0x7f,
))]
pub(crate) const fn session_name(id: &[u8]) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= id.len(),
            forall |k: int| 0 <= k < i ==>
                id[k] != b'/' && id[k] != b'\\' && id[k] != b':' && id[k] >= 0x20 && id[k] != 0x7f,
        decreases id.len() - i,
    ))]
    while i < id.len() {
        let byte = id[i];
        if byte == b'/' || byte == b'\\' || byte == b':' || byte < 0x20 || byte == 0x7f {
            return false;
        }
        i += 1;
    }
    i > 0
}

#[cfg(any(windows, test))]
pub(crate) fn windows_device(id: &str) -> bool {
    let stem = id
        .split_once('.')
        .map_or(id, |(base, _)| base)
        .trim_end_matches(' ');
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|name| stem.eq_ignore_ascii_case(name))
    {
        return true;
    }
    let Some((prefix, digit)) = stem.split_at_checked(3) else {
        return false;
    };
    (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
        && matches!(
            digit,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
}

#[cfg(test)]
mod tests {
    use super::{session_name, windows_device};

    #[test]
    fn device_names_remain_reserved_with_an_extension() {
        for name in [
            "nul",
            "CON.more",
            "AUX ",
            "CoM1",
            "lpt².name",
            "prn",
            "conout$",
        ] {
            assert!(windows_device(name), "{name}");
        }
        for name in [
            "COM",
            "COM0",
            "lpt0.file",
            "LPT10",
            "nully",
            "日本語",
            "aux-session",
            "a.b",
        ] {
            assert!(!windows_device(name), "{name}");
        }
    }

    #[test]
    fn only_single_nonempty_names_can_select_cache_files() {
        for accepted in ["session", "a-b.c", "記録"] {
            assert!(session_name(accepted.as_bytes()));
        }
        for rejected in [
            "",
            "../name",
            r"..\name",
            "/absolute",
            "a:b",
            "a\0b",
            "a\nb",
            "\x7f",
        ] {
            assert!(!session_name(rejected.as_bytes()));
        }
    }
}
