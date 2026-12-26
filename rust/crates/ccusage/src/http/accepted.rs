use ccusage_effects::{Effect, Handler};

use super::{
    CACHE_ETAG_MAX_BYTES, CacheEntry,
    policy::{Change, Origin, cache_change, valid_tag},
};

struct Publication<'a> {
    etag: &'a str,
    body: &'a str,
}

impl Effect for Publication<'_> {
    type Output = ();
}

pub(super) struct RetryWithoutValidator;

pub(super) fn offer(
    cache: Option<&CacheEntry>,
    origin: Origin<&str>,
    body: &str,
    load: impl FnOnce(&str) -> bool,
) -> Result<(), RetryWithoutValidator> {
    let accepted = load(body);
    let Some(cache) = cache else {
        return Ok(());
    };
    match cache_change(origin, accepted) {
        Change::Publish(etag) => cache.handle(Publication { etag, body }),
        Change::Invalidate => cache.invalidate().map_err(|_| RetryWithoutValidator)?,
        Change::Keep => {}
    }
    Ok(())
}

impl Handler<Publication<'_>> for CacheEntry {
    fn handle(&self, Publication { etag, body }: Publication<'_>) {
        if !valid_tag(etag.as_bytes(), CACHE_ETAG_MAX_BYTES) {
            return;
        }
        if let Some(parent) = self.path.parent()
            && std::fs::create_dir_all(parent).is_err()
        {
            return;
        }
        let _ = ccusage_core::write_atomically(&self.path, format!("{etag}\n{body}").as_bytes());
    }
}

#[cfg(test)]
impl CacheEntry {
    pub(super) fn seed(&self, etag: &str, body: &str) {
        self.handle(Publication { etag, body });
    }
}
