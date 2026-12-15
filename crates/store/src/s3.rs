//! A blob store on S3 or any S3-compatible service (MinIO, Ceph, R2, ...).
//!
//! Blobs are objects whose keys follow the same layout as the filesystem store
//! (`<prefix><repo>/blobs/ab/cdef...`, ADR 0014). Requests are signed with
//! SigV4 by `rusty-s3`, which only builds presigned URLs, and sent with `ureq`
//! over a blocking HTTP client, matching the synchronous store API (ADR 0012).
//!
//! S3 makes a successful `PUT` visible to every later `GET` and `HEAD`, and a
//! `PUT` replaces an object atomically, so a reader never sees a partial blob.
//! Writing a blob twice stores the same bytes twice, which is harmless. Reads
//! are verified against the blob ID by the [`BlobStore`] provided methods, so a
//! damaged or substituted object is reported, never returned.
//!
//! Transient failures (connection errors, `429`, and `5xx`) are retried a few
//! times, since every operation here is idempotent. A missing object (`404`)
//! is `None` or `false`. Anything else, including `403`, is an error: note that
//! S3 answers `403` instead of `404` for a missing key when the credentials may
//! not list the bucket, so grant `s3:ListBucket` as well as get and put.

use std::fmt;
use std::thread;
use std::time::Duration;

use graftwood_core::{BlobId, MAX_BLOB_SIZE, RepoId};
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};

use crate::{BlobStore, StoreError};

/// How many times to try a request before giving up.
const ATTEMPTS: u32 = 3;

/// How long a signed URL stays valid. Each attempt signs a fresh one.
const SIGNATURE_LIFETIME: Duration = Duration::from_secs(300);

/// Slack for the one-byte frame header when bounding a downloaded object.
const BODY_SLACK: u64 = 64;

/// Connection settings for an S3-compatible service.
#[derive(Clone)]
pub struct S3Config {
    /// Base URL of the service, for example `https://s3.eu-west-1.amazonaws.com`
    /// or `http://127.0.0.1:9000`.
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    /// For temporary credentials.
    pub session_token: Option<String>,
    /// Use `endpoint/bucket/key` URLs instead of `bucket.endpoint/key`. Most
    /// self-hosted services need this.
    pub path_style: bool,
    /// Prepended to every key, so one bucket can serve several stores. Empty
    /// for none, otherwise it should end in `/`.
    pub key_prefix: String,
    /// Limit for a whole request, including the transfer.
    pub timeout: Duration,
}

impl S3Config {
    pub fn new(
        endpoint: impl Into<String>,
        bucket: impl Into<String>,
        region: impl Into<String>,
        access_key: impl Into<String>,
        secret_key: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            bucket: bucket.into(),
            region: region.into(),
            access_key: access_key.into(),
            secret_key: secret_key.into(),
            session_token: None,
            path_style: false,
            key_prefix: String::new(),
            timeout: Duration::from_secs(300),
        }
    }
}

impl fmt::Debug for S3Config {
    /// Never prints the secrets.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("access_key", &self.access_key)
            .field("secret_key", &"<redacted>")
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "<redacted>"),
            )
            .field("path_style", &self.path_style)
            .field("key_prefix", &self.key_prefix)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Blob storage in an S3 bucket.
pub struct S3BlobStore {
    bucket: Bucket,
    credentials: Credentials,
    agent: ureq::Agent,
    key_prefix: String,
}

impl fmt::Debug for S3BlobStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3BlobStore")
            .field("bucket", &self.bucket.name())
            .field("key_prefix", &self.key_prefix)
            .finish_non_exhaustive()
    }
}

/// What came back from one request.
struct Reply {
    status: u16,
    body: Vec<u8>,
}

enum Request<'a> {
    Get,
    Head,
    Put(&'a [u8]),
}

