//! What the Meta connectors share: the Graph API client ([`Graph`]), its
//! error codes, its `paging.next` links, its insights' dates, and the
//! rule that a metric Meta refuses (error code 100) is left out of that
//! fetch with one warning while the others are kept
//! ([`Graph::insights_dropping_invalid`]).
//!
//! * [`pages`]: `meta`, Facebook Pages and their Instagram Business
//!   accounts.
//! * [`ads`]: `metaads`, the Marketing API's ad accounts.
//! * [`whatsapp`]: `whatsapp`, WhatsApp Business accounts (WABAs).
//!
//! The token always goes in the `Authorization: Bearer` header. Meta's
//! `paging.next` links carry an `access_token` in their query: it is taken
//! out before the link is followed (the header carries the token), and the
//! link's host is replaced by the configured API URL. No URL is ever put in
//! a message or a log line, and a token Meta echoes in an error message is
//! redacted.

#[cfg(feature = "metaads")]
pub mod ads;
#[cfg(feature = "meta")]
pub mod pages;
#[cfg(feature = "whatsapp")]
pub mod whatsapp;

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use chrono::NaiveDate;
use serde_json::Value;

use super::http::{ApiError, ApiHttp, Auth, HttpPolicy};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_API_URL: &str = "https://graph.facebook.com";
pub const DEFAULT_API_VERSION: &str = "v26.0";
/// Time between two refreshes.
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);
/// Days fetched and stored at a time (the Marketing API's insights): a
/// long window is never held in memory whole.
pub const CHUNK_DAYS: i64 = 30;
/// Days of page and Instagram insights per call: the call asks from a day
/// before to a day after (see [`insight_date`]), and Instagram takes at
/// most 30 days per call.
pub const INSIGHTS_CHUNK_DAYS: i64 = 28;
/// The most `paging.next` links followed for one list (a guard against a
/// link that never ends).
pub const MAX_PAGES: usize = 10_000;

/// Meta's rate-limit error codes: application (4), user (17), page (32),
/// "calls within one hour" (613), and the Marketing API's business use
/// case limits (80000 to 80014).
pub fn is_rate_limit_code(code: i64) -> bool {
    matches!(code, 4 | 17 | 32 | 613 | 80_000..=80_014)
}

/// An answer that asks to slow down: HTTP 429, or a rate-limit
/// `error.code` ([`is_rate_limit_code`]).
pub fn meta_rate_limited(status: u16, body: &str) -> bool {
    if status == 429 {
        return true;
    }
    if (200..300).contains(&status) {
        return false;
    }
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["code"].as_i64())
        .is_some_and(is_rate_limit_code)
}

/// Meta's message with its code: `Invalid OAuth access token (code 190)`.
pub fn meta_message(body: &str) -> String {
    let message = super::http::error_message(body);
    match serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["code"].as_i64())
    {
        Some(code) => format!("{message} (code {code})"),
        None => message,
    }
}

/// Whether a message says the token may not read what it asked: HTTP 401
/// or 403, or Meta's codes 10 and 200 to 299 (permission) and 190 (the
/// token is invalid or expired), as [`meta_message`] writes them.
pub fn meta_denied(message: &str) -> bool {
    // A rate limit (codes 4, 17, 32, 613, 80000+) is no refusal, whatever
    // its HTTP status.
    let code = |wanted: &dyn Fn(i64) -> bool| {
        message.match_indices("(code ").any(|(at, _)| {
            let digits: String = message[at + 6..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse::<i64>().is_ok_and(wanted)
        })
    };
    if crate::api::says_limited(message) || code(&is_rate_limit_code) {
        return false;
    }
    if crate::api::http_denied(message) {
        return true;
    }
    code(&|c| matches!(c, 10 | 190 | 200..=299))
}

/// Meta's `error.code` of a failed call.
pub fn error_code(e: &ApiError) -> Option<i64> {
    e.body.as_ref().and_then(|b| b["error"]["code"].as_i64())
}

/// A reader of `driver`'s data source settings in `env`.
pub fn reader<'a>(
    driver: &DriverConfig,
    env: &'a dyn EnvSource,
) -> impl Fn(&str) -> Result<Option<String>> + 'a {
    let declared = data_sources(env);
    let ds = driver.data_source.data_source.clone();
    let pre_aggs = driver.data_source.pre_aggregations;
    move |origin: &str| -> Result<Option<String>> {
        let key = env_key(origin, &declared, Some(&ds), pre_aggs)?;
        Ok(env
            .get(&key)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty()))
    }
}

