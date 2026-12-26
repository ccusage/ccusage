//! Typed requests and synchronous I/O protocols. Only bounded reads need `alloc`.
//!
//! ```
//! use ccusage_effects::{Effect, Handler};
//! struct Lookup<'a>(&'a str);
//! impl Effect for Lookup<'_> { type Output = Option<u64>; }
//!
//! let lookup = |Lookup(key): Lookup<'_>| (key == "example").then_some(12);
//! let prices: &dyn for<'a> Handler<Lookup<'a>> = &lookup;
//! assert_eq!(prices.handle(Lookup("example")), Some(12));
//! assert_eq!(prices.handle(Lookup("unknown")), None);
//! ```

#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(not(verus_keep_ghost), deny(missing_docs))]

#[cfg(feature = "alloc")]
extern crate alloc;

/// A request paired with the result its handler must return.
pub trait Effect {
    /// The response, including any recoverable error.
    type Output;
}

/// Handle one request type. Functions and closures work directly.
///
/// ```compile_fail,E0308
/// use ccusage_effects::{Effect, Handler};
/// fn invalid<R: Effect, S: Effect>(reader: &impl Handler<R>, send: S) {
///     reader.handle(send);
/// }
/// ```
///
/// ```compile_fail,E0382
/// use ccusage_effects::{Effect, Handler};
/// fn duplicate<E: Effect>(sender: &impl Handler<E>, claim: E) {
///     sender.handle(claim);
///     sender.handle(claim);
/// }
/// ```
pub trait Handler<E: Effect> {
    /// Consume the request and return its response synchronously.
    fn handle(&self, request: E) -> E::Output;
}

impl<E: Effect, F: Fn(E) -> E::Output> Handler<E> for F {
    fn handle(&self, request: E) -> E::Output {
        self(request)
    }
}

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// A driver lends one handler for one operation. A step cannot outlive that borrow.
///
/// ```compile_fail,E0423
/// use ccusage_effects::{Step, publication::{Publish, Staging}};
/// fn bypass<S: Staging>(s: &mut S) { let _ = S::publish(Step(s, Publish)); }
/// ```
///
/// ```compile_fail,E0616
/// use ccusage_effects::Step;
/// fn swap<'a, H, A>(mut step: Step<'a, H, A>, other: &'a mut H) { step.0 = other; }
/// ```
///
/// ```compile_fail,E0382
/// use ccusage_effects::{Step, pipe::{Pipe, Wait}};
/// fn twice<P: Pipe>(step: Step<'_, P, Wait>) {
///     let _ = P::wait(step);
///     let _ = P::wait(step);
/// }
/// ```
///
/// ```compile_fail
/// use ccusage_effects::Step;
/// fn escape<H: 'static, A>(s: Step<'_, H, A>) -> Step<'static, H, A> { s }
/// ```
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct Step<'a, H, Op>(&'a mut H, Op);

impl<'a, H, Op> Step<'a, H, Op> {
    #[cfg(verus_keep_ghost)]
    verus! {
        pub closed spec fn before(self) -> H { *self.0 }
        #[verifier::prophetic]
        pub closed spec fn after(self) -> H { *final(self.0) }
        pub closed spec fn action(self) -> Op { self.1 }
    }

    /// Consume this step to access its handler and arguments.
    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        ensures *result.0 == self.before(), *final(result.0) == self.after(),
            result.1 == self.action(),
    ))]
    pub fn into_parts(self) -> (&'a mut H, Op) {
        (self.0, self.1)
    }
}

/// Read one length-limited frame into a reusable buffer.
///
/// ```compile_fail,E0277
/// use ccusage_effects::{bounded::Source, publication};
/// fn save<S: Source>(s: S) { let _ = publication::commit(s, b"result"); }
/// ```
#[cfg(feature = "alloc")]
pub mod bounded {
    use super::Step;
    use super::alloc::vec::Vec;
    #[cfg(verus_keep_ghost)]
    use vstd::prelude::*;