impl S3BlobStore {
    pub fn new(config: S3Config) -> Result<Self, StoreError> {
        let endpoint = config
            .endpoint
            .parse()
            .map_err(|err| StoreError::backend_msg(format!("invalid S3 endpoint: {err}")))?;
        let style = if config.path_style {
            UrlStyle::Path
        } else {
            UrlStyle::VirtualHost
        };
        let bucket = Bucket::new(endpoint, style, config.bucket, config.region)
            .map_err(|err| StoreError::backend_msg(format!("invalid S3 bucket settings: {err}")))?;
        let credentials = match config.session_token {
            Some(token) => Credentials::new_with_token(config.access_key, config.secret_key, token),
            None => Credentials::new(config.access_key, config.secret_key),
        };
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                // Statuses are handled here, not turned into errors.
                .http_status_as_error(false)
                .timeout_global(Some(config.timeout))
                .build(),
        );
        Ok(Self {
            bucket,
            credentials,
            agent,
            key_prefix: config.key_prefix,
        })
    }

    /// The object key for a blob.
    pub fn key(&self, repo: &RepoId, id: &BlobId) -> String {
        let hex = id.to_hex();
        format!(
            "{}{}/blobs/{}/{}",
            self.key_prefix,
            repo.as_str(),
            &hex[..2],
            &hex[2..]
        )
    }

    /// Send one request, retrying transient failures.
    fn send(&self, request: &Request<'_>, key: &str) -> Result<Reply, StoreError> {
        let mut last_error = String::new();
        for attempt in 0..ATTEMPTS {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(100 * 4u64.pow(attempt - 1)));
            }
            match self.send_once(request, key) {
                Ok(reply) if is_transient(reply.status) => {
                    last_error = format!("HTTP {}", reply.status);
                }
                Ok(reply) => return Ok(reply),
                Err(err) => last_error = err.to_string(),
            }
        }
        Err(StoreError::backend_msg(format!(
            "S3 request for {key} failed after {ATTEMPTS} attempts: {last_error}"
        )))
    }

    fn send_once(&self, request: &Request<'_>, key: &str) -> Result<Reply, ureq::Error> {
        let creds = Some(&self.credentials);
        let mut response = match request {
            Request::Get => {
                let url = self.bucket.get_object(creds, key).sign(SIGNATURE_LIFETIME);
                self.agent.get(url.as_str()).call()?
            }
            Request::Head => {
                let url = self.bucket.head_object(creds, key).sign(SIGNATURE_LIFETIME);
                self.agent.head(url.as_str()).call()?
            }
            Request::Put(body) => {
                let url = self.bucket.put_object(creds, key).sign(SIGNATURE_LIFETIME);
                self.agent.put(url.as_str()).send(*body)?
            }
        };
        let status = response.status().as_u16();
        // Objects are bounded by the blob size limit. Error bodies are read
        // only for the message, so a small bound is enough there.
        let limit = if status == 200 {
            MAX_BLOB_SIZE + BODY_SLACK
        } else {
            4096
        };
        let body = match request {
            Request::Head => Vec::new(),
            _ => response
                .body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .unwrap_or_default(),
        };
        Ok(Reply { status, body })
    }
}

fn is_transient(status: u16) -> bool {
    status == 429 || (500..600).contains(&status)
}

fn unexpected(what: &str, key: &str, reply: &Reply) -> StoreError {
    let detail = String::from_utf8_lossy(&reply.body);
    let detail = detail.trim();
    StoreError::backend_msg(if detail.is_empty() {
        format!("S3 {what} {key}: HTTP {}", reply.status)
    } else {
        format!("S3 {what} {key}: HTTP {}: {detail}", reply.status)
    })
}

impl BlobStore for S3BlobStore {
    fn put_frame(&self, repo: &RepoId, id: &BlobId, frame: &[u8]) -> Result<(), StoreError> {
        let key = self.key(repo, id);
        let reply = self.send(&Request::Put(frame), &key)?;
        match reply.status {
            200 | 201 | 204 => Ok(()),
            _ => Err(unexpected("PUT", &key, &reply)),
        }
    }

    fn get_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, StoreError> {
        let key = self.key(repo, id);
        let reply = self.send(&Request::Get, &key)?;
        match reply.status {
            200 => Ok(Some(reply.body)),
            404 => Ok(None),
            _ => Err(unexpected("GET", &key, &reply)),
        }
    }

