use std::{
    fs::{File, Metadata},
    io,
    path::{Path, PathBuf},
};

use ccusage_effects::{Effect, Handler};

/// User-managed settings may point to a regular file in a dotfiles directory.
pub fn open_config(path: &Path) -> io::Result<File> {
    open(path, Access::Input)
}

/// Opening and inspection are separate so only a failed open can select
/// another encoding. No bytes are exposed before the handle is checked.
pub struct LogFile(File);

impl LogFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        crate::profiler::count("io.open", 1);
        open_handle(path, &Access::Input).map(Self)
    }

    pub fn inspect(self) -> io::Result<(File, Metadata)> {
        let metadata = crate::profiler::file_metadata(&self.0)?;
        require_regular(&metadata)?;
        Ok((self.0, metadata))
    }
}

/// File age is independent of a caller's report date.
#[cfg(unix)]
pub fn cache_wall_seconds() -> Option<i64> {
    #[cfg(feature = "test-environment")]
    if let Some(seconds) =
        crate::cli::environment::Environment::current().var_os("CCUSAGE_TEST_CACHE_SECONDS")
    {
        return seconds.to_str()?.parse().ok();
    }
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    i64::try_from(seconds).ok()
}

/// Cache files and locks must not follow a final symlink.
pub fn open_for_read(path: &Path) -> io::Result<File> {
    open(path, Access::Cache)
}

/// A replacement carries no destination. Only a held writer can supply it.
///
/// ```compile_fail,E0599
/// use ccusage_core::state_file::Replace;
/// use ccusage_effects::Handler;
/// fn publish(file: &std::fs::File) { let _ = file.handle(Replace(b"new")); }
/// ```
pub struct Replace<'a>(pub &'a [u8]);

impl Effect for Replace<'_> {
    type Output = io::Result<()>;
}

/// Holds the sidecar lock for a single publication path.
#[must_use = "dropping the writer releases the file lock"]
pub struct Writer {
    path: PathBuf,
    lock: File,
}

impl Writer {
    pub fn acquire(path: &Path) -> io::Result<Self> {
        Self::settings(path, File::lock)
    }

    pub fn try_acquire(path: &Path) -> io::Result<Self> {
        Self::settings(path, |file| Ok(file.try_lock()?))
    }

    fn settings(path: &Path, acquire: fn(&File) -> io::Result<()>) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Self::open(path, "lock", acquire)
    }

    /// Cache directories are created and checked by the caller.
    pub fn try_cache(path: &Path) -> io::Result<Self> {
        Self::open(path, "writer", |file| Ok(file.try_lock()?))
    }

    fn open(
        path: &Path,
        extension: &str,
        acquire: fn(&File) -> io::Result<()>,
    ) -> io::Result<Self> {
        if path.file_name().is_none()
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let lock = open_for_lock(&path.with_extension(extension))?;
        acquire(&lock)?;
        Ok(Self {
            path: path.to_owned(),
            lock,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn try_lock_current(&self) -> io::Result<LockedReader> {
        let file = open_existing_for_lock(&self.path)?;
        // NOTE(2026-12-25, #2839): An exclusive Windows lock stops readers from reusing the last output during a render. A shared lock still excludes legacy writers.
        #[cfg(windows)]
        file.try_lock_shared()?;
        #[cfg(not(windows))]
        file.try_lock()?;
        Ok(LockedReader(file))
    }
}

impl Handler<Replace<'_>> for Writer {
    fn handle(&self, Replace(bytes): Replace<'_>) -> io::Result<()> {
        crate::write_atomically(&self.path, bytes)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

/// Excludes writers on the current file while the sidecar protects its replacement.
pub struct LockedReader(File);

impl io::Read for LockedReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        io::Read::read(&mut self.0, bytes)
    }
}

impl Drop for LockedReader {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn open_for_lock(path: &Path) -> io::Result<File> {
    open(path, Access::Lock)
}

fn open_existing_for_lock(path: &Path) -> io::Result<File> {
    open(path, Access::ExistingLock)
}

enum Access {
    Input,
    Cache,
    Lock,
    ExistingLock,
}

fn open_handle(path: &Path, access: &Access) -> io::Result<File> {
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
        if !matches!(access, Access::Input) {
            flags |= OFlags::NOFOLLOW;
        }
        options.custom_flags(flags.bits().cast_signed()).mode(0o600);
    }
    #[cfg(windows)]
    if !matches!(access, Access::Input) {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(any(unix, windows)))]
    if !matches!(access, Access::Input) {
        match path.symlink_metadata() {
            Ok(meta) if !meta.is_file() => return Err(io::ErrorKind::InvalidInput.into()),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    options.open(path)
}

fn open(path: &Path, access: Access) -> io::Result<File> {
    let file = open_handle(path, &access)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    if !matches!(access, Access::Input) {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    require_regular(&metadata)?;
    Ok(file)
}

fn require_regular(metadata: &Metadata) -> io::Result<()> {
    if metadata.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Replace, Writer, open_config, open_existing_for_lock, open_for_lock, open_for_read,
    };
    use ccusage_effects::Handler;
    use ccusage_test_support::Fixture;

    #[test]
    fn the_writer_holds_its_target_across_replacements() {
        let fixture = Fixture::new();
        let path = fixture.write_file("state.json", "old");
        let writer = Writer::acquire(&path).unwrap();
        for bytes in [b"first".as_slice(), b"next"] {
            writer.handle(Replace(bytes)).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert!(
                matches!(Writer::try_acquire(&path), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
            );
        }
        drop(writer);
        assert!(Writer::try_acquire(&path).is_ok());
    }

    #[test]
    fn the_lock_file_cannot_be_its_own_replacement_target() {
        let fixture = Fixture::new();
        for target in ["entry.writer", "entry.WRITER", "entry.Writer"] {
            assert!(
                matches!(Writer::try_cache(&fixture.path(target)), Err(error) if error.kind() == std::io::ErrorKind::InvalidInput)
            );
        }
        for target in ["state.lock", "state.LOCK", "state.Lock"] {
            assert!(
                matches!(Writer::try_acquire(&fixture.path(target)), Err(error) if error.kind() == std::io::ErrorKind::InvalidInput)
            );
        }
        assert!(!fixture.path("state.lock").exists());
        assert!(!fixture.path("entry.writer").exists());
    }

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
