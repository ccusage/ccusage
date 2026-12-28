#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Version {
    pub(crate) file: (u64, u64),
    pub(crate) len: u64,
    pub(crate) modified: (i64, i64),
    pub(crate) changed: (i64, i64),
}

// NOTE(2026-12-28, #2954): Two writes within one filesystem clock tick can share a timestamp. Only trust a timestamp older than any tick.
#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok == eligible_spec(wal_mode, seconds),
))]
pub(crate) const fn eligible(wal_mode: bool, seconds: u64) -> bool {
    wal_mode && seconds >= 5
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok == empty_spec(len),
))]
pub(crate) const fn empty(len: Option<u64>) -> bool {
    matches!(len, None | Some(0))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok == (*a == *b),
))]
pub(crate) fn same(a: &Version, b: &Version) -> bool {
    a.file.0 == b.file.0
        && a.file.1 == b.file.1
        && a.len == b.len
        && a.modified.0 == b.modified.0
        && a.modified.1 == b.modified.1
        && a.changed.0 == b.changed.0
        && a.changed.1 == b.changed.1
}

#[cfg(verus_keep_ghost)]
verus! {
    spec fn eligible_spec(mode: bool, age: u64) -> bool { mode && age >= 5 }
    spec fn empty_spec(len: Option<u64>) -> bool { len == None || len == Some(0) }

    type Image = Seq<int>;

    struct State {
        main: Image,
        wal: Option<u64>,
        version: Version,
        commits: Seq<Image>,
    }

    spec fn committed(s: State) -> bool {
        s.commits.contains(s.main)
    }

    #[verifier::opaque]
    spec fn step(a: State, b: State) -> bool {
        // NOTE(2026-12-28): A checkpoint copies pages one by one, can grow or shrink the file, and can stop halfway. Allow any contents while the WAL holds frames, so the proof depends on none of these details.
        ||| a == b
        ||| (b.main == a.main && !empty_spec(b.wal)
            && (b.commits == a.commits
                || exists|image: Image| b.commits == a.commits.push(image)))
        ||| (!empty_spec(a.wal) && !empty_spec(b.wal) && b.commits == a.commits)
        ||| (b.main == a.main && b.commits == a.commits && committed(a) && empty_spec(b.wal))
        ||| (b.commits == a.commits.push(b.main) && empty_spec(b.wal))
    }

    proof fn preserve(a: State, b: State)
        requires step(a, b), empty_spec(a.wal) ==> committed(a),
        ensures empty_spec(b.wal) ==> committed(b),
    {
        reveal(step);
        if b.commits == a.commits.push(b.main) {
            assert(b.commits[a.commits.len() as int] == b.main);
        }
    }

    spec fn writer(h: Seq<State>, mode: bool, age: u64) -> bool {
        &&& h.len() > 0
        &&& mode ==> (empty_spec(h[0].wal) ==> committed(h[0]))
        &&& forall|i: int| 0 <= i < h.len() - 1 ==> {
            let a = #[trigger] h[i];
            let b = h[i + 1];
            &&& mode ==> step(a, b)
            &&& age >= 5 && (a.main != b.main || a.version != h[0].version)
                ==> b.version != h[0].version
        }
    }

    proof fn prefix(h: Seq<State>, mode: bool, age: u64, i: int)
        requires writer(h, mode, age), eligible_spec(mode, age), 0 <= i < h.len(),
        ensures
            empty_spec(h[i].wal) ==> committed(h[i]),
            h[i].version == h[0].version ==>
                forall|j: int| 0 <= j <= i ==> #[trigger] h[j].main == h[0].main,
        decreases i,
    {
        if i > 0 {
            prefix(h, mode, age, i - 1);
            preserve(h[i - 1], h[i]);
            if h[i].version == h[0].version {
                assert(h[i - 1].version == h[0].version);
                assert(h[i - 1].main == h[0].main);
            }
        }
    }

    proof fn one_snapshot(h: Seq<State>, mode: bool, age: u64, wal_at: int)
        requires
            writer(h, mode, age), eligible_spec(mode, age),
            0 <= wal_at < h.len(), empty_spec(h[wal_at].wal),
            h.last().version == h[0].version,
        ensures
            exists|image: Image| h[wal_at].commits.contains(image)
                && forall|i: int| 0 <= i < h.len() ==> #[trigger] h[i].main == image,
    {
        prefix(h, mode, age, h.len() - 1);
        prefix(h, mode, age, wal_at);
        assert(h[wal_at].main == h[0].main);
        assert(h[wal_at].commits.contains(h[0].main));
    }
}