    fn contains(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
        let key = self.key(repo, id);
        let reply = self.send(&Request::Head, &key)?;
        match reply.status {
            200 => Ok(true),
            404 => Ok(false),
            _ => Err(unexpected("HEAD", &key, &reply)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    use graftwood_core::Blob;

    use super::*;
    use crate::conformance;

    const BUCKET: &str = "testbucket";

    /// What the fake server holds and how it should misbehave.
    #[derive(Default)]
    struct State {
        objects: HashMap<String, Vec<u8>>,
        /// Every request seen, as (method, target).
        requests: Vec<(String, String)>,
        /// Statuses to answer the next requests with, instead of serving them.
        fail_with: VecDeque<u16>,
        /// How many upcoming connections to close without answering.
        drop_connections: usize,
        /// Answer every request with 403.
        forbid_all: bool,
    }

    /// A tiny in-process S3 stand-in: path-style PUT, GET and HEAD of objects.
    /// It does not check signatures, but tests assert that they are present.
    struct FakeS3 {
        port: u16,
        state: Arc<Mutex<State>>,
    }

    impl FakeS3 {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let state = Arc::new(Mutex::new(State::default()));
            let shared = Arc::clone(&state);
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let state = Arc::clone(&shared);
                    thread::spawn(move || handle(stream, &state));
                }
            });
            Self { port, state }
        }

        fn endpoint(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }

        fn store(&self, prefix: &str) -> S3BlobStore {
            let mut config = S3Config::new(self.endpoint(), BUCKET, "us-east-1", "AK", "SK");
            config.path_style = true;
            config.key_prefix = prefix.to_owned();
            config.timeout = Duration::from_secs(20);
            S3BlobStore::new(config).unwrap()
        }

        fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap()
        }
    }

    fn respond(stream: &mut TcpStream, status: u16, content_length: usize, body: &[u8]) {
        let reason = match status {
            200 => "OK",
            404 => "Not Found",
            403 => "Forbidden",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            503 => "Service Unavailable",
            _ => "Status",
        };
        let head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {content_length}\r\n\
             Connection: close\r\n\r\n"
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    }

    fn handle(mut stream: TcpStream, state: &Mutex<State>) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_owned();
        let target = parts.next().unwrap_or("").to_owned();

        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; content_length];
        if reader.read_exact(&mut body).is_err() {
            return;
        }

        let mut st = state.lock().unwrap();
        st.requests.push((method.clone(), target.clone()));
        if st.drop_connections > 0 {
            st.drop_connections -= 1;
            return; // closes the connection without a reply
        }
        if st.forbid_all {
            drop(st);
            return respond(&mut stream, 403, 0, b"");
        }
        if let Some(status) = st.fail_with.pop_front() {
            drop(st);
            return respond(&mut stream, status, 0, b"");
        }

        let path = target.split('?').next().unwrap_or("");
        let key = path
            .trim_start_matches('/')
            .strip_prefix(&format!("{BUCKET}/"))
            .unwrap_or("")
            .to_owned();
        match method.as_str() {
            "PUT" => {
                st.objects.insert(key, body);
                drop(st);
                respond(&mut stream, 200, 0, b"");
            }
            "GET" => match st.objects.get(&key).cloned() {
                Some(bytes) => {
                    drop(st);
                    respond(&mut stream, 200, bytes.len(), &bytes);
                }
                None => {
                    drop(st);
                    let xml = b"<Error><Code>NoSuchKey</Code></Error>";
                    respond(&mut stream, 404, xml.len(), xml);
                }
            },
            "HEAD" => {
                let found = st.objects.get(&key).map(Vec::len);
                drop(st);
                match found {
                    Some(len) => respond(&mut stream, 200, len, b""),
                    None => respond(&mut stream, 404, 0, b""),
                }
            }
            _ => {
                drop(st);
                respond(&mut stream, 403, 0, b"");
            }
        }
    }

    fn repo() -> RepoId {
        RepoId::new("s3-test").unwrap()
    }

    fn blob(content: &[u8]) -> Blob {
        Blob::new(content.to_vec()).unwrap()
    }

    #[test]
    fn conforms_against_the_fake_server() {
        conformance::blob_store(|| FakeS3::start().store("conformance/"));
    }

    #[test]
    fn keys_follow_the_layout_and_prefix() {
        let fake = FakeS3::start();
        let store = fake.store("team-a/prod/");
        let b = blob(b"layout");
        let id = store.put(&repo(), &b).unwrap();
        let hex = id.to_hex();
        let expected = format!("team-a/prod/s3-test/blobs/{}/{}", &hex[..2], &hex[2..]);
        assert_eq!(store.key(&repo(), &id), expected);
        let keys: Vec<String> = fake.state().objects.keys().cloned().collect();
        assert_eq!(keys, [expected]);
    }

    #[test]
    fn every_request_is_signed() {
        let fake = FakeS3::start();
        let store = fake.store("");
        let id = store.put(&repo(), &blob(b"signed")).unwrap();
        store.contains(&repo(), &id).unwrap();
        store.get(&repo(), &id).unwrap();
        let requests = fake.state().requests.clone();
        assert!(requests.len() >= 3);
        for (method, target) in requests {
            for needle in [
                "X-Amz-Algorithm=AWS4-HMAC-SHA256",
                "X-Amz-Credential=AK%2F",
                "X-Amz-Signature=",
            ] {
                assert!(target.contains(needle), "{method} {target} lacks {needle}");
            }
        }
    }

    #[test]
    fn transient_server_errors_are_retried() {
        let fake = FakeS3::start();
        let store = fake.store("");
        let b = blob(b"eventually");
        let id = b.id();
        let frame = graftwood_core::frame::encode(b.content()).unwrap();
        fake.state().fail_with = VecDeque::from([500, 503]);
        store.put_frame(&repo(), &id, &frame).unwrap();
        assert_eq!(fake.state().requests.len(), 3, "two failures, then success");
        assert!(store.contains(&repo(), &id).unwrap());

        // Rate limiting is transient too.
        fake.state().fail_with = VecDeque::from([429]);
        assert!(store.get(&repo(), &id).unwrap().is_some());
    }

    #[test]
    fn dropped_connections_are_retried() {
        let fake = FakeS3::start();
        let store = fake.store("");
        let b = blob(b"through the flakiness");
        let frame = graftwood_core::frame::encode(b.content()).unwrap();
        fake.state().drop_connections = 2;
        store.put_frame(&repo(), &b.id(), &frame).unwrap();
        assert_eq!(fake.state().requests.len(), 3);
    }

    #[test]
    fn giving_up_reports_an_error_after_a_bounded_number_of_attempts() {
        let fake = FakeS3::start();
        let store = fake.store("");
        fake.state().fail_with = VecDeque::from([500; 10]);
        let doomed = blob(b"doomed");
        let frame = graftwood_core::frame::encode(doomed.content()).unwrap();
        let err = store.put_frame(&repo(), &doomed.id(), &frame).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("3 attempts"), "{message}");
        assert!(message.contains("500"), "{message}");
        assert_eq!(fake.state().requests.len(), ATTEMPTS as usize);
    }

    #[test]
    fn forbidden_is_an_error_not_a_missing_blob() {
        let fake = FakeS3::start();
        let store = fake.store("");
        fake.state().forbid_all = true;
        let id = BlobId::of(b"anything");
        for result in [
            store.get(&repo(), &id).map(|_| ()),
            store.contains(&repo(), &id).map(|_| ()),
            store.put_frame(&repo(), &id, b"x"),
        ] {
            let message = result.unwrap_err().to_string();
            assert!(message.contains("403"), "{message}");
        }
        // Not retried: a refusal will not change.
        assert_eq!(fake.state().requests.len(), 3);
    }

    #[test]
    fn a_substituted_object_is_reported_not_returned() {
        let fake = FakeS3::start();
        let store = fake.store("");
        let id = store.put(&repo(), &blob(b"the real thing")).unwrap();
        let key = store.key(&repo(), &id);

        // Someone replaces the object with a different valid frame.
        let other = graftwood_core::frame::encode(b"an impostor").unwrap();
        fake.state().objects.insert(key.clone(), other);
        let err = store.get(&repo(), &id).unwrap_err();
        assert!(matches!(err, StoreError::Integrity(_)), "{err}");

        // Or with garbage.
        fake.state().objects.insert(key, b"\xff\xff".to_vec());
        assert!(store.get(&repo(), &id).is_err());
    }

    #[test]
    fn large_blobs_round_trip() {
        let fake = FakeS3::start();
        let store = fake.store("");
        let mut state = 0x1234_5678_9abc_def0u64;
        let noise: Vec<u8> = (0..3_000_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect();
        let b = blob(&noise);
        let id = store.put(&repo(), &b).unwrap();
        assert_eq!(store.get(&repo(), &id).unwrap().unwrap().content(), noise);
    }

    #[test]
    fn bad_configuration_is_rejected() {
        let bad_endpoint = S3Config::new("not a url", BUCKET, "us-east-1", "AK", "SK");
        assert!(S3BlobStore::new(bad_endpoint).is_err());
        let bad_scheme = S3Config::new("ftp://example.com", BUCKET, "us-east-1", "AK", "SK");
        assert!(S3BlobStore::new(bad_scheme).is_err());
        // Virtual-host style cannot work with an IP address.
        let ip_virtual = S3Config::new("http://127.0.0.1:9000", BUCKET, "us-east-1", "AK", "SK");
        assert!(S3BlobStore::new(ip_virtual).is_err());
    }

    #[test]
    fn secrets_never_appear_in_debug_output() {
        let mut config = S3Config::new("http://127.0.0.1:1", BUCKET, "r", "ACCESS", "SECRET-VALUE");
        config.path_style = true;
        config.session_token = Some("TOKEN-VALUE".into());
        let text = format!("{config:?}");
        assert!(
            text.contains("ACCESS") && !text.contains("SECRET-VALUE"),
            "{text}"
        );
        assert!(!text.contains("TOKEN-VALUE"), "{text}");
        let store = S3BlobStore::new(config).unwrap();
        let text = format!("{store:?}");
        assert!(
            !text.contains("SECRET-VALUE") && !text.contains("TOKEN-VALUE"),
            "{text}"
        );
    }

    // -- Against a real S3-compatible service ------------------------------
    //
    // Set GRAFTWOOD_TEST_S3_ENDPOINT (and optionally _BUCKET, _ACCESS_KEY,
    // _SECRET_KEY, _REGION) to run these. Without it they pass without doing
    // anything, so ordinary test runs need no service.

    fn real_service() -> Option<S3Config> {
        let endpoint = std::env::var("GRAFTWOOD_TEST_S3_ENDPOINT").ok()?;
        let var = |name: &str, default: &str| {
            std::env::var(format!("GRAFTWOOD_TEST_S3_{name}")).unwrap_or_else(|_| default.into())
        };
        let mut config = S3Config::new(
            endpoint,
            var("BUCKET", "graftwood-test"),
            var("REGION", "us-east-1"),
            var("ACCESS_KEY", "testkey"),
            var("SECRET_KEY", "testsecret"),
        );
        config.path_style = true;
        Some(config)
    }

    /// Create the bucket if it does not exist yet.
    fn ensure_bucket(config: &S3Config) {
        let bucket = Bucket::new(
            config.endpoint.parse().unwrap(),
            UrlStyle::Path,
            config.bucket.clone(),
            config.region.clone(),
        )
        .unwrap();
        let creds = Credentials::new(config.access_key.clone(), config.secret_key.clone());
        let url = bucket.create_bucket(&creds).sign(Duration::from_secs(60));
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build(),
        );
        let status = agent
            .put(url.as_str())
            .send(&[][..])
            .unwrap()
            .status()
            .as_u16();
        // 409 means it is already there.
        assert!(
            matches!(status, 200 | 409),
            "creating the bucket: HTTP {status}"
        );
    }

    fn unique_prefix() -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("test-{}-{nanos}/", std::process::id())
    }

    #[test]
    fn conforms_against_a_real_service() {
        let Some(config) = real_service() else {
            eprintln!("GRAFTWOOD_TEST_S3_ENDPOINT is not set, skipping");
            return;
        };
        ensure_bucket(&config);
        conformance::blob_store(|| {
            let mut config = config.clone();
            config.key_prefix = unique_prefix();
            S3BlobStore::new(config).unwrap()
        });
    }

    #[test]
    fn a_real_service_rejects_bad_credentials() {
        let Some(mut config) = real_service() else {
            return;
        };
        ensure_bucket(&config);
        config.secret_key = "definitely-wrong".into();
        let store = S3BlobStore::new(config).unwrap();
        let err = store
            .put_frame(&repo(), &BlobId::of(b"x"), b"x")
            .unwrap_err()
            .to_string();
        assert!(err.contains("403"), "{err}");
    }
}
