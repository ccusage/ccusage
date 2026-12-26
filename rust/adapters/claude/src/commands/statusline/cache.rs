use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use ccusage_adapter_common::units::decode_json;
use ccusage_core::state_file::{LockedReader, Replace, Writer, open_for_read};
use ccusage_core::{Diagnostics, TimestampMs, format_rfc3339_millis};
use ccusage_effects::Handler;
use serde::{Deserialize, Serialize};

use super::{History, StatuslineArgs, StatuslineHook};
pub(super) use decision::CacheCheck;
use decision::{CacheDecision, decide};

mod decision;
mod session;

const MAX_CACHE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct TranscriptVersion {
    length: u64,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    changed: (i64, i64),
    #[cfg(windows)]
    created: u64,
}

impl From<&fs::Metadata> for TranscriptVersion {
    fn from(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;

        Self {
            length: metadata.len(),
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            #[cfg(windows)]
            created: metadata.creation_time(),
        }
    }
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct StatuslineCache {
    pub(super) date: String,
    #[serde(default)]
    pub(super) history: Option<Box<History>>,
    #[serde(rename = "lastOutput")]
    pub(super) last_output: String,
    #[serde(rename = "lastUpdateTime")]
    pub(super) last_update_time: u64,
    #[serde(default, rename = "transcriptVersion")]
    pub(super) version: Option<TranscriptVersion>,
    #[serde(rename = "transcriptPath")]
    pub(super) transcript_path: String,
    #[serde(rename = "transcriptMtime")]
    pub(super) transcript_mtime: Option<i64>,
    #[serde(rename = "transcriptMtimeSubmsNanos")]
    pub(super) transcript_mtime_subms_nanos: Option<u32>,
    #[serde(rename = "isUpdating", default)]
    pub(super) is_updating: bool,
    pub(super) pid: Option<u32>,
}

impl StatuslineCache {
    fn completed(
        hook: &StatuslineHook,
        last_output: String,
        mtime: Option<(i64, u32)>,
        last_update_time: u64,
    ) -> Self {
        let (transcript_mtime, transcript_mtime_subms_nanos) = mtime.unzip();
        Self {
            date: format_cache_date(last_update_time),
            history: None,
            version: None,
            last_output,
            last_update_time,
            transcript_path: hook.transcript_path.clone(),
            transcript_mtime,
            transcript_mtime_subms_nanos,
            is_updating: false,
            pid: None,
        }
    }
}

pub(super) fn cached_statusline_output(
    cache: &StatuslineCache,
    current_mtime: Option<(i64, u32)>,
    now: u64,
    check: CacheCheck,
) -> Option<&str> {
    match decide(
        !cache.last_output.is_empty(),
        cache.last_update_time,
        now,
        check,
        (cache.transcript_mtime, cache.transcript_mtime_subms_nanos) != current_mtime.unzip(),
        cache.is_updating,
        cache.pid,
    ) {
        CacheDecision::Reuse => Some(&cache.last_output),
        CacheDecision::Refresh => None,
        CacheDecision::CheckOwner(pid) => process_is_alive(pid).then_some(&cache.last_output),
    }
}

#[cfg(unix)]
pub(super) fn process_is_alive(pid: u32) -> bool {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
}

#[cfg(not(unix))]
pub(super) fn process_is_alive(pid: u32) -> bool {
    pid == std::process::id()
}

pub(super) enum CacheAccess<'a> {
    Reuse(Box<History>),
    Render(Option<CacheUpdate<'a>>),
}

struct CacheFile<'a> {
    path: PathBuf,
    hook: &'a StatuslineHook,
    version: Option<TranscriptVersion>,
    transcript_mtime: Option<(i64, u32)>,
    previous: Option<StatuslineCache>,
}

impl<'a> CacheFile<'a> {
    fn cached_output(&self, check: CacheCheck) -> Option<&str> {
        let previous = self.previous.as_ref()?;
        if previous.transcript_path != self.hook.transcript_path || previous.version != self.version
        {
            return None;
        }
        cached_statusline_output(previous, self.transcript_mtime, now_millis(), check)
    }

