//! `threads` against an in-process fake of the Threads API
//! (`/v1.0/…` and `/refresh_access_token`). Nothing here calls Meta.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use super::*;
use crate::api::ApiDriver;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::driver::Driver;
use crate::types::QueryOptions;

const TOKEN: &str = "THAAconfigured-threads-token-secret";
/// Tokens the fake issues on each refresh: `<prefix><n>`.
const ROTATED: &str = "THAArotated-threads-secret-";
const USER: &str = "17841400001";
const USERNAME: &str = "cube_threads";
const POSTS: [&str; 5] = ["180001", "180002", "180003", "180004", "180005"];
/// A Unix time of the tests' clock.
const T0: u64 = 1_780_000_000;
const DAY_SECS: u64 = 86_400;
/// The `expires_in` of a renewed token by default (about 60 days).
const LIFETIME: u64 = 5_183_944;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
}

fn day(back: i64) -> NaiveDate {
    today() - chrono::Duration::days(back)
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-threads-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "threads".to_string()),
        ("CUBEJS_DB_THREADS_ACCESS_TOKEN", TOKEN.to_string()),
        ("CUBEJS_DB_THREADS_API_URL", endpoint.to_string()),
        ("CUBEJS_API_CACHE_DIR", cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn config(env: &HashMap<String, String>) -> Result<ThreadsConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    ThreadsConfig::from_env_source(driver, env)
}

/// A driver of `env` whose clock says `now` (Unix seconds) and today is
/// [`today`].
fn driver_at(env: &HashMap<String, String>, now: u64) -> ApiDriver<ThreadsSource> {
    let mut config = config(env).unwrap();
    config.page_size = 2;
    let source = ThreadsSource::new(config);
    source.set_today(Some(today()));
    source.set_now(Some(now));
    ApiDriver::idle(source).unwrap()
}

fn driver_for(endpoint: &str, cache: &Path) -> ApiDriver<ThreadsSource> {
    driver_at(&env_for(endpoint, cache), T0)
}

/// One call the fake received.
#[derive(Debug, Clone)]
struct Call {
    path: String,
    query: HashMap<String, String>,
    /// The Bearer token sent, if any.
    bearer: Option<String>,
    target: String,
}

impl Call {
    fn metrics(&self) -> Vec<String> {
        self.query
            .get("metric")
            .map(|m| m.split(',').map(str::to_string).collect())
            .unwrap_or_default()
    }
}

fn query_of(target: &str) -> (String, HashMap<String, String>) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    (
        path.to_string(),
        url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect(),
    )
}

fn graph_error(status: u16, code: i64, message: &str) -> MockResponse {
    MockResponse::json(
        status,
        "application/json",
        json!({"error": {"message": message, "type": "OAuthException", "code": code}}),
    )
}

fn expired() -> MockResponse {
    graph_error(400, 190, "Error validating access token: Session has expired")
}

