//! HTTP calls of the API connectors: JSON in and out, at most
//! [`MAX_CONCURRENT`] calls at once per connection, and an answer that asks
//! to slow down retried up to [`MAX_RETRIES`] times with a growing wait.
//!
//! What "slow down" and "failed" look like differs by platform (HTTP 429,
//! Google's `RESOURCE_EXHAUSTED`, Meta's error codes, TikTok's `code` in a
//! 200 answer), so each source gives an [`HttpPolicy`] of plain functions.
//!
//! Errors never carry a URL (it may hold a token) nor a header: only the
//! platform's name, the HTTP status and the platform's own message.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::Semaphore;

use crate::error::DriverError;

/// The most calls in flight at once for one connection.
pub const MAX_CONCURRENT: usize = 4;

/// How many times an answer that asks to slow down is asked again.
pub const MAX_RETRIES: u32 = 3;

/// The first wait before a retry; each later one doubles it. Tests wait
/// milliseconds.
pub const RETRY_BASE: Duration = if cfg!(test) {
    Duration::from_millis(5)
} else {
    Duration::from_secs(2)
};

/// The longest wait a `Retry-After` header is followed for.
pub const RETRY_AFTER_CAP: Duration = Duration::from_secs(60);

/// How a platform's answers are read. Plain functions, so a policy is a
/// `const` of the source.
#[derive(Clone, Copy)]
pub struct HttpPolicy {
    /// The platform's name in errors (`Google Search Console`).
    pub service: &'static str,
    /// The `pool_name` of the errors (the db type).
    pub pool_name: &'static str,
    /// Whether an answer (any status, its body as text) asks to slow down:
    /// it is retried. 429 alone by default.
    pub is_rate_limited: fn(status: u16, body: &str) -> bool,
    /// The error a 2xx answer carries in its body (TikTok's non-zero
    /// `code`), else `None`. None by default.
    pub error_in_body: fn(body: &Value) -> Option<String>,
    /// The platform's message in an error body. [`error_message`] by
    /// default.
    pub message: fn(body: &str) -> String,
}

impl std::fmt::Debug for HttpPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpPolicy")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

fn status_429(status: u16, _body: &str) -> bool {
    status == 429
}

fn no_body_error(_body: &Value) -> Option<String> {
    None
}

impl HttpPolicy {
    /// 429 is a rate limit, a non-2xx status a failure, and the message is
    /// [`error_message`]'s.
    pub const fn new(service: &'static str, pool_name: &'static str) -> Self {
        Self {
            service,
            pool_name,
            is_rate_limited: status_429,
            error_in_body: no_body_error,
            message: error_message,
        }
    }

    pub const fn rate_limited(mut self, f: fn(u16, &str) -> bool) -> Self {
        self.is_rate_limited = f;
        self
    }

    pub const fn body_error(mut self, f: fn(&Value) -> Option<String>) -> Self {
        self.error_in_body = f;
        self
    }

    pub const fn with_message(mut self, f: fn(&str) -> String) -> Self {
        self.message = f;
        self
    }
}

/// The platform's message in an error body: `error.message`, `message`,
/// `error_description`, a string `error`; else the start of the body.
pub fn error_message(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    parsed
        .as_ref()
        .and_then(|v| {
            [
                &v["error"]["message"],
                &v["message"],
                &v["error_description"],
                &v["error"],
            ]
            .into_iter()
            .find_map(|m| m.as_str().filter(|m| !m.trim().is_empty()))
            .map(str::to_string)
        })
        .unwrap_or_else(|| body.trim().chars().take(300).collect())
}

/// Google's rate limits: 429, `error.status` `RESOURCE_EXHAUSTED`, or an
/// `error.errors[].reason` `rateLimitExceeded` / `userRateLimitExceeded`.
/// Added to the message of a failed answer that asked to slow down (or
/// said a quota is spent), so the classification outlives the error's
/// conversion to text: such an answer is never taken for a refusal of
/// access ([`super::says_limited`]).
pub const LIMITED_MARK: &str = "[rate limited]";

