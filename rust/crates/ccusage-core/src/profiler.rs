// NOTE(2026-12-04): The span and counter design comes from the vize profiler, MIT licensed; see profiler/LICENSE-vize. Keep that notice with this code.
#[cfg(feature = "profiling")]
mod enabled;

use std::{
    fs::{self, File, Metadata},
    io,
    path::Path,
};

#[cfg(feature = "profiling")]
pub use enabled::{AllocationSource, AllocationTotals, finish, start};

// NOTE(2026-12-07): Span, span, and count are defined once here with feature-gated bodies instead of once per feature module. Hawk checks the all-features build plus a featureless build for build scripts only, so a separate featureless copy would show no callers there and be reported as dead.
#[must_use = "a span measures only while its guard is alive"]
pub struct Span {
    #[cfg(feature = "profiling")]
    _guard: enabled::Guard,
}

#[inline]
pub fn span(name: &'static str) -> Span {
    #[cfg(feature = "profiling")]
    let span = Span {
        _guard: enabled::span(name),
    };
    #[cfg(not(feature = "profiling"))]
    let span = {
        let _ = name;
        Span {}
    };
    span
}

#[inline]
pub fn count(name: &'static str, value: u64) {
    #[cfg(feature = "profiling")]
    enabled::count(name, value);
    #[cfg(not(feature = "profiling"))]
    let _ = (name, value);
}

#[inline]
pub fn is_recording() -> bool {
    #[cfg(feature = "profiling")]
    let recording = enabled::is_recording();
    #[cfg(not(feature = "profiling"))]
    let recording = false;
    recording
}

#[inline]
pub fn open_file(path: &Path) -> io::Result<File> {
    count("io.open", 1);
    File::open(path)
}

#[inline]
pub fn metadata(path: &Path) -> io::Result<Metadata> {
    count("io.metadata.path", 1);
    fs::metadata(path)
}

#[inline]
pub fn file_metadata(file: &File) -> io::Result<Metadata> {
    count("io.metadata.handle", 1);
    file.metadata()
}

pub(crate) struct FlushOnExit;

impl Drop for FlushOnExit {
    #[inline]
    fn drop(&mut self) {
        #[cfg(feature = "profiling")]
        enabled::flush_thread();
    }
}

/// Counts the bytes each successful `read` returns under `counter`.
pub struct CountedRead<R> {
    counter: &'static str,
    inner: R,
}

impl<R> CountedRead<R> {
    #[inline]
    pub const fn new(counter: &'static str, inner: R) -> Self {
        Self { counter, inner }
    }
}

impl<R: std::io::Read> std::io::Read for CountedRead<R> {
    #[inline]
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        count(self.counter, read as u64);
        Ok(read)
    }
}

#[cfg(feature = "profiling")]
#[macro_export]
macro_rules! profile {
    ($name:expr, $body:expr) => {{
        let _profile_span = $crate::profiler::span($name);
        $body
    }};
}

#[cfg(not(feature = "profiling"))]
#[macro_export]
macro_rules! profile {
    ($name:expr, $body:expr) => {
        $body
    };
}
