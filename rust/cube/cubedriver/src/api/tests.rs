//! The Google connectors against in-process fakes of Google's token
//! endpoint and APIs (the Analytics Data API for `ga4`, the YouTube Data
//! and Analytics APIs for `youtube`). Nothing here calls Google.
#![cfg_attr(not(feature = "ga4"), allow(dead_code, unused_imports))]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use super::*;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};

const TEST_KEY: &str = include_str!("../../test/fixtures/rsa_test_key.pem");
const ACCESS_TOKEN: &str = "ya29.fake-access-token";

/// Dates the fake knows, `YYYYMMDD`, oldest first: the last five days up to
/// today (UTC, as the source counts), so a refresh right after the first
/// asks for `3daysAgo`, which gets the last 3.
fn dates() -> Vec<String> {
    let today = chrono::Utc::now().date_naive();
    (0..5)
        .rev()
        .map(|back| {
            (today - chrono::Duration::days(back))
                .format("%Y%m%d")
                .to_string()
        })
        .collect()
}

/// The store of `driver`'s first entity.
fn store_of<S: ApiSource>(driver: &ApiDriver<S>) -> TableStore {
    driver.entity_store(&driver.source().entities()[0])
}

/// `dates()[i]` as `YYYY-MM-DD`.
fn iso(i: usize) -> String {
    let d = &dates()[i];
    format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..])
}
/// Rows the fake sends at most per page, whatever `limit` asks.
const FAKE_PAGE: usize = 10;

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-google-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn credentials_json(token_uri: &str) -> String {
    json!({
        "type": "service_account",
        "project_id": "p",
        "client_email": "cube@p.iam.gserviceaccount.com",
        "private_key": TEST_KEY,
        "private_key_id": "kid",
        "token_uri": token_uri,
    })
    .to_string()
}

fn env_for(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "ga4".to_string()),
        ("CUBEJS_DB_GA4_PROPERTY_ID", "123456".to_string()),
        (
            "CUBEJS_DB_GA4_CREDENTIALS",
            credentials_json(&format!("{endpoint}/token")),
        ),
        ("CUBEJS_DB_GA4_API_URL", endpoint.to_string()),
        ("CUBEJS_GOOGLE_CACHE_DIR", cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

#[cfg(feature = "ga4")]
fn config(env: &HashMap<String, String>) -> Result<Ga4Config> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    Ga4Config::from_env_source(driver, env)
}

#[cfg(feature = "ga4")]
fn driver(endpoint: &str, cache: &Path) -> ApiDriver<Ga4Source> {
    let env = env_for(endpoint, cache);
    // No refresh until the test asks: the tests count the requests.
    ApiDriver::idle(Ga4Source::new(config(&env).unwrap())).unwrap()
}

/// What the fake answers: `phase` 0 the first data, 1 changed values,
/// 2 an error of `fail_status`.
struct Fake {
    phase: AtomicUsize,
    fail_status: u16,
    fail_body: Value,
    /// Requests with this dimension fail even in phase 0.
    failing_dimension: Option<&'static str>,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: AtomicUsize::new(0),
            fail_status: 500,
            fail_body: json!({"error": {"code": 500, "message": "Internal error"}}),
            failing_dimension: None,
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
        if !request
            .target
            .ends_with("/v1beta/properties/123456:runReport")
        {
            return MockResponse::json(
                404,
                "application/json",
                json!({"error": {"message": "no"}}),
            );
        }
        if request.header("authorization") != Some(&format!("Bearer {ACCESS_TOKEN}")) {
            return MockResponse::json(
                401,
                "application/json",
                json!({"error": {"message": "no token"}}),
            );
        }
        let body = request.json();
        let dims: Vec<String> = body["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["name"].as_str().unwrap().to_string())
            .collect();
        let phase = self.phase.load(Ordering::SeqCst);
        if phase == 2
            || self
                .failing_dimension
                .is_some_and(|d| dims.iter().any(|x| x == d))
        {
            return MockResponse::json(
                self.fail_status,
                "application/json",
                self.fail_body.clone(),
            );
        }
        let metrics = body["metrics"].as_array().unwrap().len();
        let start = body["dateRanges"][0]["startDate"].as_str().unwrap();
        let known = dates();
        let dates: &[String] = if start == "3daysAgo" {
            &known[2..]
        } else {
            &known
        };
        // `pages` has five paths a day: 25 rows over three pages.
        let per_day = if dims.iter().any(|d| d == "pagePath") {
            5
        } else {
            1
        };
        let mut all = Vec::new();
        for date in dates {
            let day_index = known.iter().position(|d| d == date).unwrap();
            for k in 0..per_day {
                let dimension_values: Vec<Value> = dims
                    .iter()
                    .map(|d| match d.as_str() {
                        "date" => json!({"value": date}),
                        other => json!({"value": format!("{other}-{k}")}),
                    })
                    .collect();
                // Sessions: 10, 20, ... in phase 0; 1000 a day in phase 1.
                let value = if phase == 1 {
                    1000
                } else {
                    (day_index + 1) * 10
                };
                let metric_values: Vec<Value> = (0..metrics)
                    .map(|_| json!({"value": value.to_string()}))
                    .collect();
                all.push(
                    json!({"dimensionValues": dimension_values, "metricValues": metric_values}),
                );
            }
        }
        let offset = body["offset"].as_u64().unwrap_or(0) as usize;
        let limit = (body["limit"].as_u64().unwrap_or(10_000) as usize).min(FAKE_PAGE);
        let page: Vec<Value> = all.iter().skip(offset).take(limit).cloned().collect();
        let mut answer = json!({
            "dimensionHeaders": dims.iter().map(|d| json!({"name": d})).collect::<Vec<_>>(),
            "rows": page,
        });
        if !all.is_empty() {
            answer["rowCount"] = json!(all.len());
        }
        MockResponse::json(200, "application/json", answer)
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |r| fake.answer(r)).await
}

fn report_requests(server: &MockServer) -> Vec<Value> {
    server
        .requests()
        .into_iter()
        .filter(|r| r.target.ends_with(":runReport"))
        .map(|r| r.json())
        // Not the engine's check of the property (a one-row report).
        .filter(|b| b.get("orderBys").is_some())
        .collect()
}

#[cfg(feature = "ga4")]
async fn scalar(driver: &ApiDriver<Ga4Source>, sql: &str) -> Value {
    let result = driver
        .query(sql, &[], &QueryOptions::default())
        .await
        .unwrap();
    result.rows[0][0].clone()
}

fn as_i64(v: &Value) -> i64 {
    match v {
        Value::Number(n) => n.as_i64().unwrap_or_else(|| n.as_f64().unwrap() as i64),
        Value::String(s) => s.parse::<f64>().unwrap() as i64,
        other => panic!("not a number: {other:?}"),
    }
}

