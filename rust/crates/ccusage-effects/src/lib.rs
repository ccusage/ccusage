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
