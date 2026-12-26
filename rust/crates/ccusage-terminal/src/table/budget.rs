#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
verus! {
    spec fn sum_seq(s: Seq<usize>) -> int
        decreases s.len(),
    {
        if s.len() == 0 {
            0
        } else {
            sum_seq(s.drop_last()) + s.last()
        }
    }

    spec fn headroom_at(width: usize, limit: usize) -> int {
        if width < limit {
            limit - width
        } else {
            0
        }
    }

    spec fn total_headroom(widths: Seq<usize>, limits: Seq<usize>) -> int
        decreases widths.len(),
    {
        if widths.len() == 0 || widths.len() != limits.len() {
            0
        } else {
            total_headroom(widths.drop_last(), limits.drop_last())
                + headroom_at(widths.last(), limits.last())
        }
    }

    proof fn lemma_sum_nonneg(s: Seq<usize>)
        ensures
            sum_seq(s) >= 0,
        decreases s.len(),
    {
        if s.len() > 0 {
            lemma_sum_nonneg(s.drop_last());
        }
    }

    proof fn lemma_sum_prefix_step(s: Seq<usize>, i: int)
        requires
            0 <= i < s.len(),
        ensures
            sum_seq(s.subrange(0, i + 1)) == sum_seq(s.subrange(0, i)) + s[i],
    {
        let prefix = s.subrange(0, i + 1);
        assert(prefix.drop_last() =~= s.subrange(0, i));
        assert(prefix.last() == s[i]);
    }

    proof fn lemma_headroom_nonneg(widths: Seq<usize>, limits: Seq<usize>)
        requires
            widths.len() == limits.len(),
        ensures
            total_headroom(widths, limits) >= 0,
        decreases widths.len(),
    {
        if widths.len() > 0 {
            lemma_headroom_nonneg(widths.drop_last(), limits.drop_last());
        }
    }

    proof fn lemma_no_headroom_zero(widths: Seq<usize>, limits: Seq<usize>)
        requires
            widths.len() == limits.len(),
            forall |i: int| 0 <= i < widths.len() ==> widths[i] >= limits[i],
        ensures
            total_headroom(widths, limits) == 0,
        decreases widths.len(),
    {
        if widths.len() > 0 {
            lemma_no_headroom_zero(widths.drop_last(), limits.drop_last());
            assert(widths[widths.len() - 1] >= limits[limits.len() - 1]);
        }
    }

    proof fn lemma_inc_at(widths: Seq<usize>, limits: Seq<usize>, idx: int)
        requires
            widths.len() == limits.len(),
            0 <= idx < widths.len(),
            widths[idx] < limits[idx],
        ensures
            sum_seq(widths.update(idx, (widths[idx] + 1) as usize)) == sum_seq(widths) + 1,
            total_headroom(widths.update(idx, (widths[idx] + 1) as usize), limits)
                == total_headroom(widths, limits) - 1,
        decreases widths.len(),
    {
        let next = widths.update(idx, (widths[idx] + 1) as usize);
        if idx == widths.len() - 1 {
            assert(next.drop_last() =~= widths.drop_last());
            assert(next.last() == widths.last() + 1);
        } else {
            assert(next.drop_last() =~= widths.drop_last().update(idx, (widths[idx] + 1) as usize));
            assert(next.last() == widths.last());
            lemma_inc_at(widths.drop_last(), limits.drop_last(), idx);
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(limit =>
    ensures
        is_first_primary && compact_dates ==> limit == first_column_min,
        !is_first_primary || !compact_dates ==> limit == natural_width,
))]
pub(crate) const fn expansion_limit(
    is_first_primary: bool,
    natural_width: usize,
    first_column_min: usize,
    compact_dates: bool,
) -> usize {
    if is_first_primary && compact_dates {
        first_column_min
    } else {
        natural_width
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(total =>
    ensures
        total == if sum_seq(widths@) + widths.len() + 1 <= usize::MAX {
            (sum_seq(widths@) + widths.len() + 1) as usize
        } else {
            usize::MAX
        },
))]
pub(crate) fn required_width(widths: &[usize]) -> usize {
    let mut sum: usize = 0;
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            i <= widths.len(),
            sum == if sum_seq(widths@.subrange(0, i as int)) <= usize::MAX {
                sum_seq(widths@.subrange(0, i as int)) as usize
            } else {
                usize::MAX
            },
        decreases widths.len() - i,
    ))]
    while i < widths.len() {
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_sum_nonneg(widths@.subrange(0, i as int));
            lemma_sum_prefix_step(widths@, i as int);
        }
        sum = sum.saturating_add(widths[i]);
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(widths@.subrange(0, widths.len() as int) =~= widths@);
        lemma_sum_nonneg(widths@);
    }
    sum.saturating_add(widths.len()).saturating_add(1)
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        old(widths).len() == natural_widths.len(),
    ensures
        final(widths).len() == old(widths).len(),
        forall |i: int| 0 <= i < final(widths).len() ==> old(widths)[i] <= final(widths)[i],
        forall |i: int| #![auto] 0 <= i < final(widths).len() && old(widths)[i] <= natural_widths[i]
            ==> final(widths)[i] <= natural_widths[i],
        forall |i: int| #![auto] 0 <= i < final(widths).len() && old(widths)[i] > natural_widths[i]
            ==> final(widths)[i] == old(widths)[i],
        sum_seq(final(widths)@) == sum_seq(old(widths)@)
            + if (spare as int) <= total_headroom(old(widths)@, natural_widths@) {
                spare as int
            } else {
                total_headroom(old(widths)@, natural_widths@)
            },
))]
pub(crate) fn distribute_spare_width(widths: &mut [usize], natural_widths: &[usize], spare: usize) {
    let len = widths.len();
    if len == 0 {
        return;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_headroom_nonneg(widths@, natural_widths@);
    }
    let mut remaining = spare;
    let mut done = false;
    let mut start: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            len == widths.len(),
            len == natural_widths.len(),
            len == old(widths).len(),
            len > 0,
            start < len,
            remaining <= spare,
            forall |i: int| 0 <= i < len ==> old(widths)[i] <= widths[i],
            forall |i: int| #![auto] 0 <= i < len && old(widths)[i] <= natural_widths[i]
                ==> widths[i] <= natural_widths[i],
            forall |i: int| #![auto] 0 <= i < len && old(widths)[i] > natural_widths[i]
                ==> widths[i] == old(widths)[i],
            sum_seq(widths@) - sum_seq(old(widths)@) == (spare - remaining) as int,
            total_headroom(widths@, natural_widths@)
                == total_headroom(old(widths)@, natural_widths@) - (spare - remaining) as int,
            total_headroom(widths@, natural_widths@) >= 0,
            done ==> total_headroom(widths@, natural_widths@) == 0,
        decreases remaining, if done { 0int } else { 1int },
    ))]
    while remaining > 0 && !done {
        let mut found: Option<usize> = None;
        let mut offset: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                len == widths.len(),
                len == natural_widths.len(),
                len > 0,
                start < len,
                offset <= len,
                match found {
                    Some(idx) => idx < len && widths[idx as int] < natural_widths[idx as int],
                    None => forall |i: int| #![auto] 0 <= i < len
                        && ((start <= i && i < start + offset) || (i + len < start + offset))
                        ==> widths[i] >= natural_widths[i],
                },
            decreases len - offset, if found.is_none() { 1int } else { 0int },
        ))]
        while offset < len && found.is_none() {
            let index = if offset < len - start {
                start + offset
            } else {
                offset - (len - start)
            };
            if widths[index] < natural_widths[index] {
                found = Some(index);
            } else {
                offset += 1;
            }
        }
        if let Some(index) = found {
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_inc_at(widths@, natural_widths@, index as int);
            }
            let next = widths[index] + 1;
            widths[index] = next;
            #[cfg(verus_keep_ghost)]
            proof! {
                lemma_headroom_nonneg(widths@, natural_widths@);
            }
            remaining -= 1;
            start = if index + 1 < len { index + 1 } else { 0 };
        } else {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert forall |i: int| #![auto] 0 <= i < len implies widths[i] >= natural_widths[i] by {
                    if i >= start as int {
                        assert(start <= i && i < start + offset);
                    } else {
                        assert(i + len < start + offset);
                    }
                };
                lemma_no_headroom_zero(widths@, natural_widths@);
            }
            done = true;
        }
    }
}