/// The fake Threads API. The user has daily insights for every day; five
/// posts, two per page.
struct Fake {
    /// Tokens data calls accept.
    valid: Mutex<HashSet<String>>,
    /// Tokens the refresh endpoint accepts (data calls may refuse them).
    refreshable: Mutex<HashSet<String>>,
    /// A metric answered with error code 100 whenever it is asked.
    refused_metric: Mutex<Option<String>>,
    /// The id `/me` and `/{USER}` answer.
    me: Mutex<String>,
    rotated: AtomicUsize,
    /// The `expires_in` of the tokens the refresh issues.
    expires_in: AtomicU64,
    phase: AtomicI64,
    calls: Mutex<Vec<Call>>,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            valid: Mutex::new([TOKEN.to_string()].into_iter().collect()),
            refreshable: Mutex::new([TOKEN.to_string()].into_iter().collect()),
            refused_metric: Mutex::new(None),
            me: Mutex::new(USER.to_string()),
            rotated: AtomicUsize::new(0),
            expires_in: AtomicU64::new(LIFETIME),
            phase: AtomicI64::new(0),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }

    fn refreshes(&self) -> Vec<String> {
        self.calls()
            .iter()
            .filter(|c| c.path == "/refresh_access_token")
            .map(|c| c.query["access_token"].clone())
            .collect()
    }

    /// The Bearer tokens of the data calls, in order, without repeats.
    fn bearers(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in self.calls() {
            if let Some(b) = c.bearer {
                if out.last() != Some(&b) {
                    out.push(b);
                }
            }
        }
        out
    }

    fn views(&self, d: NaiveDate) -> i64 {
        d.ordinal() as i64 + 1000 * self.phase.load(Ordering::SeqCst)
    }

    fn total(metric: &str, d: NaiveDate) -> i64 {
        match metric {
            "likes" => d.day() as i64,
            "replies" => 2,
            "reposts" => 3,
            "quotes" => 4,
            other => panic!("no total {other}"),
        }
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        let (path, query) = query_of(&request.target);
        let bearer = request
            .header("authorization")
            .map(|v| v.trim_start_matches("Bearer ").to_string());
        self.calls.lock().unwrap().push(Call {
            path: path.clone(),
            query: query.clone(),
            bearer: bearer.clone(),
            target: request.target.clone(),
        });
        if path == "/refresh_access_token" {
            assert_eq!(query["grant_type"], "th_refresh_token");
            let sent = query.get("access_token").cloned().unwrap_or_default();
            if !self.refreshable.lock().unwrap().contains(&sent) {
                // Echoes the token, as an error may: it must be redacted.
                return graph_error(
                    400,
                    190,
                    &format!("Error validating access token {sent}: Session has expired"),
                );
            }
            let n = self.rotated.fetch_add(1, Ordering::SeqCst) + 1;
            let new = format!("{ROTATED}{n}");
            self.valid.lock().unwrap().insert(new.clone());
            self.refreshable.lock().unwrap().insert(new.clone());
            return MockResponse::json(
                200,
                "application/json",
                json!({"access_token": new, "token_type": "bearer",
                    "expires_in": self.expires_in.load(Ordering::SeqCst)}),
            );
        }
        if !bearer
            .as_ref()
            .is_some_and(|b| self.valid.lock().unwrap().contains(b))
        {
            return expired();
        }
        let Some(rest) = path.strip_prefix("/v1.0/") else {
            return graph_error(400, 100, "Unsupported get request");
        };
        let metrics: Vec<String> = query
            .get("metric")
            .map(|m| m.split(',').map(str::to_string).collect())
            .unwrap_or_default();
        if let Some(refused) = self.refused_metric.lock().unwrap().as_ref() {
            if metrics.contains(refused) {
                return graph_error(
                    400,
                    100,
                    "(#100) The value must be a valid insights metric",
                );
            }
        }
        let ok = |v: Value| MockResponse::json(200, "application/json", v);
        let me = self.me.lock().unwrap().clone();
        if rest == "me" || rest == USER {
            return ok(json!({"id": me, "username": USERNAME, "name": "Cube Threads"}));
        }
        if rest == format!("{USER}/threads_insights") {
            let unix = |k: &str| {
                query.get(k).map(|v| {
                    chrono::DateTime::from_timestamp(v.parse::<i64>().unwrap(), 0)
                        .unwrap()
                        .date_naive()
                })
            };
            let (since, until) = (unix("since"), unix("until"));
            let mut data = Vec::new();
            for m in &metrics {
                let entry = match m.as_str() {
                    "followers_count" => {
                        assert!(since.is_none(), "followers_count takes no since");
                        json!({"name": m, "period": "day", "total_value": {"value": 1234}})
                    }
                    "views" => {
                        let (since, until) = (since.unwrap(), until.unwrap());
                        let mut values = Vec::new();
                        let mut d = since;
                        while d < until {
                            let end = (d + chrono::Duration::days(1))
                                .format("%Y-%m-%dT08:00:00+0000")
                                .to_string();
                            values.push(json!({"value": self.views(d), "end_time": end}));
                            d += chrono::Duration::days(1);
                        }
                        json!({"name": "views", "period": "day", "values": values})
                    }
                    other => {
                        let (since, until) = (since.unwrap(), until.unwrap());
                        assert_eq!(until - since, chrono::Duration::days(1), "a total of one day");
                        json!({"name": other, "period": "day",
                            "total_value": {"value": Self::total(other, since)}})
                    }
                };
                data.push(entry);
            }
            return ok(json!({"data": data}));
        }
        if rest == format!("{USER}/threads") {
            let post = |i: usize| {
                json!({
                    "id": POSTS[i],
                    "timestamp": format!("2026-06-0{}T10:00:00+0000", i + 1),
                    "media_type": "TEXT_POST",
                    "text": format!("post {}", i + 1),
                    "permalink": format!("https://www.threads.com/@{USERNAME}/post/{}", i + 1),
                })
            };
            return match query.get("after").map(String::as_str) {
                None => ok(json!({"data": [post(0), post(1)],
                    "paging": {"cursors": {"before": "b1", "after": "c1"}}})),
                Some("c1") => ok(json!({"data": [post(2), post(3)],
                    "paging": {"cursors": {"before": "b2", "after": "c2"}}})),
                Some("c2") => ok(json!({"data": [post(4)],
                    "paging": {"cursors": {"before": "b3"}}})),
                Some(other) => panic!("unexpected cursor {other}"),
            };
        }
        if let Some(post) = rest.strip_suffix("/insights") {
            let n = POSTS.iter().position(|p| *p == post).expect("a post") as i64 + 1;
            let data: Vec<Value> = metrics
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    json!({"name": m, "period": "lifetime",
                        "values": [{"value": n * 10 + i as i64}]})
                })
                .collect();
            return ok(json!({"data": data}));
        }
        graph_error(400, 100, "Unsupported get request")
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

