use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use ccusage_effects::{
    Step,
    publication::{self, Discard, Publish, Staging, commit},
};

/// Publishes complete bytes with a same-directory rename. The caller owns any
/// serialization between writers and decides how to handle a failed publication.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    publish(path, bytes, &NEXT)
}

const STAGING_NAMES: u64 = 16;

fn publish(path: &Path, bytes: &[u8], next: &AtomicU64) -> io::Result<()> {
    let base = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    // NOTE(2026-12-25, #2838): A terminated process can leave its staging file behind. A later process can inherit its PID, so a collision must not prevent publication.
    for _ in 0..STAGING_NAMES {
        let mut name = base.to_owned();
        name.push(format!(
            ".tmp.{}.{}",
            std::process::id(),
            next.fetch_add(1, Ordering::Relaxed)
        ));
        match StagedFile::create(path, path.with_file_name(name)) {
            Ok(stage) => return commit(stage, bytes),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

struct StagedFile<'a, W = fs::File> {
    target: &'a Path,
    temporary: PathBuf,
    file: W,
}

impl<'a> StagedFile<'a> {
    fn create(target: &'a Path, temporary: PathBuf) -> io::Result<Self> {
        let mut options = fs::File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&temporary)?;
        Ok(Self {
            target,
            temporary,
            file,
        })
    }
}

impl<W: Write> Staging for StagedFile<'_, W> {
    type Error = io::Error;

    fn write(step: Step<'_, Self, publication::Write<'_>>) -> io::Result<()> {
        let (stage, publication::Write(bytes)) = step.into_parts();
        stage.file.write_all(bytes)
    }

    fn publish(step: Step<'_, Self, Publish>) -> io::Result<()> {
        let (stage, Publish) = step.into_parts();
        fs::rename(&stage.temporary, stage.target)
    }

    fn discard(step: Step<'_, Self, Discard>) {
        let (stage, Discard) = step.into_parts();
        let _ = fs::remove_file(&stage.temporary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::{Fixture, read_fixture_dir};

    struct PartialWrite(Option<fs::File>);

    impl Write for PartialWrite {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut file = self.0.take().ok_or(io::ErrorKind::StorageFull)?;
            file.write(&bytes[..bytes.len().min(1)])
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_short_write_cannot_truncate_the_previous_entry() {
        let dir = Fixture::new();
        let target = dir.write_file("state", "old");
        let temp = dir.path("pending");
        let stage = StagedFile::create(&target, temp.clone()).unwrap();
        let stage = StagedFile {
            file: PartialWrite(Some(stage.file)),
            target: stage.target,
            temporary: stage.temporary,
        };
        let failure = commit(stage, b"complete").unwrap_err();
        assert_eq!(failure.kind(), io::ErrorKind::StorageFull);
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert!(!temp.exists());
        write_atomically(&target, b"complete").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"complete");
    }

    #[test]
    fn a_failed_rename_only_removes_our_own_temporary_file() {
        let dir = Fixture::new();
        let target = dir.path("occupied");
        let child = dir.write_file("occupied/state", "old");
        let parent = target.parent().unwrap();
        assert!(write_atomically(&target, b"new").is_err());
        assert_eq!(fs::read(child).unwrap(), b"old");
        assert_eq!(read_fixture_dir(parent).unwrap().count(), 1);
    }

    #[test]
    fn a_reused_pid_cannot_overwrite_staging_files_or_block_publication() {
        let dir = Fixture::new();
        let target = dir.write_file("state", "old");
        let existing = dir.write_file(format!("state.tmp.{}.0", std::process::id()), "pending");
        let next = AtomicU64::new(0);
        publish(&target, b"new", &next).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"new");
        assert_eq!(fs::read(existing).unwrap(), b"pending");
        assert_eq!(next.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn occupied_names_are_bounded_and_other_errors_stop_immediately() {
        let dir = Fixture::new();
        let target = dir.write_file("state", "old");
        let next = AtomicU64::new(0);
        for i in 0..STAGING_NAMES {
            dir.write_file(format!("state.tmp.{}.{i}", std::process::id()), "pending");
        }
        assert_eq!(
            publish(&target, b"new", &next).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(next.load(Ordering::Relaxed), STAGING_NAMES);

        let missing = dir.path("missing/state");
        assert_eq!(
            publish(&missing, b"new", &next).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(next.load(Ordering::Relaxed), STAGING_NAMES + 1);
    }

    #[test]
    fn an_existing_staging_name_is_never_opened_or_removed() {
        let dir = Fixture::new();
        let target = dir.path("state");
        let occupied = dir.write_file("occupied", "other");
        assert!(StagedFile::create(&target, occupied.clone()).is_err());
        assert_eq!(fs::read(occupied).unwrap(), b"other");
        assert!(!target.exists());
    }
}
