use std::{
    fs::Metadata,
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use ccusage_core::{
    TimestampMs,
    bounded::read_bounded_bytes,
    cli::SessionLength,
    state_file::{Replace, Writer, open_for_read},
};
use ccusage_effects::Handler;
use ring::{
    digest::{Context, Digest, SHA256},
    rand::{SecureRandom, SystemRandom},
};

use crate::{dedupe::DedupEntry, paths::extract_session_parts};

pub(crate) const MAX_BYTES: usize = 8 << 20;
const MAGIC: &[u8; 8] = b"CCUARC02";
type Salt = [u8; 16];
type FileId = [u8; 32];
// NOTE(2026-12-26): A short ID can only force a full scan. Skipping a read requires the full digest of the path and file metadata.
type Tag = [u8; 5];
const HEADER: usize = 8 + 16 + 8 + 8 + 8 + 4;
const CHECKSUM: usize = 32;

fn file_id(salt: &Salt, file: &Path, root: Option<&Path>, meta: &Metadata) -> FileId {
    let mut hash = Context::new(&SHA256);
    hash.update(salt);
    for name in [file, root.unwrap_or(Path::new(""))] {
        let bytes = name.as_os_str().as_encoded_bytes();
        hash.update(&bytes.len().to_le_bytes());
        hash.update(bytes);
    }
    for field in [meta.dev(), meta.ino(), meta.len()] {
        hash.update(&field.to_le_bytes());
    }
    for field in [
        meta.ctime(),
        meta.ctime_nsec(),
        meta.mtime(),
        meta.mtime_nsec(),
    ] {
        hash.update(&field.to_le_bytes());
    }
    hash.finish()
        .as_ref()
        .try_into()
        .expect("SHA-256 digest length")
}

fn tag(salt: &Salt, id: &str) -> Tag {
    let mut hash = Context::new(&SHA256);
    hash.update(salt);
    hash.update(id.as_bytes());
    let mut tag = Tag::default();
    tag.copy_from_slice(&hash.finish().as_ref()[..size_of::<Tag>()]);
    tag
}

pub(crate) struct Archive<'a> {
    salt: Salt,
    pub(crate) latest: i64,
    pub(crate) day: i64,
    files: &'a [FileId],
    ids: &'a [Tag],
}

pub(crate) fn read(path: &Path, day: i64, now: u64) -> Option<Vec<u8>> {
    let mut file = open_for_read(path).ok()?;
    let mut header = [0u8; HEADER];
    file.read_exact(&mut header).ok()?;
    let observed = u64::from_le_bytes(header[40..48].try_into().ok()?);
    let saved = i64::from_le_bytes(header[32..40].try_into().ok()?);
    if !header.starts_with(MAGIC) || !super::policy::fresh(saved, day, observed, now) {
        return None;
    }
    read_bounded_bytes(header.as_slice().chain(file), MAX_BYTES as u64).ok()?
}

fn checksum(bytes: &[u8]) -> Option<Digest> {
    // NOTE(2026-12-26): A new binary can recognize usage that the old parser ignored. Bind the index to the executable that classified the files.
    let exe = std::env::current_exe().ok()?;
    let metadata = std::fs::metadata(&exe).ok()?;
    let mut hash = Context::new(&SHA256);
    hash.update(&file_id(&Salt::default(), &exe, None, &metadata));
    hash.update(bytes);
    Some(hash.finish())
}

impl<'a> Archive<'a> {
    pub(crate) fn decode(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES || bytes.len() < HEADER + CHECKSUM {
            return None;
        }
        let (body, expected) = bytes.split_at(bytes.len() - CHECKSUM);
        if !body.starts_with(MAGIC) || checksum(body)?.as_ref() != expected {
            return None;
        }
        let salt = body[8..24].try_into().ok()?;
        let latest = i64::from_le_bytes(body[24..32].try_into().ok()?);
        let day = i64::from_le_bytes(body[32..40].try_into().ok()?);
        let n = usize::try_from(u32::from_le_bytes(body[48..HEADER].try_into().ok()?)).ok()?;
        let (files, ids) = body[HEADER..].split_at_checked(n.checked_mul(size_of::<FileId>())?)?;
        let (files, _) = files.as_chunks::<32>();
        let (ids, rest) = ids.as_chunks::<5>();
        if !rest.is_empty() || files.is_empty() || !files.is_sorted() || !ids.is_sorted() {
            return None;
        }
        Some(Self {
            salt,
            latest,
            day,
            files,
            ids,
        })
    }

    pub(crate) fn might_contain(&self, id: &str) -> bool {
        self.ids.binary_search(&tag(&self.salt, id)).is_ok()
    }

    pub(crate) fn shares_message(&self, rows: &[impl DedupEntry]) -> bool {
        rows.iter()
            .any(|row| row.message_id().is_some_and(|id| self.might_contain(id)))
    }

    pub(crate) fn unchanged(&self, path: &Path, root: Option<&Path>, metadata: &Metadata) -> bool {
        self.position(path, root, metadata).is_some()
    }

    pub(crate) fn file_count(&self) -> usize {
        self.files.len()
    }