async fn rows(driver: &ApiDriver<ThreadsSource>, sql: &str) -> Vec<Vec<Value>> {
    driver
        .query(sql, &[], &QueryOptions::default())
        .await
        .unwrap()
        .rows
}

fn as_i64(v: &Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .or_else(|| v.as_f64().map(|f| f as i64))
        .unwrap_or_else(|| panic!("not a number: {v}"))
}

async fn count(driver: &ApiDriver<ThreadsSource>, sql: &str) -> i64 {
    as_i64(&rows(driver, sql).await[0][0])
}

fn assert_no_secret(text: &str) {
    for secret in [TOKEN, ROTATED] {
        assert!(!text.contains(secret), "{text}");
    }
}

/// The days of the per-day total calls, in order.
fn total_days(fake: &Fake) -> Vec<NaiveDate> {
    fake.calls()
        .iter()
        .filter(|c| c.path.ends_with("/threads_insights") && c.metrics().contains(&"likes".into()))
        .map(|c| {
            chrono::DateTime::from_timestamp(c.query["since"].parse().unwrap(), 0)
                .unwrap()
                .date_naive()
        })
        .collect()
}

#[tokio::test]
async fn threads_fetches_profile_daily_and_paged_posts() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    // The user found through `/me`.
    assert_eq!(driver.visible_entities(), [USER]);

    let profile = rows(
        &driver,
        "SELECT user_id, username, name, followers_count FROM threads.profile",
    )
    .await;
    assert_eq!(profile.len(), 1);
    assert_eq!(profile[0][0], json!(USER));
    assert_eq!(profile[0][1], json!(USERNAME));
    assert_eq!(profile[0][2], json!("Cube Threads"));
    assert_eq!(as_i64(&profile[0][3]), 1234);

    // 90 days, up to yesterday, one row each.
    assert_eq!(count(&driver, "SELECT count(*) FROM threads.user_daily").await, 90);
    assert_eq!(
        count(&driver, "SELECT count(DISTINCT date) FROM threads.user_daily").await,
        90
    );
    let span = rows(
        &driver,
        "SELECT CAST(min(date) AS VARCHAR), CAST(max(date) AS VARCHAR) FROM threads.user_daily",
    )
    .await;
    assert_eq!(span[0], [json!(ymd(day(90))), json!(ymd(day(1)))]);
    let d = day(10);
    let r = rows(
        &driver,
        &format!(
            "SELECT user_id, views, likes, replies, reposts, quotes FROM threads.user_daily \
             WHERE date = DATE '{}'",
            ymd(d)
        ),
    )
    .await;
    assert_eq!(r[0][0], json!(USER));
    assert_eq!(as_i64(&r[0][1]), fake.views(d));
    assert_eq!(as_i64(&r[0][2]), d.day() as i64);
    assert_eq!(
        [as_i64(&r[0][3]), as_i64(&r[0][4]), as_i64(&r[0][5])],
        [2, 3, 4]
    );

    // Five posts over three pages, each once, with their insights.
    assert_eq!(count(&driver, "SELECT count(*) FROM threads.posts").await, 5);
    assert_eq!(
        count(&driver, "SELECT count(DISTINCT id) FROM threads.posts").await,
        5
    );
    let p = rows(
        &driver,
        &format!(
            "SELECT user_id, CAST(timestamp AS VARCHAR), media_type, text, permalink, views, likes, \
             replies, reposts, quotes, shares FROM threads.posts WHERE id = '{}'",
            POSTS[2]
        ),
    )
    .await;
    assert_eq!(p[0][0], json!(USER));
    assert_eq!(p[0][1], json!("2026-06-03 10:00:00"));
    assert_eq!(p[0][2], json!("TEXT_POST"));
    assert_eq!(p[0][3], json!("post 3"));
    assert_eq!(
        p[0][4],
        json!(format!("https://www.threads.com/@{USERNAME}/post/3"))
    );
    let values: Vec<i64> = p[0][5..].iter().map(as_i64).collect();
    assert_eq!(values, [30, 31, 32, 33, 34, 35]);

    let listing: Vec<Call> = fake
        .calls()
        .into_iter()
        .filter(|c| c.path == format!("/v1.0/{USER}/threads"))
        .collect();
    assert_eq!(listing.len(), 3);
    let afters: Vec<Option<&str>> = listing
        .iter()
        .map(|c| c.query.get("after").map(String::as_str))
        .collect();
    assert_eq!(afters, [None, Some("c1"), Some("c2")]);
    for c in &listing {
        assert_eq!(c.query["limit"], "2");
        assert_eq!(c.query["since"], ymd(day(90)));
    }

    // A token seen for the first time is renewed first (its age is not
    // known); the data calls carry the renewed token, in the header only.
    assert_eq!(fake.refreshes(), [TOKEN]);
    let renewed = format!("{ROTATED}1");
    for c in fake.calls() {
        if c.path == "/refresh_access_token" {
            continue;
        }
        assert!(!c.target.contains("access_token"), "{}", c.target);
        assert_eq!(c.bearer.as_deref(), Some(renewed.as_str()), "{}", c.target);
    }
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn threads_refetches_the_last_7_days() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    assert_eq!(total_days(&fake).first(), Some(&day(90)));

    fake.clear();
    fake.phase.store(1, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    let days = total_days(&fake);
    assert_eq!(days.first(), Some(&day(8)), "{days:?}");
    assert_eq!(days.last(), Some(&day(1)));
    assert_eq!(days.len(), 8);
    assert_eq!(count(&driver, "SELECT count(*) FROM threads.user_daily").await, 90);
    let views = |d: NaiveDate| {
        format!(
            "SELECT views FROM threads.user_daily WHERE date = DATE '{}'",
            ymd(d)
        )
    };
    // Re-read days take the new values; older ones keep theirs.
    assert_eq!(
        count(&driver, &views(day(5))).await,
        day(5).ordinal() as i64 + 1000
    );
    assert_eq!(count(&driver, &views(day(20))).await, day(20).ordinal() as i64);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn threads_drops_a_refused_metric_once() {
    let fake = Fake::new();
    *fake.refused_metric.lock().unwrap() = Some("quotes".to_string());
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    assert_eq!(count(&driver, "SELECT count(*) FROM threads.user_daily").await, 90);
    assert_eq!(
        count(&driver, "SELECT count(quotes) FROM threads.user_daily").await,
        0
    );
    assert_eq!(
        count(&driver, "SELECT count(likes) FROM threads.user_daily").await,
        90
    );
    assert_eq!(count(&driver, "SELECT count(*) FROM threads.posts").await, 5);
    assert_eq!(count(&driver, "SELECT count(quotes) FROM threads.posts").await, 0);
    assert_eq!(count(&driver, "SELECT count(shares) FROM threads.posts").await, 5);
    // One warning for the whole refresh, and the metric is not asked again
    // once refused: once in the list, once alone.
    assert_eq!(driver.source().warned_metrics(), ["quotes"]);
    let asked = fake
        .calls()
        .iter()
        .filter(|c| c.metrics().contains(&"quotes".to_string()))
        .count();
    assert_eq!(asked, 2);
    let _ = std::fs::remove_dir_all(&cache);
}

/// What the token file says: the token kept and when it is renewed next.
fn kept(path: &Path) -> (Option<String>, u64) {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    (
        v["access_token"].as_str().map(str::to_string),
        v["renew_at"].as_u64().unwrap(),
    )
}

#[tokio::test]
async fn threads_renews_a_new_token_and_keeps_it_after_a_restart() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);

    // First sight: its age is unknown, so it is renewed at once, and the
    // next renewal is when half of the new token's lifetime has passed.
    let driver = driver_at(&env, T0);
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [TOKEN]);
    let first = format!("{ROTATED}1");
    assert_eq!(fake.bearers(), [first.clone()]);
    let config = driver.source().threads_config().clone();
    let path = config.secrets_dir.join(TOKEN_FILE);
    assert_eq!(kept(&path), (Some(first.clone()), T0 + LIFETIME / 2));
    // The renewal's URL carries the token; no message does.
    if let Some(e) = driver.last_refresh_error() {
        assert_no_secret(&e);
    }
    assert_no_secret(&format!("{:?}", driver.source()));

    // Kept outside every DuckDB directory, private.
    assert!(path.is_absolute());
    assert!(!config.secrets_dir.starts_with(&config.cache_dir));
    let own = driver.entity_dir(USER);
    assert!(own.is_dir(), "{}", own.display());
    assert!(!path.starts_with(own.parent().unwrap()), "{}", path.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&config.secrets_dir), 0o700);
        assert_eq!(mode(config.secrets_dir.parent().unwrap()), 0o700);
    }
    let leftovers: Vec<_> = std::fs::read_dir(&config.secrets_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, [TOKEN_FILE]);
    let err = driver
        .query(
            &format!("SELECT * FROM read_text('{}')", path.display()),
            &[],
            &QueryOptions::default(),
        )
        .await
        .unwrap_err()
        .to_string();
    assert_no_secret(&err);

    // A restart before the renewal is due: the kept token is read back (the
    // configured one no longer works) and not renewed.
    fake.valid.lock().unwrap().remove(TOKEN);
    fake.refreshable.lock().unwrap().remove(TOKEN);
    fake.clear();
    let driver = driver_at(&env, T0 + LIFETIME / 2 - 1);
    driver.refresh_now().await.unwrap();
    assert!(fake.refreshes().is_empty());
    assert_eq!(fake.bearers(), [first.clone()]);
    assert_eq!(count(&driver, "SELECT count(*) FROM threads.posts").await, 5);

    // Due: the kept token is the one renewed. The new one lives 1000 s.
    fake.expires_in.store(1000, Ordering::SeqCst);
    fake.clear();
    let t1 = T0 + LIFETIME / 2;
    let driver = driver_at(&env, t1);
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [first]);
    let second = format!("{ROTATED}2");
    assert_eq!(fake.bearers(), [second.clone()]);
    assert_eq!(kept(&path), (Some(second.clone()), t1 + 500));

    // The schedule follows that lifetime: not before half of it, then yes.
    fake.clear();
    driver_at(&env, t1 + 499).refresh_now().await.unwrap();
    assert!(fake.refreshes().is_empty());
    fake.clear();
    driver_at(&env, t1 + 500).refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [second]);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn threads_a_failed_renewal_keeps_the_working_token() {
    let fake = Fake::new();
    // Too young (or otherwise refused) to renew; the token still works.
    fake.refreshable.lock().unwrap().clear();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    // Tried once in the refresh, the data read with the configured token.
    assert_eq!(fake.refreshes(), [TOKEN]);
    assert_eq!(fake.bearers(), [TOKEN.to_string()]);
    assert_eq!(count(&driver, "SELECT count(*) FROM threads.posts").await, 5);
    // Its error, which echoed the token, is redacted.
    let e = driver.source().last_renewal_error().expect("the renewal's error");
    assert!(e.contains("[redacted]"), "{e}");
    assert!(e.contains("code 190"), "{e}");
    assert_no_secret(&e);
    assert!(driver.last_refresh_error().is_none());
    // Nothing kept: tried again on the next refresh.
    let config = driver.source().threads_config().clone();
    assert!(!config.secrets_dir.join(TOKEN_FILE).exists());
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [TOKEN]);
    // Once it is accepted, the renewed token is used.
    fake.refreshable.lock().unwrap().insert(TOKEN.to_string());
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [TOKEN]);
    assert_eq!(fake.bearers(), [format!("{ROTATED}1")]);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn threads_refreshes_a_token_refused_as_expired() {
    let fake = Fake::new();
    let cache = scratch_dir();
    // A kept token, not due for renewal, that data calls refuse (code 190)
    // while the refresh endpoint still takes it.
    let kept_token = "THAArotated-threads-secret-kept";
    fake.refreshable.lock().unwrap().insert(kept_token.to_string());
    let server = serve(fake.clone()).await;
    let env = env_for(&server.endpoint, &cache);
    let config = config(&env).unwrap();
    crate::api::secrets::persist(
        &config.secrets_dir,
        TOKEN_FILE,
        &json!({"access_token": kept_token, "renew_at": T0 + 10 * DAY_SECS}).to_string(),
    )
    .unwrap();
    let driver = driver_at(&env, T0);
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [kept_token]);
    assert_eq!(fake.bearers(), [kept_token.to_string(), format!("{ROTATED}1")]);
    assert_eq!(count(&driver, "SELECT count(*) FROM threads.posts").await, 5);
    let _ = std::fs::remove_dir_all(&cache);
}