    /// A bounded read into the driver's empty buffer.
    #[cfg_attr(verus_keep_ghost, verus_verify)]
    pub struct Prefix<'a> {
        /// Includes one byte to detect an oversized frame.
        pub cap: u64,
        /// Retain only the bytes consumed from this frame.
        pub bytes: &'a mut Vec<u8>,
    }

    /// Provides one frame, such as a line or the body of a response.
    #[cfg_attr(verus_keep_ghost, verus_verify)]
    pub trait Source: Sized {
        /// An error reading the frame.
        type Error;

        #[cfg(verus_keep_ghost)]
        verus! {
            uninterp spec fn consumed(&self) -> nat;
            uninterp spec fn frame(&self) -> Seq<u8>;
        }

        /// Fill up to the end of the frame or the cap, even after a short read.
        ///
        /// ```compile_fail,E0599
        /// use ccusage_effects::bounded::Source;
        /// fn bypass<S: Source>(s: &mut S) { let _ = s.read_prefix(u64::MAX, &mut vec![]); }
        /// ```
        #[cfg_attr(verus_keep_ghost, verus_spec(result =>
            requires old(step.action().bytes)@.len() == 0, step.action().cap > 0,
            ensures
                result.is_ok() ==> step.after().consumed()
                    == step.before().consumed() + final(step.action().bytes)@.len(),
                result.is_ok() ==> final(step.action().bytes)@
                    == if step.before().frame().len() > step.action().cap {
                        step.before().frame().take(step.action().cap as int)
                    } else {
                        step.before().frame()
                    },
        ))]
        fn read_prefix(step: Step<'_, Self, Prefix<'_>>) -> Result<(), Self::Error>;
    }

    /// Keep a complete frame including its delimiter. An empty frame fits at limit zero.
    /// Overflow consumes one extra byte and returns `Ok(false)`. A limit of
    /// `u64::MAX` returns `Ok(false)` without reading. Rejection and errors clear
    /// the buffer. A source can consume input before failing.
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
    pub fn read<S: Source>(
        source: &mut S,
        limit: u64,
        bytes: &mut Vec<u8>,
    ) -> Result<bool, S::Error> {
        bytes.clear();
        let Some(cap) = limit.checked_add(1) else {
            return Ok(false);
        };
        if let Err(error) = S::read_prefix(Step(source, Prefix { cap, bytes })) {
            bytes.clear();
            return Err(error);
        }
        if bytes.len() as u64 > limit {
            bytes.clear();
            return Ok(false);
        }
        Ok(true)
    }
}

/// Close the input of a child process and collect its result.
///
/// ```compile_fail,E0277
/// use ccusage_effects::{pipe, publication::Staging};
/// fn wait<S: Staging>(file: S) { let _ = pipe::deliver(file); }
/// ```
pub mod pipe {
    use super::Step;
    #[cfg(verus_keep_ghost)]
    use vstd::prelude::*;

    #[cfg(verus_keep_ghost)]
    #[verus_verify]
    pub enum Phase<E> {
        Started,
        Closed(Result<(), E>),
        Waited(Result<(), E>, Result<(), E>),
    }

    /// Write and close the child's input.
    #[cfg_attr(verus_keep_ghost, verus_verify)]
    pub struct Close;

    /// Collect the child's exit status.
    #[cfg_attr(verus_keep_ghost, verus_verify)]
    pub struct Wait;

    /// A started process with input that still needs to be closed.
    #[cfg_attr(verus_keep_ghost, verus_verify)]
    pub trait Pipe: Sized {
        /// An error writing to or waiting for the process.
        type Error;

        #[cfg(verus_keep_ghost)]
        verus! {
            uninterp spec fn phase(&self) -> Phase<Self::Error>;
        }

