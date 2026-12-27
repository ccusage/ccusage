#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Selection<T> {
    seen: usize,
    rows: Vec<(usize, T)>,
}

#[cfg(verus_keep_ghost)]
verus! {
    impl<T> Selection<T> {
        spec fn ordered(&self) -> bool {
            &&& self.rows@.len() <= self.seen
            &&& forall|i: int| 0 <= i < self.rows@.len() ==> (#[trigger] self.rows@[i]).0 < self.seen
            &&& forall|i: int, j: int| 0 <= i < j < self.rows@.len() ==>
                (#[trigger] self.rows@[i]).0 < (#[trigger] self.rows@[j]).0
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(out =>
    ensures out.ordered(), out.seen == 0, out.rows@.len() == 0,
))]
pub(crate) fn empty<T>() -> Selection<T> {
    Selection {
        seen: 0,
        rows: Vec::new(),
    }
}

impl<T> Selection<T> {
    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires old(self).ordered(), old(self).seen < usize::MAX,
        ensures
            final(self).ordered(),
            final(self).seen == old(self).seen + 1,
            final(self).rows@ == if keep {
                old(self).rows@.push((old(self).seen, value))
            } else {
                old(self).rows@
            },
    ))]
    pub(crate) fn record(&mut self, value: T, keep: bool) {
        if keep {
            self.rows.push((self.seen, value));
        }
        self.seen += 1;
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(rows =>
        ensures rows@ == self.rows@,
    ))]
    pub(crate) fn into_rows(self) -> Vec<(usize, T)> {
        self.rows
    }
}
