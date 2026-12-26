#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Default)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Cursor {
    pub(crate) start: usize,
    pub(crate) scanned: usize,
    pub(crate) end: usize,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Step {
    Line(usize, usize),
    Fill,
    Done,
}

impl Cursor {
    #[cfg_attr(verus_keep_ghost, verus_spec(step =>
        requires
            old(self).start <= old(self).scanned <= old(self).end,
            newline.is_some() ==> old(self).scanned + newline.unwrap() < old(self).end,
        ensures
            final(self).start <= final(self).scanned <= final(self).end,
            final(self).end == old(self).end,
            step == Step::Done <==> eof && old(self).start == old(self).end,
            step == Step::Fill <==> !eof && newline.is_none(),
            match step {
                Step::Line(lo, hi) => {
                    &&& lo == old(self).start
                    &&& lo < hi <= old(self).end
                    &&& final(self).start == hi && final(self).scanned == hi
                    &&& hi == if newline.is_some() { old(self).scanned + newline.unwrap() + 1 }
                               else { old(self).end as int }
                },
                _ => final(self).start == old(self).start && final(self).scanned == old(self).end,
            },
    ))]
    pub(crate) fn scan(&mut self, newline: Option<usize>, eof: bool) -> Step {
        let end = match newline {
            Some(offset) => self.scanned + offset + 1,
            None => self.end,
        };
        self.scanned = end;
        if newline.is_none() && !eof {
            return Step::Fill;
        }
        if self.start == end {
            return Step::Done;
        }
        let start = self.start;
        self.start = end;
        Step::Line(start, end)
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(
        requires old(self).start <= old(self).scanned <= old(self).end,
        ensures
            final(self).start == 0,
            final(self).scanned <= final(self).end,
            final(self).end + old(self).start == old(self).end,
            final(self).scanned + old(self).start == old(self).scanned,
    ))]
    pub(crate) fn compact(&mut self) {
        self.scanned -= self.start;
        self.end -= self.start;
        self.start = 0;
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(valid =>
        requires old(self).start <= old(self).scanned <= old(self).end <= capacity,
        ensures
            valid == (old(self).end + read <= capacity),
            final(self).start == old(self).start,
            final(self).scanned == old(self).scanned,
            final(self).scanned <= final(self).end <= capacity,
            final(self).end == if valid { old(self).end + read } else { old(self).end as int },
    ))]
    pub(crate) fn append(&mut self, read: usize, capacity: usize) -> bool {
        if read > capacity - self.end {
            return false;
        }
        self.end += read;
        true
    }
}
