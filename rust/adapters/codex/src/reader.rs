use ccusage_adapter_common::{
    UnitError,
    jsonl::{Encoding, Interruption, ReadFailure, ReadPolicy, ReadSource, jsonl_encoding},
};
use ccusage_core::SkipKind;
use std::{
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(super) const READ_BUFFER_SIZE: usize = 128 * 1024;
// NOTE(2026-11-16, #2102): Codex embeds `base_instructions` in the first `session_meta` line. A 64 KiB probe fits the observed first lines of up to 49.4 KB without growing.
pub(super) const PROBE_BUFFER_SIZE: usize = 64 * 1024;

pub(super) fn large_rollout_cost(path: &Path, bytes: u64) -> Option<u64> {
    // NOTE(2026-12-28): A compressed rollout takes about eight times as long per byte on disk. Scheduling by stored size alone leaves the largest decompressions until last.
    let cost = if jsonl_encoding(path) == Some(Encoding::Zstd) {
        bytes.saturating_mul(8)
    } else {
        bytes
    };
    (cost >= 128 << 20).then_some(cost)
}

#[derive(PartialEq, Eq)]
pub(crate) struct RolloutVersion {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(unix)]
    changed: (i64, i64),
    #[cfg(not(unix))]
    created: Option<SystemTime>,
}
impl RolloutVersion {
    pub(crate) fn from_metadata(metadata: &std::fs::Metadata) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        Ok(Self {
            len: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            #[cfg(not(unix))]
            created: metadata.created().ok(),
        })
    }
}

pub(super) fn is_rollout_file(path: &Path) -> bool {
    jsonl_encoding(path).is_some()
}

pub(super) fn uncompressed_rollout_path(path: &Path) -> PathBuf {
    if jsonl_encoding(path) == Some(Encoding::Zstd) {
        path.with_extension("")
    } else {
        path.to_path_buf()
    }
}

pub(super) fn rollout_policy(capacity: usize, keep_records: bool) -> ReadPolicy {
    ReadPolicy {
        capacity,
        // NOTE(2026-10-14, #1890): Codex can compress or restore a rollout after discovery. The other encoding can still hold the same rollout.
        source: ReadSource::MigratingJsonl,
        open_failure: Some("rollout open failed"),
        interrupted: if keep_records {
            keep_interruption
        } else {
            reject_interruption
        },
        probe: !keep_records,
        ..ReadPolicy::PLAIN
    }
}

fn keep_interruption(failure: ReadFailure) -> Interruption {
    if failure.complete_lines == 0 {
        return reject_interruption(failure);
    }
    if failure.error.kind() == io::ErrorKind::UnexpectedEof {
        Interruption::KeepUnit(
            failure.incomplete("zstd stream ends inside a frame; earlier records were kept"),
        )
    } else {
        Interruption::KeepRecords(SkipKind::ReadInterrupted, "rollout read failed")
    }
}

fn reject_interruption(failure: ReadFailure) -> Interruption {
    Interruption::RejectRecords(if failure.error.kind() == io::ErrorKind::UnexpectedEof {
        failure.incomplete("zstd stream ends inside its first frame")
    } else {
        UnitError::new(SkipKind::ReadInterrupted, "rollout read failed")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_rollouts_use_the_same_cost_threshold_for_scheduling_and_history() {
        for (name, bytes) in [("a.jsonl", 128 << 20), ("a.jsonl.zst", 16 << 20)] {
            let path = Path::new(name);
            assert_eq!(large_rollout_cost(path, bytes - 1), None);
            assert_eq!(large_rollout_cost(path, bytes), Some(128 << 20));
        }
    }

    #[test]
    fn recognizes_plain_and_compressed_rollouts_only() {
        assert!(is_rollout_file(Path::new("a/session.jsonl")));
        assert!(is_rollout_file(Path::new("a/session.jsonl.zst")));
        assert!(!is_rollout_file(Path::new("a/session.zst")));
        assert!(!is_rollout_file(Path::new("a/session.json.zst")));
        assert!(!is_rollout_file(Path::new("a/session.json")));
    }

    #[test]
    fn maps_compressed_rollouts_to_their_plain_path() {
        assert_eq!(
            uncompressed_rollout_path(Path::new("a/session.jsonl.zst")),
            PathBuf::from("a/session.jsonl")
        );
        assert_eq!(
            uncompressed_rollout_path(Path::new("a/session.jsonl")),
            PathBuf::from("a/session.jsonl")
        );
    }
}
