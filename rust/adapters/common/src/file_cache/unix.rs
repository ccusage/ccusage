use std::{
    fs::{File, Metadata},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use ccusage_core::profiler::{self, CountedRead};
use ring::digest::{Context, Digest, SHA256};
use rustix::fs::{AtFlags, Mode, OFlags, mkdirat, open, openat, renameat, unlinkat};

use super::{MAX_PAYLOAD, Source, decision::payload_size};

const DIRECTORY: &str = "ccusage-file-cache-v1";
const MAX_SOURCE: u64 = 1 << 30;
const HEADER: usize = 8 + 32 + 32;

pub(super) struct SourceDigest {
    context: Context,
    len: u64,
}

impl SourceDigest {
    pub(super) fn new() -> Self {
        Self {
            context: Context::new(&SHA256),
            len: 0,
        }
    }

    pub(super) fn update(&mut self, bytes: &[u8]) {
        self.len = self.len.saturating_add(bytes.len() as u64);
        if self.len <= MAX_SOURCE {
            self.context.update(bytes);
        }
    }
}

pub struct FileCache(File);

pub struct Entry<'a> {
    cache: &'a FileCache,
    path: PathBuf,
    snapshot: Metadata,
    name: String,
}

fn owned(meta: &Metadata, forbidden: u32) -> bool {
    meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & forbidden == 0
}

fn directory(parent: &File, name: &std::ffi::OsStr) -> Option<File> {
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
    profiler::count("io.open", 1);
    openat(parent, name, flags, Mode::empty())
        .ok()
        .map(File::from)
}

fn symlink_metadata(path: &Path) -> Option<Metadata> {
    profiler::count("io.metadata.path", 1);
    path.symlink_metadata().ok()
}

impl FileCache {
    pub(super) fn open(root: &Path) -> Option<Self> {
        let mut components = root.components();
        (components.next()? == Component::RootDir).then_some(())?;
        profiler::count("io.open", 1);
        let mut parent = File::from(
            open(
                "/",
                OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::RDONLY,
                Mode::empty(),
            )
            .ok()?,
        );
        for component in components {
            let Component::Normal(name) = component else {
                return None;
            };
            parent = directory(&parent, name)?;
        }
        owned(&profiler::file_metadata(&parent).ok()?, 0o022).then_some(())?;
        match mkdirat(&parent, DIRECTORY, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(_) => return None,
        }
        let dir = directory(&parent, DIRECTORY.as_ref())?;
        owned(&profiler::file_metadata(&dir).ok()?, 0o077).then_some(Self(dir))
    }

    /// Capture the source before parsing. Include parser options in the schema.
    pub fn entry(&self, path: &Path, schema: &[u8]) -> Option<Entry<'_>> {
        use std::fmt::Write;

        let path = std::path::absolute(path).ok()?;
        let snapshot = symlink_metadata(&path)?;
        if !snapshot.is_file() || snapshot.len() > MAX_SOURCE || schema.is_empty() {
            return None;
        }
        let mut key = Context::new(&SHA256);
        key.update(&schema.len().to_le_bytes());
        key.update(schema);
        key.update(path.as_os_str().as_encoded_bytes());
        let mut name = String::with_capacity(64);
        for byte in key.finish().as_ref() {
            write!(name, "{byte:02x}").ok()?;
        }
        Some(Entry {
            cache: self,
            path,
            snapshot,
            name,
        })
    }
}