/// [`google_rate_limited`], or a spent quota (`quotaExceeded`,
/// `dailyLimitExceeded`: not worth retrying, but no refusal either).
pub fn google_limited_or_quota(status: u16, body: &str) -> bool {
    google_rate_limited(status, body)
        || serde_json::from_str::<Value>(body).is_ok_and(|v| {
            v["error"]["errors"].as_array().is_some_and(|errors| {
                errors.iter().any(|e| {
                    matches!(
                        e["reason"].as_str(),
                        Some("quotaExceeded" | "dailyLimitExceeded")
                    )
                })
            })
        })
}

pub fn google_rate_limited(status: u16, body: &str) -> bool {
    if status == 429 {
        return true;
    }
    if (200..300).contains(&status) {
        return false;
    }
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    v["error"]["status"].as_str() == Some("RESOURCE_EXHAUSTED")
        || v["error"]["errors"].as_array().is_some_and(|errors| {
            errors.iter().any(|e| {
                matches!(
                    e["reason"].as_str(),
                    Some("rateLimitExceeded" | "userRateLimitExceeded")
                )
            })
        })
}

/// A failed call: the status when the platform answered, its parsed error
/// body (for codes such as Meta's `error.code`), and a message that is safe
/// to show.
#[derive(Debug, Clone)]
pub struct ApiError {
    /// The HTTP status; `None` when no answer came (network, timeout).
    pub status: Option<u16>,
    /// The answer's body as JSON, when it was JSON.
    pub body: Option<Value>,
    /// Whether the answer still asked to slow down after every retry.
    pub rate_limited: bool,
    /// `<service> (<status>): <platform's message>` or `<service>: <why>`.
    pub message: String,
    pool_name: &'static str,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<ApiError> for DriverError {
    fn from(e: ApiError) -> Self {
        DriverError::Connection {
            pool_name: e.pool_name.to_string(),
            message: e.message,
        }
    }
}

/// How a request is authorized. The secret goes in a header, never in the
/// URL.
#[derive(Clone, Copy)]
pub enum Auth<'a> {
    None,
    /// `Authorization: Bearer <token>`.
    Bearer(&'a str),
    /// A header of the platform's own (`Access-Token`, `X-Goog-Api-Key`).
    Header(&'a str, &'a str),
}

impl std::fmt::Debug for Auth<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Auth::None => f.write_str("None"),
            Auth::Bearer(_) => f.write_str("Bearer(..)"),
            Auth::Header(name, _) => write!(f, "Header({name}, ..)"),
        }
    }
}

/// The semaphore of each connection (cache directory) in the process: a
/// connection's drivers, made one per request, share its
/// [`MAX_CONCURRENT`] calls.
static PERMITS: std::sync::LazyLock<std::sync::Mutex<HashMap<PathBuf, Arc<Semaphore>>>> =
    std::sync::LazyLock::new(Default::default);

fn permits_of(connection: &Path) -> Arc<Semaphore> {
    let key = std::path::absolute(connection).unwrap_or_else(|_| connection.to_path_buf());
    super::lock(&PERMITS)
        .entry(key)
        .or_insert_with(|| Arc::new(Semaphore::new(MAX_CONCURRENT)))
        .clone()
}

/// A connection's HTTP client.
#[derive(Clone)]
pub struct ApiHttp {
    client: reqwest::Client,
    permits: Arc<Semaphore>,
    policy: HttpPolicy,
    retry_base: Duration,
}

impl std::fmt::Debug for ApiHttp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiHttp")
            .field("service", &self.policy.service)
            .finish_non_exhaustive()
    }
}