    pub(crate) fn position(
        &self,
        path: &Path,
        root: Option<&Path>,
        metadata: &Metadata,
    ) -> Option<usize> {
        self.files
            .binary_search(&file_id(&self.salt, path, root, metadata))
            .ok()
    }
}

struct Entries {
    latest: i64,
    files: Vec<FileId>,
    ids: Vec<Tag>,
}

impl Entries {
    fn encode(mut self, salt: &Salt, day: i64) -> Option<Vec<u8>> {
        if self.files.is_empty() {
            return None;
        }
        self.files.sort_unstable();
        self.ids.sort_unstable();
        self.ids.dedup();
        let n = u32::try_from(self.files.len()).ok()?;
        let len =
            HEADER + self.files.as_flattened().len() + self.ids.as_flattened().len() + CHECKSUM;
        if len > MAX_BYTES {
            return None;
        }
        let mut out = Vec::with_capacity(len);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(salt);
        out.extend_from_slice(&self.latest.to_le_bytes());
        out.extend_from_slice(&day.to_le_bytes());
        out.extend_from_slice(&super::now_millis().to_le_bytes());
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(self.files.as_flattened());
        out.extend_from_slice(self.ids.as_flattened());
        out.extend_from_slice(checksum(&out)?.as_ref());
        Some(out)
    }
}

pub(crate) struct Builder {
    salt: Salt,
    day: i64,
    before: i64,
    stable_before: i64,
    data: Mutex<Option<Entries>>,
    full: AtomicBool,
}

impl Builder {
    pub(crate) fn new(day: i64, now: TimestampMs) -> Option<Self> {
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        Self::at(day, now, i64::try_from(seconds).ok()?)
    }

    pub(crate) fn at(day: i64, now: TimestampMs, wall_seconds: i64) -> Option<Self> {
        let mut salt = Salt::default();
        SystemRandom::new().fill(&mut salt).ok()?;
        // NOTE(2026-12-26): Some filesystems round change times to whole seconds. A second edit in the same tick could preserve every checked field.
        let stable_before = wall_seconds.checked_sub(60)?;
        let before = day.min(
            now.as_millis()
                .saturating_sub(SessionLength::DEFAULT.as_millis()),
        );
        Some(Self {
            salt,
            day,
            before,
            stable_before,
            full: AtomicBool::new(false),
            data: Mutex::new(Some(Entries {
                latest: i64::MIN,
                files: Vec::new(),
                ids: Vec::new(),
            })),
        })
    }

    pub(crate) fn stable(&self, metadata: &Metadata, latest: i64) -> bool {
        metadata.ctime() < self.stable_before && latest < self.before
    }

    pub(crate) fn record<E: DedupEntry>(
        &self,
        path: &Path,
        root: Option<&Path>,
        metadata: &Metadata,
        rows: &[E],
        exclude: impl Fn(&E) -> bool,
    ) -> bool {
        if self.full.load(Ordering::Relaxed) || rows.len() > MAX_BYTES / size_of::<Tag>() {
            return false;
        }
        let latest = rows
            .iter()
            .map(|row| row.timestamp().as_millis())
            .max()
            .unwrap_or(i64::MIN);
        if !self.stable(metadata, latest) {
            return false;
        }
        let file = file_id(&self.salt, path, root, metadata);
        let Ok(current) = ccusage_core::profiler::metadata(path) else {
            return false;
        };
        if file_id(&self.salt, path, root, &current) != file {
            return false;
        }
        let mut ids = Vec::with_capacity(rows.len() + 1);
        let (session, _) = extract_session_parts(path, root);
        if !rows.is_empty() {
            ids.push(tag(&self.salt, &session));
        }
        let mut previous = session.as_str();
        // NOTE(2026-12-26): Every cross-file merge needs a matching message ID. Include discarded and advisor rows before deduplication, plus both ways of identifying a session.
        for entry in rows {
            if exclude(entry) || ids.len() + 2 > MAX_BYTES / size_of::<Tag>() {
                return false;
            }
            let recorded = entry.session_id();
            if recorded != previous {
                ids.push(tag(&self.salt, recorded));
                previous = recorded;
            }
            if let Some(id) = entry.message_id() {
                ids.push(tag(&self.salt, id));
            }
        }
        let Ok(mut archive) = self.data.lock() else {
            return false;
        };
        let Some(archive) = archive.as_mut() else {
            return false;
        };
        let bytes = HEADER
            + CHECKSUM
            + (archive.files.len() + 1) * size_of::<FileId>()
            + (archive.ids.len() + ids.len()) * size_of::<Tag>();
        if bytes <= MAX_BYTES {
            archive.latest = archive.latest.max(latest);
            archive.files.push(file);
            archive.ids.extend(ids);
            true
        } else {
            self.full.store(true, Ordering::Relaxed);
            false
        }
    }

    pub(crate) fn finish(&self) -> Option<Vec<u8>> {
        self.data.lock().ok()?.take()?.encode(&self.salt, self.day)
    }
}

pub(crate) fn publish(path: &Path, bytes: &[u8]) -> Option<()> {
    let writer = Writer::try_cache(path).ok()?;
    writer.handle(Replace(bytes)).ok()
}
