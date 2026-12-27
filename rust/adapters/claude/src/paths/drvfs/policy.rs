#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

pub(crate) type Device = (u32, u32);

#[cfg(verus_keep_ghost)]
verus! {
    spec fn on_drive(root: Option<Device>, drives: &[Device]) -> bool {
        root.is_some() && exists |j: int| 0 <= j < drives.len() && drives[j] == root.unwrap()
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(parallel =>
    ensures parallel <==> !single_thread && filtered && roots.len() > 0 &&
        forall |k: int| 0 <= k < roots.len() ==> on_drive(#[trigger] roots[k], drives),
))]
pub(crate) fn use_readers(
    single_thread: bool,
    filtered: bool,
    roots: &[Option<Device>],
    drives: &[Device],
) -> bool {
    if single_thread || !filtered || roots.is_empty() {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            !single_thread && filtered && roots.len() > 0,
            i <= roots.len(),
            forall |k: int| 0 <= k < i ==> on_drive(#[trigger] roots[k], drives),
        decreases roots.len() - i,
    ))]
    while i < roots.len() {
        let Some(device) = roots[i] else {
            return false;
        };
        if !drives.contains(&device) {
            return false;
        }
        i += 1;
    }
    true
}