        #[cfg_attr(verus_keep_ghost, verus_spec(result =>
            requires step.before().phase() == Phase::Started,
            ensures step.after().phase() == Phase::Closed(result),
        ))]
        /// Close input before returning, including on a write error.
        fn write_and_close(step: Step<'_, Self, Close>) -> Result<(), Self::Error>;

        #[cfg_attr(verus_keep_ghost, verus_spec(result =>
            requires step.before().phase() is Closed,
            ensures step.before().phase() matches Phase::Closed(write)
                && step.after().phase() == Phase::Waited(write, result),
        ))]
        /// Wait for termination and report the process outcome.
        ///
        /// ```compile_fail,E0308
        /// use ccusage_effects::{Step, pipe::{Close, Pipe}};
        /// fn skip<P: Pipe>(s: Step<'_, P, Close>) { let _ = P::wait(s); }
        /// ```
        fn wait(step: Step<'_, Self, Wait>) -> Result<(), Self::Error>;
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(pipe).phase() == Phase::Started,
        ensures match final(pipe).phase() {
            Phase::Waited(write, wait) => result == if wait.is_ok() { write } else { wait },
            _ => false,
        },
    ))]
    fn deliver_once<P: Pipe>(pipe: &mut P) -> Result<(), P::Error> {
        let write = P::write_and_close(Step(pipe, Close));
        // NOTE(2026-12-25): A filter may reject the program before reading stdin. Prefer its diagnostic to the resulting broken pipe.
        match P::wait(Step(pipe, Wait)) {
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
    #[cfg_attr(verus_keep_ghost, verus_spec(requires pipe.phase() == Phase::Started,))]
    pub fn deliver<P: Pipe>(mut pipe: P) -> Result<(), P::Error> {
        deliver_once(&mut pipe)
    }
}

/// Publish staged bytes or attempt cleanup on failure.
///
/// ```compile_fail,E0061
/// use ccusage_effects::publication::Staging;
/// fn bypass<S: Staging>() { let _ = S::publish(); }
/// ```
pub mod publication {
    use super::Step;
    #[cfg(verus_keep_ghost)]
    use vstd::prelude::*;

    #[cfg(verus_keep_ghost)]
    #[verus_verify]
    pub enum Phase<E> {
        Open,
        Written(Seq<u8>),
        Published,
        Failed(E),
        CleanupAttempted(E),
    }

    /// The bytes to stage for publication.
    #[cfg_attr(verus_keep_ghost, verus_verify)]
    pub struct Write<'a>(pub &'a [u8]);

    /// Replace the destination.
    #[cfg_attr(verus_keep_ghost, verus_verify)]
    pub struct Publish;

    /// Remove incomplete work.
    #[cfg_attr(verus_keep_ghost, verus_verify)]
    pub struct Discard;

    /// A fresh, private staging area for one atomic replacement.
    #[cfg_attr(verus_keep_ghost, verus_verify)]
    pub trait Staging: Sized {
        /// An error writing or publishing the staged bytes.
        type Error;

        #[cfg(verus_keep_ghost)]
        verus! {
            uninterp spec fn phase(&self) -> Phase<Self::Error>;
            uninterp spec fn visible(&self) -> Option<Seq<u8>>;
        }

        #[cfg_attr(verus_keep_ghost, verus_spec(result =>
            requires step.before().phase() == Phase::Open,
            ensures
                step.after().visible() == step.before().visible(),
                result.is_ok() ==> step.after().phase() == Phase::Written(step.action().0@),
                result.is_err() ==> step.after().phase() == Phase::Failed(result.unwrap_err()),
        ))]
        /// Stage all bytes, keeping the previous destination visible on either outcome.
        fn write(step: Step<'_, Self, Write<'_>>) -> Result<(), Self::Error>;

        #[cfg_attr(verus_keep_ghost, verus_spec(result =>
            requires step.before().phase() is Written,
            ensures
                result.is_ok() ==> step.after().phase() == Phase::Published,
                result.is_ok() ==> (step.before().phase() matches Phase::Written(bytes)
                    && step.after().visible() == Some(bytes)),
                result.is_err() ==> step.after().visible() == step.before().visible(),
                result.is_err() ==> step.after().phase() == Phase::Failed(result.unwrap_err()),
        ))]
        /// Make the complete result visible atomically. Failure must leave the old destination intact.
        ///
        /// ```compile_fail,E0308
        /// use ccusage_effects::{Step, publication::{Staging, Write}};
        /// fn skip<S: Staging>(s: Step<'_, S, Write<'_>>) { let _ = S::publish(s); }
        /// ```
        fn publish(step: Step<'_, Self, Publish>) -> Result<(), Self::Error>;

        #[cfg_attr(verus_keep_ghost, verus_spec(
            requires step.before().phase() is Failed,
            ensures
                step.before().phase() matches Phase::Failed(e)
                    && step.after().phase() == Phase::CleanupAttempted(e),
                step.after().visible() == step.before().visible(),
        ))]
        /// Attempt cleanup without changing the destination or masking the original error.
        fn discard(step: Step<'_, Self, Discard>);
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(stage).phase() == Phase::Open,
        ensures
            result.is_ok() ==> final(stage).phase() == Phase::Published
                && final(stage).visible() == Some(bytes@),
            result.is_err() ==> final(stage).visible() == old(stage).visible(),
            result.is_err() ==> final(stage).phase() == Phase::CleanupAttempted(result.unwrap_err()),
    ))]
    fn publish_once<S: Staging>(stage: &mut S, bytes: &[u8]) -> Result<(), S::Error> {
        let result = match S::write(Step(stage, Write(bytes))) {
            Ok(()) => S::publish(Step(stage, Publish)),
            Err(error) => Err(error),
        };
        if result.is_err() {
            S::discard(Step(stage, Discard));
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
    #[cfg_attr(verus_keep_ghost, verus_spec(requires stage.phase() == Phase::Open,))]
    pub fn commit<S: Staging>(mut stage: S, bytes: &[u8]) -> Result<(), S::Error> {
        publish_once(&mut stage, bytes)
    }
}
