#[cfg(not(unix))]
use std::path::Path;
use std::{
    fs::{File, Metadata},
    io::{self, Read, Seek},
};

use ccusage_core::cli::environment::Environment;

#[cfg(unix)]
mod decision;

pub const MAX_PAYLOAD: usize = 8 << 20;

pub struct Source {
    file: File,
    opened_bytes: u64,
    #[cfg(unix)]
    digest: Option<unix::SourceDigest>,
}

impl Source {
    pub fn opened_bytes(&self) -> u64 {
        self.opened_bytes
    }

    pub fn rewind(&mut self) -> io::Result<()> {
        self.file.rewind()?;
        #[cfg(unix)]
        {
            self.digest = Some(unix::SourceDigest::new());
        }
        Ok(())
    }
}

impl Read for Source {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buffer)?;
        #[cfg(unix)]
        if let Some(digest) = &mut self.digest {
            digest.update(&buffer[..count]);
        }
        Ok(count)
    }
}

impl ccusage_zstd::FileRead for &mut Source {
    fn metadata(&self) -> io::Result<Metadata> {
        self.file.metadata()
    }

    fn replay_file(&mut self) -> io::Result<File> {
        // NOTE(2026-12-25): The decoder can replay through a cloned file. Its bytes bypass this digest, so the result cannot be indexed.
        #[cfg(unix)]
        {
            self.digest = None;
        }
        self.file.try_clone()
    }
}

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{Entry, FileCache, open_source};

#[cfg(not(unix))]
pub fn open_source(_: &Path) -> Option<Source> {
    None
}

#[cfg(not(unix))]
pub struct FileCache(());

#[cfg(not(unix))]
pub struct Entry<'a> {
    _cache: &'a FileCache,
}

#[cfg(not(unix))]
impl FileCache {
    fn open(_: &Path) -> Option<Self> {
        None
    }

    pub fn entry(&self, _: &Path, _: &[u8]) -> Option<Entry<'_>> {
        None
    }
}

#[cfg(not(unix))]
impl Entry<'_> {
    pub fn load(&self, _: &mut Source) -> Option<Vec<u8>> {
        None
    }

    pub fn store(&self, _: &Source, _: &[u8]) {}
}

impl FileCache {
    pub fn from_env() -> Option<Self> {
        let root = Environment::current().var_os("CCUSAGE_INDEX_DIR")?;
        Self::open(std::path::Path::new(&root))
    }
}
