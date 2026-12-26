#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
#[verus_verify]
pub enum Phase {
    Started,
    Closed(bool),
    Waited(bool, bool),
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub trait Pipe {
    type Error;

    #[cfg(verus_keep_ghost)]
    verus! {
        uninterp spec fn phase(&self) -> Phase;
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(self).phase() == Phase::Started,
        ensures final(self).phase() == Phase::Closed(result.is_ok()),
    ))]
    fn write_and_close(&mut self) -> Result<(), Self::Error>;

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(self).phase() is Closed,
        ensures final(self).phase() == Phase::Waited(old(self).phase() == Phase::Closed(true), result.is_ok()),
    ))]
    fn wait(&mut self) -> Result<(), Self::Error>;
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    requires old(pipe).phase() == Phase::Started,
    ensures
        final(pipe).phase() is Waited,
        result.is_ok() == (final(pipe).phase() == Phase::Waited(true, true)),
))]
pub fn deliver<P: Pipe>(pipe: &mut P) -> Result<(), P::Error> {
    let write = pipe.write_and_close();
    // NOTE(2026-12-25): A filter may reject the program before reading stdin. Prefer its diagnostic to the resulting broken pipe.
    match pipe.wait() {
        Ok(()) => write,
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{Pipe, deliver};

    struct Stub {
        write: Result<(), &'static str>,
        wait: Result<(), &'static str>,
        calls: Vec<&'static str>,
    }

    impl Pipe for Stub {
        type Error = &'static str;

        fn write_and_close(&mut self) -> Result<(), Self::Error> {
            self.calls.push("close");
            self.write
        }

        fn wait(&mut self) -> Result<(), Self::Error> {
            self.calls.push("wait");
            self.wait
        }
    }

    #[test]
    fn every_delivery_closes_then_waits_and_reports_filter_failure_first() {
        for write in [Ok(()), Err("write")] {
            for wait in [Ok(()), Err("wait")] {
                let mut pipe = Stub {
                    write,
                    wait,
                    calls: Vec::new(),
                };
                assert_eq!(deliver(&mut pipe), wait.and(write));
                assert_eq!(pipe.calls, ["close", "wait"]);
            }
        }
    }
}
