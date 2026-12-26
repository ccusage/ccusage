#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Export {
    pub(crate) index: usize,
    pub(crate) millis: i64,
    pub(crate) fallback: u64,
}

impl Export {
    #[cfg_attr(verus_keep_ghost, verus_spec(discarded =>
        ensures
            final(self).millis <= old(self).millis && final(self).millis <= other.millis,
            final(self).millis == old(self).millis || final(self).millis == other.millis,
            final(self).fallback <= old(self).fallback && final(self).fallback <= other.fallback,
            final(self).fallback == old(self).fallback || final(self).fallback == other.fallback,
            if old(self).millis < other.millis ||
                (old(self).millis == other.millis && !prefer_other) {
                final(self).index == old(self).index && discarded == other.index
            } else {
                final(self).index == other.index && discarded == old(self).index
            },
    ))]
    pub(crate) const fn merge(&mut self, other: Self, prefer_other: bool) -> usize {
        if other.fallback < self.fallback {
            self.fallback = other.fallback;
        }
        if other.millis < self.millis || (other.millis == self.millis && prefer_other) {
            let discarded = self.index;
            self.millis = other.millis;
            self.index = other.index;
            discarded
        } else {
            other.index
        }
    }
}
