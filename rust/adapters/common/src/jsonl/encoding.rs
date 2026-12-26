#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Only a migrating JSONL source can use a sibling after discovery.
#[derive(Clone, Copy)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub enum ReadSource {
    Plain,
    Zstd,
    MigratingJsonl,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub enum Encoding {
    Plain,
    Zstd,
}

#[cfg_attr(verus_keep_ghost, verus_spec(codec =>
    ensures
        codec == Encoding::Zstd <==> (source == ReadSource::Zstd
            || (source == ReadSource::MigratingJsonl && name == Some(Encoding::Zstd))),
))]
pub(crate) const fn primary_encoding(source: ReadSource, name: Option<Encoding>) -> Encoding {
    match (source, name) {
        (ReadSource::Zstd, _) | (ReadSource::MigratingJsonl, Some(Encoding::Zstd)) => {
            Encoding::Zstd
        }
        _ => Encoding::Plain,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(other =>
    ensures
        other.is_some() == (source == ReadSource::MigratingJsonl && missing && name.is_some()),
        other.is_some() ==> other != name,
))]
pub(crate) const fn alternate_encoding(
    source: ReadSource,
    name: Option<Encoding>,
    missing: bool,
) -> Option<Encoding> {
    match (source, name, missing) {
        (ReadSource::MigratingJsonl, Some(Encoding::Zstd), true) => Some(Encoding::Plain),
        (ReadSource::MigratingJsonl, Some(Encoding::Plain), true) => Some(Encoding::Zstd),
        _ => None,
    }
}
