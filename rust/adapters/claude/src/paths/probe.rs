#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct ProbeWindow {
    pub(crate) offset: u64,
    pub(crate) len: usize,
    pub(crate) prefix: usize,
}

#[cfg_attr(verus_keep_ghost, verus_spec(probe =>
    requires window > 0, overlap > 0, window + overlap <= usize::MAX,
    ensures
        probe.offset + probe.len == end,
        probe.len <= window + overlap,
        probe.prefix <= probe.len,
        end > 0 ==> probe.prefix < probe.len,
        probe.offset > 0 ==> probe.prefix > 0,
        probe.offset + probe.prefix == if window < end { end - window } else { 0 },
))]
pub(crate) fn probe_window(end: u64, window: u64, overlap: u64) -> ProbeWindow {
    let start = end.saturating_sub(window);
    let offset = start.saturating_sub(overlap);
    ProbeWindow {
        offset,
        len: (end - offset) as usize,
        prefix: (start - offset) as usize,
    }
}

impl ProbeWindow {
    #[cfg_attr(verus_keep_ghost, verus_spec(extra =>
        requires
            0 < old(self).prefix < old(self).len <= budget <= usize::MAX,
            budget <= u64::MAX / 2,
            old(self).offset > 0,
        ensures
            extra.is_none() == (old(self).len == budget),
            final(self).offset + final(self).len == old(self).offset + old(self).len,
            final(self).offset + final(self).prefix == old(self).offset + old(self).prefix,
            0 < final(self).prefix < final(self).len <= budget,
            extra.is_some() ==> extra.unwrap() > 0
                && final(self).offset + extra.unwrap() == old(self).offset
                && final(self).len == old(self).len + extra.unwrap(),
    ))]
    pub(crate) fn extend(&mut self, budget: u64) -> Option<usize> {
        let available = budget - self.len as u64;
        let extra = self.offset.min(self.prefix as u64 * 2).min(available);
        if extra == 0 {
            return None;
        }
        self.offset -= extra;
        self.len += extra as usize;
        self.prefix += extra as usize;
        Some(extra as usize)
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(end =>
        requires
            self.offset + self.len <= u64::MAX,
            from <= self.prefix <= self.len,
            self.len > 0 ==> self.prefix < self.len,
        ensures
            end + (self.len - from) == self.offset + self.len,
            self.len > 0 ==> end < self.offset + self.len,
    ))]
    pub(crate) fn preceding_end(&self, from: usize) -> u64 {
        self.offset + from as u64
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    ensures
        result >= first,
        result >= second,
        result == first || result == second,
))]
pub(crate) const fn combined_bound(first: i64, second: i64) -> i64 {
    if first >= second { first } else { second }
}
