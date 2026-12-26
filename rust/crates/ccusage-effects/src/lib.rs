//! Effect handlers for bounded reads, file publication and child processes.
//!
//! Each protocol takes only the operations it needs. The caller chooses the implementation.
//! A read-only handler cannot be used to publish a file.
//!
//! ```compile_fail,E0277
//! use ccusage_effects::{bounded::Source, publication};
//!
//! fn save<S: Source>(source: &mut S) {
//!     let _ = publication::commit(source, b"result");
//! }
//! ```
//!
//! Likewise, writing a file does not grant permission to wait on a child process.
//!
//! ```compile_fail,E0277
//! use ccusage_effects::{pipe, publication::Staging};
//!
//! fn wait<S: Staging>(file: &mut S) {
//!     let _ = pipe::deliver(file);
//! }
//! ```

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod bounded;
pub mod pipe;
pub mod publication;

/// A request and the result its handler must return. Keep the request's
/// constructor with the code that checks the policy for issuing it.
pub trait Effect {
    type Output;
}

/// Permission to perform one kind of request. Consuming the request makes
/// a non-cloneable grant single-use.
///
/// ```compile_fail,E0308
/// use ccusage_effects::{Effect, Handler};
/// struct Read;
/// struct Send;
/// impl Effect for Read { type Output = (); }
/// impl Effect for Send { type Output = (); }
/// fn invalid(reader: &impl Handler<Read>, send: Send) {
///     reader.handle(send);
/// }
/// ```
///
/// ```compile_fail,E0382
/// use ccusage_effects::{Effect, Handler};
/// struct Claim;
/// impl Effect for Claim { type Output = (); }
/// fn duplicate(sender: &impl Handler<Claim>, claim: Claim) {
///     sender.handle(claim);
///     sender.handle(claim);
/// }
/// ```
pub trait Handler<E: Effect> {
    fn handle(&self, request: E) -> E::Output;
}

impl<E: Effect, F: Fn(E) -> E::Output> Handler<E> for F {
    fn handle(&self, request: E) -> E::Output {
        self(request)
    }
}
