#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
#[verus_verify]
pub(crate) enum Mode {
    ReadOnly,
    Timed,
    QueryOnly,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) trait Reader: Sized {
    type Error;
    type Path: ?Sized;

    #[cfg(verus_keep_ghost)]
    verus! {
        uninterp spec fn mode(&self) -> Mode;
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        ensures match result { Ok(db) => db.mode() == Mode::ReadOnly, Err(_) => true },
    ))]
    fn open_existing(path: &Self::Path, immutable: bool) -> Result<Self, Self::Error>;

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(self).mode() == Mode::ReadOnly, millis == 5_000,
        ensures result.is_ok() ==> final(self).mode() == Mode::Timed,
    ))]
    fn wait_for_locks(&mut self, millis: usize) -> Result<(), Self::Error>;

    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        requires old(self).mode() == Mode::Timed,
        ensures result.is_ok() ==> final(self).mode() == Mode::QueryOnly,
    ))]
    fn restrict_to_queries(&mut self) -> Result<(), Self::Error>;
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    ensures match result { Ok(db) => db.mode() == Mode::QueryOnly, Err(_) => true },
))]
pub(crate) fn open<C: Reader>(path: &C::Path, immutable: bool) -> Result<C, C::Error> {
    let mut connection = C::open_existing(path, immutable)?;
    connection.wait_for_locks(5_000)?;
    connection.restrict_to_queries()?;
    Ok(connection)
}

#[cfg_attr(verus_keep_ghost, verus_spec(tokens =>
    ensures
        tokens == match value {
            Some(raw) if raw > 0 => raw as int,
            _ => 0int,
        },
))]
pub(crate) const fn count(value: Option<i64>) -> u64 {
    match value {
        Some(raw) if raw > 0 => raw as u64,
        _ => 0,
    }
}
