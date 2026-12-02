//! `searchconsole` against an in-process fake of Google's token endpoint
//! and the Search Analytics `query` method. Nothing here calls Google.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use serde_json::{json, Value};

use super::*;
use crate::api::ApiDriver;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::driver::Driver;
use crate::types::QueryOptions;

const TEST_KEY: &str = include_str!("../../test/fixtures/rsa_test_key.pem");
const ACCESS_TOKEN: &str = "ya29.fake-sc-token";
const SITE: &str = "sc-domain:example.com";
const SITE_PATH: &str = "sc-domain%3Aexample.com";

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
}

fn day(back: i64) -> NaiveDate {
    today() - chrono::Duration::days(back)
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-searchconsole-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn credentials_json(token_uri: &str, key_id: &str) -> String {
    json!({
        "type": "service_account",
        "project_id": "p",
        "client_email": "cube@p.iam.gserviceaccount.com",
        "private_key": TEST_KEY,
        "private_key_id": key_id,
        "token_uri": token_uri,
    })
    .to_string()
}

fn env_for(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "searchconsole".to_string()),
        ("CUBEJS_DB_SEARCHCONSOLE_SITE_URL", SITE.to_string()),
        (
            "CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS",
            credentials_json(&format!("{endpoint}/token"), "kid"),
        ),
        ("CUBEJS_DB_SEARCHCONSOLE_API_URL", endpoint.to_string()),
        ("CUBEJS_API_CACHE_DIR", cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn config(env: &HashMap<String, String>) -> Result<SearchConsoleConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    SearchConsoleConfig::from_env_source(driver, env)
}

fn driver_with(endpoint: &str, cache: &Path, row_limit: u64) -> ApiDriver<SearchConsoleSource> {
    let mut config = config(&env_for(endpoint, cache)).unwrap();
    config.row_limit = row_limit;
    let source = SearchConsoleSource::new(config);
    source.set_today(Some(today()));
    ApiDriver::idle(source).unwrap()
}

/// What the fake answers.
struct Fake {
    /// 0: the first data; 1: changed values.
    phase: AtomicUsize,
    /// Each date that has data: `day(6)` to `day(2)` (Search Console lags).
    dates: Vec<NaiveDate>,
    /// Keys of each dimension.
    keys: HashMap<&'static str, Vec<String>>,
    /// Answer every query with this status and body.
    fail: Mutex<Option<(u16, Value)>>,
    /// Answer this many queries 429 first.
    limited: AtomicUsize,
    /// Answer 500 to every query whose window starts on this day.
    fail_from: Mutex<Option<NaiveDate>>,
}

impl Fake {
    /// Data on every day from `day(oldest)` to `day(newest)`.
    fn with_dates(queries: usize, oldest: i64, newest: i64) -> Arc<Self> {
        let mut fake = Arc::into_inner(Self::new(queries)).unwrap();
        fake.dates = (newest..=oldest).rev().map(day).collect();
        Arc::new(fake)
    }

    fn new(queries: usize) -> Arc<Self> {
        let keys = HashMap::from([
            ("query", (0..queries).map(|i| format!("q{i:03}")).collect()),
            (
                "page",
                vec![
                    "https://example.com/".into(),
                    "https://example.com/a".into(),
                ],
            ),
            ("country", vec!["bra".into(), "usa".into()]),
            (
                "device",
                vec!["DESKTOP".into(), "MOBILE".into(), "TABLET".into()],
            ),
        ]);
        Arc::new(Self {
            phase: AtomicUsize::new(0),
            dates: (2..=6).rev().map(day).collect(),
            keys,
            fail: Mutex::new(None),
            limited: AtomicUsize::new(0),
            fail_from: Mutex::new(None),
        })
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        if request.target == "/token" {
            return MockResponse::json(
                200,
                "application/json",
                json!({"access_token": ACCESS_TOKEN, "expires_in": 3600, "token_type": "Bearer"}),
            );
        }
        assert_eq!(request.method, "POST");
        assert_eq!(
            request.target,
            format!("/webmasters/v3/sites/{SITE_PATH}/searchAnalytics/query")
        );
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {ACCESS_TOKEN}").as_str())
        );
        if let Some((status, body)) = self.fail.lock().unwrap().clone() {
            return MockResponse::json(status, "application/json", body);
        }
        if self
            .limited
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return MockResponse::json(
                429,
                "application/json",
                json!({"error": {"code": 429, "status": "RESOURCE_EXHAUSTED", "message": "Quota exceeded"}}),
            );
        }
        let body = request.json();
        let date =
            |k: &str| NaiveDate::parse_from_str(body[k].as_str().unwrap(), "%Y-%m-%d").unwrap();
        let (start, end) = (date("startDate"), date("endDate"));
        if *self.fail_from.lock().unwrap() == Some(start) {
            return MockResponse::json(
                500,
                "application/json",
                json!({"error": {"code": 500, "message": "Backend Error"}}),
            );
        }
        let dims: Vec<String> = body["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_str().unwrap().to_string())
            .collect();
        assert_eq!(dims[0], "date");
        let phase = self.phase.load(Ordering::SeqCst) as i64;
        let mut rows = Vec::new();
        for d in self.dates.iter().filter(|d| **d >= start && **d <= end) {
            let keys: Vec<Option<&String>> = match dims.get(1) {
                None => vec![None],
                Some(dim) => self.keys[dim.as_str()].iter().map(Some).collect(),
            };
            for key in keys {
                let mut k = vec![json!(d.format("%Y-%m-%d").to_string())];
                k.extend(key.map(|key| json!(key)));
                rows.push(json!({
                    "keys": k,
                    "clicks": 10 + 100 * phase,
                    "impressions": 200.0,
                    "ctr": 0.05,
                    "position": 3.25,
                }));
            }
        }
        let limit = body["rowLimit"].as_u64().unwrap() as usize;
        let from = body["startRow"].as_u64().unwrap_or(0) as usize;
        let page: Vec<Value> = rows.into_iter().skip(from).take(limit).collect();
        if page.is_empty() {
            // As the API does: no `rows` at all.
            return MockResponse::json(
                200,
                "application/json",
                json!({"responseAggregationType": "byProperty"}),
            );
        }
        MockResponse::json(
            200,
            "application/json",
            json!({"rows": page, "responseAggregationType": "byProperty"}),
        )
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

fn queries_sent(server: &MockServer) -> Vec<Value> {
    server
        .requests()
        .iter()
        .filter(|r| r.target != "/token")
        .map(|r| r.json())
        // Not the engine's check of the site (a one-row query).
        .filter(|b| b.get("type").is_some())
        .collect()
}

async fn rows(driver: &ApiDriver<SearchConsoleSource>, sql: &str) -> Vec<Vec<Value>> {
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

fn assert_no_secret(text: &str) {
    for secret in ["PRIVATE KEY", ACCESS_TOKEN, &TEST_KEY[40..80]] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[tokio::test]
async fn searchconsole_fetches_five_tables() {
    let fake = Fake::new(3);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, ROW_LIMIT);
    driver.refresh_now().await.unwrap();

    let structure = driver.tables_schema().await.unwrap();
    let tables: Vec<String> = structure
        .get("searchconsole")
        .map(|t| {
            let mut v: Vec<String> = t.keys().cloned().collect();
            v.sort();
            v
        })
        .unwrap_or_default();
    assert_eq!(
        tables,
        ["countries", "daily", "devices", "pages", "queries"]
    );

    let types = rows(
        &driver,
        "SELECT column_name, data_type FROM information_schema.columns \
         WHERE table_schema = 'searchconsole' AND table_name = 'queries' ORDER BY ordinal_position",
    )
    .await;
    let types: Vec<(String, String)> = types
        .iter()
        .map(|r| {
            (
                r[0].as_str().unwrap().to_string(),
                r[1].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        types,
        [
            ("date", "DATE"),
            ("query", "VARCHAR"),
            ("clicks", "BIGINT"),
            ("impressions", "BIGINT"),
            ("ctr", "DOUBLE"),
            ("position", "DOUBLE")
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );

    for (table, expected) in [
        ("daily", 5),
        ("queries", 15),
        ("pages", 10),
        ("countries", 10),
        ("devices", 15),
    ] {
        let count = rows(
            &driver,
            &format!("SELECT count(*) FROM searchconsole.{table}"),
        )
        .await;
        assert_eq!(as_i64(&count[0][0]), expected, "{table}");
    }
    let daily = rows(
        &driver,
        "SELECT CAST(date AS VARCHAR), clicks, impressions, ctr, position FROM searchconsole.daily ORDER BY date LIMIT 1",
    )
    .await;
    assert_eq!(daily[0][0], json!(day(6).format("%Y-%m-%d").to_string()));
    assert_eq!(as_i64(&daily[0][1]), 10);
    assert_eq!(as_i64(&daily[0][2]), 200);
    let f = |v: &Value| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    };
    assert_eq!(f(&daily[0][3]), Some(0.05));
    assert_eq!(f(&daily[0][4]), Some(3.25));
    let devices = rows(
        &driver,
        "SELECT DISTINCT device FROM searchconsole.devices ORDER BY 1",
    )
    .await;
    assert_eq!(
        devices,
        [[json!("DESKTOP")], [json!("MOBILE")], [json!("TABLET")]]
    );

    let sent = queries_sent(&server);
    // 91 days (day(90)..today) in chunks of 30: 4 per table.
    assert_eq!(sent.len(), 20);
    for body in &sent {
        assert_eq!(body["type"], "web");
        assert_eq!(body["rowLimit"], ROW_LIMIT);
        assert_eq!(body["startRow"], 0);
    }
    assert_eq!(
        sent[0]["startDate"],
        json!(day(90).format("%Y-%m-%d").to_string())
    );
    assert_eq!(
        sent[3]["endDate"],
        json!(today().format("%Y-%m-%d").to_string())
    );
    let sent: Vec<Value> = sent.into_iter().step_by(4).collect();
    let dims: Vec<Value> = sent.iter().map(|b| b["dimensions"].clone()).collect();
    assert_eq!(
        dims,
        [
            json!(["date"]),
            json!(["date", "query"]),
            json!(["date", "page"]),
            json!(["date", "country"]),
            json!(["date", "device"])
        ]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn searchconsole_pages_with_start_row() {
    // 5 dates × 5 queries = 25 rows; 10 per page.
    let fake = Fake::new(5);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, 10);
    driver.refresh_now().await.unwrap();

    let starts: Vec<u64> = queries_sent(&server)
        .iter()
        .filter(|b| b["dimensions"] == json!(["date", "query"]))
        .filter(|b| b["startDate"] == json!(day(30).format("%Y-%m-%d").to_string()))
        .map(|b| {
            assert_eq!(b["rowLimit"], 10);
            b["startRow"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(starts, [0, 10, 20]);
    let counted = rows(
        &driver,
        "SELECT count(*), count(DISTINCT (date, query)) FROM searchconsole.queries",
    )
    .await;
    assert_eq!(as_i64(&counted[0][0]), 25);
    assert_eq!(as_i64(&counted[0][1]), 25);
    // A last page exactly full asks once more and gets no rows: 10 devices
    // rows would be a page, then an empty one.
    let device_pages = queries_sent(&server)
        .iter()
        .filter(|b| b["dimensions"] == json!(["date", "device"]))
        .filter(|b| b["startDate"] == json!(day(30).format("%Y-%m-%d").to_string()))
        .count();
    assert_eq!(device_pages, 2, "15 rows: 10 then 5");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn searchconsole_second_refresh_reads_from_newest_minus_three() {
    let fake = Fake::new(2);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, ROW_LIMIT);
    driver.refresh_now().await.unwrap();
    let first = queries_sent(&server).len();

    fake.phase.store(1, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    let later = &queries_sent(&server)[first..];
    assert_eq!(later.len(), 5);
    // The newest date stored is day(2): the window starts 3 days before.
    for body in later {
        assert_eq!(
            body["startDate"],
            json!(day(5).format("%Y-%m-%d").to_string())
        );
    }
    let by_date = rows(
        &driver,
        "SELECT CAST(date AS VARCHAR), clicks FROM searchconsole.daily ORDER BY date",
    )
    .await;
    let got: Vec<(String, i64)> = by_date
        .iter()
        .map(|r| (r[0].as_str().unwrap().to_string(), as_i64(&r[1])))
        .collect();
    let expected: Vec<(String, i64)> = (2..=6)
        .rev()
        .map(|b| {
            (
                day(b).format("%Y-%m-%d").to_string(),
                if b == 6 { 10 } else { 110 },
            )
        })
        .collect();
    assert_eq!(
        got, expected,
        "day(6) is outside the window and keeps its value"
    );
    let dup = rows(
        &driver,
        "SELECT count(*) - count(DISTINCT (date, query)) FROM searchconsole.queries",
    )
    .await;
    assert_eq!(as_i64(&dup[0][0]), 0);

    // Idle for 20 days: the window still starts at newest − 3, so no gap.
    driver
        .source()
        .set_today(Some(today() + chrono::Duration::days(20)));
    let before = queries_sent(&server).len();
    driver.refresh_now().await.unwrap();
    for body in &queries_sent(&server)[before..] {
        assert_eq!(
            body["startDate"],
            json!(day(5).format("%Y-%m-%d").to_string())
        );
    }
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn searchconsole_window_is_capped_at_days() {
    let server = serve(Fake::new(1)).await;
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, ROW_LIMIT);
    let source = driver.source();
    assert_eq!(source.window_start(None), day(90));
    assert_eq!(source.window_start(Some(day(2))), day(5));
    assert_eq!(source.window_start(Some(day(400))), day(90));
}

#[tokio::test]
async fn searchconsole_403_reaches_test_connection() {
    let fake = Fake::new(1);
    *fake.fail.lock().unwrap() = Some((
        403,
        json!({"error": {"code": 403, "status": "PERMISSION_DENIED",
            "message": "User does not have sufficient permission for site 'sc-domain:example.com'."}}),
    ));
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, ROW_LIMIT);

    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("Google Search Console (403)"), "{err}");
    assert!(err.contains("sufficient permission"), "{err}");
    assert_no_secret(&err);
    // Not a rate limit: asked once.
    let asked = |server: &MockServer| server.requests().iter().filter(|r| r.target != "/token").count();
    assert_eq!(asked(&server), 1);

    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("(403)"), "{err}");
    assert_no_secret(&err);
    let count = rows(&driver, "SELECT count(*) FROM searchconsole.daily").await;
    assert_eq!(as_i64(&count[0][0]), 0, "the table is listed and empty");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn searchconsole_rate_limit_is_retried() {
    let fake = Fake::new(1);
    fake.limited.store(2, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, ROW_LIMIT);
    driver.refresh_now().await.unwrap();
    // The check of the site, refused twice then answered; then the 5
    // reports in 4 chunks each.
    assert_eq!(queries_sent(&server).len(), 20);
    let all = server.requests().iter().filter(|r| r.target != "/token").count();
    assert_eq!(all, 23);
    let count = rows(&driver, "SELECT count(*) FROM searchconsole.daily").await;
    assert_eq!(as_i64(&count[0][0]), 5);

    // Rate limited past every retry: that table fails, its data stays.
    fake.limited.store(100, Ordering::SeqCst);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("Google Search Console (429)"), "{err}");
    let count = rows(&driver, "SELECT count(*) FROM searchconsole.daily").await;
    assert_eq!(as_i64(&count[0][0]), 5);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn searchconsole_config_checks_its_settings() {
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
    let ok = with(&[]).unwrap();
    assert_eq!(ok.site_url, SITE);
    assert_eq!(ok.days, 90);
    assert_eq!(ok.row_limit, ROW_LIMIT);
    assert!(ok.cache_dir.starts_with(&cache));

    let err = with(&[("CUBEJS_DB_SEARCHCONSOLE_SITE_URL", None)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_SEARCHCONSOLE_SITE_URL"), "{err}");
    let err = with(&[("CUBEJS_DB_SEARCHCONSOLE_SITE_URL", Some("example.com"))])
        .unwrap_err()
        .to_string();
    assert!(err.contains("sc-domain:"), "{err}");
    let err = with(&[("CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS", None)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS"), "{err}");
    let err = with(&[(
        "CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS",
        Some("{\"private_key\": \"x-secret\"}"),
    )])
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS") && !err.contains("x-secret"),
        "{err}"
    );

    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD
        .encode(&base["CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS"]);
    let decoded = with(&[("CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS", Some(&b64))]).unwrap();
    assert_eq!(
        decoded.credentials.client_email,
        "cube@p.iam.gserviceaccount.com"
    );
    assert_eq!(decoded.cache_dir, ok.cache_dir);

    assert_eq!(
        with(&[("CUBEJS_DB_SEARCHCONSOLE_DAYS", Some("480"))])
            .unwrap()
            .days,
        480
    );
    for bad in ["0", "481", "x"] {
        let err = with(&[("CUBEJS_DB_SEARCHCONSOLE_DAYS", Some(bad))])
            .unwrap_err()
            .to_string();
        assert!(err.contains("1 to 480"), "{err}");
    }
    let url = with(&[(
        "CUBEJS_DB_SEARCHCONSOLE_SITE_URL",
        Some("https://example.com/"),
    )])
    .unwrap();
    assert_ne!(url.cache_dir, ok.cache_dir);
    let other_key = with(&[(
        "CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS",
        Some(&credentials_json("http://127.0.0.1:1/token", "other-kid")),
    )])
    .unwrap();
    assert_ne!(other_key.cache_dir, ok.cache_dir);
    assert!(!ok.cache_dir.to_string_lossy().contains("PRIVATE"));

    // The old cache variable is still read.
    let old = with(&[
        ("CUBEJS_API_CACHE_DIR", None),
        (
            "CUBEJS_GOOGLE_CACHE_DIR",
            Some(&cache.join("old").display().to_string()),
        ),
    ])
    .unwrap();
    assert!(old.cache_dir.starts_with(cache.join("old")));

    // A named data source.
    let mut named: HashMap<String, String> = HashMap::from([
        ("CUBEJS_DATASOURCES".into(), "default,sc".into()),
        ("CUBEJS_DS_SC_DB_TYPE".into(), "searchconsole".into()),
        (
            "CUBEJS_DS_SC_DB_SEARCHCONSOLE_SITE_URL".into(),
            "https://shop.example/".into(),
        ),
        (
            "CUBEJS_DS_SC_DB_SEARCHCONSOLE_CREDENTIALS".into(),
            base["CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS"].clone(),
        ),
        ("CUBEJS_API_CACHE_DIR".into(), cache.display().to_string()),
    ]);
    named.insert("CUBEJS_DB_TYPE".into(), "postgres".into());
    let driver = DriverConfig::from_env_source(&named, Some("sc"), false).unwrap();
    let sc = SearchConsoleConfig::from_env_source(driver, &named).unwrap();
    assert_eq!(sc.site_url, "https://shop.example/");
}

#[test]
fn searchconsole_debug_hides_credentials() {
    let cache = scratch_dir();
    let config = config(&env_for("http://127.0.0.1:1", &cache)).unwrap();
    let source = SearchConsoleSource::new(config.clone());
    let shown = format!("{config:?} {source:?}");
    assert!(shown.contains("cube@p.iam.gserviceaccount.com"), "{shown}");
    assert_no_secret(&shown);
}

#[test]
fn site_urls_are_one_path_segment() {
    assert_eq!(
        path_segment("sc-domain:example.com"),
        "sc-domain%3Aexample.com"
    );
    assert_eq!(
        path_segment("https://example.com/a b"),
        "https%3A%2F%2Fexample.com%2Fa%20b"
    );
}

#[tokio::test]
async fn the_factory_builds_searchconsole() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("searchconsole", driver_config, &env)
            .unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

fn ymd(d: NaiveDate) -> Value {
    json!(d.format("%Y-%m-%d").to_string())
}

/// `(startDate, endDate)` of the `daily` queries sent from `from` on.
fn daily_windows(server: &MockServer, from: usize) -> Vec<(NaiveDate, NaiveDate)> {
    let date = |v: &Value| NaiveDate::parse_from_str(v.as_str().unwrap(), "%Y-%m-%d").unwrap();
    queries_sent(server)[from..]
        .iter()
        .filter(|b| b["dimensions"] == json!(["date"]))
        .map(|b| (date(&b["startDate"]), date(&b["endDate"])))
        .collect()
}

/// (date, clicks) of `daily`, oldest first.
async fn daily_clicks(driver: &ApiDriver<SearchConsoleSource>) -> Vec<(String, i64)> {
    rows(
        driver,
        "SELECT CAST(date AS VARCHAR), clicks FROM searchconsole.daily ORDER BY date",
    )
    .await
    .iter()
    .map(|r| (r[0].as_str().unwrap().to_string(), as_i64(&r[1])))
    .collect()
}

#[tokio::test]
async fn searchconsole_fetches_in_contiguous_chunks_and_keeps_stored_ones() {
    // Data on each of the 91 days of the first window.
    let fake = Fake::with_dates(1, 90, 0);
    let server = serve(fake.clone()).await;

    // A whole first fetch: contiguous, non-overlapping chunks, oldest first.
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, ROW_LIMIT);
    driver.refresh_now().await.unwrap();
    let windows = daily_windows(&server, 0);
    assert!(windows.len() >= 3, "{windows:?}");
    assert_eq!(windows[0].0, day(90));
    assert_eq!(windows.last().unwrap().1, today());
    for (i, (start, end)) in windows.iter().enumerate() {
        assert!(start <= end);
        assert!((*end - *start).num_days() < CHUNK_DAYS);
        if i > 0 {
            assert_eq!(*start, windows[i - 1].1 + chrono::Duration::days(1));
        }
    }
    let stored = daily_clicks(&driver).await;
    assert_eq!(stored.len(), 91, "the rows of every chunk");
    let _ = std::fs::remove_dir_all(&cache);

    // The 2nd chunk fails: the 1st stays stored, nothing later is.
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, ROW_LIMIT);
    *fake.fail_from.lock().unwrap() = Some(day(60));
    let before = queries_sent(&server).len();
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("(500)"), "{err}");
    assert_eq!(
        daily_windows(&server, before),
        [
            (day(90), day(61)),
            (day(60), day(60) + chrono::Duration::days(29))
        ]
    );
    let stored = daily_clicks(&driver).await;
    let first_chunk: Vec<(String, i64)> = (61..=90)
        .rev()
        .map(|b| (day(b).format("%Y-%m-%d").to_string(), 10))
        .collect();
    assert_eq!(stored, first_chunk);

    // The next refresh resumes from newest − 3 = day(64) and fails in its
    // 2nd chunk: its 1st chunk is stored with the new values, the older
    // dates keep theirs, and no later date is stored.
    fake.phase.store(1, Ordering::SeqCst);
    *fake.fail_from.lock().unwrap() = Some(day(34));
    let before = queries_sent(&server).len();
    driver.refresh_now().await.unwrap_err();
    assert_eq!(
        daily_windows(&server, before),
        [(day(64), day(35)), (day(34), day(5))]
    );
    let stored = daily_clicks(&driver).await;
    let expected: Vec<(String, i64)> = (35..=90)
        .rev()
        .map(|b| {
            (
                day(b).format("%Y-%m-%d").to_string(),
                if b > 64 { 10 } else { 110 },
            )
        })
        .collect();
    assert_eq!(stored, expected);

    // Without the failure, it completes from day(38): every day once.
    *fake.fail_from.lock().unwrap() = None;
    let before = queries_sent(&server).len();
    driver.refresh_now().await.unwrap();
    assert_eq!(daily_windows(&server, before)[0].0, day(38));
    let stored = daily_clicks(&driver).await;
    assert_eq!(stored.len(), 91);
    assert_eq!(stored.last().unwrap().0, ymd(today()).as_str().unwrap());
    let _ = std::fs::remove_dir_all(&cache);
}
