#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Clone, Debug, Default)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct SessionHint {
    pub(crate) priority: u8,
    pub(crate) id: Option<String>,
}

impl SessionHint {
    #[cfg_attr(verus_keep_ghost, verus_spec(
        ensures
            final(self).priority ==
                vstd::math::max(other.priority as int, old(self).priority as int),
            other.priority > old(self).priority ==> final(self).id == other.id,
            other.priority < old(self).priority ==> final(self).id == old(self).id,
            other.priority == old(self).priority ==> final(self).id.deep_view() ==
                (if other.id.deep_view() == old(self).id.deep_view() {
                    other.id.deep_view()
                } else {
                    None
                }),
    ))]
    pub(crate) fn merge(&mut self, other: Self) {
        if other.priority > self.priority {
            *self = other;
        } else if other.priority == self.priority && other.id != self.id {
            self.id = None;
        }
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(id =>
        ensures
            match trace {
                Some(t) if t.priority > self.priority && t.id.is_some() =>
                    id.deep_view() == t.id.deep_view(),
                _ => id == self.id,
            },
    ))]
    pub(crate) fn resolve(self, trace: Option<&Self>) -> Option<String> {
        match trace {
            Some(hint) if hint.priority > self.priority && hint.id.is_some() => hint.id.clone(),
            _ => self.id,
        }
    }
}
