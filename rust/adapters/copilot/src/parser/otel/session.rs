#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Clone, Debug, Default)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct SessionHint {
    pub(crate) priority: u8,
    pub(crate) id: Option<String>,
}

#[cfg(verus_keep_ghost)]
verus! {
    spec fn combine(left: SessionHint, right: SessionHint) -> SessionHint {
        if left.priority > right.priority {
            left
        } else if right.priority > left.priority {
            right
        } else if left.id.deep_view() == right.id.deep_view() {
            left
        } else {
            SessionHint { priority: left.priority, id: None }
        }
    }

    spec fn agrees(a: SessionHint, b: SessionHint) -> bool {
        a.priority == b.priority && a.id.deep_view() == b.id.deep_view()
    }

    proof fn merge_laws(a: SessionHint, b: SessionHint, c: SessionHint)
        ensures
            agrees(combine(a, a), a),
            agrees(combine(a, b), combine(b, a)),
            agrees(combine(combine(a, b), c), combine(a, combine(b, c))),
    {}
}

impl SessionHint {
    #[cfg_attr(verus_keep_ghost, verus_spec(
        ensures
            agrees(*final(self), combine(*old(self), other)),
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