/// A driver error's message without the `Unable to connect` prefix.
pub fn plain_message(e: &DriverError) -> String {
    match e {
        DriverError::Connection { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

/// The error of a table some entities (pages, accounts) of which failed:
/// each is logged, and the error is the first one's, saying how many more
/// failed.
pub fn failure(service: &str, pool_name: &str, failed: Vec<(String, String)>) -> DriverError {
    for (id, e) in &failed {
        log::warn!("{service}: {id} not refreshed, its previous rows stay: {e}");
    }
    let n = failed.len();
    let (_, first) = failed.into_iter().next().unwrap_or_default();
    DriverError::Connection {
        pool_name: pool_name.to_string(),
        message: if n > 1 {
            format!("{first} (and {} more)", n - 1)
        } else {
            first
        },
    }
}

/// `Ok` when no entity failed, else [`failure`].
pub fn failed_result(service: &str, pool_name: &str, failed: Vec<(String, String)>) -> Result<()> {
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failure(service, pool_name, failed))
    }
}

/// The hex SHA-256 of a token: the credential part of a cache identity.
pub fn token_fingerprint(token: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `text` with every `secret` and every `access_token=…` query value
/// replaced by `[redacted]`.
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for secret in secrets.iter().filter(|s| s.len() >= 4) {
        out = out.replace(secret, "[redacted]");
    }
    let mut result = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(at) = rest.find("access_token=") {
        let (head, tail) = rest.split_at(at + "access_token=".len());
        result.push_str(head);
        let end = tail
            .find(|c: char| c == '&' || c == '"' || c == '\'' || c.is_whitespace())
            .unwrap_or(tail.len());
        if !tail[..end].is_empty() && &tail[..end] != "[redacted]" {
            result.push_str("[redacted]");
        } else {
            result.push_str(&tail[..end]);
        }
        rest = &tail[end..];
    }
    result.push_str(rest);
    result
}

/// `e` with `secrets` redacted from its message and body.
fn redacted(mut e: ApiError, secrets: &[&str]) -> ApiError {
    e.message = redact(&e.message, secrets);
    if let Some(body) = &e.body {
        let text = redact(&body.to_string(), secrets);
        e.body = serde_json::from_str(&text).ok();
    }
    e
}

/// Names of configurable metrics live as long as the process (a table's
/// columns are `&'static str`); each distinct name is kept once.
pub fn intern(name: &str) -> &'static str {
    static NAMES: std::sync::LazyLock<std::sync::Mutex<HashSet<&'static str>>> =
        std::sync::LazyLock::new(Default::default);
    let mut names = super::lock(&NAMES);
    if let Some(found) = names.get(name) {
        return found;
    }
    let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
    names.insert(leaked);
    leaked
}

/// A comma-separated list, trimmed, without empty items or repeats.
pub fn parse_list(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| seen.insert(s.to_string()))
        .map(str::to_string)
        .collect()
}

/// A metric list (`raw`, else `default`): names of lower-case letters,
/// digits and `_`, none of them `reserved` (the table's other columns).
pub fn parse_metrics(
    var: &str,
    raw: Option<&str>,
    default: &str,
    reserved: &[&str],
) -> Result<Vec<&'static str>> {
    let names = parse_list(raw.unwrap_or(default));
    if names.is_empty() {
        return Err(DriverError::Config(format!(
            "{var} needs at least one metric"
        )));
    }
    names
        .iter()
        .map(|name| {
            let valid = name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                && name.chars().next().is_some_and(|c| c.is_ascii_lowercase());
            if !valid {
                return Err(DriverError::Config(format!(
                    "{var}: {name} is not a metric name (lower-case letters, digits and _)"
                )));
            }
            if reserved.contains(&name.as_str()) {
                return Err(DriverError::Config(format!(
                    "{var}: {name} is a column of the table already"
                )));
            }
            Ok(intern(name))
        })
        .collect()
}

/// Days of history: `raw` from 1 to `max`, else `default`.
pub fn parse_days(var: &str, raw: Option<&str>, default: u32, max: u32) -> Result<u32> {
    match raw {
        None => Ok(default),
        Some(v) => v
            .parse::<u32>()
            .ok()
            .filter(|d| (1..=max).contains(d))
            .ok_or_else(|| {
                DriverError::Config(format!(
                    "{var} must be a whole number of days from 1 to {max}, not {v}"
                ))
            }),
    }
}

