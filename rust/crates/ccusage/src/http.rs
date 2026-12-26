use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use ccusage_cli::environment::Environment;
use ccusage_core::pricing::FetchCatalogue;
use ccusage_effects::Handler;

mod accepted;
mod policy;
mod tls;

use policy::{Origin, Response, response as plan_response, valid_tag};

const PRICING_FETCH_TIMEOUT_SECONDS: u64 = 10;
const PRICING_FETCH_MAX_BYTES: u64 = 64 * 1024 * 1024;
const CACHE_ETAG_MAX_BYTES: u64 = 4096;
const CACHE_FILE_MAX_BYTES: u64 = PRICING_FETCH_MAX_BYTES + CACHE_ETAG_MAX_BYTES + 1;

pub(crate) struct Catalogues;

impl Handler<FetchCatalogue<'_>> for Catalogues {
    fn handle(&self, mut fetch: FetchCatalogue<'_>) -> io::Result<()> {
        let cache_dir = default_cache_dir();
        let agent = http_agent(
            Duration::from_secs(PRICING_FETCH_TIMEOUT_SECONDS),
            tls::pricing_config()?,
        );
        fetch_json_with_cache_dir_with_agent(
            fetch.request().url(),
            cache_dir.as_deref(),
            |body| fetch.load(body),
            &agent,
        )
    }
}

pub(crate) struct Telemetry;

impl Handler<crate::telemetry::ApprovedPing> for Telemetry {
    fn handle(&self, ping: crate::telemetry::ApprovedPing) -> io::Result<()> {
        let url = crate::telemetry::ENDPOINT.ok_or(io::ErrorKind::NotConnected)?;
        let body = serde_json::to_vec(&ping.into_payload())?;
        let status = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(3)))
            .max_redirects(0)
            .tls_config(tls::telemetry_config())
            .build()
            .new_agent()
            .post(url)
            .header("content-type", "application/json")
            .send(body)
            .map_err(|error| io::Error::other(error.to_string()))?
            .status()
            .as_u16();
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(io::Error::other(format!("HTTP {status}")))
        }
    }
}

fn default_cache_dir() -> Option<PathBuf> {
    cache_dir_under(
        Environment::current()
            .var_os("XDG_CACHE_HOME")
            .map(PathBuf::from),
        ccusage_core::cli::home::home_dir(),
    )
}

fn cache_dir_under(xdg_cache_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg_cache_home
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.filter(|path| path.is_absolute())
                .map(|home| home.join(".cache"))
        })
        .map(|base| base.join("ccusage").join("http-cache"))
}

fn fetch_json_with_cache_dir_with_agent(
    url: &str,
    cache_dir: Option<&Path>,
    mut load: impl FnMut(&str) -> bool,
    agent: &ureq::Agent,
) -> io::Result<()> {
    let cache = cache_dir.map(|dir| CacheEntry::for_url(dir, url));
    let mut cached = cache.as_ref().and_then(CacheEntry::read);

    // NOTE(2026-12-25, #2845): If a stale entry cannot be removed, a later invocation would send the same validator. Only the first request has a validator, so a second 304 always fails.
    loop {
        let mut request = agent.get(url);
        if let Some(cached) = cached.as_ref() {
            request = request.header("if-none-match", &cached.etag);
        }
        let mut response = request
            .call()
            .map_err(|error| io::Error::other(error.to_string()))?;
        let status = response.status().as_u16();
        let declared = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        let matches_validator = !response.headers().contains_key("etag")
            || cached.as_ref().is_some_and(|entry| {
                single_tag(response.headers())
                    .is_some_and(|tag| opaque_tag(tag) == opaque_tag(&entry.etag))
            });
        let (body, origin) = match plan_response(
            status,
            cached.take(),
            matches_validator,
            declared,
            PRICING_FETCH_MAX_BYTES,
        ) {
            Response::Cached(entry) => (entry.body, Origin::Revalidated),
            Response::Conflict => {
                if cache
                    .as_ref()
                    .is_some_and(|entry| entry.invalidate().is_err())
                {
                    continue;
                }
                return Err(io::Error::other("HTTP 304 with a different entity tag"));
            }
            Response::Download => {
                let body = read_bounded_body(
                    response.body_mut().with_config().reader(),
                    PRICING_FETCH_MAX_BYTES,
                )
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
                (body, Origin::Downloaded(single_tag(response.headers())))
            }
            Response::NoValidator => {
                return Err(io::Error::other("HTTP 304 without a cached body"));
            }
            Response::TooLarge => {
                return Err(io::Error::other(format!(
                    "response body over {PRICING_FETCH_MAX_BYTES} bytes"
                )));
            }
            Response::Reject(code) => return Err(io::Error::other(format!("HTTP {code}"))),
        };

        match accepted::offer(cache.as_ref(), origin, &body, &mut load) {
            Ok(()) => return Ok(()),
            Err(accepted::RetryWithoutValidator) => continue,
        }
    }
}

