mod decision;

use std::{
    fs::Metadata,
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::SystemTime,
};

use decision::Version;
use sqlite::{Connection, OpenFlags};

use super::{SQLITE_UTF8_ONLY, session, setup_error, sidecar};
use crate::UnitError;

struct Immutable(Connection);

impl session::Reader for Immutable {
    type Error = UnitError;
    type Path = Path;

    fn open_existing(path: &Path) -> Result<Self, UnitError> {
        LazyLock::force(&SQLITE_UTF8_ONLY);
        Connection::open_with_flags(
            immutable_uri(path),
            OpenFlags::new().with_read_only().with_uri(),
        )
        .map(Self)
        .map_err(setup_error)
    }

    fn wait_for_locks(&mut self, millis: usize) -> Result<(), UnitError> {
        self.0.wait_for_locks(millis)
    }

    fn restrict_to_queries(&mut self) -> Result<(), UnitError> {
        self.0.restrict_to_queries()
    }
}

fn immutable_uri(path: &Path) -> String {
    use std::fmt::Write;
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    uri.push_str("?immutable=1");
    uri
}

impl Version {
    fn of(metadata: &Metadata) -> Self {
        Self {
            file: (metadata.dev(), metadata.ino()),
            len: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

#[cfg(target_os = "macos")]
fn apfs_directory(file: &std::fs::File, path: &Path, initial: &Version) -> Option<Version> {
    // NOTE(2026-12-28, #2954): Removing the WAL advances the parent ctime on APFS. Other filesystems can give the directory a finer clock than the database.
    ccusage_core::profiler::count("io.metadata.volume", 1);
    let name = rustix::fs::fstatfs(file).ok()?.f_fstypename;
    if !name.map(i8::cast_unsigned).starts_with(b"apfs\0") {
        return None;
    }
    let parent = Version::of(&ccusage_core::profiler::metadata(path.parent()?).ok()?);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    let observed = (
        i64::try_from(now.as_secs()).ok()?,
        i64::from(now.subsec_nanos()),
    );
    if parent.changed > observed {
        return None;
    }
    // NOTE(2026-12-28, #2954): The directory time only bounds later writes. Sample the open file again before trusting its header.
    let current = ccusage_core::profiler::file_metadata(file).ok()?;
    decision::same(initial, &Version::of(&current)).then_some(parent)
}

pub(super) struct Database {
    path: PathBuf,
    version: Version,
}

impl Database {
    pub(super) fn len(&self) -> u64 {
        self.version.len
    }

    pub(super) fn find(path: &Path) -> Option<Self> {
        // NOTE(2026-12-28, #2954): SQLite resolves links before it names the `-wal` file. Look beside the file it would open.
        let path = path.canonicalize().ok()?;
        let (mut file, metadata) = ccusage_core::state_file::LogFile::open(&path)
            .ok()?
            .inspect()
            .ok()?;
        let age = SystemTime::now()
            .duration_since(metadata.modified().ok()?)
            .ok()?
            .as_secs();
        let version = Version::of(&metadata);
        let directory = if decision::old_enough(age) {
            None
        } else {
            #[cfg(not(target_os = "macos"))]
            return None;
            #[cfg(target_os = "macos")]
            Some(apfs_directory(&file, &path, &version)?)
        };
        let mut header = [0; 20];
        file.read_exact(&mut header).ok()?;
        // NOTE(2026-12-28, #2954): Both file format version bytes are 2 in WAL mode. Only there do uncommitted pages stay out of the main file, so its size and times tell whether a reader can see a half-finished write.
        if !decision::eligible(header[18..] == [2, 2], age, &version, directory.as_ref()) {
            return None;
        }
        let database = Self { path, version };
        database.has_empty_wal().then_some(database)
    }

    pub(super) fn read<T>(&self, read: impl Fn(&Connection) -> Result<T, UnitError>) -> Option<T> {
        if !self.is_unchanged() {
            return None;
        }
        let Immutable(connection) = session::open(self.path.as_path()).ok()?;
        let value = read(&connection).ok()?;
        self.is_unchanged().then_some(value)
    }

    fn has_empty_wal(&self) -> bool {
        match ccusage_core::profiler::metadata(&sidecar(&self.path, "-wal")) {
            Ok(metadata) => decision::empty(Some(metadata.len())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => decision::empty(None),
            Err(_) => false,
        }
    }

    fn is_unchanged(&self) -> bool {
        self.has_empty_wal()
            && ccusage_core::profiler::metadata(&self.path)
                .is_ok_and(|metadata| decision::same(&self.version, &Version::of(&metadata)))
    }
}
