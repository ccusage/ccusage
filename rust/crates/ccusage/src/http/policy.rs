#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
verus! {
    spec fn opaque(tag: &[u8], start: int) -> bool {
        &&& 0 <= start
        &&& tag.len() >= start + 2
        &&& tag[start] == b'"'
        &&& tag[tag.len() - 1] == b'"'
        &&& forall |k: int| start < k < tag.len() - 1 ==>
            tag[k] == 0x21 || 0x23 <= tag[k] <= 0x7e
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok <==> tag.len() <= limit && (opaque(tag, 0)
        || (tag.len() >= 4 && tag[0] == b'W' && tag[1] == b'/' && opaque(tag, 2))),
))]
pub(crate) const fn valid_tag(tag: &[u8], limit: u64) -> bool {
    if tag.len() as u64 > limit || tag.len() < 2 {
        return false;
    }
    let start = if tag[0] == b'W' && tag[1] == b'/' {
        2
    } else {
        0
    };
    if tag.len() < start + 2 || tag[start] != b'"' || tag[tag.len() - 1] != b'"' {
        return false;
    }
    let mut i = start + 1;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            start < i < tag.len(),
            tag.len() <= limit,
            start == 0 || (start == 2 && tag[0] == b'W' && tag[1] == b'/'),
            tag[start as int] == b'"',
            tag[tag.len() - 1] == b'"',
            forall |k: int| start < k < i ==> tag[k] == 0x21 || 0x23 <= tag[k] <= 0x7e,
        decreases tag.len() - i,
    ))]
    while i < tag.len() - 1 {
        let b = tag[i];
        if b < 0x21 || b == b'"' || b > 0x7e {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Response<C> {
    Cached(C),
    Download,
    NoValidator,
    Conflict,
    TooLarge,
    Reject(u16),
}

#[cfg_attr(verus_keep_ghost, verus_spec(plan =>
    ensures
        match plan {
            Response::Cached(value) => status == 304 && matches_validator && cached == Some(value),
            Response::Conflict => status == 304 && !matches_validator && cached.is_some(),
            Response::NoValidator => status == 304 && cached.is_none(),
            Response::Download => status == 200 && (declared.is_none() || declared.unwrap() <= limit),
            Response::TooLarge => status == 200 && declared.is_some() && declared.unwrap() > limit,
            Response::Reject(code) => status != 200 && status != 304 && code == status,
        },
))]
pub(crate) fn response<C>(
    status: u16,
    cached: Option<C>,
    matches_validator: bool,
    declared: Option<u64>,
    limit: u64,
) -> Response<C> {
    match status {
        304 => match cached {
            Some(entry) if matches_validator => Response::Cached(entry),
            Some(_) => Response::Conflict,
            None => Response::NoValidator,
        },
        200 => match declared {
            Some(bytes) if bytes > limit => Response::TooLarge,
            _ => Response::Download,
        },
        _ => Response::Reject(status),
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Origin<T> {
    Revalidated,
    Downloaded(Option<T>),
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Change<T> {
    Keep,
    Publish(T),
    Invalidate,
}

#[cfg_attr(verus_keep_ghost, verus_spec(change =>
    ensures
        match change {
            Change::Publish(tag) => accepted && origin == Origin::Downloaded(Some(tag)),
            Change::Invalidate => !accepted && origin == Origin::Revalidated,
            Change::Keep => match origin {
                Origin::Revalidated => accepted,
                Origin::Downloaded(tag) => !accepted || tag.is_none(),
            },
        },
))]
pub(crate) fn cache_change<T>(origin: Origin<T>, accepted: bool) -> Change<T> {
    match origin {
        Origin::Revalidated if !accepted => Change::Invalidate,
        Origin::Downloaded(Some(tag)) if accepted => Change::Publish(tag),
        Origin::Revalidated | Origin::Downloaded(_) => Change::Keep,
    }
}