/// A token refused as expired while another driver or process of the
/// connection kept a newer one: that one is read and used, not renewed
/// from the refused one.
#[tokio::test]
async fn threads_a_refused_token_takes_a_newer_kept_one() {
    let fake = Fake::new();
    let cache = scratch_dir();
    let (old, newer) = ("THAArotated-threads-secret-old", "THAArotated-threads-secret-newer");
    // The old token is refused everywhere; the newer one works.
    fake.valid.lock().unwrap().insert(newer.to_string());
    let server = serve(fake.clone()).await;
    let env = env_for(&server.endpoint, &cache);
    let config = config(&env).unwrap();
    let write = |token: &str, renew_at: u64| {
        crate::api::secrets::persist(
            &config.secrets_dir,
            TOKEN_FILE,
            &json!({"access_token": token, "renew_at": renew_at}).to_string(),
        )
        .unwrap()
    };
    write(old, T0 + 10 * DAY_SECS);
    let driver = driver_at(&env, T0);
    // Loaded, then the other one renews.
    driver.source().probe().await.unwrap_err();
    write(newer, T0 + 20 * DAY_SECS);
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert!(fake.refreshes().is_empty(), "{:?}", fake.refreshes());
    assert_eq!(fake.bearers(), [old.to_string(), newer.to_string()]);
    assert_eq!(count(&driver, "SELECT count(*) FROM threads.posts").await, 5);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn threads_auth_error_reaches_test_connection() {
    let fake = Fake::new();
    fake.valid.lock().unwrap().clear();
    fake.refreshable.lock().unwrap().clear();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    let err = driver.test_connection().await.unwrap_err();
    let text = err.to_string();
    assert!(text.contains("Threads (400)"), "{text}");
    assert!(text.contains("code 190"), "{text}");
    assert_no_secret(&text);
    assert!(driver.source().denies_access(&err));
    // The renewal was tried once only (not again on the 190).
    assert_eq!(fake.refreshes(), [TOKEN]);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn threads_test_connection_succeeds() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.test_connection().await.unwrap();
    let calls = fake.calls();
    let first = calls
        .iter()
        .find(|c| c.path != "/refresh_access_token")
        .unwrap();
    assert_eq!(first.path, "/v1.0/me");
    assert_eq!(first.query["fields"], "id");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn threads_checks_the_configured_user_is_the_tokens() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_THREADS_USER_ID".into(), USER.into());
    let driver = driver_at(&env, T0);
    assert_eq!(driver.source().entities(), [USER]);
    assert!(!driver.source().discovers_entities());
    driver.verify_now().await.unwrap();
    let check = fake.calls().last().cloned().unwrap();
    assert_eq!(check.path, format!("/v1.0/{USER}"));
    assert_eq!(check.query["fields"], "id");

    // The token is another user's: refused.
    *fake.me.lock().unwrap() = "555".to_string();
    let err = driver.source().verify_entity(USER).await.unwrap_err();
    assert!(err.to_string().contains("(403)"), "{err}");
    assert!(driver.source().denies_access(&err));
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn threads_errors_are_classified() {
    let cache = scratch_dir();
    let source = ThreadsSource::new(config(&env_for("http://127.0.0.1:1", &cache)).unwrap());
    let err = |m: &str| DriverError::Connection {
        pool_name: "threads".into(),
        message: m.into(),
    };
    assert!(source.denies_access(&err("Threads (400): Session has expired (code 190)")));
    assert!(source.denies_access(&err("Threads (403): x")));
    assert!(source.denies_access(&err("Threads (400): Permissions error (code 10)")));
    assert!(!source.denies_access(&err("Threads (403): limit (code 4) [rate limited]")));
    assert!(!source.denies_access(&err("Threads (500): oops")));
    assert!(meta_like_rate_limited(400, r#"{"error":{"code":4}}"#));
}

fn meta_like_rate_limited(status: u16, body: &str) -> bool {
    crate::api::meta::meta_rate_limited(status, body)
}

#[test]
fn threads_config_checks_its_settings() {
    let cache = scratch_dir();
    let base = env_for("http://127.0.0.1:1", &cache);
    let with = |changes: &[(&str, Option<&str>)]| {
        let mut env = base.clone();
        for (k, v) in changes {
            match v {
                Some(v) => env.insert(k.to_string(), v.to_string()),
                None => env.remove(*k),
            };
        }
        config(&env)
    };
    let c = with(&[]).unwrap();
    assert_eq!(c.days, 90);
    assert_eq!(c.api_version, "v1.0");
    assert!(c.user_id.is_none());
    assert_eq!(c.api_url, "http://127.0.0.1:1");
    let err = with(&[("CUBEJS_DB_THREADS_ACCESS_TOKEN", None)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_THREADS_ACCESS_TOKEN"), "{err}");
    assert!(with(&[("CUBEJS_DB_THREADS_ACCESS_TOKEN", Some("a b"))]).is_err());
    assert!(with(&[("CUBEJS_DB_THREADS_DAYS", Some("0"))]).is_err());
    assert!(with(&[("CUBEJS_DB_THREADS_DAYS", Some("x"))]).is_err());
    assert_eq!(with(&[("CUBEJS_DB_THREADS_DAYS", Some("30"))]).unwrap().days, 30);
    assert!(with(&[("CUBEJS_DB_THREADS_USER_ID", Some("me/x"))]).is_err());
    assert_eq!(
        with(&[("CUBEJS_DB_THREADS_USER_ID", Some(" 42 "))])
            .unwrap()
            .user_id
            .as_deref(),
        Some("42")
    );
    assert!(with(&[("CUBEJS_DB_THREADS_API_VERSION", Some("1"))]).is_err());
    assert_eq!(
        with(&[("CUBEJS_DB_THREADS_API_VERSION", Some("v1.1"))])
            .unwrap()
            .api_version,
        "v1.1"
    );
    // Another token: another cache and secrets directory.
    let other = with(&[("CUBEJS_DB_THREADS_ACCESS_TOKEN", Some("THAAother"))]).unwrap();
    assert_ne!(other.cache_dir, c.cache_dir);
    assert_ne!(other.secrets_dir, c.secrets_dir);
    let unset = with(&[("CUBEJS_DB_THREADS_API_URL", None)]).unwrap();
    assert_eq!(unset.api_url, DEFAULT_API_URL);
    assert_eq!(DEFAULT_API_URL, "https://graph.threads.net");
}

#[test]
fn threads_first_day_is_inside_the_apis_history() {
    let d = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
    // Not before 2024-04-13, the first day the insights serve.
    assert_eq!(first_day(d("2024-06-01"), 365, None), d("2024-04-13"));
    assert_eq!(first_day(d("2026-06-15"), 90, None), d("2026-03-17"));
    assert_eq!(
        first_day(d("2026-06-15"), 90, Some(d("2026-06-14"))),
        d("2026-06-07")
    );
}

#[test]
fn threads_debug_hides_secrets() {
    let cache = scratch_dir();
    let config = config(&env_for("http://127.0.0.1:1", &cache)).unwrap();
    let text = format!("{config:?}");
    assert_no_secret(&text);
    assert_no_secret(&format!("{:?}", ThreadsSource::new(config)));
}

#[tokio::test]
async fn the_factory_builds_threads() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("threads", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}
