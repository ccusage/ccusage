#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Default)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Field<T> {
    #[default]
    Missing,
    Unique(T),
    Repeated,
}

impl<T> Field<T> {
    #[cfg_attr(verus_keep_ghost, verus_spec(
        ensures
            *final(self) == if *old(self) == Self::Missing {
                Self::Unique(value)
            } else {
                Self::Repeated
            },
    ))]
    pub(crate) fn record(&mut self, value: T) {
        *self = match self {
            Self::Missing => Self::Unique(value),
            Self::Unique(_) | Self::Repeated => Self::Repeated,
        };
    }

    pub(crate) fn repeated(&self) -> bool {
        matches!(self, Self::Repeated)
    }
}