    fn take_history(&mut self, check: CacheCheck) -> Option<Box<History>> {
        self.cached_output(check)?;
        self.previous.as_mut()?.history.take()
    }

    fn begin_update(mut self, diagnostics: &Diagnostics) -> CacheAccess<'a> {
        match self.lock_if_unchanged() {
            Ok(Some(locks)) => CacheAccess::Render(Some(CacheUpdate {
                hook: self.hook,
                version: self.version,
                transcript_mtime: self.transcript_mtime,
                as_of: None,
                locks,
            })),
            Ok(None) => CacheAccess::Render(None),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => self
                .take_history(CacheCheck::WriterBusy)
                .map_or(CacheAccess::Render(None), CacheAccess::Reuse),
            Err(error) => {
                cache_error(diagnostics, &self.path, error);
                CacheAccess::Render(None)
            }
        }
    }

    fn lock_if_unchanged(&self) -> io::Result<Option<Locks>> {
        let writer = Writer::try_cache(&self.path)?;
        let mut locks = Locks {
            writer,
            legacy: None,
        };
        let current = match locks.writer.try_lock_current() {
            Ok(mut file) => {
                let current = read_cache_file(&mut file)?;
                locks.legacy = Some(file);
                current
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok((current == self.previous).then_some(locks))
    }
}

fn read_cache_path(path: &Path) -> io::Result<Option<StatuslineCache>> {
    match open_for_read(path) {
        Ok(mut file) => read_cache_file(&mut file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_cache_file(file: &mut impl io::Read) -> io::Result<Option<StatuslineCache>> {
    let bytes = ccusage_core::bounded::read_bounded_bytes(file, MAX_CACHE_BYTES as u64)?;
    Ok(bytes.and_then(|data| decode_json::<StatuslineCache>(&data).ok()))
}

fn ensure_directory(parent: &Path) -> io::Result<fs::Metadata> {
    let meta = match fs::symlink_metadata(parent) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            if let Err(error) = builder.create(parent)
                && error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(error);
            }
            fs::symlink_metadata(parent)?
        }
        result => result?,
    };
    if !meta.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(meta)
}

fn cache_directory() -> io::Result<PathBuf> {
    let parent = env::temp_dir().join("ccusage-semaphore");
    #[cfg(not(unix))]
    ensure_directory(&parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let meta = ensure_directory(&parent)?;
        let owner = rustix::process::geteuid().as_raw();
        if meta.uid() != owner || meta.mode() & 0o022 != 0 {
            // NOTE(2026-12-25): Old entries and open writer handles survive a permission change. A fresh directory isolates the upgraded cache.
            let private = parent.with_file_name(format!("ccusage-semaphore-{owner}"));
            let checked = ensure_directory(&private)?;
            if checked.uid() != owner || checked.mode() & 0o077 != 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            return Ok(private);
        }
        if meta.mode() & 0o077 != 0 {
            let directory = fs::File::open(&parent)?;
            let opened = directory.metadata()?;
            if !opened.is_dir()
                || opened.uid() != owner
                || (opened.dev(), opened.ino()) != (meta.dev(), meta.ino())
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            directory.set_permissions(fs::Permissions::from_mode(opened.mode() & 0o700))?;
        }
    }
    Ok(parent)
}

pub(super) fn access<'a>(
    hook: &'a StatuslineHook,
    args: &StatuslineArgs,
    diagnostics: &Diagnostics,
    key: Option<[u8; 32]>,
    now: TimestampMs,
) -> CacheAccess<'a> {
    let Some(key) = key else {
        return CacheAccess::Render(None);
    };
    if !args.cache || !session::session_name(hook.session_id.as_bytes()) {
        return CacheAccess::Render(None);
    }
    #[cfg(windows)]
    if session::windows_device(&hook.session_id) {
        return CacheAccess::Render(None);
    }
    let dir = match cache_directory() {
        Ok(dir) => dir,
        Err(error) => {
            cache_error(
                diagnostics,
                &env::temp_dir().join("ccusage-semaphore"),
                error,
            );
            return CacheAccess::Render(None);
        }
    };
    let path = dir.join(format!("{}.lock", hook.session_id));
    let previous = match read_cache_path(&path) {
        Ok(previous) => previous,
        Err(error) => {
            cache_error(diagnostics, &path, error);
            return CacheAccess::Render(None);
        }
    };
    let metadata = fs::metadata(&hook.transcript_path).ok();
    let mut cache = CacheFile {
        previous,
        path,
        hook,
        version: metadata.as_ref().map(TranscriptVersion::from),
        transcript_mtime: metadata.as_ref().and_then(transcript_mtime),
    };
    let compatible = cache
        .previous
        .as_ref()
        .and_then(|entry| entry.history.as_deref())
        .is_some_and(|history| history.reusable(&key, now));
    if compatible
        && let Some(history) = cache.take_history(CacheCheck::Interval(args.refresh_interval))
    {
        return CacheAccess::Reuse(history);
    }
    let access = cache.begin_update(diagnostics);
    if !compatible && matches!(access, CacheAccess::Reuse(_)) {
        CacheAccess::Render(None)
    } else {
        access
    }
}

