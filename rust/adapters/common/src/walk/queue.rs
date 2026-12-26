#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

use std::collections::VecDeque;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Work<T, P> {
    Ordinary(T),
    Link(P),
}

#[cfg_attr(verus_keep_ghost, verus_spec(step =>
    ensures
        step.is_none() == (old(stack)@.len() == 0 && old(links)@.len() == 0),
        old(stack)@.len() > 0 ==> step == Some(Work::Ordinary(old(stack)@.last())),
        old(stack)@.len() == 0 && old(links)@.len() > 0 ==> step == Some(Work::Link(old(links)@[0])),
        final(stack)@ == if old(stack)@.len() > 0 { old(stack)@.drop_last() } else { old(stack)@ },
        final(links)@ == if old(stack)@.len() == 0 && old(links)@.len() > 0
            { old(links)@.drop_first() } else { old(links)@ },
))]
pub(crate) fn take_next<T, P>(stack: &mut Vec<T>, links: &mut VecDeque<P>) -> Option<Work<T, P>> {
    if let Some(entry) = stack.pop() {
        return Some(Work::Ordinary(entry));
    }
    Some(Work::Link(links.pop_front()?))
}
