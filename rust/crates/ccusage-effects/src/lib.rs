//! Typed, synchronous requests and I/O protocols.
//!
//! Define a request next to the policy that permits it. Pass a handler for
//! that request to the code that needs it. A handler can be a closure,
//! a concrete type or a trait object.
//!
//! ```
//! use ccusage_effects::{Effect, Handler};
//!
//! struct Lookup<'a>(&'a str);
//!
//! impl Effect for Lookup<'_> {
//!     type Output = Option<u64>;
//! }
//!
//! fn price(prices: &dyn for<'a> Handler<Lookup<'a>>, name: &str) -> Option<u64> {
//!     prices.handle(Lookup(name))
//! }
//!
//! let fixture = |Lookup(name): Lookup<'_>| (name == "example").then_some(12);
//! assert_eq!(price(&fixture, "example"), Some(12));
//! assert_eq!(price(&fixture, "unknown"), None);
//! ```
//!
//! Restrict the request's constructor to control who can issue it.
//! Passing it by value prevents a caller from reusing a non-cloneable
//! request. The handler can still fail or ignore it. The type system
//! cannot enforce how often a handler performs I/O.
//!
//! The default `alloc` feature enables bounded input.
//! Disable it to use the other protocols without an allocator.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(any(feature = "alloc", test))]
extern crate alloc;

/// Read one length-limited frame into a reusable buffer.
///
/// ```compile_fail,E0277
/// use ccusage_effects::{bounded::Source, publication};
/// fn save<S: Source>(source: S) {
///     let _ = publication::commit(source, b"result");
/// }
/// ```
#[cfg(feature = "alloc")]
pub mod bounded;

/// Close the input of a child process and collect its result.
///
/// ```compile_fail,E0277
/// use ccusage_effects::{pipe, publication::Staging};
/// fn wait<S: Staging>(file: S) {
///     let _ = pipe::deliver(file);
/// }
/// ```
pub mod pipe;

/// Publish staged bytes or attempt cleanup on failure.
///
/// ```compile_fail,E0061
/// use ccusage_effects::publication::Staging;
/// fn bypass<S: Staging>(stage: &mut S) {
///     let _ = stage.publish();
/// }
/// ```
pub mod publication;

/// A request paired with the result its handler must return.
pub trait Effect {
    /// The response, including any recoverable error.
    type Output;
}

/// Handles one kind of request. A function or closure implementing
/// `Fn(E) -> E::Output` can be used directly.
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
    /// Consume the request and return its response synchronously.
    fn handle(&self, request: E) -> E::Output;
}

impl<E: Effect, F: Fn(E) -> E::Output> Handler<E> for F {
    fn handle(&self, request: E) -> E::Output {
        self(request)
    }
}