fn single_tag(headers: &ureq::http::HeaderMap) -> Option<&str> {
    let mut tags = headers.get_all("etag").iter();
    let tag = tags.next()?.to_str().ok()?;
    (tags.next().is_none() && valid_tag(tag.as_bytes(), CACHE_ETAG_MAX_BYTES)).then_some(tag)
}

fn opaque_tag(tag: &str) -> &str {
    tag.strip_prefix("W/").unwrap_or(tag)
}

fn http_agent(timeout: Duration, tls_config: ureq::tls::TlsConfig) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .tls_config(tls_config)
        .build()
        .new_agent()
}

fn read_bounded_body(reader: impl Read, max_bytes: u64) -> io::Result<String> {
    ccusage_core::bounded::read_bounded_string(reader, max_bytes)?
        .ok_or_else(|| io::Error::other(format!("response body over {max_bytes} bytes")))
}

struct CacheEntry {
    path: PathBuf,
}

struct CachedResponse {
    etag: String,
    body: String,
}

impl CacheEntry {
    fn for_url(dir: &Path, url: &str) -> Self {
        Self {
            path: dir.join(format!("{}.cache", cache_file_stem(url))),
        }
    }

    fn read(&self) -> Option<CachedResponse> {
        let raw = ccusage_core::bounded::read_bounded_string(
            ccusage_core::state_file::open_for_read(&self.path).ok()?,
            CACHE_FILE_MAX_BYTES,
        )
        .ok()??;
        let (etag, body) = raw.split_once('\n')?;
        if body.len() as u64 > PRICING_FETCH_MAX_BYTES {
            return None;
        }
        if !valid_tag(etag.as_bytes(), CACHE_ETAG_MAX_BYTES) {
            return None;
        }
        Some(CachedResponse {
            etag: etag.to_string(),
            body: body.to_string(),
        })
    }

