use std::{
    ffi::OsString,
    fs::Metadata,
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, SystemTime},
};

use sqlite::{Connection, OpenFlags};

use super::{SQLITE_UTF8_ONLY, session, setup_error};
use crate::UnitError;

// NOTE(2026-12-28, #2954): A second write can leave the modification time as it was if it follows the first within one clock tick of the file system. Only trust the time once it is older than any tick.
const SETTLED_AFTER: Duration = Duration::from_secs(5);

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

#[derive(PartialEq, Eq)]
struct Version {
    file: (u64, u64),
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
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

struct Database {
    path: PathBuf,
    version: Version,
}

impl Database {
    fn find(path: &Path) -> Option<Self> {
        // NOTE(2026-12-28, #2954): SQLite resolves links before it names the `-wal` file. Look beside the file it would open.
        let path = path.canonicalize().ok()?;
        let (mut file, metadata) = ccusage_core::state_file::LogFile::open(&path)
            .ok()?
            .inspect()
            .ok()?;
        let age = SystemTime::now()
            .duration_since(metadata.modified().ok()?)
            .ok()?;
        let mut header = [0; 20];
        file.read_exact(&mut header).ok()?;
        // NOTE(2026-12-28, https://sqlite.org/fileformat.html#file_format_version_numbers): Both version bytes are 2 in WAL mode. Only there do uncommitted pages stay out of the main file, so its size and times tell whether a reader can see a half-finished write.
        let database = (header[18..] == [2, 2] && age >= SETTLED_AFTER).then(|| Self {
            path,
            version: Version::of(&metadata),
        })?;
        database.has_empty_wal().then_some(database)
    }

    fn has_empty_wal(&self) -> bool {
        let mut wal = OsString::from(&self.path);
        wal.push("-wal");
        match ccusage_core::profiler::metadata(Path::new(&wal)) {
            Ok(metadata) => metadata.len() == 0,
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }

    fn is_unchanged(&self) -> bool {
        self.has_empty_wal()
            && ccusage_core::profiler::metadata(&self.path)
                .is_ok_and(|metadata| Version::of(&metadata) == self.version)
    }
}

/// Returns `None` unless the read succeeded and no process wrote to the database meanwhile.
pub(super) fn read<T>(
    path: &Path,
    read: impl Fn(&Connection) -> Result<T, UnitError>,
) -> Option<T> {
    let database = Database::find(path)?;
    let Immutable(connection) = session::open(database.path.as_path()).ok()?;
    let value = read(&connection).ok()?;
    database.is_unchanged().then_some(value)
}