/// A Graph API version: `v` and a number (`v26.0`).
pub fn parse_version(var: &str, raw: Option<&str>) -> Result<String> {
    let version = raw.unwrap_or(DEFAULT_API_VERSION);
    let digits = version.strip_prefix('v').unwrap_or("");
    let valid = !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        && digits.chars().next().is_some_and(|c| c.is_ascii_digit());
    if valid {
        Ok(version.to_string())
    } else {
        Err(DriverError::Config(format!(
            "{var} must be a Graph API version such as v26.0, not {version}"
        )))
    }
}

/// The first day a fetch reads: `days` back without stored data; else
/// `refetch` days before the newest date stored, never further back than
/// `days`.
pub fn window_start(
    today: NaiveDate,
    days: u32,
    newest: Option<NaiveDate>,
    refetch: i64,
) -> NaiveDate {
    let floor = today - chrono::Duration::days(i64::from(days.max(1)));
    match newest {
        None => floor,
        Some(newest) => (newest - chrono::Duration::days(refetch)).max(floor),
    }
}

/// `from..=to` in chunks of at most `size` days, oldest first.
pub fn date_chunks(from: NaiveDate, to: NaiveDate, size: i64) -> Vec<(NaiveDate, NaiveDate)> {
    let mut chunks = Vec::new();
    let mut start = from;
    while start <= to {
        let end = (start + chrono::Duration::days(size.max(1) - 1)).min(to);
        chunks.push((start, end));
        start = end + chrono::Duration::days(1);
    }
    chunks
}

/// The Unix time of `day`'s midnight, UTC.
pub fn unix_day(day: NaiveDate) -> String {
    day.and_hms_opt(0, 0, 0)
        .map(|t| t.and_utc().timestamp())
        .unwrap_or_default()
        .to_string()
}

/// The day a daily insight value counts: its `end_time` is the end of that
/// day (`2026-06-02T07:00:00+0000` is the end of June 1st, Pacific time).
/// Meta gives the values whose `end_time` is within `(since, until]`, so
/// days `start..=end` are asked as `since` = start − 1 and `until` =
/// end + 2 (midnight UTC), and the days outside are left out.
pub fn insight_date(end_time: &str) -> Option<NaiveDate> {
    let t = chrono::DateTime::parse_from_str(end_time, "%Y-%m-%dT%H:%M:%S%z").ok()?;
    Some((t - chrono::Duration::days(1)).date_naive())
}

/// A Graph time (`2026-06-01T12:00:00+0000`) as `2026-06-01 12:00:00`
/// (UTC), for a TIMESTAMP column; null when it is not one.
pub fn timestamp(v: &Value) -> Value {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%z").ok())
        .map(|t| {
            Value::String(
                t.with_timezone(&chrono::Utc)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string(),
            )
        })
        .unwrap_or(Value::Null)
}

/// A number or a numeric text as is; anything else (a breakdown object,
/// a missing value) null.
pub fn number(v: &Value) -> Value {
    match v {
        Value::Number(_) => v.clone(),
        Value::String(s) if s.trim().parse::<f64>().is_ok() => v.clone(),
        _ => Value::Null,
    }
}

/// A text or a number as text; anything else null.
pub fn text(v: &Value) -> Value {
    match v {
        Value::String(_) => v.clone(),
        Value::Number(n) => Value::String(n.to_string()),
        _ => Value::Null,
    }
}

/// The Graph API of one connection.
#[derive(Clone)]
pub struct Graph {
    http: ApiHttp,
    /// Scheme and host, without a trailing `/`.
    api_url: String,
    version: String,
}