impl Entry<'_> {
    fn unchanged(&self, source: &Source) -> Option<()> {
        let identity = |m: &Metadata| {
            (
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
            )
        };
        for meta in [
            profiler::file_metadata(&source.file).ok()?,
            symlink_metadata(&self.path)?,
        ] {
            if !meta.is_file() || identity(&meta) != identity(&self.snapshot) {
                return None;
            }
        }
        Some(())
    }

    fn content_digest(&self, source: &mut Source) -> Option<Digest> {
        self.unchanged(source)?;
        source.rewind().ok()?;
        let mut reader = CountedRead::new("io.read.cache_verify_bytes", source.by_ref())
            .take(self.snapshot.len());
        let mut buffer = [0; 32768];
        while reader.limit() != 0 {
            let read = reader.read(&mut buffer).ok()?;
            if read == 0 {
                return None;
            }
        }
        self.unchanged(source)?;
        Some(source.digest.as_ref()?.context.clone().finish())
    }

    fn checksum(&self, len: u64, fingerprint: &[u8], payload: &[u8]) -> Digest {
        let mut digest = Context::new(&SHA256);
        digest.update(self.name.as_bytes());
        digest.update(&self.snapshot.dev().to_le_bytes());
        digest.update(&self.snapshot.ino().to_le_bytes());
        digest.update(&len.to_le_bytes());
        digest.update(fingerprint);
        digest.update(payload);
        digest.finish()
    }

    pub fn load(&self, source: &mut Source) -> Option<Vec<u8>> {
        profiler::count("io.metadata.path", 1);
        let stat = rustix::fs::statat(&self.cache.0, self.name.as_str(), AtFlags::SYMLINK_NOFOLLOW)
            .ok()?;
        if rustix::fs::FileType::from_raw_mode(stat.st_mode) != rustix::fs::FileType::RegularFile {
            return None;
        }
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        profiler::count("io.open", 1);
        let file =
            File::from(openat(&self.cache.0, self.name.as_str(), flags, Mode::empty()).ok()?);
        let meta = profiler::file_metadata(&file).ok()?;
        if !meta.is_file() || !owned(&meta, 0o077) || meta.nlink() != 1 {
            return None;
        }
        let mut file = CountedRead::new("io.read.cache_bytes", file);
        let mut header = [0; HEADER];
        file.read_exact(&mut header).ok()?;
        let len = u64::from_le_bytes(header[..8].try_into().ok()?);
        let size = payload_size(
            self.snapshot.len(),
            len,
            meta.len(),
            HEADER as u64,
            MAX_PAYLOAD as u64,
        )?;
        let fingerprint = &header[8..40];
        let mut payload = vec![0; usize::try_from(size).ok()?];
        file.read_exact(&mut payload).ok()?;
        if file.read(&mut [0]).ok()? != 0
            || self.checksum(len, fingerprint, &payload).as_ref() != &header[40..]
            || self.content_digest(source)?.as_ref() != fingerprint
        {
            return None;
        }
        Some(payload)
    }

    /// Store only compact, redacted parser state for a fully consumed source.
    pub fn store(&self, source: &Source, payload: &[u8]) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let Some(digest) = &source.digest else {
            return;
        };
        let len = digest.len;
        if payload.len() > MAX_PAYLOAD
            || len > MAX_SOURCE
            || len != self.snapshot.len()
            || self.unchanged(source).is_none()
        {
            return;
        }
        let fingerprint = digest.context.clone().finish();
        let checksum = self.checksum(len, fingerprint.as_ref(), payload);
        let dir = &self.cache.0;
        let tmp = format!(
            ".{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        profiler::count("io.open", 1);
        let Ok(fd) = openat(dir, tmp.as_str(), flags, Mode::RUSR | Mode::WUSR) else {
            return;
        };
        let mut file = File::from(fd);
        if file.write_all(&len.to_le_bytes()).is_err()
            || file.write_all(fingerprint.as_ref()).is_err()
            || file.write_all(checksum.as_ref()).is_err()
            || file.write_all(payload).is_err()
            || self.unchanged(source).is_none()
            || renameat(dir, tmp.as_str(), dir, self.name.as_str()).is_err()
        {
            let _ = unlinkat(dir, tmp.as_str(), AtFlags::empty());
        }
    }
}

pub fn open_source(path: &Path) -> Option<Source> {
    let meta = symlink_metadata(path)?;
    if !meta.is_file() {
        return None;
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    profiler::count("io.open", 1);
    let file = File::from(open(path, flags, Mode::empty()).ok()?);
    let actual = profiler::file_metadata(&file).ok()?;
    if !actual.is_file() || (actual.dev(), actual.ino()) != (meta.dev(), meta.ino()) {
        return None;
    }
    rustix::fs::fcntl_setfl(&file, OFlags::empty()).ok()?;
    Some(Source {
        file,
        opened_bytes: actual.len(),
        digest: Some(SourceDigest::new()),
    })
}

#[cfg(test)]
mod tests;
