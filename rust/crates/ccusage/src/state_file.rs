use std::{fs::File, io, path::Path};

pub(crate) fn open_for_read(path: &Path) -> io::Result<File> {
    open(path, File::options().read(true))
}

pub(crate) fn open_for_lock(path: &Path) -> io::Result<File> {
    open(
        path,
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false),
    )
}

fn open(path: &Path, options: &mut std::fs::OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;

        // NOTE(2026-12-25): Opening a FIFO can wait forever before the size limit applies. Check the opened handle so replacing the path cannot bypass the check.
        let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
        options.custom_flags(flags.bits().cast_signed()).mode(0o600);
    }
    let file = options.open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "state path is not a regular file",
        ))
    }
}

#[cfg(all(test, unix))]
pub(crate) fn make_fifo(path: &Path) {
    use rustix::fs::Mode;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create FIFO fixture directory");
    }
    rustix::fs::mkfifoat(rustix::fs::CWD, path, Mode::RUSR | Mode::WUSR)
        .expect("create FIFO fixture");
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::make_fifo;
    use super::{open_for_lock, open_for_read};
    use ccusage_test_support::Fixture;
    #[cfg(unix)]
    use std::fs;
    #[cfg(unix)]
    use std::io;

    #[test]
    fn regular_files_remain_readable_and_locks_remain_creatable() {
        let fixture = Fixture::new();
        let path = fixture.write_file("state.json", "{}");

        assert!(
            open_for_read(&path)
                .expect("open regular state file")
                .metadata()
                .expect("read state file metadata")
                .is_file()
        );

        let lock_path = fixture.path("state.lock");
        assert!(
            open_for_lock(&lock_path)
                .expect("create regular lock file")
                .metadata()
                .expect("read lock file metadata")
                .is_file()
        );
    }

    #[cfg(unix)]
    #[test]
    fn fifo_and_directory_paths_are_rejected() {
        let fixture = Fixture::new();
        let fifo_path = fixture.path("fifo");
        make_fifo(&fifo_path);
        let error = open_for_read(&fifo_path).expect_err("reject FIFO state path");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);

        let directory_path = fixture.path("directory");
        fs::create_dir(&directory_path).expect("create directory fixture");
        assert!(open_for_read(&directory_path).is_err());
        assert!(open_for_lock(&directory_path).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn final_symlinks_are_not_followed() {
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new();
        let target = fixture.write_file("target.json", "{}");
        let link = fixture.path("link.json");
        symlink(target, &link).expect("create state symlink fixture");

        assert!(open_for_read(&link).is_err());
        assert!(open_for_lock(&link).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn lock_fifo_is_rejected_without_waiting_for_a_peer() {
        let fixture = Fixture::new();
        let path = fixture.path("state.lock");
        make_fifo(&path);

        assert!(
            open_for_lock(&path).is_err(),
            "a FIFO cannot be used as a lock file"
        );
    }
}
