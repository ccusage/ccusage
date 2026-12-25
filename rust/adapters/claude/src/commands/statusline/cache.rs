use std::{
    env, fs,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use ccusage_adapter_common::units::{decode_json, read_json};
use ccusage_core::{Diagnostics, TimestampMs, format_rfc3339_millis};
use serde::{Deserialize, Serialize};

use super::{StatuslineArgs, StatuslineHook};
use decision::{CacheDecision, decide};

mod decision;

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct StatuslineCache {
    pub(super) date: String,
    #[serde(rename = "lastOutput")]
    pub(super) last_output: String,
    #[serde(rename = "lastUpdateTime")]
    pub(super) last_update_time: u64,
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
    refresh_interval: u64,
) -> Option<&str> {
    match decide(
        !cache.last_output.is_empty(),
        cache.last_update_time,
        now,
        refresh_interval,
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

pub(super) struct CacheFile<'a> {
    path: PathBuf,
    hook: &'a StatuslineHook,
    transcript_mtime: Option<(i64, u32)>,
    previous: Option<StatuslineCache>,
}

impl<'a> CacheFile<'a> {
    pub(super) fn open(hook: &'a StatuslineHook, args: &StatuslineArgs) -> Option<Self> {
        if !args.cache {
            return None;
        }
        let path = env::temp_dir()
            .join("ccusage-semaphore")
            .join(format!("{}.lock", hook.session_id));
        let transcript_mtime = transcript_mtime(Path::new(&hook.transcript_path));
        Some(Self {
            previous: read_json(&path).ok(),
            path,
            hook,
            transcript_mtime,
        })
    }

    pub(super) fn cached_output(&self, refresh_interval: u64) -> Option<&str> {
        cached_statusline_output(
            self.previous.as_ref()?,
            self.transcript_mtime,
            now_millis(),
            refresh_interval,
        )
    }

    pub(super) fn begin_update(mut self, diagnostics: &Diagnostics) -> Option<CacheUpdate<'a>> {
        let mut file = match self.lock_if_unchanged() {
            Ok(file) => file?,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return None,
            Err(error) => {
                self.write_error(diagnostics, error);
                return None;
            }
        };
        let mut marker = self
            .previous
            .take()
            .unwrap_or_else(|| StatuslineCache::completed(self.hook, String::new(), None, 0));
        marker.date = format_cache_date(now_millis());
        marker.is_updating = true;
        marker.pid = Some(std::process::id());
        if let Err(error) = write(&mut file, &marker) {
            self.write_error(diagnostics, error);
            return None;
        }
        Some(CacheUpdate { file, cache: self })
    }

    fn lock_if_unchanged(&self) -> io::Result<Option<fs::File>> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&self.path)?;
        file.try_lock()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let current = decode_json::<StatuslineCache>(&bytes).ok();
        Ok((current == self.previous).then_some(file))
    }

    fn write_error(&self, diagnostics: &Diagnostics, error: io::Error) {
        diagnostics.debug_note(
            &self.path,
            format!(
                "claude: could not write statusline cache ({})",
                error.kind()
            ),
        );
    }
}

pub(super) struct CacheUpdate<'a> {
    file: fs::File,
    cache: CacheFile<'a>,
}

impl CacheUpdate<'_> {
    pub(super) fn complete(mut self, statusline: String, diagnostics: &Diagnostics) {
        let entry = StatuslineCache::completed(
            self.cache.hook,
            statusline,
            self.cache.transcript_mtime,
            now_millis(),
        );
        if let Err(error) = write(&mut self.file, &entry) {
            self.cache.write_error(diagnostics, error);
        }
    }
}

fn write(file: &mut fs::File, entry: &StatuslineCache) -> io::Result<()> {
    let bytes = serde_json::to_vec(entry)?;
    file.rewind()?;
    file.set_len(0)?;
    file.write_all(&bytes)
}

fn transcript_mtime(path: &Path) -> Option<(i64, u32)> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let nanos = jiff::Timestamp::try_from(modified).ok()?.as_nanosecond();
    let millis = nanos.div_euclid(1_000_000).try_into().ok()?;
    let subms_nanos = nanos.rem_euclid(1_000_000).try_into().ok()?;
    Some((millis, subms_nanos))
}

fn now_millis() -> u64 {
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
            transcript_mtime: Some((20, 200)),
            previous: read_json(path).ok(),
        }
    }

    #[test]
    fn an_interrupted_update_keeps_the_timestamp_of_the_output_it_carries() {
        let fixture = Fixture::new();
        let path = fixture.path("session.lock");
        let hook = hook();
        let first = StatuslineCache::completed(&hook, "first".to_string(), Some((20, 100)), 1000);
        fs::write(&path, serde_json::to_vec(&first).unwrap()).unwrap();
        let cache = read_cache(&path, &hook);
        let update = cache.begin_update(&Diagnostics::new("claude")).unwrap();
        drop(update);
        let mut marker: StatuslineCache = read_json(&path).unwrap();
        marker.pid = Some(0);
        assert_eq!(
            cached_statusline_output(&marker, Some((20, 200)), 1001, 600),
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
        assert_eq!(cached_statusline_output(&old, mtime, 1001, 600), None);
        assert_eq!(cached_statusline_output(&old, None, 1001, 600), None);
        let new = StatuslineCache::completed(&hook(), "new".to_string(), mtime, 1001);
        assert_eq!(
            cached_statusline_output(&new, mtime, 1002, 600),
            Some("new")
        );
    }

    #[test]
    fn a_late_writer_preserves_an_update_completed_since_its_read() {
        let fixture = Fixture::new();
        let path = fixture.path("session.lock");
        let hook = hook();
        let diagnostics = Diagnostics::new("claude");
        let late = read_cache(&path, &hook);
        let other = read_cache(&path, &hook).begin_update(&diagnostics).unwrap();
        other.complete("newer".to_string(), &diagnostics);
        let saved = fs::read_to_string(&path).unwrap();
        assert!(late.begin_update(&diagnostics).is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        assert_eq!(read_cache(&path, &hook).cached_output(600), Some("newer"));
    }
}