fn schema_tables(structure: &DatabaseStructure, schema: &str) -> Vec<String> {
    let mut tables: Vec<String> = structure
        .get(schema)
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default();
    tables.sort();
    tables
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_fetches_every_table() {
    let server = serve(Fake::new()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    let structure = driver.tables_schema().await.unwrap();
    assert_eq!(
        schema_tables(&structure, "ga4"),
        vec![
            "daily",
            "devices",
            "events",
            "geo",
            "pages",
            "traffic_sources"
        ]
    );
    // 10 + 20 + 30 + 40 + 50.
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT sum(sessions) FROM ga4.daily").await),
        150
    );
    assert_eq!(
        scalar(&driver, "SELECT CAST(min(date) AS VARCHAR) FROM ga4.daily").await,
        json!(iso(0))
    );
    assert_eq!(
        scalar(&driver, "SELECT typeof(date) || ',' || typeof(sessions) || ',' || typeof(conversions) FROM ga4.daily LIMIT 1").await,
        json!("DATE,BIGINT,DOUBLE")
    );
    // `conversions` is asked for as keyEvents.
    let daily = report_requests(&server)
        .into_iter()
        .find(|b| b["dimensions"].as_array().unwrap().len() == 1)
        .unwrap();
    let metrics: Vec<&str> = daily["metrics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert!(metrics.contains(&"keyEvents"));
    assert!(!metrics.contains(&"conversions"));
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_pages_through_rows() {
    let server = serve(Fake::new()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    assert_eq!(
        as_i64(&scalar(&driver, "SELECT count(*) FROM ga4.pages").await),
        25
    );
    assert_eq!(
        as_i64(
            &scalar(
                &driver,
                "SELECT count(DISTINCT (date, pagePath)) FROM ga4.pages"
            )
            .await
        ),
        25
    );
    let offsets: Vec<u64> = report_requests(&server)
        .into_iter()
        .filter(|b| {
            b["dimensions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["name"] == "pagePath")
        })
        .map(|b| b["offset"].as_u64().unwrap())
        .collect();
    assert_eq!(offsets, vec![0, 10, 20]);
    // Offset paging in a stated order: every dimension, in every request.
    for body in report_requests(&server) {
        let dims: Vec<Value> = body["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["name"].clone())
            .collect();
        let order: Vec<Value> = body["orderBys"]
            .as_array()
            .unwrap_or_else(|| panic!("no orderBys: {body}"))
            .iter()
            .map(|o| o["dimension"]["dimensionName"].clone())
            .collect();
        assert_eq!(order, dims, "{body}");
    }
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_second_refresh_fetches_three_days_and_merges() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    let first = report_requests(&server);
    assert!(first
        .iter()
        .all(|b| b["dateRanges"][0]["startDate"] == "90daysAgo"));

    fake.phase.store(1, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    let second: Vec<Value> = report_requests(&server)
        .into_iter()
        .skip(first.len())
        .collect();
    // Six reports; `pages` has 15 rows in 3 days, two pages.
    assert_eq!(second.len(), 7);
    assert!(second
        .iter()
        .all(|b| b["dateRanges"][0]["startDate"] == "3daysAgo"));

    // 11/01 and 11/02 kept (10, 20); the last three replaced by 1000 each.
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT count(*) FROM ga4.daily").await),
        5
    );
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT sum(sessions) FROM ga4.daily").await),
        3030
    );
    assert_eq!(
        as_i64(
            &scalar(
                &driver,
                &format!(
                    "SELECT sessions FROM ga4.daily WHERE date = DATE '{}'",
                    iso(1)
                )
            )
            .await
        ),
        20
    );
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT count(*) FROM ga4.pages").await),
        25
    );
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_403_reaches_test_connection() {
    let fake = Arc::new(Fake {
        phase: AtomicUsize::new(2),
        fail_status: 403,
        fail_body: json!({"error": {"code": 403, "message": "User does not have sufficient permissions for this property.", "status": "PERMISSION_DENIED"}}),
        failing_dimension: None,
    });
    let server = serve(fake).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(
        err.contains("User does not have sufficient permissions"),
        "{err}"
    );
    assert!(err.contains("403"), "{err}");
    for secret in ["PRIVATE KEY", ACCESS_TOKEN, "MII"] {
        assert!(!err.contains(secret), "{err}");
    }
    // The refresh fails the same way and writes nothing.
    let refresh = driver.refresh_now().await.unwrap_err().to_string();
    assert!(
        refresh.contains("User does not have sufficient permissions"),
        "{refresh}"
    );
    assert!(!refresh.contains("PRIVATE KEY") && !refresh.contains(ACCESS_TOKEN));
    // No data: every table is listed, empty, with its columns.
    let structure = driver.tables_schema().await.unwrap();
    assert_eq!(schema_tables(&structure, "ga4").len(), 6);
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT count(*) FROM ga4.daily").await),
        0
    );
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_failed_refresh_keeps_previous() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    let file = store_of(&driver).parquet("daily");
    let before = std::fs::read(&file).unwrap();

    fake.phase.store(2, Ordering::SeqCst);
    assert!(driver.refresh_now().await.is_err());
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT sum(sessions) FROM ga4.daily").await),
        150
    );
    // No temp file is left behind.
    let leftovers: Vec<_> = std::fs::read_dir(store_of(&driver).dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty());
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_table_not_fetched_is_empty_with_its_columns() {
    let fake = Arc::new(Fake {
        phase: AtomicUsize::new(0),
        fail_status: 500,
        fail_body: json!({"error": {"message": "backend error"}}),
        failing_dimension: Some("eventName"),
    });
    let server = serve(fake).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("backend error"), "{err}");

    let structure = driver.tables_schema().await.unwrap();
    assert_eq!(
        schema_tables(&structure, "ga4"),
        vec![
            "daily",
            "devices",
            "events",
            "geo",
            "pages",
            "traffic_sources"
        ]
    );
    let events: Vec<String> = structure["ga4"]["events"]
        .iter()
        .map(|c| c.name.clone())
        .collect();
    // The structure lists them by name.
    assert_eq!(
        events,
        vec!["date", "eventCount", "eventName", "totalUsers"]
    );
    assert_eq!(
        scalar(
            &driver,
            "SELECT typeof(date) || ',' || typeof(eventCount) FROM \
             (SELECT * FROM ga4.events UNION ALL SELECT DATE '2026-01-01', 'x', 1, 1)"
        )
        .await,
        json!("DATE,BIGINT")
    );
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT count(*) FROM ga4.events").await),
        0
    );
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT sum(sessions) FROM ga4.daily").await),
        150
    );
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_first_query_starts_a_background_refresh() {
    let server = serve(Fake::new()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    // Nothing fetched yet: every table listed, no rows, no error.
    let structure = driver.tables_schema().await.unwrap();
    assert_eq!(schema_tables(&structure, "ga4").len(), 6);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let rows = as_i64(&scalar(&driver, "SELECT count(*) FROM ga4.daily").await);
        let pages = as_i64(&scalar(&driver, "SELECT count(*) FROM ga4.pages").await);
        if rows == 5 && pages == 25 && !lock(&REFRESHING).contains(driver.connection_dir()) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the background refresh never ended"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Fresh files: the next query starts no other refresh.
    let requests = report_requests(&server).len();
    driver.tables_schema().await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(report_requests(&server).len(), requests);
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn table_store_merges_by_a_key_column() {
    let dir = scratch_dir();
    let store = TableStore::new(&dir);
    let columns = [("id", "VARCHAR"), ("n", "BIGINT"), ("x", "DOUBLE")];
    store
        .write(
            "t",
            &columns,
            vec![
                vec![json!("a"), json!("1"), json!(0.5)],
                vec![json!("b"), json!(2), Value::Null],
            ],
        )
        .await
        .unwrap();
    store
        .merge_by(
            "t",
            "id",
            &columns,
            vec![
                vec![json!("b"), json!("20.0"), json!("1.5")],
                vec![json!("c"), json!(3), json!(2)],
            ],
        )
        .await
        .unwrap();
    let duck = DuckDbDriver::new(DuckDbConfig::default()).unwrap();
    let result = duck
        .query(
            &format!(
                "SELECT id, n, x FROM read_parquet({}) ORDER BY id",
                literal(&store.parquet("t").to_string_lossy())
            ),
            &[],
            &QueryOptions::default(),
        )
        .await
        .unwrap();
    let rows: Vec<(String, i64)> = result
        .rows
        .iter()
        .map(|r| (r[0].as_str().unwrap().to_string(), as_i64(&r[1])))
        .collect();
    assert_eq!(
        rows,
        vec![("a".into(), 1), ("b".into(), 20), ("c".into(), 3)]
    );
    // An empty write still has the columns.
    store.write("empty", &columns, Vec::new()).await.unwrap();
    let result = duck
        .query(
            &format!(
                "SELECT count(*) FROM read_parquet({})",
                literal(&store.parquet("empty").to_string_lossy())
            ),
            &[],
            &QueryOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(as_i64(&result.rows[0][0]), 0);
    assert!(store
        .merge_by("t", "nope", &columns, Vec::new())
        .await
        .is_err());
    duck.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn table_store_replaces_an_entity_date_range() {
    let dir = scratch_dir();
    let store = TableStore::new(&dir);
    let columns = [
        ("date", "DATE"),
        ("k", "VARCHAR"),
        ("e", "VARCHAR"),
        ("n", "BIGINT"),
    ];
    let d = |day: u32| chrono::NaiveDate::from_ymd_opt(2026, 6, day).unwrap();
    let row = |day: u32, k: &str, e: &str, n: i64| {
        vec![json!(d(day).to_string()), json!(k), json!(e), json!(n)]
    };
    // No file yet: a write.
    store
        .replace_range(
            "t",
            "k",
            "A",
            "date",
            d(1),
            d(5),
            &columns,
            vec![row(1, "A", "x", 1)],
        )
        .await
        .unwrap();
    store
        .merge_by_keys(
            "t",
            &["k", "e", "date"],
            &columns,
            vec![
                row(2, "A", "x", 1),
                row(2, "A", "y", 1),
                row(4, "A", "y", 1),
                row(9, "A", "x", 1),
                row(2, "B", "x", 1),
                vec![Value::Null, json!("A"), json!("z"), json!(1)],
            ],
        )
        .await
        .unwrap();
    // A's days 2..=4: y is gone, x is replaced; day 1 and 9, B, and the
    // row with no date stay.
    store
        .replace_range(
            "t",
            "k",
            "A",
            "date",
            d(2),
            d(4),
            &columns,
            vec![row(2, "A", "x", 7)],
        )
        .await
        .unwrap();
    // An empty range replace empties it.
    store
        .replace_range("t", "k", "A", "date", d(9), d(9), &columns, Vec::new())
        .await
        .unwrap();
    let duck = DuckDbDriver::new(DuckDbConfig::default()).unwrap();
    let result = duck
        .query(
            &format!(
                "SELECT CAST(date AS VARCHAR), k, e, n FROM read_parquet({}) ORDER BY 2, 1 NULLS LAST, 3",
                literal(&store.parquet("t").to_string_lossy())
            ),
            &[],
            &QueryOptions::default(),
        )
        .await
        .unwrap();
    let rows: Vec<String> = result
        .rows
        .iter()
        .map(|r| {
            format!(
                "{} {} {} {}",
                r[0].as_str().unwrap_or("-"),
                r[1].as_str().unwrap(),
                r[2].as_str().unwrap(),
                as_i64(&r[3])
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            "2026-06-01 A x 1",
            "2026-06-02 A x 7",
            "- A z 1",
            "2026-06-02 B x 1",
        ]
    );
    assert!(store
        .replace_range("t", "nope", "A", "date", d(1), d(2), &columns, Vec::new())
        .await
        .is_err());
    duck.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "ga4")]
#[test]
fn ga4_config_rejects_missing_property_and_bad_json() {
    let cache = scratch_dir();
    let mut env = env_for("http://127.0.0.1:1", &cache);
    env.remove("CUBEJS_DB_GA4_PROPERTY_ID");
    let err = config(&env).unwrap_err().to_string();
    assert!(err.contains("CUBEJS_DB_GA4_PROPERTY_ID"), "{err}");

    let mut env = env_for("http://127.0.0.1:1", &cache);
    env.insert("CUBEJS_DB_GA4_PROPERTY_ID".into(), "properties/987".into());
    let parsed = config(&env).unwrap();
    assert_eq!(parsed.property_id, "987");
    assert_eq!(parsed.days, 90);

    let mut env = env_for("http://127.0.0.1:1", &cache);
    env.insert(
        "CUBEJS_DB_GA4_CREDENTIALS".into(),
        "{\"client_email\": \"x\", \"private_key\": oops-secret}".into(),
    );
    let err = config(&env).unwrap_err().to_string();
    assert!(err.contains("CUBEJS_DB_GA4_CREDENTIALS"), "{err}");
    assert!(!err.contains("oops-secret"), "{err}");

    // A field of the wrong type: serde would quote the value.
    env.insert(
        "CUBEJS_DB_GA4_CREDENTIALS".into(),
        "{\"client_email\": \"x\", \"private_key\": [\"very-secret\"]}".into(),
    );
    let err = config(&env).unwrap_err().to_string();
    assert!(
        err.contains("CUBEJS_DB_GA4_CREDENTIALS") && !err.contains("very-secret"),
        "{err}"
    );

    env.insert(
        "CUBEJS_DB_GA4_CREDENTIALS".into(),
        "not base64 at all!".into(),
    );
    let err = config(&env).unwrap_err().to_string();
    assert!(
        err.contains("CUBEJS_DB_GA4_CREDENTIALS") && !err.contains("not base64 at all"),
        "{err}"
    );

    env.remove("CUBEJS_DB_GA4_CREDENTIALS");
    let err = config(&env).unwrap_err().to_string();
    assert!(err.contains("CUBEJS_DB_GA4_CREDENTIALS"), "{err}");

    // Base64 of the JSON is read too.
    use base64::Engine;
    let mut env = env_for("http://127.0.0.1:1", &cache);
    let encoded = base64::engine::general_purpose::STANDARD
        .encode(credentials_json("http://127.0.0.1:1/token"));
    env.insert("CUBEJS_DB_GA4_CREDENTIALS".into(), encoded);
    env.insert("CUBEJS_DB_GA4_DAYS".into(), "30".into());
    let parsed = config(&env).unwrap();
    assert_eq!(
        parsed.credentials.client_email,
        "cube@p.iam.gserviceaccount.com"
    );
    assert_eq!(parsed.days, 30);

    env.insert("CUBEJS_DB_GA4_DAYS".into(), "0".into());
    assert!(config(&env)
        .unwrap_err()
        .to_string()
        .contains("CUBEJS_DB_GA4_DAYS"));
}

#[cfg(feature = "ga4")]
#[test]
fn ga4_config_reads_a_named_data_source_and_hashes_the_cache_dir() {
    let cache = scratch_dir();
    let mut env: HashMap<String, String> = HashMap::new();
    env.insert("CUBEJS_DATASOURCES".into(), "default,analytics".into());
    env.insert("CUBEJS_DS_ANALYTICS_DB_TYPE".into(), "ga4".into());
    env.insert("CUBEJS_DS_ANALYTICS_DB_GA4_PROPERTY_ID".into(), "42".into());
    env.insert(
        "CUBEJS_DS_ANALYTICS_DB_GA4_CREDENTIALS".into(),
        credentials_json("http://127.0.0.1:1/token"),
    );
    env.insert(
        "CUBEJS_DS_ANALYTICS_DB_GOOGLE_TOKEN_URL".into(),
        "http://127.0.0.1:2/t".into(),
    );
    env.insert(
        "CUBEJS_GOOGLE_CACHE_DIR".into(),
        cache.display().to_string(),
    );
    let driver = DriverConfig::from_env_source(&env, Some("analytics"), false).unwrap();
    let parsed = Ga4Config::from_env_source(driver, &env).unwrap();
    assert_eq!(parsed.property_id, "42");
    assert_eq!(parsed.credentials.token_uri(), "http://127.0.0.1:2/t");
    assert_eq!(parsed.api_url, "https://analyticsdata.googleapis.com");
    assert_eq!(parsed.cache_dir.parent(), Some(cache.as_path()));
    let name = parsed
        .cache_dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert_eq!(name.len(), 64);
    assert!(name.chars().all(|c| c.is_ascii_hexdigit()));
}

#[cfg(feature = "ga4")]
#[test]
fn ga4_debug_hides_credentials() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let parsed = config(&env).unwrap();
    let shown = format!("{parsed:?}");
    assert!(shown.contains("123456") && shown.contains("cube@p.iam.gserviceaccount.com"));
    assert!(
        !shown.contains("PRIVATE KEY") && !shown.contains("MII"),
        "{shown}"
    );
    let source = Ga4Source::new(parsed.clone());
    let shown = format!("{source:?}");
    assert!(
        !shown.contains("PRIVATE KEY") && !shown.contains("MII"),
        "{shown}"
    );
    let shown = format!("{:?}", parsed.credentials);
    assert!(
        !shown.contains("PRIVATE KEY") && !shown.contains("MII"),
        "{shown}"
    );
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn the_factory_builds_ga4() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("ga4", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

/// Waits until `driver`'s `daily` file exists and no refresh runs.
#[cfg(feature = "ga4")]
async fn wait_for_first_refresh(driver: &ApiDriver<Ga4Source>) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(store_of(&driver).has("devices") && !lock(&REFRESHING).contains(driver.connection_dir())) {
        assert!(Instant::now() < deadline, "the first refresh never ended");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_new_driver_starts_the_first_refresh() {
    let server = serve(Fake::new()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    let driver = ApiDriver::new(Ga4Source::new(config(&env).unwrap())).unwrap();
    // No query: creating it was enough.
    wait_for_first_refresh(&driver).await;
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT sum(sessions) FROM ga4.daily").await),
        150
    );
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_test_connection_starts_the_first_refresh() {
    let server = serve(Fake::new()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    assert!(!store_of(&driver).has("daily"));
    driver.test_connection().await.unwrap();
    wait_for_first_refresh(&driver).await;
    assert!(TABLES_ALL.iter().all(|t| store_of(&driver).has(t)));
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

const TABLES_ALL: &[&str] = &[
    "daily",
    "pages",
    "traffic_sources",
    "events",
    "geo",
    "devices",
];

#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_idle_connection_catches_up_from_its_newest_date() {
    let server = serve(Fake::new()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    // Stored data that ends 10 days ago.
    let today = chrono::Utc::now().date_naive();
    let day = |back: i64| {
        json!((today - chrono::Duration::days(back))
            .format("%Y-%m-%d")
            .to_string())
    };
    let columns = driver.source().columns("daily");
    let row = |d: Value| {
        let mut r = vec![d];
        r.extend(std::iter::repeat_n(json!("1"), columns.len() - 1));
        r
    };
    store_of(&driver)
        .write("daily", &columns, vec![row(day(12)), row(day(10))])
        .await
        .unwrap();
    driver.refresh_now().await.unwrap();
    let starts: Vec<(usize, String)> = report_requests(&server)
        .into_iter()
        .map(|b| {
            (
                b["dimensions"].as_array().unwrap().len(),
                b["dateRanges"][0]["startDate"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            )
        })
        .collect();
    // `daily` (one dimension) from 3 days before its newest date; the
    // others, never fetched, from the configured 90 days.
    assert!(starts.contains(&(1, "13daysAgo".to_string())), "{starts:?}");
    assert!(starts
        .iter()
        .filter(|(n, _)| *n != 1)
        .all(|(_, s)| s == "90daysAgo"));
    // The old dates stay; the fetched ones are added.
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT count(*) FROM ga4.daily").await),
        7
    );
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[cfg(feature = "ga4")]
#[test]
fn ga4_refresh_window_is_capped() {
    use super::ga4::refresh_window;
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let ago = |n: i64| Some(today - chrono::Duration::days(n));
    assert_eq!(refresh_window(ago(0), today, 90), 3);
    assert_eq!(refresh_window(ago(1), today, 90), 4);
    assert_eq!(refresh_window(ago(10), today, 90), 13);
    assert_eq!(refresh_window(ago(400), today, 90), 90);
    assert_eq!(refresh_window(None, today, 90), 90);
    // Fewer days configured than the revision window.
    assert_eq!(refresh_window(ago(0), today, 2), 2);
    // A date in the future (clock skew) still reads the last 3 days.
    assert_eq!(
        refresh_window(Some(today + chrono::Duration::days(2)), today, 90),
        3
    );
}

#[cfg(feature = "ga4")]
#[test]
fn ga4_cache_dir_depends_on_the_credential() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let a = config(&env).unwrap();
    let again = config(&env).unwrap();
    assert_eq!(a.cache_dir, again.cache_dir);

    // Same property, same e-mail, another key: another directory.
    let mut other = env.clone();
    let mut json: Value = serde_json::from_str(&env["CUBEJS_DB_GA4_CREDENTIALS"]).unwrap();
    json["private_key"] = json!(TEST_KEY.replace("MII", "MIJ"));
    other.insert("CUBEJS_DB_GA4_CREDENTIALS".into(), json.to_string());
    let b = config(&other).unwrap();
    assert_ne!(a.cache_dir, b.cache_dir);

    // Another key id or e-mail: another directory too.
    let mut json: Value = serde_json::from_str(&env["CUBEJS_DB_GA4_CREDENTIALS"]).unwrap();
    json["private_key_id"] = json!("kid-2");
    other.insert("CUBEJS_DB_GA4_CREDENTIALS".into(), json.to_string());
    assert_ne!(a.cache_dir, config(&other).unwrap().cache_dir);
    let mut json: Value = serde_json::from_str(&env["CUBEJS_DB_GA4_CREDENTIALS"]).unwrap();
    json["client_email"] = json!("other@p.iam.gserviceaccount.com");
    other.insert("CUBEJS_DB_GA4_CREDENTIALS".into(), json.to_string());
    assert_ne!(a.cache_dir, config(&other).unwrap().cache_dir);

    // The path holds no part of the key.
    let path = a.cache_dir.to_string_lossy().to_string();
    assert!(!path.contains("MII") && !path.contains("cube@p"), "{path}");
}

/// A server that accepts connections and never answers.
async fn hanging_endpoint() -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            if let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        }
    });
    (format!("http://{addr}"), task)
}

/// The health probes never ask Google: no request reaches the fake, and a
/// failed last refresh is a note (no secret in it), not a failure.
#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_health_check_never_calls_google() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    assert_eq!(driver.health_check().await.unwrap(), None);
    assert!(server.requests().is_empty());

    fake.phase.store(2, Ordering::SeqCst);
    assert!(driver.refresh_now().await.is_err());
    let asked = server.requests().len();
    for _ in 0..5 {
        let note = driver.health_check().await.unwrap().expect("degraded");
        assert!(note.contains("500") && note.contains("Internal error"), "{note}");
        for secret in ["PRIVATE KEY", ACCESS_TOKEN, "MII"] {
            assert!(!note.contains(secret), "{note}");
        }
    }
    assert_eq!(server.requests().len(), asked);
    // No background refresh was started by the checks either.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.requests().len(), asked);
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

/// The form's Test waits a bounded time for a Google that never answers.
#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_test_connection_times_out_against_a_hanging_google() {
    let (endpoint, hanging) = hanging_endpoint().await;
    let cache = scratch_dir();
    let driver = driver(&endpoint, &cache).with_probe_timeout(Duration::from_millis(300));
    assert_eq!(driver.test_connection_timeout(), Duration::from_millis(300));
    let started = Instant::now();
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    assert!(err.contains("did not answer"), "{err}");
    assert!(!err.contains("PRIVATE KEY"), "{err}");
    // The default is 30 s.
    let other = self::driver(&endpoint, &cache);
    assert_eq!(other.test_connection_timeout(), API_PROBE_TIMEOUT);
    assert_eq!(API_PROBE_TIMEOUT, Duration::from_secs(30));
    hanging.abort();
    driver.release().await.unwrap();
    other.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

/// A connection test that succeeds leaves a failed refresh's backoff as it
/// is: the next query does not start another refresh at once.
#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_test_connection_keeps_the_refresh_backoff() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    fake.phase.store(2, Ordering::SeqCst);
    assert!(driver.refresh_now().await.is_err());
    fake.phase.store(0, Ordering::SeqCst);
    driver.test_connection().await.unwrap();
    assert!(driver.last_refresh_error().is_some());
    let asked = report_requests(&server).len();
    // A query: no refresh, the backoff holds.
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT count(*) FROM ga4.daily").await),
        0
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(report_requests(&server).len(), asked);
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

/// A connection's DuckDB reads only its own cache directory: another
/// connection's files, by path, glob or `..`, and any other file fail, and
/// the confinement cannot be lifted; its own views keep working, also after
/// a refresh replaces their files.
#[cfg(feature = "ga4")]
#[tokio::test]
async fn ga4_duckdb_reads_only_its_own_cache_dir() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache_a = scratch_dir();
    let cache_b = scratch_dir();
    let a = driver(&server.endpoint, &cache_a);
    let b = driver(&server.endpoint, &cache_b);
    a.refresh_now().await.unwrap();
    b.refresh_now().await.unwrap();
    let theirs = store_of(&a).parquet("daily");
    assert!(theirs.is_file());
    let b_dir = store_of(&b).dir().to_string_lossy().to_string();
    let a_dir_name = store_of(&a).dir().file_name().unwrap().to_string_lossy().to_string();
    let a_root = store_of(&a).dir().parent().unwrap().to_string_lossy().to_string();
    let csv = cache_b.join("other.csv");
    std::fs::write(&csv, "x\n1\n").unwrap();

    let refused = [
        format!("SELECT count(*) FROM read_parquet('{}')", theirs.display()),
        format!("SELECT count(*) FROM read_parquet('{a_root}/*/daily.parquet')"),
        format!(
            "SELECT count(*) FROM read_parquet('{b_dir}/../../../{}/entities/{a_dir_name}/daily.parquet')",
            cache_a.file_name().unwrap().to_string_lossy()
        ),
        format!("SELECT count(*) FROM read_csv('{}')", csv.display()),
        "SELECT count(*) FROM read_csv('/etc/hostname')".to_string(),
        "SET enable_external_access = true".to_string(),
        format!("SET allowed_directories = ['{a_root}']"),
        "SET lock_configuration = false".to_string(),
    ];
    for sql in &refused {
        let result = b.query(sql, &[], &QueryOptions::default()).await;
        let err = match result {
            Err(e) => e.to_string(),
            Ok(r) => panic!("not refused: {sql}: {r:?}"),
        };
        // Refused by the confinement (or, for a statement other than a
        // SELECT, before it runs), not for want of an extension.
        assert!(
            err.contains("Permission")
                || err.contains("lock")
                || err.contains("disabled")
                || err.contains("read-only"),
            "{sql}: {err}"
        );
    }
    // Its own views answer, before and after a refresh rewrites the files.
    assert_eq!(
        as_i64(&scalar(&b, "SELECT sum(sessions) FROM ga4.daily").await),
        150
    );
    fake.phase.store(1, Ordering::SeqCst);
    b.refresh_now().await.unwrap();
    assert_eq!(
        as_i64(&scalar(&b, "SELECT sum(sessions) FROM ga4.daily").await),
        150 - 30 - 40 - 50 + 3000
    );
    let structure = b.tables_schema().await.unwrap();
    assert_eq!(schema_tables(&structure, "ga4").len(), 6);
    // Its own file by path is allowed.
    let own = format!(
        "SELECT count(*) FROM read_parquet('{}')",
        store_of(&b).parquet("daily").display()
    );
    assert_eq!(as_i64(&scalar(&b, &own).await), 5);
    a.release().await.unwrap();
    b.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache_a);
    let _ = std::fs::remove_dir_all(&cache_b);
}

/// The `youtube` connector against a fake of the token endpoint, the
/// YouTube Data API v3 and the YouTube Analytics API v2.
#[cfg(feature = "youtube")]
mod youtube {
    use super::*;
    use crate::api::youtube::{duration_seconds, YoutubeConfig, YoutubeSource};
    use chrono::NaiveDate;

    const API_KEY: &str = "AIza-test-api-key-0123456789";
    const CLIENT_SECRET: &str = "GOCSPX-test-client-secret";
    const REFRESH_TOKEN: &str = "1//test-refresh-token";
    const YT_ACCESS_TOKEN: &str = "ya29.youtube-access-token";
    const CHANNEL: &str = "UCchannel0000000000000001";
    const METRICS: &str = "views,estimatedMinutesWatched,averageViewDuration,subscribersGained,subscribersLost,likes,comments,shares";

    /// The day the tests collect on.
    fn day0() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
    }

    fn rfc3339(day: NaiveDate) -> String {
        format!("{}T12:00:00Z", day.format("%Y-%m-%d"))
    }

    fn query_of(target: &str) -> HashMap<String, String> {
        reqwest::Url::parse(&format!("http://x{target}"))
            .unwrap()
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    fn path_of(target: &str) -> &str {
        target.split('?').next().unwrap()
    }

    /// `videos` uploads; video `i` is published `i * 7 + 10` days before
    /// `day0`. Statistics grow by 1000 views per `phase`.
    /// Analytics: the "top videos" report lists `active` (every video when
    /// `None`); the daily report of the video `failing` names answers its
    /// status; daily views are 10 + 100 per `phase`.
    struct YtFake {
        videos: usize,
        phase: AtomicUsize,
        active: std::sync::Mutex<Option<Vec<usize>>>,
        failing: std::sync::Mutex<Option<(String, u16)>>,
    }

    impl YtFake {
        fn new(videos: usize) -> Arc<Self> {
            Arc::new(Self {
                videos,
                phase: AtomicUsize::new(0),
                active: std::sync::Mutex::new(None),
                failing: std::sync::Mutex::new(None),
            })
        }

        fn video_id(i: usize) -> String {
            format!("vid{i:04}")
        }

        fn published(i: usize) -> NaiveDate {
            day0() - chrono::Duration::days(i as i64 * 7 + 10)
        }

        fn error(status: u16, message: &str) -> MockResponse {
            MockResponse::json(
                status,
                "application/json",
                json!({"error": {"code": status, "message": message}}),
            )
        }

        fn ok(body: Value) -> MockResponse {
            MockResponse::json(200, "application/json", body)
        }

        fn answer(&self, request: &MockRequest) -> MockResponse {
            let path = path_of(&request.target);
            let query = query_of(&request.target);
            if path == "/token" {
                let form: HashMap<String, String> = reqwest::Url::parse(&format!(
                    "http://x/?{}",
                    String::from_utf8_lossy(&request.body)
                ))
                .unwrap()
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
                if form.get("grant_type").map(String::as_str) != Some("refresh_token")
                    || form.get("refresh_token").map(String::as_str) != Some(REFRESH_TOKEN)
                {
                    return MockResponse::json(
                        400,
                        "application/json",
                        json!({"error": "invalid_grant"}),
                    );
                }
                return Self::ok(
                    json!({"access_token": YT_ACCESS_TOKEN, "expires_in": 3600, "token_type": "Bearer"}),
                );
            }
            if path == "/v2/reports" {
                if request.header("authorization") != Some(&format!("Bearer {YT_ACCESS_TOKEN}")) {
                    return Self::error(401, "no token");
                }
                // The token owner's channel, or the configured channel
                // whose Analytics the engine found the token reads.
                assert!(
                    query["ids"] == "channel==MINE" || query["ids"] == format!("channel=={CHANNEL}"),
                    "{}",
                    query["ids"]
                );
                if query["dimensions"] == "video" {
                    assert_eq!(query["sort"], "-views");
                    assert_eq!(query["maxResults"], "200");
                    let active = lock(&self.active)
                        .clone()
                        .unwrap_or_else(|| (0..self.videos).collect());
                    let rows: Vec<Value> = active
                        .iter()
                        .map(|i| json!([Self::video_id(*i), 50]))
                        .collect();
                    return Self::ok(json!({
                        "columnHeaders": [{"name": "video"}, {"name": "views"}],
                        "rows": rows,
                    }));
                }
                if let Some((video, status)) = lock(&self.failing).clone() {
                    if query.get("filters") == Some(&format!("video=={video}")) {
                        return Self::error(status, "The request cannot be completed");
                    }
                }
                let views = 10 + 100 * self.phase.load(Ordering::SeqCst);
                let start = NaiveDate::parse_from_str(&query["startDate"], "%Y-%m-%d").unwrap();
                let end = NaiveDate::parse_from_str(&query["endDate"], "%Y-%m-%d").unwrap();
                let mut rows = Vec::new();
                let mut day = start;
                while day <= end {
                    rows.push(json!([
                        day.format("%Y-%m-%d").to_string(),
                        views,
                        20,
                        30,
                        1,
                        0,
                        2,
                        3,
                        4
                    ]));
                    day += chrono::Duration::days(1);
                }
                let mut headers = vec![json!({"name": "day", "columnType": "DIMENSION"})];
                headers.extend(
                    METRICS
                        .split(',')
                        .map(|m| json!({"name": m, "columnType": "METRIC"})),
                );
                return Self::ok(json!({
                    "kind": "youtubeAnalytics#resultTable",
                    "columnHeaders": headers,
                    "rows": rows,
                }));
            }
            if request.header("x-goog-api-key") != Some(API_KEY) {
                return Self::error(400, "API key not valid. Please pass a valid API key.");
            }
            match path {
                "/youtube/v3/channels" => {
                    let items: Vec<Value> = query["id"]
                        .split(',')
                        .filter(|id| *id == CHANNEL)
                        .map(|id| {
                            json!({
                                "id": id,
                                "snippet": {
                                    "title": "Test channel",
                                    "customUrl": "@test",
                                    "country": "BR",
                                    "publishedAt": rfc3339(day0() - chrono::Duration::days(400)),
                                },
                                "contentDetails": {"relatedPlaylists": {"uploads": "UUchannel"}},
                                "statistics": {"subscriberCount": "1500", "viewCount": "98765", "videoCount": self.videos.to_string()},
                            })
                        })
                        .collect();
                    Self::ok(json!({"items": items}))
                }
                "/youtube/v3/playlistItems" => {
                    assert_eq!(query["playlistId"], "UUchannel");
                    let page: usize = query
                        .get("pageToken")
                        .map_or(0, |t| t.trim_start_matches('p').parse().unwrap());
                    let ids: Vec<Value> = (page * 50..((page + 1) * 50).min(self.videos))
                        .map(|i| json!({"contentDetails": {"videoId": Self::video_id(i)}}))
                        .collect();
                    let mut body = json!({"items": ids});
                    if (page + 1) * 50 < self.videos {
                        body["nextPageToken"] = json!(format!("p{}", page + 1));
                    }
                    Self::ok(body)
                }
                "/youtube/v3/videos" => {
                    let phase = self.phase.load(Ordering::SeqCst);
                    let items: Vec<Value> = query["id"]
                        .split(',')
                        .map(|id| {
                            let i: usize = id.trim_start_matches("vid").parse().unwrap();
                            json!({
                                "id": id,
                                "snippet": {
                                    "channelId": CHANNEL,
                                    "title": format!("Video {i}"),
                                    "description": "about",
                                    "publishedAt": rfc3339(Self::published(i)),
                                    "tags": ["a", "b"],
                                    "categoryId": "22",
                                },
                                "contentDetails": {"duration": "PT1M5S"},
                                "statistics": {
                                    "viewCount": (100 * (i + 1) + 1000 * phase).to_string(),
                                    "likeCount": "7",
                                    "commentCount": "2",
                                },
                            })
                        })
                        .collect();
                    Self::ok(json!({"items": items}))
                }
                _ => Self::error(404, "no"),
            }
        }
    }

    async fn serve(fake: Arc<YtFake>) -> MockServer {
        MockServer::start(move |r| fake.answer(r)).await
    }

    fn yt_env(endpoint: &str, cache: &Path, oauth: bool) -> HashMap<String, String> {
        let mut env: HashMap<String, String> = [
            ("CUBEJS_DB_TYPE", "youtube".to_string()),
            ("CUBEJS_DB_YOUTUBE_API_KEY", API_KEY.to_string()),
            ("CUBEJS_DB_YOUTUBE_CHANNEL_IDS", CHANNEL.to_string()),
            ("CUBEJS_DB_YOUTUBE_API_URL", endpoint.to_string()),
            ("CUBEJS_DB_YOUTUBE_ANALYTICS_URL", endpoint.to_string()),
            ("CUBEJS_DB_GOOGLE_TOKEN_URL", format!("{endpoint}/token")),
            ("CUBEJS_GOOGLE_CACHE_DIR", cache.display().to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        if oauth {
            env.insert(
                "CUBEJS_DB_YOUTUBE_CLIENT_ID".into(),
                "client-1.apps.googleusercontent.com".into(),
            );
            env.insert(
                "CUBEJS_DB_YOUTUBE_CLIENT_SECRET".into(),
                CLIENT_SECRET.into(),
            );
            env.insert(
                "CUBEJS_DB_YOUTUBE_REFRESH_TOKEN".into(),
                REFRESH_TOKEN.into(),
            );
        }
        env
    }

    fn yt_config(env: &HashMap<String, String>) -> Result<YoutubeConfig> {
        let driver = DriverConfig::from_env_source(env, None, false)?;
        YoutubeConfig::from_env_source(driver, env)
    }

    /// `day` at `hour`:00 UTC.
    fn at(day: NaiveDate, hour: u32) -> chrono::DateTime<chrono::Utc> {
        day.and_hms_opt(hour, 0, 0).unwrap().and_utc()
    }

    /// No refresh until the test asks; collecting on `day0()`, at noon.
    fn yt_driver(env: &HashMap<String, String>) -> ApiDriver<YoutubeSource> {
        let driver = ApiDriver::idle(YoutubeSource::new(yt_config(env).unwrap())).unwrap();
        driver.source().set_today(Some(day0()));
        driver.source().set_now(Some(at(day0(), 12)));
        driver
    }

    async fn yt_scalar(driver: &ApiDriver<YoutubeSource>, sql: &str) -> Value {
        let result = driver
            .query(sql, &[], &QueryOptions::default())
            .await
            .unwrap();
        result.rows[0][0].clone()
    }

    fn requests_to(server: &MockServer, path: &str) -> Vec<HashMap<String, String>> {
        server
            .requests()
            .into_iter()
            .filter(|r| path_of(&r.target) == path)
            .map(|r| query_of(&r.target))
            .filter(|q| !is_check(q))
            .collect()
    }

    /// The engine's check of an entity: a channel listed by id alone, or a
    /// one-day Analytics report of a named channel.
    fn is_check(q: &HashMap<String, String>) -> bool {
        let one = |k: &str| q.get(k).map(String::as_str);
        let channel_check = one("part") == Some("id") && one("maxResults") == Some("1");
        let day = |k: &str| {
            one(k).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        };
        let analytics_check = one("ids").is_some_and(|ids| ids != "channel==MINE")
            && one("dimensions") == Some("day")
            && one("filters").is_none()
            && matches!((day("startDate"), day("endDate")), (Some(s), Some(e)) if e - s == chrono::Duration::days(1));
        channel_check || analytics_check
    }

    fn assert_no_secret(text: &str) {
        for secret in [API_KEY, CLIENT_SECRET, REFRESH_TOKEN, YT_ACCESS_TOKEN] {
            assert!(!text.contains(secret), "a secret leaked: {text}");
        }
    }

    #[tokio::test]
    async fn youtube_public_tables() {
        let server = serve(YtFake::new(3)).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, false));
        assert_eq!(
            driver.source().tables(),
            &["channels", "videos", "video_stats"]
        );
        driver.refresh_now().await.unwrap();

        let structure = driver.tables_schema().await.unwrap();
        assert_eq!(
            schema_tables(&structure, "youtube"),
            vec!["channels", "video_stats", "videos"]
        );
        let row = driver
            .query(
                "SELECT channel_id, subscriber_count, view_count, video_count, \
                 CAST(published_at AS VARCHAR) FROM youtube.channels",
                &[],
                &QueryOptions::default(),
            )
            .await
            .unwrap()
            .rows
            .remove(0);
        assert_eq!(row[0], json!(CHANNEL));
        assert_eq!(as_i64(&row[1]), 1500);
        assert_eq!(as_i64(&row[2]), 98765);
        assert_eq!(as_i64(&row[3]), 3);
        assert_eq!(
            row[4],
            json!(format!(
                "{} 12:00:00",
                (day0() - chrono::Duration::days(400)).format("%Y-%m-%d")
            ))
        );
        let row = driver
            .query(
                "SELECT video_id, duration_seconds, tags, title FROM youtube.videos ORDER BY video_id",
                &[],
                &QueryOptions::default(),
            )
            .await
            .unwrap()
            .rows
            .remove(0);
        assert_eq!(row[0], json!("vid0000"));
        assert_eq!(as_i64(&row[1]), 65);
        assert_eq!(row[2], json!("a,b"));
        assert_eq!(row[3], json!("Video 0"));
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT sum(view_count) FROM youtube.video_stats").await),
            100 + 200 + 300
        );
        // No OAuth: the Analytics API is never asked.
        assert!(requests_to(&server, "/v2/reports").is_empty());
        assert!(requests_to(&server, "/token").is_empty());
        // The key travels in a header, never in a URL.
        assert!(server
            .requests()
            .iter()
            .all(|r| !r.target.contains(API_KEY)));
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[tokio::test]
    async fn youtube_pages_videos() {
        let server = serve(YtFake::new(120)).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, false));
        driver.refresh_now().await.unwrap();

        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.videos").await),
            120
        );
        assert_eq!(
            as_i64(
                &yt_scalar(
                    &driver,
                    "SELECT count(DISTINCT video_id) FROM youtube.videos"
                )
                .await
            ),
            120
        );
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.video_stats").await),
            120
        );
        assert_eq!(requests_to(&server, "/youtube/v3/playlistItems").len(), 3);
        // videos.list in batches of 50 at most; one pass serves both tables.
        let batches: Vec<usize> = requests_to(&server, "/youtube/v3/videos")
            .iter()
            .map(|q| q["id"].split(',').count())
            .collect();
        assert_eq!(batches, vec![50, 50, 20]);
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[tokio::test]
    async fn youtube_stats_one_row_per_day() {
        let fake = YtFake::new(3);
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, false));
        driver.refresh_now().await.unwrap();
        fake.phase.store(1, Ordering::SeqCst);
        // Six hours later (the public tables' least interval).
        driver.source().set_now(Some(at(day0(), 18)));
        driver.refresh_now().await.unwrap();

        // The same day again: replaced, with the newer counts.
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.video_stats").await),
            3
        );
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT sum(view_count) FROM youtube.video_stats").await),
            600 + 3000
        );

        // The next day: a row more per video, the first day's kept.
        driver
            .source()
            .set_today(Some(day0() + chrono::Duration::days(1)));
        fake.phase.store(2, Ordering::SeqCst);
        driver.refresh_now().await.unwrap();
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.video_stats").await),
            6
        );
        assert_eq!(
            as_i64(
                &yt_scalar(
                    &driver,
                    "SELECT count(DISTINCT collected_date) FROM youtube.video_stats"
                )
                .await
            ),
            2
        );
        assert_eq!(
            as_i64(
                &yt_scalar(
                    &driver,
                    &format!(
                        "SELECT sum(view_count) FROM youtube.video_stats WHERE collected_date = DATE '{}'",
                        day0().format("%Y-%m-%d")
                    )
                )
                .await
            ),
            3600
        );
        assert_eq!(
            as_i64(
                &yt_scalar(
                    &driver,
                    "SELECT count(*) FROM (SELECT video_id, collected_date FROM youtube.video_stats \
                     GROUP BY 1, 2 HAVING count(*) > 1)"
                )
                .await
            ),
            0
        );
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[tokio::test]
    async fn youtube_analytics_with_oauth() {
        let server = serve(YtFake::new(2)).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, true));
        assert_eq!(driver.source().tables().len(), 5);
        driver.refresh_now().await.unwrap();

        let structure = driver.tables_schema().await.unwrap();
        assert_eq!(
            schema_tables(&structure, "youtube"),
            vec![
                "channel_daily",
                "channels",
                "video_daily",
                "video_stats",
                "videos"
            ]
        );
        // The channel is 400 days old: the first fetch reads 365 days back.
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.channel_daily").await),
            366
        );
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT sum(views) FROM youtube.channel_daily").await),
            3660
        );
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT sum(shares) FROM youtube.channel_daily").await),
            4 * 366
        );
        // Each video from its publication: 10 and 17 days ago, both days in.
        assert_eq!(
            as_i64(
                &yt_scalar(
                    &driver,
                    "SELECT count(*) FROM youtube.video_daily WHERE video_id = 'vid0000'"
                )
                .await
            ),
            11
        );
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.video_daily").await),
            11 + 18
        );
        let (top, reports) = analytics_requests(&server);
        // One "top videos" report over the same window picks the videos.
        assert_eq!(top.len(), 1);
        assert_eq!(top[0]["metrics"], "views");
        assert_eq!(top[0]["endDate"], day0().format("%Y-%m-%d").to_string());
        assert_eq!(reports.len(), 3);
        for q in &reports {
            // The channel the token was found to read.
            assert_eq!(q["ids"], format!("channel=={CHANNEL}"));
            assert_eq!(q["metrics"], METRICS);
            assert_eq!(q["dimensions"], "day");
            assert_eq!(q["endDate"], day0().format("%Y-%m-%d").to_string());
        }
        let mut filters: Vec<&str> = reports
            .iter()
            .filter_map(|q| q.get("filters").map(String::as_str))
            .collect();
        filters.sort();
        assert_eq!(filters, vec!["video==vid0000", "video==vid0001"]);
        // One refresh-token grant, reused.
        assert_eq!(requests_to(&server, "/token").len(), 1);

        // Twenty idle days later: from 7 days before the newest stored day,
        // so no day is missing.
        let later = day0() + chrono::Duration::days(20);
        driver.source().set_today(Some(later));
        driver.refresh_now().await.unwrap();
        let (top, reports) = analytics_requests(&server);
        assert_eq!(top.len(), 2);
        let again = &reports[3..];
        assert_eq!(again.len(), 3);
        let from = (day0() - chrono::Duration::days(7))
            .format("%Y-%m-%d")
            .to_string();
        assert!(again.iter().all(|q| q["startDate"] == from), "{again:?}");
        assert_eq!(top[1]["startDate"], from);
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.channel_daily").await),
            366 + 20
        );
        assert_eq!(
            as_i64(
                &yt_scalar(
                    &driver,
                    "SELECT count(*) FROM (SELECT day FROM youtube.channel_daily GROUP BY day HAVING count(*) > 1)"
                )
                .await
            ),
            0
        );
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.video_daily").await),
            11 + 18 + 2 * 20
        );
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    type Query = HashMap<String, String>;

    /// The Analytics requests: ("top videos" reports, daily reports).
    fn analytics_requests(server: &MockServer) -> (Vec<Query>, Vec<Query>) {
        requests_to(server, "/v2/reports")
            .into_iter()
            .partition(|q| q["dimensions"] == "video")
    }

    /// `video_daily`'s rows of `video` and their sum of views.
    async fn video_rows(driver: &ApiDriver<YoutubeSource>, video: &str) -> (i64, i64) {
        let result = driver
            .query(
                &format!(
                    "SELECT count(*), coalesce(sum(views), 0) FROM youtube.video_daily \
                     WHERE video_id = '{video}'"
                ),
                &[],
                &QueryOptions::default(),
            )
            .await
            .unwrap();
        (as_i64(&result.rows[0][0]), as_i64(&result.rows[0][1]))
    }

    #[tokio::test]
    async fn youtube_analytics_once_a_day() {
        let fake = YtFake::new(2);
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, true));
        driver.refresh_now().await.unwrap();
        let analytics = requests_to(&server, "/v2/reports").len();
        let videos = requests_to(&server, "/youtube/v3/videos").len();
        assert_eq!(analytics, 4);

        // The same day again, six hours later: the public tables refresh,
        // Analytics is not asked.
        fake.phase.store(1, Ordering::SeqCst);
        driver.source().set_now(Some(at(day0(), 18)));
        driver.refresh_now().await.unwrap();
        assert_eq!(requests_to(&server, "/v2/reports").len(), analytics);
        assert!(requests_to(&server, "/youtube/v3/videos").len() > videos);
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT sum(view_count) FROM youtube.video_stats").await),
            300 + 2000
        );
        assert_eq!(video_rows(&driver, "vid0000").await, (11, 110));

        // A new driver on the same cache (a restart) on the same day: still not.
        driver.release().await.unwrap();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, true));
        driver.refresh_now().await.unwrap();
        assert_eq!(requests_to(&server, "/v2/reports").len(), analytics);

        // The next day: asked again, and the window's rows replaced.
        driver
            .source()
            .set_today(Some(day0() + chrono::Duration::days(1)));
        driver.refresh_now().await.unwrap();
        assert_eq!(requests_to(&server, "/v2/reports").len(), analytics * 2);
        // vid0000: 11 days + 1 new; the last 9 (day0-7 .. day0+1) at 110 views.
        assert_eq!(video_rows(&driver, "vid0000").await, (12, 3 * 10 + 9 * 110));
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[tokio::test]
    async fn youtube_one_video_failing_keeps_its_rows_and_stores_the_others() {
        let fake = YtFake::new(3);
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, true));
        driver.refresh_now().await.unwrap();
        let before_failing = video_rows(&driver, "vid0001").await;
        assert_eq!(before_failing, (18, 180));

        // The next day vid0001 answers 429; the others change.
        *lock(&fake.failing) = Some(("vid0001".to_string(), 429));
        fake.phase.store(1, Ordering::SeqCst);
        driver
            .source()
            .set_today(Some(day0() + chrono::Duration::days(1)));
        driver.refresh_now().await.unwrap();
        assert_eq!(video_rows(&driver, "vid0001").await, before_failing);
        assert_eq!(video_rows(&driver, "vid0000").await, (12, 3 * 10 + 9 * 110));
        assert_eq!(video_rows(&driver, "vid0002").await.0, 26);
        assert_eq!(
            as_i64(
                &yt_scalar(
                    &driver,
                    "SELECT count(*) FROM (SELECT video_id, day FROM youtube.video_daily \
                     GROUP BY 1, 2 HAVING count(*) > 1)"
                )
                .await
            ),
            0
        );

        // A 403 (not the token owner's video): skipped, the table still refreshes.
        *lock(&fake.failing) = Some(("vid0002".to_string(), 403));
        fake.phase.store(2, Ordering::SeqCst);
        driver
            .source()
            .set_today(Some(day0() + chrono::Duration::days(2)));
        driver.refresh_now().await.unwrap();
        assert_eq!(video_rows(&driver, "vid0000").await.0, 13);
        assert_eq!(video_rows(&driver, "vid0002").await.0, 26);

        // Every video failing: the table fails, its previous file stays.
        let file = driver
            .entity_store(&format!("analytics:{CHANNEL}"))
            .parquet("video_daily");
        let bytes = std::fs::read(&file).unwrap();
        *lock(&fake.active) = Some(vec![1]);
        *lock(&fake.failing) = Some(("vid0001".to_string(), 500));
        driver
            .source()
            .set_today(Some(day0() + chrono::Duration::days(3)));
        let err = driver.refresh_now().await.unwrap_err().to_string();
        assert!(err.contains("500"), "{err}");
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[tokio::test]
    async fn youtube_top_videos_report_picks_the_videos_asked() {
        let fake = YtFake::new(3);
        *lock(&fake.active) = Some(vec![0, 2]);
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, true));
        driver.refresh_now().await.unwrap();
        let (top, reports) = analytics_requests(&server);
        assert_eq!(top.len(), 1);
        let mut filters: Vec<&str> = reports
            .iter()
            .filter_map(|q| q.get("filters").map(String::as_str))
            .collect();
        filters.sort();
        assert_eq!(filters, vec!["video==vid0000", "video==vid0002"]);
        assert_eq!(video_rows(&driver, "vid0001").await.0, 0);
        assert_eq!(
            as_i64(
                &yt_scalar(
                    &driver,
                    "SELECT count(DISTINCT video_id) FROM youtube.video_daily"
                )
                .await
            ),
            2
        );
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// The public tables are asked at most every six hours (the Data API's
    /// quota), `video_stats` also on a new day; Analytics once a day.
    #[tokio::test]
    async fn youtube_public_tables_at_most_every_six_hours() {
        let fake = YtFake::new(3);
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, false));
        let data_api = |server: &MockServer| {
            server
                .requests()
                .iter()
                .filter(|r| r.target.starts_with("/youtube/v3/"))
                .count()
        };
        driver.source().set_now(Some(at(day0(), 20)));
        driver.refresh_now().await.unwrap();
        let first = data_api(&server);
        assert!(first > 0);

        // Three hours later: nothing asked, the data stays.
        fake.phase.store(1, Ordering::SeqCst);
        driver.source().set_now(Some(at(day0(), 23)));
        driver.refresh_now().await.unwrap();
        assert_eq!(data_api(&server), first);
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT sum(view_count) FROM youtube.video_stats").await),
            600
        );

        // Past midnight, five hours after: only `video_stats`, for the new day.
        let next = day0() + chrono::Duration::days(1);
        driver.source().set_today(Some(next));
        driver.source().set_now(Some(at(next, 1)));
        driver.refresh_now().await.unwrap();
        assert!(requests_to(&server, "/youtube/v3/channels").len() == 1);
        assert!(requests_to(&server, "/youtube/v3/playlistItems").len() == 1);
        assert_eq!(
            as_i64(
                &yt_scalar(
                    &driver,
                    "SELECT count(DISTINCT collected_date) FROM youtube.video_stats"
                )
                .await
            ),
            2
        );
        let asked = data_api(&server);

        // Six hours after the full fetch: everything again.
        driver.source().set_now(Some(at(next, 2)));
        driver.refresh_now().await.unwrap();
        assert_eq!(requests_to(&server, "/youtube/v3/channels").len(), 2);
        assert_eq!(requests_to(&server, "/youtube/v3/playlistItems").len(), 2);
        assert!(data_api(&server) > asked);
        // Still one row per video and day.
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.video_stats").await),
            6
        );
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// A video whose first `video_daily` fetch failed is asked from its
    /// publication on the next day's fetch, even with no views in the
    /// window, instead of only the last days.
    #[tokio::test]
    async fn youtube_video_failing_its_first_fetch_is_backfilled() {
        let fake = YtFake::new(3);
        *lock(&fake.failing) = Some(("vid0001".to_string(), 429));
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, true));
        driver.refresh_now().await.unwrap();
        assert_eq!(video_rows(&driver, "vid0001").await.0, 0);
        assert_eq!(video_rows(&driver, "vid0000").await.0, 11);

        // The next day it answers, and has no views in the window: asked all
        // the same (it failed), from its publication (day0 - 17).
        *lock(&fake.failing) = None;
        *lock(&fake.active) = Some(vec![0, 2]);
        let next = day0() + chrono::Duration::days(1);
        driver.source().set_today(Some(next));
        driver.source().set_now(Some(at(next, 12)));
        driver.refresh_now().await.unwrap();
        assert_eq!(video_rows(&driver, "vid0001").await.0, 19);
        let starts: Vec<String> = requests_to(&server, "/v2/reports")
            .into_iter()
            .filter(|q| q.get("filters").map(String::as_str) == Some("video==vid0001"))
            .map(|q| q["startDate"].clone())
            .collect();
        assert_eq!(
            starts.last().unwrap(),
            &YtFake::published(1).format("%Y-%m-%d").to_string()
        );
        // The others only from the window (newest - 7): 1 day more each.
        assert_eq!(video_rows(&driver, "vid0000").await.0, 12);

        // Stored now: the day after, not asked again unless active.
        let asked = requests_to(&server, "/v2/reports").len();
        let after = next + chrono::Duration::days(1);
        driver.source().set_today(Some(after));
        driver.source().set_now(Some(at(after, 12)));
        driver.refresh_now().await.unwrap();
        let again: Vec<HashMap<String, String>> = requests_to(&server, "/v2/reports")
            .into_iter()
            .skip(asked)
            .collect();
        assert!(again
            .iter()
            .all(|q| q.get("filters").map(String::as_str) != Some("video==vid0001")));
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// The health probes never ask Google: neither the Data API nor
    /// Analytics nor the token endpoint.
    #[tokio::test]
    async fn youtube_health_check_never_calls_google() {
        let server = serve(YtFake::new(3)).await;
        let cache = scratch_dir();
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, true));
        for _ in 0..5 {
            assert_eq!(driver.health_check().await.unwrap(), None);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(server.requests().is_empty());
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[tokio::test]
    async fn youtube_bad_key_reaches_test_connection() {
        let server = serve(YtFake::new(3)).await;
        let cache = scratch_dir();
        let mut env = yt_env(&server.endpoint, &cache, false);
        env.insert("CUBEJS_DB_YOUTUBE_API_KEY".into(), "AIza-wrong-key".into());
        let driver = yt_driver(&env);
        let err = driver.test_connection().await.unwrap_err().to_string();
        assert!(err.contains("API key not valid"), "{err}");
        assert!(err.contains("400"), "{err}");
        assert!(!err.contains("AIza-wrong-key"), "{err}");
        let err = driver.refresh_now().await.unwrap_err().to_string();
        assert!(err.contains("API key not valid"), "{err}");
        assert!(!err.contains("AIza-wrong-key"), "{err}");
        // The tables are listed, empty.
        assert_eq!(
            as_i64(&yt_scalar(&driver, "SELECT count(*) FROM youtube.videos").await),
            0
        );
        driver.release().await.unwrap();

        // The right key, a channel that does not exist: named.
        let mut env = yt_env(&server.endpoint, &cache, false);
        env.insert(
            "CUBEJS_DB_YOUTUBE_CHANNEL_IDS".into(),
            format!("{CHANNEL}, UCnope"),
        );
        let driver = yt_driver(&env);
        let err = driver.test_connection().await.unwrap_err().to_string();
        assert!(err.contains("UCnope") && !err.contains(CHANNEL), "{err}");
        driver.release().await.unwrap();

        // With OAuth, the probe also asks Analytics (token included).
        let driver = yt_driver(&yt_env(&server.endpoint, &cache, true));
        driver.test_connection().await.unwrap();
        assert!(!requests_to(&server, "/v2/reports").is_empty());
        driver.release().await.unwrap();
        let mut env = yt_env(&server.endpoint, &cache, true);
        env.insert(
            "CUBEJS_DB_YOUTUBE_REFRESH_TOKEN".into(),
            "1//revoked".into(),
        );
        let driver = yt_driver(&env);
        let err = driver.test_connection().await.unwrap_err().to_string();
        assert!(err.contains("invalid_grant"), "{err}");
        assert!(!err.contains("1//revoked"), "{err}");
        assert_no_secret(&err);
        driver.release().await.unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn youtube_debug_hides_secrets() {
        let cache = scratch_dir();
        let config = yt_config(&yt_env("http://127.0.0.1:1", &cache, true)).unwrap();
        let shown = format!("{config:?}");
        assert!(shown.contains(CHANNEL), "{shown}");
        assert_no_secret(&shown);
        let source = YoutubeSource::new(config);
        assert_no_secret(&format!("{source:?}"));
        let driver = ApiDriver::idle(source).unwrap();
        assert_no_secret(&format!("{driver:?}"));
        let path = store_of(&driver).dir().to_string_lossy().to_string();
        assert_no_secret(&path);
    }

    #[test]
    fn youtube_config_checks_its_settings() {
        let cache = scratch_dir();
        let env = yt_env("http://127.0.0.1:1", &cache, false);
        let base = yt_config(&env).unwrap();
        assert!(base.oauth.is_none());
        assert_eq!(base.channel_ids, vec![CHANNEL.to_string()]);

        let mut no_key = env.clone();
        no_key.remove("CUBEJS_DB_YOUTUBE_API_KEY");
        let err = yt_config(&no_key).unwrap_err().to_string();
        assert!(err.contains("CUBEJS_DB_YOUTUBE_API_KEY"), "{err}");

        let mut no_channels = env.clone();
        no_channels.insert("CUBEJS_DB_YOUTUBE_CHANNEL_IDS".into(), " , ".into());
        let err = yt_config(&no_channels).unwrap_err().to_string();
        assert!(err.contains("CUBEJS_DB_YOUTUBE_CHANNEL_IDS"), "{err}");

        // Part of the OAuth settings: the missing ones are named, no value.
        let mut partial = env.clone();
        partial.insert(
            "CUBEJS_DB_YOUTUBE_CLIENT_SECRET".into(),
            CLIENT_SECRET.into(),
        );
        let err = yt_config(&partial).unwrap_err().to_string();
        assert!(
            err.contains("CUBEJS_DB_YOUTUBE_CLIENT_ID")
                && err.contains("CUBEJS_DB_YOUTUBE_REFRESH_TOKEN")
                && !err.contains("CUBEJS_DB_YOUTUBE_CLIENT_SECRET"),
            "{err}"
        );
        assert_no_secret(&err);

        // Several channels, a channel URL, duplicates.
        let mut many = env.clone();
        many.insert(
            "CUBEJS_DB_YOUTUBE_CHANNEL_IDS".into(),
            format!("{CHANNEL}, https://www.youtube.com/channel/UCother/videos,{CHANNEL}"),
        );
        assert_eq!(
            yt_config(&many).unwrap().channel_ids,
            vec![CHANNEL.to_string(), "UCother".to_string()]
        );

        // The cache belongs to the channels and the credentials.
        assert_eq!(base.cache_dir, yt_config(&env).unwrap().cache_dir);
        let mut other_key = env.clone();
        other_key.insert("CUBEJS_DB_YOUTUBE_API_KEY".into(), "AIza-other".into());
        assert_ne!(base.cache_dir, yt_config(&other_key).unwrap().cache_dir);
        assert_ne!(base.cache_dir, yt_config(&many).unwrap().cache_dir);
        let with_oauth = yt_config(&yt_env("http://127.0.0.1:1", &cache, true)).unwrap();
        assert_ne!(base.cache_dir, with_oauth.cache_dir);
        let mut other_token = yt_env("http://127.0.0.1:1", &cache, true);
        other_token.insert("CUBEJS_DB_YOUTUBE_REFRESH_TOKEN".into(), "1//other".into());
        assert_ne!(
            with_oauth.cache_dir,
            yt_config(&other_token).unwrap().cache_dir
        );

        // A named data source reads its own variables.
        let mut named = env.clone();
        named.insert("CUBEJS_DATASOURCES".into(), "default,yt".into());
        named.insert("CUBEJS_DS_YT_DB_TYPE".into(), "youtube".into());
        named.insert("CUBEJS_DS_YT_DB_YOUTUBE_API_KEY".into(), "AIza-yt".into());
        named.insert(
            "CUBEJS_DS_YT_DB_YOUTUBE_CHANNEL_IDS".into(),
            "UCnamed".into(),
        );
        let driver = DriverConfig::from_env_source(&named, Some("yt"), false).unwrap();
        let config = YoutubeConfig::from_env_source(driver, &named).unwrap();
        assert_eq!(config.api_key, "AIza-yt");
        assert_eq!(config.channel_ids, vec!["UCnamed".to_string()]);
    }

    #[test]
    fn youtube_durations_in_seconds() {
        assert_eq!(duration_seconds("PT1M5S"), Some(65));
        assert_eq!(duration_seconds("PT1H2M3S"), Some(3723));
        assert_eq!(duration_seconds("PT45S"), Some(45));
        assert_eq!(duration_seconds("P1DT2H"), Some(93_600));
        assert_eq!(duration_seconds("P1W"), Some(604_800));
        assert_eq!(duration_seconds("P0D"), Some(0));
        assert_eq!(duration_seconds("PT"), None);
        assert_eq!(duration_seconds("1M"), None);
        assert_eq!(duration_seconds("PT5"), None);
    }

    #[tokio::test]
    async fn the_factory_builds_youtube() {
        let cache = scratch_dir();
        let env = yt_env("http://127.0.0.1:1", &cache, false);
        let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
        let driver =
            crate::factory::DriverFactory::create_with_env("youtube", driver_config, &env).unwrap();
        assert!(driver.read_only());
        driver.release().await.unwrap();
    }
}