impl std::fmt::Debug for Graph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Graph")
            .field("api_url", &self.api_url)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl Graph {
    pub fn new(policy: HttpPolicy, connection: &Path, api_url: &str, version: &str) -> Self {
        Self {
            http: ApiHttp::new(policy, connection),
            api_url: api_url.trim_end_matches('/').to_string(),
            version: version.to_string(),
        }
    }

    pub fn service(&self) -> &'static str {
        self.http.policy().service
    }

    fn url(&self, path: &str) -> String {
        format!(
            "{}/{}/{}",
            self.api_url,
            self.version,
            path.trim_start_matches('/')
        )
    }

    /// `GET {api}/{version}/{path}?query` with `token` as the Bearer.
    pub async fn get(
        &self,
        path: &str,
        query: &[(&str, &str)],
        token: &str,
    ) -> std::result::Result<Value, ApiError> {
        self.http
            .get_json(&self.url(path), query, Auth::Bearer(token))
            .await
            .map_err(|e| redacted(e, &[token]))
    }

    /// A `paging.next` link, without its `access_token` and on the
    /// configured API URL's host; `None` when it is not a URL.
    pub fn next_url(&self, next: &str) -> Option<String> {
        let parsed = url::Url::parse(next).ok()?;
        let pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(k, _)| k != "access_token")
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let mut out = url::Url::parse(&format!("{}{}", self.api_url, parsed.path())).ok()?;
        if pairs.is_empty() {
            out.set_query(None);
        } else {
            out.query_pairs_mut().clear().extend_pairs(pairs);
        }
        Some(out.to_string())
    }

    /// Every page of the list at `path`: `on_page` gets each page's `data`
    /// and says whether to go on; the `paging.next` links are followed
    /// until there is none (or `on_page` says stop).
    pub async fn get_all(
        &self,
        path: &str,
        query: &[(&str, &str)],
        token: &str,
        mut on_page: impl FnMut(Vec<Value>) -> bool,
    ) -> std::result::Result<(), ApiError> {
        let mut answer = self.get(path, query, token).await?;
        let mut seen = HashSet::new();
        for _ in 0..MAX_PAGES {
            let data = match answer.get_mut("data").map(Value::take) {
                Some(Value::Array(data)) => data,
                _ => Vec::new(),
            };
            let empty = data.is_empty();
            if !on_page(data) || empty {
                return Ok(());
            }
            let Some(next) = answer["paging"]["next"]
                .as_str()
                .and_then(|n| self.next_url(n))
            else {
                return Ok(());
            };
            if !seen.insert(next.clone()) {
                return Ok(());
            }
            answer = self
                .http
                .get_json(&next, &[], Auth::Bearer(token))
                .await
                .map_err(|e| redacted(e, &[token]))?;
        }
        Ok(())
    }

    /// The insights `call(metrics)` asks for, as its `data` entries. When
    /// Meta refuses the list as invalid (error code 100), each metric is
    /// asked alone: the refused ones are left out (with one warning per
    /// metric in `warned`, the fetch's), the others' entries are kept, and
    /// they are returned with the refused names. When every metric is
    /// refused alone too, the request itself is wrong (a page that does not
    /// exist is code 100 too): the first error is returned.
    pub async fn insights_dropping_invalid<F, Fut>(
        &self,
        metrics: &[&'static str],
        warned: &mut HashSet<&'static str>,
        call: F,
    ) -> std::result::Result<(Vec<Value>, Vec<&'static str>), ApiError>
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = std::result::Result<Value, ApiError>>,
    {
        let data_of = |mut v: Value| match v.get_mut("data").map(Value::take) {
            Some(Value::Array(data)) => data,
            _ => Vec::new(),
        };
        let first = match call(metrics.join(",")).await {
            Ok(v) => return Ok((data_of(v), Vec::new())),
            Err(e) if error_code(&e) == Some(100) && metrics.len() > 1 => e,
            Err(e) => return Err(e),
        };
        let mut data = Vec::new();
        let mut refused = Vec::new();
        for metric in metrics {
            match call(metric.to_string()).await {
                Ok(v) => data.extend(data_of(v)),
                Err(e) if error_code(&e) == Some(100) => refused.push((*metric, e.message)),
                Err(e) => return Err(e),
            }
        }
        if refused.len() == metrics.len() {
            return Err(first);
        }
        for (metric, message) in &refused {
            if warned.insert(metric) {
                log::warn!(
                    "{}: the metric {metric} was refused and is left out of this fetch: {message}",
                    self.service()
                );
            }
        }
        Ok((data, refused.into_iter().map(|(m, _)| m).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aws_test_server::{MockResponse, MockServer};
    use serde_json::json;

    fn dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("meta-graph-test-{name}-{}", std::process::id()))
    }

    const POLICY: HttpPolicy = HttpPolicy::new("Meta", "meta")
        .rate_limited(meta_rate_limited)
        .with_message(meta_message);

    #[test]
    fn rate_limit_codes_are_recognized() {
        for code in [4, 17, 32, 613, 80_000, 80_004, 80_014] {
            let body = json!({"error": {"code": code, "message": "x"}}).to_string();
            assert!(meta_rate_limited(400, &body), "{code}");
        }
        for code in [1, 100, 190, 200, 80_015] {
            let body = json!({"error": {"code": code, "message": "x"}}).to_string();
            assert!(!meta_rate_limited(400, &body), "{code}");
        }
        assert!(meta_rate_limited(429, ""));
        assert!(!meta_rate_limited(200, r#"{"error":{"code":17}}"#));
    }

    #[test]
    fn messages_carry_the_code_and_secrets_are_redacted() {
        assert_eq!(
            meta_message(r#"{"error":{"message":"Invalid OAuth access token.","code":190}}"#),
            "Invalid OAuth access token. (code 190)"
        );
        assert_eq!(
            redact(
                "Malformed access token EAAsecret at https://x/v21.0/me?access_token=EAAother&a=1",
                &["EAAsecret"]
            ),
            "Malformed access token [redacted] at https://x/v21.0/me?access_token=[redacted]&a=1"
        );
    }

    #[test]
    fn next_links_lose_the_token_and_keep_the_configured_host() {
        let graph = Graph::new(POLICY, &dir("next"), "http://127.0.0.1:9/", "v21.0");
        let next = graph
            .next_url(
                "https://graph.facebook.com/v21.0/123/posts?access_token=EAAsecret&limit=100&after=QVFI%3D",
            )
            .unwrap();
        assert_eq!(
            next,
            "http://127.0.0.1:9/v21.0/123/posts?limit=100&after=QVFI%3D"
        );
        assert!(graph.next_url("not a url").is_none());
    }

    #[test]
    fn helpers() {
        assert_eq!(
            insight_date("2026-06-02T07:00:00+0000"),
            NaiveDate::from_ymd_opt(2026, 6, 1)
        );
        assert_eq!(
            timestamp(&json!("2026-06-01T12:00:00-0300")),
            json!("2026-06-01 15:00:00")
        );
        assert_eq!(number(&json!({"a": 1})), Value::Null);
        assert_eq!(number(&json!("12.5")), json!("12.5"));
        let d = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let chunks = date_chunks(d("2026-01-01"), d("2026-03-01"), CHUNK_DAYS);
        assert_eq!(
            chunks,
            [
                (d("2026-01-01"), d("2026-01-30")),
                (d("2026-01-31"), d("2026-03-01"))
            ]
        );
        let today = d("2026-06-15");
        assert_eq!(window_start(today, 90, None, 28), d("2026-03-17"));
        assert_eq!(
            window_start(today, 90, Some(d("2026-06-14")), 28),
            d("2026-05-17")
        );
        assert_eq!(
            window_start(today, 90, Some(d("2025-01-01")), 28),
            d("2026-03-17")
        );
        assert!(parse_version("V", Some("v21.0")).is_ok());
        assert!(parse_version("V", Some("21")).is_err());
        assert!(parse_metrics("M", Some("reach, Bad-Name"), "x", &[]).is_err());
        assert!(parse_metrics("M", Some("date"), "x", &["date"]).is_err());
        assert_eq!(
            parse_metrics("M", None, "reach,reach,views", &[]).unwrap(),
            ["reach", "views"]
        );
        assert_eq!(token_fingerprint("a").len(), 64);
    }

    #[tokio::test]
    async fn paging_next_is_followed_with_the_token_in_the_header_only() {
        let server = MockServer::start(|request| {
            let base = format!("http://{}", request.header("host").unwrap());
            let page = |n: u32, next: Option<&str>| {
                let mut body =
                    json!({"data": [{"id": format!("p{n}a")}, {"id": format!("p{n}b")}]});
                if let Some(next) = next {
                    body["paging"] = json!({"next": format!("{base}/v21.0/{next}")});
                }
                MockResponse::json(200, "application/json", body)
            };
            if request.target.contains("after=2") {
                page(3, None)
            } else if request.target.contains("after=1") {
                page(
                    2,
                    Some("me/accounts?access_token=EAAsecret&limit=2&after=2"),
                )
            } else {
                page(
                    1,
                    Some("me/accounts?access_token=EAAsecret&limit=2&after=1"),
                )
            }
        })
        .await;
        let graph = Graph::new(POLICY, &dir("paging"), &server.endpoint, "v21.0");
        let mut ids = Vec::new();
        graph
            .get_all("me/accounts", &[("limit", "2")], "EAAsecret", |data| {
                ids.extend(data.iter().map(|d| d["id"].as_str().unwrap().to_string()));
                true
            })
            .await
            .unwrap();
        assert_eq!(ids, ["p1a", "p1b", "p2a", "p2b", "p3a", "p3b"]);
        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        for r in &requests {
            assert!(!r.target.contains("access_token"), "{}", r.target);
            assert_eq!(r.header("authorization"), Some("Bearer EAAsecret"));
        }
        assert_eq!(requests[1].target, "/v21.0/me/accounts?limit=2&after=1");
    }
}
