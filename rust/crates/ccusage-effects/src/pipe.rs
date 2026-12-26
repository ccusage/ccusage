#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
#[verus_verify]
pub enum Phase {
    Started,
    Closed(bool),
    Waited(bool, bool),
}

/// Permission to perform one step of [`deliver`] for this handler type.
/// Only the driver constructs it.
///
/// ```compile_fail,E0423
/// use ccusage_effects::pipe::{Permit, Pipe};
/// fn bypass<H: Pipe>(pipe: &mut H) {
///     let _ = pipe.wait(Permit(core::marker::PhantomData));
/// }
/// ```
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct Permit<H: ?Sized>(core::marker::PhantomData<H>);

/// A started process with input that still needs to be closed.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub trait Pipe {
    /// An error writing to or waiting for the process.
    type Error;

    #[cfg(verus_keep_ghost)]
    verus! {
        uninterp spec fn phase(&self) -> Phase;
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(self).phase() == Phase::Started,
        ensures final(self).phase() == Phase::Closed(result.is_ok()),
    ))]
    /// Close input before returning, including on a write error.
    fn write_and_close(&mut self, permit: Permit<Self>) -> Result<(), Self::Error>;

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(self).phase() is Closed,
        ensures final(self).phase() == Phase::Waited(old(self).phase() == Phase::Closed(true), result.is_ok()),
    ))]
    /// Wait for termination and report the process outcome.
    fn wait(&mut self, permit: Permit<Self>) -> Result<(), Self::Error>;
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    requires old(pipe).phase() == Phase::Started,
    ensures
        final(pipe).phase() is Waited,
        result.is_ok() == (final(pipe).phase() == Phase::Waited(true, true)),
))]
fn deliver_once<P: Pipe>(pipe: &mut P) -> Result<(), P::Error> {
    let write = pipe.write_and_close(Permit(core::marker::PhantomData));
    // NOTE(2026-12-25): A filter may reject the program before reading stdin. Prefer its diagnostic to the resulting broken pipe.
    match pipe.wait(Permit(core::marker::PhantomData)) {
        Ok(()) => write,
        Err(error) => Err(error),
    }
}

/// Consume the pipe and wait even when writing fails. If both operations
/// fail, the wait error takes precedence.
///
/// ```compile_fail,E0382
/// use ccusage_effects::pipe::{Pipe, deliver};
/// fn twice<P: Pipe>(pipe: P) {
///     let _ = deliver(pipe);
///     let _ = deliver(pipe);
/// }
/// ```
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires pipe.phase() == Phase::Started,
))]
pub fn deliver<P: Pipe>(mut pipe: P) -> Result<(), P::Error> {
    deliver_once(&mut pipe)
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{Permit, Pipe, deliver};

    struct Stub<'a> {
        write: Result<(), &'static str>,
        wait: Result<(), &'static str>,
        calls: &'a mut Vec<&'static str>,
    }

    impl Pipe for Stub<'_> {
        type Error = &'static str;

        fn write_and_close(&mut self, _: Permit<Self>) -> Result<(), Self::Error> {
            self.calls.push("close");
            self.write
        }

        fn wait(&mut self, _: Permit<Self>) -> Result<(), Self::Error> {
            self.calls.push("wait");
            self.wait
        }
    }

    #[test]
    fn every_delivery_closes_then_waits_and_reports_filter_failure_first() {
        for write in [Ok(()), Err("write")] {
            for wait in [Ok(()), Err("wait")] {
                let mut calls = Vec::new();
                let pipe = Stub {
                    write,
                    wait,
                    calls: &mut calls,
                };
                assert_eq!(deliver(pipe), wait.and(write));
                assert_eq!(calls, ["close", "wait"]);
            }
        }
    }
}