impl ApiHttp {
    /// A client for the connection whose cache directory is `connection`
    /// (its calls share [`MAX_CONCURRENT`] permits with every other client
    /// of that directory), with a 120 s timeout per call.
    pub fn new(policy: HttpPolicy, connection: &Path) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_default();
        Self::with_client(policy, connection, client)
    }

    pub fn with_client(policy: HttpPolicy, connection: &Path, client: reqwest::Client) -> Self {
        Self {
            client,
            permits: permits_of(connection),
            policy,
            retry_base: RETRY_BASE,
        }
    }

    /// The first wait before a retry (each later one doubles it).
    pub fn with_retry_base(mut self, base: Duration) -> Self {
        self.retry_base = base;
        self
    }

    /// The underlying client (for a token provider of the same connection).
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub fn policy(&self) -> &HttpPolicy {
        &self.policy
    }

    /// `GET url?query` → JSON.
    pub async fn get_json(
        &self,
        url: &str,
        query: &[(&str, &str)],
        auth: Auth<'_>,
    ) -> Result<Value, ApiError> {
        self.send_json(self.client.get(url).query(query), auth)
            .await
    }

    /// `POST url` with a JSON body → JSON.
    pub async fn post_json(
        &self,
        url: &str,
        body: &Value,
        auth: Auth<'_>,
    ) -> Result<Value, ApiError> {
        self.send_json(self.client.post(url).json(body), auth).await
    }

    fn error(&self, status: Option<u16>, body: Option<Value>, message: String) -> ApiError {
        ApiError {
            status,
            body,
            rate_limited: false,
            message,
            pool_name: self.policy.pool_name,
        }
    }

    /// Sends `request` (built on [`Self::client`]) under a permit, retrying
    /// a rate-limited answer; the answer's JSON.
    pub async fn send_json(
        &self,
        request: reqwest::RequestBuilder,
        auth: Auth<'_>,
    ) -> Result<Value, ApiError> {
        let service = self.policy.service;
        let (status, limited, body) = self.exchange(request, auth).await?;
        let lossy = String::from_utf8_lossy(&body);
        // A leading byte order mark is no part of the JSON.
        let text = lossy.strip_prefix('\u{feff}').unwrap_or(&lossy);
        let parsed: Option<Value> = serde_json::from_str(text).ok();
        let failed = |message: String| self.failed(status, limited, parsed.clone(), message);
        if !(200..300).contains(&status) {
            return Err(failed(format!(
                "{service} ({status}): {}",
                (self.policy.message)(&text)
            )));
        }
        let Some(value) = parsed.clone() else {
            return Err(failed(format!("{service}: an answer that is not JSON")));
        };
        if let Some(message) = (self.policy.error_in_body)(&value) {
            return Err(failed(format!("{service} ({status}): {message}")));
        }
        if limited {
            return Err(failed(format!("{service} ({status}): rate limited")));
        }
        Ok(value)
    }

    /// `GET url` (a file, such as a signed download link, which carries its
    /// own authorization) under a permit, retrying a rate-limited answer;
    /// the answer's bytes. The URL never reaches a message.
    pub async fn get_bytes(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        let service = self.policy.service;
        let (status, limited, body) = self.exchange(self.client.get(url), Auth::None).await?;
        if !(200..300).contains(&status) || limited {
            let text = String::from_utf8_lossy(&body);
            let parsed: Option<Value> = serde_json::from_str(&text).ok();
            return Err(self.failed(
                status,
                limited,
                parsed,
                format!("{service} ({status}): {}", (self.policy.message)(&text)),
            ));
        }
        Ok(body)
    }

    /// `POST url` with a JSON body under a permit, retrying a rate-limited
    /// answer; the answer as text (a CSV report).
    pub async fn post_text(&self, url: &str, body: &Value, auth: Auth<'_>) -> Result<String, ApiError> {
        let service = self.policy.service;
        let (status, limited, bytes) = self.exchange(self.client.post(url).json(body), auth).await?;
        let text = String::from_utf8_lossy(&bytes);
        if !(200..300).contains(&status) || limited {
            let parsed: Option<Value> = serde_json::from_str(&text).ok();
            return Err(self.failed(
                status,
                limited,
                parsed,
                format!("{service} ({status}): {}", (self.policy.message)(&text)),
            ));
        }
        Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
    }

    /// The error of a failed answer, marked when it asked to slow down.
    fn failed(&self, status: u16, limited: bool, body: Option<Value>, message: String) -> ApiError {
        let message = if limited {
            format!("{message} {LIMITED_MARK}")
        } else {
            message
        };
        let mut e = self.error(Some(status), body, message);
        e.rate_limited = limited;
        e
    }

    /// Sends `request` under a permit, retrying an answer that asks to slow
    /// down at most [`MAX_RETRIES`] times: the last answer's status,
    /// whether it still asked to slow down, and its body.
    async fn exchange(
        &self,
        request: reqwest::RequestBuilder,
        auth: Auth<'_>,
    ) -> Result<(u16, bool, Vec<u8>), ApiError> {
        let request = match auth {
            Auth::None => request,
            Auth::Bearer(token) => request.bearer_auth(token),
            Auth::Header(name, value) => request.header(name, value),
        };
        let service = self.policy.service;
        let mut attempt: u32 = 0;
        loop {
            let this = request.try_clone().ok_or_else(|| {
                self.error(
                    None,
                    None,
                    format!("{service}: a request that cannot be repeated"),
                )
            })?;
            let answer = {
                let _permit = self.permits.acquire().await.map_err(|_| {
                    self.error(None, None, format!("{service}: the connection is closing"))
                })?;
                match this.send().await {
                    Ok(response) => {
                        let status = response.status().as_u16();
                        let retry_after = response
                            .headers()
                            .get(reqwest::header::RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.trim().parse::<u64>().ok())
                            .map(Duration::from_secs);
                        response
                            .bytes()
                            .await
                            .map(|body| (status, retry_after, body.to_vec()))
                            .map_err(|e| {
                                self.error(
                                    Some(status),
                                    None,
                                    format!("{service}: {}", e.without_url()),
                                )
                            })
                    }
                    Err(e) => {
                        Err(self.error(None, None, format!("{service}: {}", e.without_url())))
                    }
                }
            }?;
            let (status, retry_after, body) = answer;
            let limited = (self.policy.is_rate_limited)(status, &String::from_utf8_lossy(&body));
            if limited && attempt < MAX_RETRIES {
                let wait = retry_after
                    .map(|w| w.min(RETRY_AFTER_CAP))
                    .unwrap_or_else(|| self.retry_base * 2u32.pow(attempt));
                log::debug!(
                    "{service}: rate limited ({status}), retry {} of {MAX_RETRIES} in {:?}",
                    attempt + 1,
                    wait
                );
                attempt += 1;
                tokio::time::sleep(wait).await;
                continue;
            }
            return Ok((status, limited, body));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aws_test_server::{MockResponse, MockServer};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("api-http-test-{name}-{}", std::process::id()))
    }

    #[tokio::test]
    async fn a_rate_limited_answer_is_retried_then_succeeds() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let server = MockServer::start(move |_| {
            if seen.fetch_add(1, Ordering::SeqCst) < 2 {
                MockResponse::json(
                    429,
                    "application/json",
                    serde_json::json!({"error": {"message": "slow down"}}),
                )
            } else {
                MockResponse::json(200, "application/json", serde_json::json!({"ok": 1}))
            }
        })
        .await;
        let http = ApiHttp::new(HttpPolicy::new("Thing", "thing"), &dir("retry"));
        let value = http
            .get_json(
                &format!("{}/x", server.endpoint),
                &[("a", "b")],
                Auth::Bearer("tok-secret"),
            )
            .await
            .unwrap();
        assert_eq!(value["ok"], 1);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let requests = server.requests();
        assert_eq!(requests[2].target, "/x?a=b");
        assert_eq!(
            requests[2].header("authorization"),
            Some("Bearer tok-secret")
        );
    }

    /// An answer that starts with a UTF-8 byte order mark (as
    /// `reqwest::Response::text` used to drop) is still JSON, a success as
    /// well as an error.
    #[tokio::test]
    async fn json_with_bom_is_parsed() {
        let server = MockServer::start(|request| {
            let (status, body) = if request.target.starts_with("/bad") {
                (400, serde_json::json!({"error": {"message": "bad thing"}}))
            } else {
                (200, serde_json::json!({"ok": 1}))
            };
            let mut bytes = "\u{feff}".as_bytes().to_vec();
            bytes.extend(body.to_string().into_bytes());
            MockResponse {
                status,
                headers: vec![("Content-Type".to_string(), "application/json".to_string())],
                body: bytes,
            }
        })
        .await;
        let http = ApiHttp::new(HttpPolicy::new("Thing", "thing"), &dir("bom"));
        let value = http
            .get_json(&format!("{}/ok", server.endpoint), &[], Auth::None)
            .await
            .unwrap();
        assert_eq!(value["ok"], 1);
        let err = http
            .get_json(&format!("{}/bad", server.endpoint), &[], Auth::None)
            .await
            .unwrap_err();
        assert_eq!(err.body.as_ref().unwrap()["error"]["message"], "bad thing");
        assert_eq!(err.message, "Thing (400): bad thing");
    }

    #[tokio::test]
    async fn retries_stop_after_three_and_name_the_platform_not_the_secret() {
        let server = MockServer::start(|_| {
            MockResponse::json(
                400,
                "application/json",
                serde_json::json!({"error": {"code": 17, "message": "User request limit reached"}}),
            )
        })
        .await;
        fn meta_limit(_status: u16, body: &str) -> bool {
            serde_json::from_str::<Value>(body).is_ok_and(|v| v["error"]["code"] == 17)
        }
        let http = ApiHttp::new(
            HttpPolicy::new("Meta", "meta").rate_limited(meta_limit),
            &dir("stop"),
        );
        let err = http
            .post_json(
                &format!("{}/y?access_token=tok-secret", server.endpoint),
                &serde_json::json!({}),
                Auth::Header("Access-Token", "tok-secret"),
            )
            .await
            .unwrap_err();
        assert_eq!(server.requests().len(), 1 + MAX_RETRIES as usize);
        assert_eq!(err.status, Some(400));
        assert!(err.rate_limited);
        assert_eq!(err.body.as_ref().unwrap()["error"]["code"], 17);
        // Marked, so it is never taken for a refusal of access once text.
        assert_eq!(
            err.message,
            format!("Meta (400): User request limit reached {LIMITED_MARK}")
        );
        let shown = format!("{err:?} {}", DriverError::from(err.clone()));
        assert!(!shown.contains("tok-secret"), "{shown}");
    }

    #[tokio::test]
    async fn an_error_in_a_200_body_fails_and_other_errors_are_not_retried() {
        let server = MockServer::start(|request| {
            if request.target.starts_with("/tiktok") {
                MockResponse::json(
                    200,
                    "application/json",
                    serde_json::json!({"code": 40001, "message": "bad advertiser"}),
                )
            } else {
                MockResponse::json(
                    403,
                    "application/json",
                    serde_json::json!({"error": {"message": "no access"}}),
                )
            }
        })
        .await;
        fn code(v: &Value) -> Option<String> {
            (v["code"].as_i64() != Some(0)).then(|| error_message(&v.to_string()))
        }
        let http = ApiHttp::new(
            HttpPolicy::new("TikTok", "tiktok").body_error(code),
            &dir("body"),
        );
        let err = http
            .get_json(&format!("{}/tiktok", server.endpoint), &[], Auth::None)
            .await
            .unwrap_err();
        assert_eq!(err.message, "TikTok (200): bad advertiser");
        let err = http
            .get_json(&format!("{}/other", server.endpoint), &[], Auth::None)
            .await
            .unwrap_err();
        assert_eq!(err.message, "TikTok (403): no access");
        assert!(!err.rate_limited);
        assert_eq!(server.requests().len(), 2);
    }

    #[tokio::test]
    async fn at_most_four_calls_at_once_per_connection() {
        let in_flight = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        // A raw server that holds each answer 50 ms.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let (f, m) = (in_flight.clone(), most.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let (f, m) = (f.clone(), m.clone());
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let now = f.fetch_add(1, Ordering::SeqCst) + 1;
                    m.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    f.fetch_sub(1, Ordering::SeqCst);
                    let body = "{}";
                    let _ = socket
                        .write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes())
                        .await;
                });
            }
        });
        let connection = dir("permits");
        // Two clients of one connection share its permits.
        let a = ApiHttp::new(HttpPolicy::new("A", "a"), &connection);
        let b = ApiHttp::new(HttpPolicy::new("A", "a"), &connection);
        let calls = (0..12).map(|i| {
            let http = if i % 2 == 0 { a.clone() } else { b.clone() };
            let url = format!("{endpoint}/z");
            async move { http.get_json(&url, &[], Auth::None).await }
        });
        for result in futures::future::join_all(calls).await {
            result.unwrap();
        }
        assert_eq!(most.load(Ordering::SeqCst), MAX_CONCURRENT);
    }

    #[test]
    fn google_rate_limits_are_recognized() {
        assert!(google_rate_limited(429, ""));
        assert!(google_rate_limited(
            403,
            r#"{"error":{"errors":[{"reason":"userRateLimitExceeded"}]}}"#
        ));
        assert!(google_rate_limited(
            400,
            r#"{"error":{"status":"RESOURCE_EXHAUSTED"}}"#
        ));
        assert!(!google_rate_limited(
            403,
            r#"{"error":{"status":"PERMISSION_DENIED"}}"#
        ));
        assert!(!google_rate_limited(
            200,
            r#"{"error":{"status":"RESOURCE_EXHAUSTED"}}"#
        ));
    }

    #[test]
    fn error_messages_of_each_shape() {
        assert_eq!(error_message(r#"{"error":{"message":"a"}}"#), "a");
        assert_eq!(error_message(r#"{"message":"b"}"#), "b");
        assert_eq!(
            error_message(r#"{"error":"c","error_description":"d"}"#),
            "d"
        );
        assert_eq!(error_message(r#"{"error":"c"}"#), "c");
        assert_eq!(error_message(" plain "), "plain");
    }

    #[tokio::test]
    async fn bytes_are_downloaded_under_a_permit_and_rate_limits_retried() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let server = MockServer::start(move |request| {
            let n = seen.fetch_add(1, Ordering::SeqCst);
            if request.target.starts_with("/missing") {
                return MockResponse::json(
                    404,
                    "application/json",
                    serde_json::json!({"message": "gone"}),
                );
            }
            if n == 0 {
                return MockResponse::json(429, "application/json", serde_json::json!({}));
            }
            MockResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "application/zip".into())],
                body: vec![0x50, 0x4b, 0x03, 0x04, 0xff, 0x00],
            }
        })
        .await;
        let http = ApiHttp::new(HttpPolicy::new("Thing", "thing"), &dir("bytes"));
        // A signed URL: its query never reaches a message.
        let bytes = http
            .get_bytes(&format!("{}/file.zip?sig=secret-signature", server.endpoint))
            .await
            .unwrap();
        assert_eq!(bytes, [0x50, 0x4b, 0x03, 0x04, 0xff, 0x00]);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let err = http
            .get_bytes(&format!("{}/missing?sig=secret-signature", server.endpoint))
            .await
            .unwrap_err();
        assert_eq!(err.status, Some(404));
        assert_eq!(err.message, "Thing (404): gone");
        let err = http
            .get_bytes("http://127.0.0.1:1/x?sig=secret-signature")
            .await
            .unwrap_err();
        assert!(!err.message.contains("secret-signature"), "{}", err.message);
    }
}
