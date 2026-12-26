#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum ParentMatch {
    #[default]
    Missing,
    Unique(usize),
    Ambiguous,
}

impl ParentMatch {
    #[cfg_attr(verus_keep_ghost, verus_spec(result =>
        ensures
            result != Self::Missing,
            forall|i: usize| (result == Self::Unique(i)) ==
                (i == index && (self == Self::Missing || self == Self::Unique(i))),
    ))]
    pub(crate) fn include(self, index: usize) -> Self {
        match self {
            Self::Missing => Self::Unique(index),
            Self::Unique(previous) if previous == index => self,
            Self::Unique(_) | Self::Ambiguous => Self::Ambiguous,
        }
    }
}