fn cache_error(diagnostics: &Diagnostics, path: &Path, error: io::Error) {
    diagnostics.debug_note(
        path,
        format!("claude: statusline cache unavailable ({})", error.kind()),
    );
}

struct Locks {
    legacy: Option<LockedReader>,
    writer: Writer,
}

pub(super) struct CacheUpdate<'a> {
    hook: &'a StatuslineHook,
    version: Option<TranscriptVersion>,
    transcript_mtime: Option<(i64, u32)>,
    as_of: Option<u64>,
    locks: Locks,
}

impl<'a> CacheUpdate<'a> {
    #[cfg(all(test, unix))]
    pub(super) fn for_fixture(path: PathBuf, hook: &'a StatuslineHook) -> Option<Self> {
        let metadata = fs::metadata(&hook.transcript_path).ok()?;
        let cache = CacheFile {
            path,
            hook,
            version: Some(TranscriptVersion::from(&metadata)),
            transcript_mtime: transcript_mtime(&metadata),
            previous: None,
        };
        match cache.begin_update(&Diagnostics::new("claude")) {
            CacheAccess::Render(update) => update,
            CacheAccess::Reuse(_) => None,
        }
    }

    #[cfg(unix)]
    pub(super) fn reuse_within<T>(
        &mut self,
        observed: u64,
        interval: u64,
        load: impl FnOnce(&Self) -> Option<T>,
    ) -> Option<T> {
        if !matches!(
            decide(
                true,
                observed,
                now_millis(),
                CacheCheck::Interval(interval),
                false,
                false,
                None
            ),
            CacheDecision::Reuse,
        ) {
            return None;
        }
        let value = load(self)?;
        // NOTE(2026-12-26): Replays reread only the live files. Starting a new interval here could postpone the next full scan indefinitely.
        self.as_of = Some(observed);
        Some(value)
    }

    #[cfg(unix)]
    pub(super) fn tracks(&self, path: &Path, metadata: &fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        path == Path::new(&self.hook.transcript_path)
            || self
                .version
                .is_some_and(|v| v.device == metadata.dev() && v.inode == metadata.ino())
    }

    #[cfg(unix)]
    pub(super) fn archive_path(&self) -> PathBuf {
        self.locks
            .writer
            .path()
            .with_file_name(".claude-history-v1.bin")
    }

    pub(super) fn complete(
        mut self,
        statusline: String,
        history: Option<Box<History>>,
        diagnostics: &Diagnostics,
    ) {
        let mut entry = StatuslineCache::completed(
            self.hook,
            statusline,
            self.transcript_mtime,
            self.as_of.unwrap_or_else(now_millis),
        );
        entry.version = self.version;
        entry.history = history;
        if let Err(error) = self.locks.publish(&entry) {
            cache_error(diagnostics, self.locks.writer.path(), error);
        }
    }
}

