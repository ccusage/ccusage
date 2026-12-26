#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
#[verus_verify]
pub enum Phase {
    Open,
    Written,
    Published,
    CleanupAttempted,
}

/// Permission to perform one step of [`commit`] for this handler type.
/// Only the driver constructs it.
///
/// ```compile_fail,E0423
/// use ccusage_effects::publication::{Permit, Staging};
/// fn bypass<H: Staging>(stage: &mut H) {
///     let _ = stage.publish(Permit(core::marker::PhantomData));
/// }
/// ```
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct Permit<H: ?Sized>(core::marker::PhantomData<H>);

/// A fresh, private staging area for one atomic replacement.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub trait Staging {
    /// An error writing or publishing the staged bytes.
    type Error;

    #[cfg(verus_keep_ghost)]
    verus! {
        uninterp spec fn phase(&self) -> Phase;
        uninterp spec fn visible(&self) -> Option<Seq<u8>>;
        uninterp spec fn pending(&self) -> Seq<u8>;
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(self).phase() == Phase::Open,
        ensures
            final(self).visible() == old(self).visible(),
            result.is_ok() ==> final(self).phase() == Phase::Written && final(self).pending() == bytes@,
            result.is_err() ==> final(self).phase() == Phase::Open,
    ))]
    /// Stage all bytes, keeping the previous destination visible on either outcome.
    fn write(&mut self, permit: Permit<Self>, bytes: &[u8]) -> Result<(), Self::Error>;

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(self).phase() == Phase::Written,
        ensures
            result.is_ok() ==> final(self).phase() == Phase::Published
                && final(self).visible() == Some(old(self).pending()),
            result.is_err() ==> final(self).visible() == old(self).visible(),
            result.is_err() ==> final(self).phase() == Phase::Written,
    ))]
    /// Make the complete result visible atomically. Failure must leave the old destination intact.
    fn publish(&mut self, permit: Permit<Self>) -> Result<(), Self::Error>;

    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires old(self).phase() == Phase::Written || old(self).phase() == Phase::Open,
        ensures final(self).phase() == Phase::CleanupAttempted,
            final(self).visible() == old(self).visible(),
    ))]
    /// Attempt cleanup without changing the destination or masking the original error.
    fn discard(&mut self, permit: Permit<Self>);
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    requires old(stage).phase() == Phase::Open,
    ensures
        result.is_ok() ==> final(stage).phase() == Phase::Published
            && final(stage).visible() == Some(bytes@),
        result.is_err() ==> final(stage).visible() == old(stage).visible(),
        result.is_err() ==> final(stage).phase() == Phase::CleanupAttempted,
))]
fn publish_once<S: Staging>(stage: &mut S, bytes: &[u8]) -> Result<(), S::Error> {
    let result = match stage.write(Permit(core::marker::PhantomData), bytes) {
        Ok(()) => stage.publish(Permit(core::marker::PhantomData)),
        Err(error) => Err(error),
    };
    if result.is_err() {
        stage.discard(Permit(core::marker::PhantomData));
    }
    result
}

/// Consume a fresh stage. A write or publication error triggers one cleanup
/// attempt and is returned unchanged. Concurrent writers require separate
/// coordination. Publication alone does not guarantee durability.
///
/// ```compile_fail,E0382
/// use ccusage_effects::publication::{Staging, commit};
/// fn twice<S: Staging>(stage: S) {
///     let _ = commit(stage, b"one");
///     let _ = commit(stage, b"two");
/// }
/// ```
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires stage.phase() == Phase::Open,
))]
pub fn commit<S: Staging>(mut stage: S, bytes: &[u8]) -> Result<(), S::Error> {
    publish_once(&mut stage, bytes)
}
