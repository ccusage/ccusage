#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
#[verus_verify]
pub(crate) enum Phase {
    Open,
    Written,
    Published,
    CleanupAttempted,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) trait Staging {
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
    fn write(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(self).phase() == Phase::Written,
        ensures
            result.is_ok() ==> final(self).phase() == Phase::Published
                && final(self).visible() == Some(old(self).pending()),
            result.is_err() ==> final(self).visible() == old(self).visible(),
            result.is_err() ==> final(self).phase() == Phase::Written,
    ))]
    fn publish(&mut self) -> Result<(), Self::Error>;

    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires old(self).phase() == Phase::Written || old(self).phase() == Phase::Open,
        ensures final(self).phase() == Phase::CleanupAttempted,
            final(self).visible() == old(self).visible(),
    ))]
    fn discard(&mut self);
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    requires old(stage).phase() == Phase::Open,
    ensures
        result.is_ok() ==> final(stage).phase() == Phase::Published
            && final(stage).visible() == Some(bytes@),
        result.is_err() ==> final(stage).visible() == old(stage).visible(),
        result.is_err() ==> final(stage).phase() == Phase::CleanupAttempted,
))]
pub(crate) fn commit<S: Staging>(stage: &mut S, bytes: &[u8]) -> Result<(), S::Error> {
    let result = match stage.write(bytes) {
        Ok(()) => stage.publish(),
        Err(error) => Err(error),
    };
    if result.is_err() {
        stage.discard();
    }
    result
}
