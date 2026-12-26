#[cfg(not(verus_keep_ghost))]
use alloc::vec::Vec;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Provides one frame, such as a line or the body of a response.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub trait Source {
    /// An error reading the frame.
    type Error;

    #[cfg(verus_keep_ghost)]
    verus! {
        uninterp spec fn consumed(&self) -> nat;
        uninterp spec fn frame(&self) -> Seq<u8>;
    }

    /// Fill the empty buffer up to the end of the frame or `cap` bytes,
    /// whichever comes first. A short read alone does not end the frame.
    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(bytes)@.len() == 0, cap > 0,
        ensures
            result.is_ok() ==> final(self).consumed() == old(self).consumed() + final(bytes)@.len(),
            result.is_ok() ==> final(bytes)@ == if old(self).frame().len() > cap {
                old(self).frame().take(cap as int)
            } else {
                old(self).frame()
            },
    ))]
    fn read_prefix(&mut self, cap: u64, bytes: &mut Vec<u8>) -> Result<(), Self::Error>;
}

/// Replace `bytes` with one complete frame. The limit includes any delimiter.
///
/// Returns `Ok(true)` for a frame that fits, including an empty frame at
/// limit zero. A longer frame consumes `limit + 1` bytes and returns
/// `Ok(false)`. A limit of `u64::MAX` cannot be probed and returns
/// `Ok(false)` without reading.
///
/// The buffer is cleared on rejection or error. A source can consume input
/// before failing. Its allocation and recovery policies are its own.
#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    ensures
        match result {
            Ok(true) => final(bytes)@ == old(source).frame() && final(bytes)@.len() <= limit
                && final(source).consumed() == old(source).consumed() + final(bytes)@.len(),
            Ok(false) => final(bytes)@.len() == 0 && if limit == u64::MAX {
                final(source).consumed() == old(source).consumed()
            } else {
                old(source).frame().len() > limit
                    && final(source).consumed() == old(source).consumed() + limit + 1
            },
            Err(_) => final(bytes)@.len() == 0,
        },
))]
pub fn read<S: Source>(source: &mut S, limit: u64, bytes: &mut Vec<u8>) -> Result<bool, S::Error> {
    bytes.clear();
    let Some(cap) = limit.checked_add(1) else {
        return Ok(false);
    };
    if let Err(error) = source.read_prefix(cap, bytes) {
        bytes.clear();
        return Err(error);
    }
    if bytes.len() as u64 > limit {
        bytes.clear();
        return Ok(false);
    }
    Ok(true)
}
