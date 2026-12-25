use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

mod protocol;
use protocol::{Staging, commit};

/// Publishes complete bytes with a same-directory rename. The caller owns any
/// serialization between writers and decides how to handle a failed publication.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);

    let mut name = path
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?
        .to_owned();
    name.push(format!(
        ".tmp.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut stage = StagedFile::create(path, path.with_file_name(name))?;
    commit(&mut stage, bytes)
}

struct StagedFile<'a> {
    target: &'a Path,
    temporary: PathBuf,
    file: fs::File,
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

impl Staging for StagedFile<'_> {
    type Error = io::Error;

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)
    }

    fn publish(&mut self) -> io::Result<()> {
        fs::rename(&self.temporary, self.target)
    }

    fn discard(&mut self) {
        let _ = fs::remove_file(&self.temporary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::{Fixture, read_fixture_dir};

    struct PartialWrite<'a>(StagedFile<'a>);

    impl Staging for PartialWrite<'_> {
        type Error = io::Error;

        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.0.write(&bytes[..1])?;
            Err(io::ErrorKind::StorageFull.into())
        }

        fn publish(&mut self) -> io::Result<()> {
            self.0.publish()
        }

        fn discard(&mut self) {
            self.0.discard();
        }
    }

    #[test]
    fn a_short_write_cannot_truncate_the_previous_entry() {
        let dir = Fixture::new();
        let target = dir.write_file("state", "old");
        let temp = dir.path("pending");
        let mut stage = PartialWrite(StagedFile::create(&target, temp.clone()).unwrap());
        let failure = commit(&mut stage, b"complete").unwrap_err();
        drop(stage);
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
    fn an_existing_staging_name_is_never_opened_or_removed() {
        let dir = Fixture::new();
        let target = dir.path("state");
        let occupied = dir.write_file("occupied", "other");
        assert!(StagedFile::create(&target, occupied.clone()).is_err());
        assert_eq!(fs::read(occupied).unwrap(), b"other");
        assert!(!target.exists());
    }
}
