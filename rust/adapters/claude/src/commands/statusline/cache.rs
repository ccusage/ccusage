use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use ccusage_adapter_common::units::read_json;
use ccusage_core::{TimestampMs, format_rfc3339_millis};
use serde::{Deserialize, Serialize};

use super::{StatuslineArgs, StatuslineHook};
use decision::{CacheDecision, decide};

mod decision;

#[derive(Debug, Deserialize, Serialize)]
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
    #[serde(rename = "isUpdating", default)]
    pub(super) is_updating: bool,
    pub(super) pid: Option<u32>,
}

impl StatuslineCache {
    fn completed(
        hook: &StatuslineHook,
        last_output: String,
        transcript_mtime: Option<i64>,
        last_update_time: u64,
    ) -> Self {
        Self {
            date: format_cache_date(last_update_time),
            last_output,
            last_update_time,
            transcript_path: hook.transcript_path.clone(),
            transcript_mtime,
            is_updating: false,
            pid: None,
        }
    }

    fn updating(
        hook: &StatuslineHook,
        transcript_mtime: Option<i64>,
        previous: Option<&Self>,
    ) -> Self {
        let now = now_millis();
        Self {
            date: format_cache_date(now),
            last_output: previous
                .map(|cache| cache.last_output.clone())
                .unwrap_or_default(),
            last_update_time: previous
                .map(|cache| cache.last_update_time)
                .unwrap_or_default(),
            transcript_path: hook.transcript_path.clone(),
            transcript_mtime,
            is_updating: true,
            pid: Some(std::process::id()),
        }
    }
}

pub(super) fn cached_statusline_output(
    cache: &StatuslineCache,
    current_mtime: Option<i64>,
    now: u64,
    refresh_interval: u64,
) -> Option<&str> {
    match decide(
        !cache.last_output.is_empty(),
        cache.last_update_time,
        now,
        refresh_interval,
        cache.transcript_mtime != current_mtime,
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
    transcript_mtime: Option<i64>,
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
        let transcript_mtime = transcript_mtime_ms(Path::new(&hook.transcript_path));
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

    pub(super) fn previous_output(&self) -> Option<&str> {
        self.previous
            .as_ref()
            .map(|entry| entry.last_output.as_str())
            .filter(|output| !output.is_empty())
    }

    pub(super) fn mark_updating(&self) {
        self.write(StatuslineCache::updating(
            self.hook,
            self.transcript_mtime,
            self.previous.as_ref(),
        ));
    }

    pub(super) fn complete(self, statusline: String) {
        self.write(StatuslineCache::completed(
            self.hook,
            statusline,
            self.transcript_mtime,
            now_millis(),
        ));
    }

    pub(super) fn release(self) {
        if let Ok(mut cache) = read_json::<StatuslineCache>(&self.path) {
            cache.is_updating = false;
            cache.pid = None;
            self.write(cache);
        }
    }

    fn write(&self, cache: StatuslineCache) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec(&cache) {
            let _ = fs::write(&self.path, bytes);
        }
    }
}

fn transcript_mtime_ms(path: &Path) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let nanos = jiff::Timestamp::try_from(modified).ok()?.as_nanosecond();
    nanos.div_euclid(1_000_000).try_into().ok()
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
