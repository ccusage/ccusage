use std::{fs::File, io, path::Path};

/// User-managed settings may point to a regular file in a dotfiles directory.
pub fn open_config(path: &Path) -> io::Result<File> {
    open(path, Access::Config)
}

/// Cache files and locks must not follow a final symlink.
pub fn open_for_read(path: &Path) -> io::Result<File> {
    open(path, Access::Cache)
}

pub fn open_for_lock(path: &Path) -> io::Result<File> {
    open(path, Access::Lock)
}

pub fn open_existing_for_lock(path: &Path) -> io::Result<File> {
    open(path, Access::ExistingLock)
}

enum Access {
    Config,
    Cache,
    Lock,
    ExistingLock,
}

fn open(path: &Path, access: Access) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    if matches!(access, Access::Lock | Access::ExistingLock) {
        options
            .write(true)
            .create(matches!(access, Access::Lock))
            .truncate(false);
    }
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;

        // NOTE(2026-12-25): A FIFO may block before a read limit can apply. Validate the opened handle so a path swap cannot bypass the check.
        let mut flags = OFlags::NONBLOCK | OFlags::NOCTTY;
        if !matches!(access, Access::Config) {
            flags |= OFlags::NOFOLLOW;
        }
        options.custom_flags(flags.bits().cast_signed()).mode(0o600);
    }
    #[cfg(windows)]
    if !matches!(access, Access::Config) {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(any(unix, windows)))]
    if !matches!(access, Access::Config) {
        match path.symlink_metadata() {
            Ok(meta) if !meta.is_file() => return Err(io::ErrorKind::InvalidInput.into()),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    if !matches!(access, Access::Config) {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    if metadata.is_file() {
        Ok(file)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{open_config, open_existing_for_lock, open_for_lock, open_for_read};
    use ccusage_test_support::Fixture;

    #[test]
    fn regular_files_remain_readable_and_locks_remain_creatable() {
        let fixture = Fixture::new();
        let path = fixture.write_file("state.json", "{}");
        assert!(open_config(&path).is_ok());
        assert!(open_for_read(&path).is_ok());
        assert!(open_existing_for_lock(&fixture.path("state.lock")).is_err());
        assert!(open_for_lock(&fixture.path("state.lock")).is_ok());
        assert!(open_existing_for_lock(&fixture.path("state.lock")).is_ok());
        assert!(open_for_read(fixture.root()).is_err());
        assert!(open_for_lock(fixture.root()).is_err());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn only_user_settings_can_follow_a_link_to_a_regular_file() {
        let fixture = Fixture::new();
        let target = fixture.path("target.json");
        let link = fixture.path("link.json");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_file(&target, &link) {
            use windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD;

            assert_eq!(
                error.raw_os_error(),
                Some(ERROR_PRIVILEGE_NOT_HELD.cast_signed()),
                "{error}"
            );
            return;
        }

        assert!(open_for_lock(&link).is_err());
        assert!(!target.try_exists().unwrap());

        fixture.write_file("target.json", "{}");
        assert!(open_config(&link).is_ok());
        assert!(open_for_read(&link).is_err());
        assert!(open_for_lock(&link).is_err());
        assert!(open_existing_for_lock(&link).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_fifo_is_not_a_settings_file() {
        use std::os::unix::fs::symlink;
        ccusage_test_support::without_fifo_peer(|| {
            let fixture = Fixture::new();
            let fifo = fixture.path("pipe");
            ccusage_test_support::make_fifo(&fifo);
            let link = fixture.path("link");
            symlink(&fifo, &link).unwrap();
            assert_eq!(
                open_config(&link).unwrap_err().kind(),
                std::io::ErrorKind::InvalidData
            );
        });
    }
}