impl Locks {
    fn publish(&mut self, entry: &StatuslineCache) -> io::Result<()> {
        let bytes = serde_json::to_vec(entry)?;
        if bytes.len() > MAX_CACHE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "statusline cache entry exceeds the size limit",
            ));
        }
        // NOTE(2026-12-25, #2839): Windows filesystems without POSIX rename semantics cannot replace an open target. The separate writer lock still serializes publishers.
        #[cfg(windows)]
        drop(self.legacy.take());
        self.writer.handle(Replace(&bytes))
    }
}

fn transcript_mtime(metadata: &fs::Metadata) -> Option<(i64, u32)> {
    let modified = metadata.modified().ok()?;
    let nanos = jiff::Timestamp::try_from(modified).ok()?.as_nanosecond();
    let millis = nanos.div_euclid(1_000_000).try_into().ok()?;
    let subms_nanos = nanos.rem_euclid(1_000_000).try_into().ok()?;
    Some((millis, subms_nanos))
}

pub(super) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

fn format_cache_date(millis: u64) -> String {
    format_rfc3339_millis(TimestampMs::from_millis(
        i64::try_from(millis).unwrap_or(i64::MAX),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use CacheCheck::Interval;
    use ccusage_test_support::Fixture;

    fn hook() -> StatuslineHook {
        serde_json::from_str(
            r#"{"session_id":"session","transcript_path":"session.jsonl","model":{"display_name":"Claude"}}"#,
        ).unwrap()
    }

    fn read_cache<'a>(path: &Path, hook: &'a StatuslineHook) -> CacheFile<'a> {
        CacheFile {
            path: path.to_owned(),
            hook,
            version: None,
            transcript_mtime: Some((20, 200)),
            previous: super::read_cache_path(path).ok().flatten(),
        }
    }

    #[test]
    fn an_interrupted_update_keeps_the_timestamp_of_the_output_it_carries() {
        let fixture = Fixture::new();
        let path = fixture.path("session.lock");
        let hook = hook();
        let mut first =
            StatuslineCache::completed(&hook, "first".to_string(), Some((20, 100)), 1000);
        first.history = Some(Box::new(History {
            key: Some([1; 32]),
            session: None,
            today: "$1.00".to_owned(),
            block: None,
            context: None,
        }));
        fs::write(&path, serde_json::to_vec(&first).unwrap()).unwrap();
        let cache = read_cache(&path, &hook);
        let mut different = self::hook();
        different.transcript_path = "other.jsonl".to_string();
        let mut foreign = read_cache(&path, &different);
        foreign.transcript_mtime = Some((20, 100));
        assert!(foreign.cached_output(Interval(u64::MAX)).is_none());
        let diagnostics = Diagnostics::new("claude");
        let CacheAccess::Render(Some(update)) = cache.begin_update(&diagnostics) else {
            panic!("first writer must acquire the update");
        };
        assert!(matches!(
            foreign.begin_update(&diagnostics),
            CacheAccess::Render(None)
        ));
        let mut same = read_cache(&path, &hook);
        same.transcript_mtime = Some((20, 100));
        assert!(
            matches!(same.begin_update(&diagnostics), CacheAccess::Reuse(history) if history.today == "$1.00")
        );
        let newer = read_cache(&path, &hook);
        let mut replaced = read_cache(&path, &hook);
        replaced.transcript_mtime = Some((20, 100));
        replaced.version = Some(TranscriptVersion::from(&fs::metadata(&path).unwrap()));
        let mut removed = read_cache(&path, &hook);
        removed.transcript_mtime = None;
        for changed in [newer, replaced, removed] {
            assert!(changed.cached_output(Interval(u64::MAX)).is_none());
            assert!(matches!(
                changed.begin_update(&diagnostics),
                CacheAccess::Render(None)
            ));
        }
        drop(update);
        assert_eq!(
            fs::read(&path).unwrap(),
            serde_json::to_vec(&first).unwrap()
        );
        let saved = super::read_cache_path(&path).unwrap().unwrap();
        assert_eq!(
            cached_statusline_output(&saved, Some((20, 200)), 1001, Interval(600)),
            None
        );
    }

    #[test]
    fn a_millisecond_only_cache_entry_needs_one_refresh_even_at_an_exact_millisecond() {
        let old: StatuslineCache = serde_json::from_str(
            r#"{"date":"","lastOutput":"old","lastUpdateTime":1000,"transcriptPath":"session.jsonl","transcriptMtime":20}"#,
        )
        .unwrap();
        let mtime = Some((20, 0));
        assert_eq!(
            cached_statusline_output(&old, mtime, 1001, Interval(600)),
            None
        );
        assert_eq!(
            cached_statusline_output(&old, None, 1001, Interval(600)),
            None
        );
        let new = StatuslineCache::completed(&hook(), "new".to_string(), mtime, 1001);
        assert_eq!(
            cached_statusline_output(&new, mtime, 1002, Interval(600)),
            Some("new")
        );
    }

    #[test]
    fn a_writer_cannot_be_redirected_to_a_different_cache() {
        let fixture = Fixture::new();
        let path = fixture.path("first.lock");
        let other = fixture.write_file("second.lock", "keep");
        let hook = hook();
        let mut locks = read_cache(&path, &hook)
            .lock_if_unchanged()
            .unwrap()
            .unwrap();
        let fresh = StatuslineCache::completed(&hook, "fresh".to_owned(), None, 1200);
        locks.publish(&fresh).unwrap();
        assert_eq!(fs::read(&other).unwrap(), b"keep");
        assert_eq!(read_cache(&path, &hook).previous.unwrap(), fresh);
    }

    #[test]
    fn the_writer_lock_outlives_replacement_of_the_legacy_target() {
        let fixture = Fixture::new();
        let path = fixture.path("session.lock");
        let hook = hook();
        let entry = StatuslineCache::completed(&hook, "old".to_owned(), Some((20, 100)), 1000);
        fs::write(&path, serde_json::to_vec(&entry).unwrap()).unwrap();
        let mut locks = read_cache(&path, &hook)
            .lock_if_unchanged()
            .unwrap()
            .unwrap();
        assert!(locks.legacy.is_some());
        let fresh = StatuslineCache::completed(&hook, "fresh".to_owned(), Some((20, 200)), 1200);
        locks.publish(&fresh).unwrap();
        assert_eq!(locks.legacy.is_none(), cfg!(windows));
        let writer = fs::File::options()
            .read(true)
            .write(true)
            .open(path.with_extension("writer"))
            .unwrap();
        assert!(matches!(
            writer.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        drop(locks);
        writer.try_lock().unwrap();
        assert_eq!(read_cache(&path, &hook).previous.unwrap(), fresh);
    }

    #[test]
    fn a_refresh_replaces_an_existing_entry() {
        let fixture = Fixture::new();
        let path = fixture.path("session.lock");
        let hook = hook();
        let diagnostics = Diagnostics::new("claude");
        for output in ["first", "second"] {
            let CacheAccess::Render(Some(update)) =
                read_cache(&path, &hook).begin_update(&diagnostics)
            else {
                panic!("uncontended refresh must acquire the writer lock");
            };
            update.complete(output.to_owned(), None, &diagnostics);
            assert_eq!(
                read_cache(&path, &hook).cached_output(Interval(600)),
                Some(output)
            );
        }
    }

    #[test]
    fn a_late_writer_preserves_an_update_completed_since_its_read() {
        let fixture = Fixture::new();
        let path = fixture.path("session.lock");
        let hook = hook();
        let diagnostics = Diagnostics::new("claude");
        let late = read_cache(&path, &hook);
        let CacheAccess::Render(Some(other)) = read_cache(&path, &hook).begin_update(&diagnostics)
        else {
            panic!("uncontended writer must acquire the update");
        };
        other.complete("newer".to_string(), None, &diagnostics);
        let saved = fs::read_to_string(&path).unwrap();
        assert!(matches!(
            late.begin_update(&diagnostics),
            CacheAccess::Render(None)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        assert_eq!(
            read_cache(&path, &hook).cached_output(Interval(600)),
            Some("newer")
        );
    }

    fn oversized_cache(path: &Path, hook: &StatuslineHook) {
        let entry =
            StatuslineCache::completed(hook, "old".to_owned(), Some((20, 200)), now_millis());
        let mut bytes = serde_json::to_vec(&entry).unwrap();
        bytes.resize(MAX_CACHE_BYTES, b' ');
        fs::write(path, &bytes).unwrap();
        assert_eq!(read_cache_path(path).unwrap(), Some(entry));
        bytes.push(b' ');
        fs::write(path, bytes).unwrap();
        assert!(read_cache_path(path).unwrap().is_none());
    }

    #[test]
    fn an_oversized_cache_is_replaced_by_a_refresh() {
        let fixture = Fixture::new();
        let path = fixture.path("session.lock");
        let hook = hook();
        oversized_cache(&path, &hook);
        let diagnostics = Diagnostics::new("claude");
        let cache = read_cache(&path, &hook);
        assert!(cache.previous.is_none());
        let CacheAccess::Render(Some(update)) = cache.begin_update(&diagnostics) else {
            panic!("oversized cache must allow a refresh to repair it");
        };
        update.complete("recovered".to_owned(), None, &diagnostics);
        assert!(fs::metadata(&path).unwrap().len() <= MAX_CACHE_BYTES as u64);
        assert_eq!(
            read_cache(&path, &hook).cached_output(Interval(600)),
            Some("recovered")
        );
    }

    #[test]
    fn a_late_refresh_from_an_oversized_cache_preserves_its_repair() {
        let fixture = Fixture::new();
        let path = fixture.path("session.lock");
        let hook = hook();
        oversized_cache(&path, &hook);
        let diagnostics = Diagnostics::new("claude");
        let late = read_cache(&path, &hook);
        let CacheAccess::Render(Some(repair)) = read_cache(&path, &hook).begin_update(&diagnostics)
        else {
            panic!("oversized cache must allow a refresh to repair it");
        };
        repair.complete("recovered".to_owned(), None, &diagnostics);
        let saved = fs::read(&path).unwrap();
        assert!(matches!(
            late.begin_update(&diagnostics),
            CacheAccess::Render(None)
        ));
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert_eq!(
            read_cache(&path, &hook).cached_output(Interval(600)),
            Some("recovered")
        );
    }

    #[test]
    fn an_oversized_serialized_entry_is_not_published() {
        let fixture = Fixture::new();
        let path = fixture.path("session.lock");
        let hook = hook();
        let mut locks = read_cache(&path, &hook)
            .lock_if_unchanged()
            .unwrap()
            .unwrap();
        let entry =
            StatuslineCache::completed(&hook, "x".repeat(MAX_CACHE_BYTES), Some((20, 200)), 1000);
        let error = locks.publish(&entry).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_cannot_block_cache_selection() {
        ccusage_test_support::without_fifo_peer(|| {
            let fixture = ccusage_test_support::Fixture::new();
            let path = fixture.path("pipe");
            ccusage_test_support::make_fifo(&path);
            assert!(super::read_cache_path(&path).is_err());
            let writer = ccusage_core::state_file::Writer::try_cache(&path).unwrap();
            assert!(writer.try_lock_current().is_err());
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_cache_is_refused() {
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new();
        let target = fixture.path("target");
        let path = fixture.path("session.lock");
        fs::write(&target, b"protected").unwrap();
        symlink(&target, &path).unwrap();
        assert!(super::read_cache_path(&path).is_err());

        let hook = hook();
        let diagnostics = Diagnostics::new("claude");
        assert!(matches!(
            read_cache(&path, &hook).begin_update(&diagnostics),
            CacheAccess::Render(None)
        ));
        assert_eq!(fs::read(&target).unwrap(), b"protected");
    }
}
