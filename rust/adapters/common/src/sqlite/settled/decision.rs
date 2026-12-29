#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct Version {
    pub(crate) file: (u64, u64),
    pub(crate) len: u64,
    pub(crate) modified: (i64, i64),
    pub(crate) changed: (i64, i64),
}

// NOTE(2026-12-28, #2954): Two writes can share a filesystem clock tick. With no evidence of a later tick, keep the five-second margin.
#[cfg_attr(verus_keep_ghost, verus_spec(old => ensures old == (seconds >= 5),))]
pub(crate) const fn old_enough(seconds: u64) -> bool {
    seconds >= 5
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok == eligible_spec(wal_mode, seconds, *initial, directory),
))]
pub(crate) const fn eligible(
    wal_mode: bool,
    seconds: u64,
    initial: &Version,
    directory: Option<&Version>,
) -> bool {
    if !wal_mode {
        return false;
    }
    if old_enough(seconds) {
        return true;
    }
    let Some(parent) = directory else {
        return false;
    };
    let (s, ns) = initial.changed;
    let (other_s, other_ns) = parent.changed;
    initial.file.0 == parent.file.0 && (s < other_s || (s == other_s && ns < other_ns))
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
    spec fn before(a: (i64, i64), b: (i64, i64)) -> bool {
        a.0 < b.0 || (a.0 == b.0 && a.1 < b.1)
    }

    spec fn eligible_spec(mode: bool, age: u64, initial: Version, directory: Option<&Version>) -> bool {
        mode && (age >= 5 || match directory {
            Some(d) => initial.file.0 == d.file.0 && before(initial.changed, d.changed),
            None => false,
        })
    }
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

    spec fn writer(h: Seq<State>, mode: bool, age: u64, directory: Option<&Version>) -> bool {
        &&& h.len() > 0
        &&& mode ==> (empty_spec(h[0].wal) ==> committed(h[0]))
        &&& forall|i: int| 0 <= i < h.len() - 1 ==> {
            let a = #[trigger] h[i];
            let b = h[i + 1];
            &&& mode ==> step(a, b)
            &&& a.version != h[0].version ==> b.version != h[0].version
            &&& age >= 5 && a.main != b.main ==> b.version != h[0].version
            &&& match directory {
                Some(d) => a.main != b.main && b.version.file == h[0].version.file
                    && b.version.file.0 == d.file.0 ==> !before(b.version.changed, d.changed),
                None => true,
            }
        }
    }

    proof fn prefix(h: Seq<State>, mode: bool, age: u64, directory: Option<&Version>, i: int)
        requires
            writer(h, mode, age, directory), eligible_spec(mode, age, h[0].version, directory),
            0 <= i < h.len(),
        ensures
            empty_spec(h[i].wal) ==> committed(h[i]),
            h[i].version == h[0].version ==>
                forall|j: int| 0 <= j <= i ==> #[trigger] h[j].main == h[0].main,
        decreases i,
    {
        if i > 0 {
            prefix(h, mode, age, directory, i - 1);
            preserve(h[i - 1], h[i]);
            if h[i].version == h[0].version {
                assert(h[i - 1].version == h[0].version);
                assert(h[i - 1].main == h[0].main);
            }
        }
    }

    proof fn one_snapshot(h: Seq<State>, mode: bool, age: u64, directory: Option<&Version>, wal_at: int)
        requires
            writer(h, mode, age, directory), eligible_spec(mode, age, h[0].version, directory),
            0 <= wal_at < h.len(), empty_spec(h[wal_at].wal),
            h.last().version == h[0].version,
        ensures
            exists|image: Image| h[wal_at].commits.contains(image)
                && forall|i: int| 0 <= i < h.len() ==> #[trigger] h[i].main == image,
    {
        prefix(h, mode, age, directory, h.len() - 1);
        prefix(h, mode, age, directory, wal_at);
        assert(h[wal_at].main == h[0].main);
        assert(h[wal_at].commits.contains(h[0].main));
    }
}

#[cfg(test)]
mod tests {
    use super::{Version, eligible};

    #[test]
    fn recent_files_need_a_strictly_later_change_on_the_same_device() {
        let version = |device, changed| Version {
            file: (device, 1),
            len: 4096,
            modified: (42, 0),
            changed,
        };
        let initial = version(1, (42, 5));
        let newer = version(1, (42, 6));
        assert!(eligible(true, 0, &initial, Some(&newer)));
        assert!(eligible(true, 0, &initial, Some(&version(1, (43, 0)))));
        assert!(!eligible(false, 0, &initial, Some(&newer)));
        assert!(!eligible(true, 4, &initial, Some(&version(2, (43, 0)))));
        assert!(!eligible(true, 4, &initial, Some(&initial)));
        assert!(!eligible(true, 4, &initial, Some(&version(1, (42, 4)))));
        assert!(!eligible(true, 4, &initial, None));
        assert!(eligible(true, 5, &initial, None));
    }
}