    fn invalidate(&self) -> io::Result<()> {
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

fn cache_file_stem(url: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let name: String = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .take(80)
        .collect();
    format!("{name}-{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::{
        CacheEntry, PRICING_FETCH_MAX_BYTES, PRICING_FETCH_TIMEOUT_SECONDS, cache_dir_under,
        cache_file_stem, fetch_json_with_cache_dir_with_agent, read_bounded_body,
    };
    use ccusage_cli::environment::Environment;
    use ccusage_test_support::{Fixture, read_fixture_dir};
    use rustls::{
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _},
        sign::{CertifiedKey, SingleCertAndKey},
    };
    use std::{
        fs,
        io::{self, Cursor, Read, Write as _},
        net::{TcpListener, TcpStream},
        path::{Path, PathBuf},
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };

    const CACHED_BODY: &str = r#"{"cached":true}"#;
    const FRESH_BODY: &str = r#"{"fresh":true}"#;
    const TEST_CA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tls/ca.pem");
    // NOTE(2026-12-20, #2743): The test fixtures are issued on 2019-06-01 with a long validity so they do not expire and stay compliant with Apple's 825-day cap for certificates issued after 2019-07-01. macOS checks the issuer on the untrusted-CA test instead of rejecting the leaf as not standards compliant.
    const TEST_SERVER_CERT: &[u8] = include_bytes!("../tests/fixtures/tls/server.pem");
    const TEST_SERVER_KEY: &[u8] = include_bytes!("../tests/fixtures/tls/server-key.pem");

    fn fetch(url: &str, dir: &Path, accept: bool) -> (io::Result<()>, Vec<String>) {
        fetch_in(
            &Environment::with_vars([("SSL_CERT_FILE", None)]),
            url,
            dir,
            accept,
        )
    }

    fn fetch_in(
        environment: &Environment,
        url: &str,
        dir: &Path,
        accept: bool,
    ) -> (io::Result<()>, Vec<String>) {
        let mut bodies = Vec::new();
        let result = environment.run(|| {
            let agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(PRICING_FETCH_TIMEOUT_SECONDS)))
                .tls_config(super::tls::pricing_config()?)
                .proxy(None)
                .build()
                .new_agent();
            fetch_json_with_cache_dir_with_agent(
                url,
                Some(dir),
                |body| {
                    bodies.push(body.to_string());
                    accept
                },
                &agent,
            )
        });
        (result, bodies)
    }

    fn accept_with_timeout(listener: &TcpListener) -> io::Result<TcpStream> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    return Ok(stream);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "timed out waiting for test request",
                        ));
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn read_request(stream: &mut TcpStream) -> io::Result<String> {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        read_request_head(stream)
    }

    fn read_request_head(stream: &mut impl Read) -> io::Result<String> {
        let mut request = Vec::new();
        let mut byte = [0u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte)? == 0 {
                break;
            }
            request.push(byte[0]);
        }
        Ok(String::from_utf8_lossy_owned(request))
    }

    fn serve_responses(
        responses: Vec<String>,
    ) -> (String, thread::JoinHandle<io::Result<Vec<String>>>) {
        serve_with_first_request(responses, |_| {})
    }

    fn serve_with_first_request(
        responses: Vec<String>,
        on_first_request: impl FnOnce(&str) + Send + 'static,
    ) -> (String, thread::JoinHandle<io::Result<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        listener
            .set_nonblocking(true)
            .expect("make test server nonblocking");
        let url = format!(
            "http://{}/pricing.json",
            listener.local_addr().expect("test server address")
        );
        let first_url = url.clone();
        let handle = ccusage_core::parallel::spawn_worker(move || {
            let mut on_first_request = Some(on_first_request);
            let mut requests = Vec::new();
            for response in responses {
                let mut stream = accept_with_timeout(&listener)?;
                requests.push(read_request(&mut stream)?);
                if let Some(hook) = on_first_request.take() {
                    hook(&first_url);
                }
                stream.write_all(response.as_bytes())?;
            }
            Ok(requests)
        });
        (url, handle)
    }

    fn serve_tls_response(response: String) -> (String, thread::JoinHandle<io::Result<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        listener
            .set_nonblocking(true)
            .expect("make test server nonblocking");
        let url = format!(
            "https://{}/pricing.json",
            listener.local_addr().expect("test server address")
        );
        let certificate =
            CertificateDer::from_pem_slice(TEST_SERVER_CERT).expect("test server certificate");
        let key = PrivateKeyDer::from_pem_slice(TEST_SERVER_KEY).expect("test server key");
        let signing_key =
            rustls::crypto::ring::sign::any_ecdsa_type(&key).expect("test server signing key");
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(super::tls::provider()))
            .with_safe_default_protocol_versions()
            .expect("test server protocol versions")
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(SingleCertAndKey::from(CertifiedKey::new(
                vec![certificate],
                signing_key,
            ))));
        let handle = ccusage_core::parallel::spawn_worker(move || {
            let stream = accept_with_timeout(&listener)?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let connection =
                rustls::ServerConnection::new(Arc::new(config)).map_err(io::Error::other)?;
            let mut tls = rustls::StreamOwned::new(connection, stream);
            let request = read_request_head(&mut tls)?;
            tls.write_all(response.as_bytes())?;
            tls.conn.send_close_notify();
            tls.flush()?;
            Ok(request)
        });
        (url, handle)
    }

    fn close_after_request() -> (String, thread::JoinHandle<io::Result<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        listener
            .set_nonblocking(true)
            .expect("make test server nonblocking");
        let url = format!(
            "http://{}/pricing.json",
            listener.local_addr().expect("test server address")
        );
        let handle = ccusage_core::parallel::spawn_worker(move || {
            let mut stream = accept_with_timeout(&listener)?;
            read_request(&mut stream)
        });
        (url, handle)
    }

    fn ok_response(etag: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\netag: {etag}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len(),
        )
    }

    fn not_modified_response() -> String {
        "HTTP/1.1 304 Not Modified\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
    }

    #[test]
    fn only_the_accepted_download_replaces_the_cached_pair() {
        let fixture = Fixture::new();
        let dir = fixture.path("http-cache");
        let (url, server) = serve_responses(vec![
            ok_response("\"first\"", FRESH_BODY),
            ok_response("\"second\"", CACHED_BODY),
            ok_response("*", CACHED_BODY),
            not_modified_response(),
        ]);
        let entry = CacheEntry::for_url(&dir, &url);
        for (accept, expected) in [
            (true, FRESH_BODY),
            (false, CACHED_BODY),
            (true, CACHED_BODY),
            (true, FRESH_BODY),
        ] {
            let (result, bodies) = fetch(&url, &dir, accept);
            result.unwrap();
            assert_eq!(bodies, [expected]);
            let cached = entry.read().unwrap();
            assert_eq!(cached.etag, "\"first\"");
            assert_eq!(cached.body, FRESH_BODY);
        }
        let requests = server.join().unwrap().unwrap();
        assert!(
            requests[3]
                .to_ascii_lowercase()
                .contains("if-none-match: \"first\"")
        );
    }

    fn unique_test_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "ccusage-http-cache-test-{label}-{}",
            std::process::id()
        ))
    }

    #[test]
    fn cache_round_trips_etag_and_body_without_validating_until_revalidation() {
        let dir = unique_test_dir("round-trip");
        let _ = fs::remove_dir_all(&dir);
        let entry = CacheEntry::for_url(&dir, "https://example.com/pricing.json");

        assert!(entry.read().is_none());
        entry.seed("\"abc123\"", "{}");
        let cached = entry.read().expect("cache entry after write");
        assert_eq!(cached.etag, "\"abc123\"");
        assert_eq!(cached.body, "{}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_read_rejects_unusable_etag_or_truncated_entry() {
        let dir = unique_test_dir("bad-etag");
        let _ = fs::remove_dir_all(&dir);
        let entry = CacheEntry::for_url(&dir, "https://example.com/pricing.json");

        entry.seed("\"ok\"", "{}");
        fs::write(&entry.path, "   \nbody").expect("overwrite cache");
        assert!(entry.read().is_none(), "blank etag must not revalidate");
        fs::write(&entry.path, "etag\rwith-cr\nbody").expect("overwrite cache");
        assert!(
            entry.read().is_none(),
            "control characters must not reach a header value"
        );
        fs::write(&entry.path, "etag-without-newline").expect("overwrite cache");
        assert!(entry.read().is_none(), "a truncated entry must not be used");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_read_rejects_body_over_the_pricing_limit_after_the_etag() {
        let dir = unique_test_dir("oversized-body");
        let _ = fs::remove_dir_all(&dir);
        let entry = CacheEntry::for_url(&dir, "https://example.com/pricing.json");

        entry.seed("\"tag\"", "small body");
        let body = "x".repeat((PRICING_FETCH_MAX_BYTES + 1) as usize);
        fs::write(&entry.path, format!("\"tag\"\n{body}")).expect("overwrite cache");

        assert!(
            entry.read().is_none(),
            "the body limit must not include the ETag allowance"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn cache_read_rejects_a_fifo_without_waiting_for_a_writer() {
        let fixture = Fixture::new();
        let path = fixture.path("http-cache/entry.cache");
        ccusage_test_support::make_fifo(&path);
        let entry = CacheEntry { path };

        ccusage_test_support::without_fifo_peer(move || assert!(entry.read().is_none()));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_cache_entry_neither_supplies_a_validator_nor_receives_the_update() {
        let fixture = Fixture::new();
        let target = fixture.write_file("unrelated", "\"old\"\nold");
        let path = fixture.path("entry");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let entry = CacheEntry { path };
        assert!(entry.read().is_none());
        entry.seed("\"new\"", "fresh");
        assert_eq!(fs::read_to_string(&target).unwrap(), "\"old\"\nold");
        let fresh = entry.read().unwrap();
        assert_eq!(fresh.etag, "\"new\"");
        assert_eq!(fresh.body, "fresh");
    }

    #[test]
    fn cache_writes_replace_the_pair_atomically_and_leave_no_temporary_files() {
        let fixture = Fixture::new();
        let dir = fixture.path("http-cache");
        let url = "https://example.com/pricing.json";
        let pairs = Vec::from_fn(8, |index| {
            (
                format!("\"etag-{index}\""),
                format!("body-{index}\nwith-newlines"),
            )
        });
        let handles: Vec<_> = pairs
            .iter()
            .cloned()
            .map(|(etag, body)| {
                let dir = dir.clone();
                let url = url.to_string();
                ccusage_core::parallel::spawn_worker(move || {
                    CacheEntry::for_url(&dir, &url).seed(&etag, &body)
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("cache writer");
        }

        let entry = CacheEntry::for_url(&dir, url);
        let cached = entry.read().expect("cache entry after concurrent writes");
        assert!(
            pairs
                .iter()
                .any(|(etag, body)| cached.etag == *etag && cached.body == *body),
            "read a torn cache pair: {:?}",
            (cached.etag, cached.body)
        );
        let leftovers: Vec<_> = read_fixture_dir(&dir)
            .expect("open HTTP cache directory")
            .map(|result| result.expect("read HTTP cache directory entry").path())
            .filter(|path| *path != entry.path)
            .collect();
        assert!(
            leftovers.is_empty(),
            "leftover temporary files: {leftovers:?}"
        );
    }

    #[test]
    fn validator_bounds_include_both_quotes_and_the_weak_prefix() {
        for tag in [r#""""#, r#""!#~""#, r#"W/"a,b""#] {
            assert!(super::valid_tag(tag.as_bytes(), tag.len() as u64));
            assert!(!super::valid_tag(tag.as_bytes(), tag.len() as u64 - 1));
        }
        for tag in [
            "",
            "W/",
            "w/\"a\"",
            "\"a b\"",
            "\"a\x7f\"",
            "\"a\rb\"",
            "\"a\"b\"",
        ] {
            assert!(!super::valid_tag(tag.as_bytes(), 100));
        }
    }

    #[test]
    fn wildcard_or_multiple_tags_cannot_revalidate_a_cached_price() {
        let fixture = Fixture::new();
        let dir = fixture.create_dir_all("http-cache");
        for malformed in ["*", "\"prior\", \"other\"", "W/weak", "unquoted"] {
            let (url, server) = serve_responses(vec![not_modified_response()]);
            let entry = CacheEntry::for_url(&dir, &url);
            fs::write(&entry.path, format!("{malformed}\n{CACHED_BODY}")).unwrap();

            let (result, bodies) = fetch(&url, &dir, true);
            let requests = server.join().unwrap().unwrap();
            assert!(bodies.is_empty(), "revalidated {malformed} as {bodies:?}");
            assert!(result.is_err());
            assert!(!requests[0].to_ascii_lowercase().contains("if-none-match:"));
        }
    }

    #[test]
    fn only_single_quoted_validators_survive_a_download() {
        let fixture = Fixture::new();
        let dir = fixture.path("http-cache");
        let (url, server) = serve_responses(vec![
            ok_response("*", FRESH_BODY),
            ok_response("W/\"tag,2\"", FRESH_BODY),
            not_modified_response(),
        ]);
        let entry = CacheEntry::for_url(&dir, &url);
        let (result, bodies) = fetch(&url, &dir, true);
        result.unwrap();
        assert_eq!(bodies, [FRESH_BODY]);
        assert!(entry.read().is_none());
        fetch(&url, &dir, true).0.unwrap();
        let (result, bodies) = fetch(&url, &dir, true);
        result.unwrap();
        assert_eq!(bodies, [FRESH_BODY]);
        let requests = server.join().unwrap().unwrap();
        assert!(!requests[1].to_ascii_lowercase().contains("if-none-match:"));
        assert!(
            requests[2]
                .to_ascii_lowercase()
                .contains("if-none-match: w/\"tag,2\"")
        );
    }

    #[test]
    fn revalidation_accepts_weak_matches_and_rejects_conflicting_or_duplicate_validators() {
        let fixture = Fixture::new();
        let dir = fixture.path("http-cache");
        let reply = |headers: &str| {
            format!("HTTP/1.1 304 Not Modified\r\n{headers}\r\nconnection: close\r\n\r\n")
        };
        let (url, server) = serve_responses(vec![
            reply("etag: \"different\""),
            ok_response("\"cached\"", FRESH_BODY),
            reply("etag: \"cached\"\r\netag: \"different\""),
            ok_response("\"cached\"", FRESH_BODY),
            reply("etag: W/\"cached\""),
        ]);
        let entry = CacheEntry::for_url(&dir, &url);
        entry.seed("\"cached\"", CACHED_BODY);
        for _ in 0..2 {
            let (result, bodies) = fetch(&url, &dir, true);
            assert!(result.is_err());
            assert!(bodies.is_empty());
            assert!(entry.read().is_none());
            let (result, bodies) = fetch(&url, &dir, true);
            result.unwrap();
            assert_eq!(bodies, [FRESH_BODY]);
        }
        let (result, bodies) = fetch(&url, &dir, true);
        result.unwrap();
        assert_eq!(bodies, [FRESH_BODY]);
        let requests = server.join().unwrap().unwrap();
        for (i, request) in requests.iter().enumerate() {
            assert_eq!(
                request.to_ascii_lowercase().contains("if-none-match"),
                i % 2 == 0
            );
        }
    }

    #[test]
    fn an_unremovable_stale_entry_allows_one_unconditional_download() {
        for (revalidate, fresh, expected) in [
            (false, true, vec![FRESH_BODY]),
            (false, false, vec![]),
            (true, true, vec![CACHED_BODY, FRESH_BODY]),
        ] {
            let fixture = Fixture::new();
            let dir = fixture.path("http-cache");
            let conflict =
                "HTTP/1.1 304 Not Modified\r\netag: \"different\"\r\nconnection: close\r\n\r\n";
            let responses = vec![
                if revalidate {
                    not_modified_response()
                } else {
                    conflict.to_owned()
                },
                if fresh {
                    ok_response("\"fresh\"", FRESH_BODY)
                } else {
                    conflict.to_owned()
                },
            ];
            let parent = dir.clone();
            let (url, server) = serve_with_first_request(responses, move |url| {
                let entry = CacheEntry::for_url(&parent, url);
                fs::remove_file(&entry.path).unwrap();
                fs::create_dir(&entry.path).unwrap();
            });
            let entry = CacheEntry::for_url(&dir, &url);
            entry.seed("\"stale\"", CACHED_BODY);
            let (result, bodies) = fetch(&url, &dir, !revalidate);
            assert_eq!(result.is_ok(), fresh);
            assert_eq!(bodies, expected);
            let requests = server.join().unwrap().unwrap();
            assert_eq!(requests.len(), 2);
            assert!(requests[0].to_ascii_lowercase().contains("if-none-match"));
            assert!(!requests[1].to_ascii_lowercase().contains("if-none-match"));
            assert!(entry.path.is_dir());
        }
    }

    #[test]
    fn hands_the_cached_body_to_the_loader_after_304() {
        let fixture = Fixture::new();
        let dir = fixture.path("http-cache");
        let (url, server) = serve_responses(vec![not_modified_response()]);
        let entry = CacheEntry::for_url(&dir, &url);
        entry.seed("\"cached\"", CACHED_BODY);

        let (result, bodies) = fetch(&url, &dir, true);
        let requests = server
            .join()
            .expect("test server")
            .expect("server response");

        result.expect("304 should reuse the cached body");
        assert_eq!(bodies, [CACHED_BODY]);
        let request = requests.first().expect("one request").to_ascii_lowercase();
        assert!(request.contains("if-none-match: \"cached\""));
        assert!(request.contains("accept-encoding: gzip"));
        assert_eq!(entry.read().expect("cache kept").body, CACHED_BODY);
    }

    #[test]
    fn drops_a_cached_body_the_loader_rejects_after_304() {
        let fixture = Fixture::new();
        let dir = fixture.path("http-cache");
        let (url, server) = serve_responses(vec![
            not_modified_response(),
            ok_response("\"fresh\"", FRESH_BODY),
        ]);
        let entry = CacheEntry::for_url(&dir, &url);
        entry.seed("\"stale\"", CACHED_BODY);

        let (rejected, rejected_bodies) = fetch(&url, &dir, false);
        assert!(
            entry.read().is_none(),
            "a rejected cached body must not be revalidated again"
        );
        let (fresh, fresh_bodies) = fetch(&url, &dir, true);
        let requests = server
            .join()
            .expect("test server")
            .expect("server response");

        rejected.expect("a 304 for a rejected body is still a response");
        fresh.expect("the next fetch should succeed");
        assert_eq!(rejected_bodies, [CACHED_BODY]);
        assert_eq!(fresh_bodies, [FRESH_BODY]);
        assert!(
            requests[0]
                .to_ascii_lowercase()
                .contains("if-none-match: \"stale\"")
        );
        assert!(!requests[1].to_ascii_lowercase().contains("if-none-match"));
        let cached = entry.read().expect("fresh cache entry");
        assert_eq!(cached.etag, "\"fresh\"");
        assert_eq!(cached.body, FRESH_BODY);
    }

    #[test]
    fn does_not_cache_a_200_body_the_loader_rejects() {
        let fixture = Fixture::new();
        let dir = fixture.path("http-cache");
        let (url, server) = serve_responses(vec![
            ok_response("\"unusable\"", CACHED_BODY),
            ok_response("\"fresh\"", FRESH_BODY),
        ]);

        let (rejected, rejected_bodies) = fetch(&url, &dir, false);
        assert!(CacheEntry::for_url(&dir, &url).read().is_none());
        let (fresh, fresh_bodies) = fetch(&url, &dir, true);
        let requests = server
            .join()
            .expect("test server")
            .expect("server response");

        rejected.expect("a rejected body is still a response");
        fresh.expect("the next fetch should succeed");
        assert_eq!(rejected_bodies, [CACHED_BODY]);
        assert_eq!(fresh_bodies, [FRESH_BODY]);
        assert_eq!(requests.len(), 2);
        assert!(
            !requests[1].to_ascii_lowercase().contains("if-none-match"),
            "no conditional request may follow a rejected body"
        );
        let cached = CacheEntry::for_url(&dir, &url)
            .read()
            .expect("accepted body is cached");
        assert_eq!(cached.etag, "\"fresh\"");
        assert_eq!(cached.body, FRESH_BODY);
    }

    #[test]
    fn transport_errors_do_not_reuse_cached_body() {
        let fixture = Fixture::new();
        let dir = fixture.path("http-cache");
        let (url, server) = close_after_request();
        let entry = CacheEntry::for_url(&dir, &url);
        entry.seed("\"cached\"", CACHED_BODY);

        let (result, bodies) = fetch(&url, &dir, true);
        assert!(
            result.is_err(),
            "a transport failure must not turn an unbounded-age cache into a response"
        );
        assert!(bodies.is_empty());
        let request = server.join().expect("test server").expect("server request");
        assert!(
            request
                .to_ascii_lowercase()
                .contains("if-none-match: \"cached\"")
        );
        let cached = entry.read().expect("transport failure keeps cache on disk");
        assert_eq!(cached.body, CACHED_BODY);
    }

    #[test]
    fn oversized_response_does_not_reuse_cached_body() {
        let fixture = Fixture::new();
        let dir = fixture.path("http-cache");
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\netag: \"oversized\"\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            PRICING_FETCH_MAX_BYTES + 1,
        );
        let (url, server) = serve_responses(vec![response]);
        let entry = CacheEntry::for_url(&dir, &url);
        entry.seed("\"cached\"", CACHED_BODY);

        let (result, bodies) = fetch(&url, &dir, true);
        assert!(
            result.is_err(),
            "an oversized response must not reuse cached pricing"
        );
        assert!(bodies.is_empty());
        let _ = server
            .join()
            .expect("test server")
            .expect("server response");
        assert_eq!(entry.read().expect("cache remains").body, CACHED_BODY);
    }

    #[test]
    fn https_fetch_rejects_a_server_outside_the_platform_roots() {
        let fixture = Fixture::new();
        let (url, server) = serve_tls_response(ok_response("\"fresh\"", FRESH_BODY));

        let (result, bodies) = fetch(&url, &fixture.path("http-cache"), true);
        let _ = server.join().expect("test server");

        let error = result.expect_err("a CA outside the platform roots must not be trusted");
        let message = error.to_string();
        #[cfg(windows)]
        let rejected = message.ends_with("invalid peer certificate: UnknownIssuer")
            || ["-2146762486", "2148204810", "800b010a"]
                .iter()
                .any(|code| message.to_ascii_lowercase().contains(code));
        #[cfg(not(windows))]
        let rejected = message.ends_with("invalid peer certificate: UnknownIssuer");
        assert!(rejected, "{error}");
        assert!(bodies.is_empty());
    }

    #[test]
    fn https_fetch_trusts_the_ssl_cert_file_bundle() {
        let fixture = Fixture::new();
        let (url, server) = serve_tls_response(ok_response("\"fresh\"", FRESH_BODY));

        let (result, bodies) = fetch_in(
            &Environment::with_var("SSL_CERT_FILE", TEST_CA),
            &url,
            &fixture.path("http-cache"),
            true,
        );
        let request = server.join().expect("test server").expect("server request");

        result.expect("the SSL_CERT_FILE bundle should trust the test CA");
        assert_eq!(bodies, [FRESH_BODY]);
        assert!(request.starts_with("GET /pricing.json"));
    }

    #[test]
    fn unusable_ssl_cert_file_fails_the_fetch() {
        let fixture = Fixture::new();
        let bundle = fixture.write_file("empty.pem", "");

        let (result, bodies) = fetch_in(
            &Environment::with_var("SSL_CERT_FILE", &bundle),
            "https://127.0.0.1:9/pricing.json",
            &fixture.path("http-cache"),
            true,
        );

        let error = result.expect_err("an empty bundle must fail the fetch");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(bodies.is_empty());
    }

    // NOTE(2026-12-20, #2743): rustls-native-certs reads SSL_CERT_DIR from the process environment, which Environment overrides cannot reach and which tests may not set without unsafe code. Each test reruns itself in a child process that has the variable.
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
    mod ssl_cert_dir {
        use super::{Environment, FRESH_BODY, Fixture, fetch, ok_response, serve_tls_response};
        use std::path::Path;
        use ureq::tls::RootCerts;

        const TEST_CA_PEM: &str = include_str!("../tests/fixtures/tls/ca.pem");
        const URL_VAR: &str = "CCUSAGE_TEST_SSL_CERT_DIR_URL";

        fn in_child() -> bool {
            Environment::current().var_os(URL_VAR).is_some()
        }

        fn rerun_with_ssl_cert_dir(test_name: &str, cert_dir: &Path, url: &str) {
            let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .args([test_name, "--exact", "--nocapture"])
                .env(URL_VAR, url)
                .env("SSL_CERT_DIR", cert_dir)
                .env_remove("SSL_CERT_FILE")
                .output()
                .expect("rerun the test binary with SSL_CERT_DIR");
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{stdout}{stderr}");
            assert!(stdout.contains("1 passed"), "{stdout}{stderr}");
        }

        #[test]
        fn https_fetch_trusts_a_ca_in_the_platform_store() {
            if in_child() {
                let config =
                    super::super::tls::pricing_config().expect("platform roots need no bundle");
                assert!(matches!(config.root_certs(), RootCerts::PlatformVerifier));
                let url = Environment::current()
                    .var(URL_VAR)
                    .expect("test server URL");
                let fixture = Fixture::new();
                let (result, bodies) = fetch(&url, &fixture.path("http-cache"), true);
                result.expect("the platform roots from SSL_CERT_DIR should trust the test CA");
                assert_eq!(bodies, [FRESH_BODY]);
                return;
            }

            let fixture = Fixture::new();
            fixture.write_file("certs/ccusage-test-ca.pem", TEST_CA_PEM);
            let (url, server) = serve_tls_response(ok_response("\"fresh\"", FRESH_BODY));

            rerun_with_ssl_cert_dir(
                "http::tests::ssl_cert_dir::https_fetch_trusts_a_ca_in_the_platform_store",
                &fixture.path("certs"),
                &url,
            );
            let request = server.join().expect("test server").expect("server request");
            assert!(request.starts_with("GET /pricing.json"));
        }

        #[test]
        fn pricing_falls_back_to_the_embedded_roots_without_platform_roots() {
            if in_child() {
                let config =
                    super::super::tls::pricing_config().expect("embedded roots need no bundle");
                assert!(matches!(config.root_certs(), RootCerts::WebPki));
                return;
            }

            let fixture = Fixture::new();
            let empty = fixture.path("certs");
            std::fs::create_dir_all(&empty).expect("create an empty certificate directory");

            rerun_with_ssl_cert_dir(
                "http::tests::ssl_cert_dir::pricing_falls_back_to_the_embedded_roots_without_platform_roots",
                &empty,
                "unused",
            );
        }
    }

    #[test]
    fn bounded_body_reader_rejects_data_over_its_limit() {
        let error = read_bounded_body(Cursor::new("12345"), 4).expect_err("body is oversized");
        assert_eq!(error.kind(), io::ErrorKind::Other);
    }

    #[test]
    fn cache_file_stem_is_filesystem_safe_and_distinct_per_url() {
        let litellm = cache_file_stem(
            "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json",
        );
        let models_dev = cache_file_stem("https://models.dev/api.json");

        assert_ne!(litellm, models_dev);
        for stem in [&litellm, &models_dev] {
            assert!(
                stem.chars()
                    .all(|character| character.is_ascii_alphanumeric()
                        || matches!(character, '.' | '-' | '_')),
                "stem {stem} must be filesystem-safe"
            );
        }
        assert_ne!(
            cache_file_stem(&format!("https://example.com/{}/a.json", "x".repeat(200))),
            cache_file_stem(&format!("https://example.com/{}/b.json", "x".repeat(200))),
        );
    }

    #[test]
    fn cache_dir_prefers_xdg_then_home() {
        assert_eq!(
            cache_dir_under(Some(PathBuf::from("/xdg")), Some(PathBuf::from("/home/u"))),
            Some(PathBuf::from("/xdg/ccusage/http-cache")),
        );
        assert_eq!(
            cache_dir_under(None, Some(PathBuf::from("/home/u"))),
            Some(PathBuf::from("/home/u/.cache/ccusage/http-cache")),
        );
        assert_eq!(cache_dir_under(Some(PathBuf::from("relative")), None), None);
    }
}
