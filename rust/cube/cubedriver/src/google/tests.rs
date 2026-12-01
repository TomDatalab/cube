//! The `ga4` connector against an in-process fake of Google's token
//! endpoint and of the Analytics Data API. Nothing here calls Google.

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

fn config(env: &HashMap<String, String>) -> Result<Ga4Config> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    Ga4Config::from_env_source(driver, env)
}

fn driver(endpoint: &str, cache: &Path) -> GoogleDriver<Ga4Source> {
    let env = env_for(endpoint, cache);
    // No refresh until the test asks: the tests count the requests.
    GoogleDriver::idle(Ga4Source::new(config(&env).unwrap())).unwrap()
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
        .collect()
}

async fn scalar(driver: &GoogleDriver<Ga4Source>, sql: &str) -> Value {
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
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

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

#[tokio::test]
async fn ga4_failed_refresh_keeps_previous() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    let file = driver.store().parquet("daily");
    let before = std::fs::read(&file).unwrap();

    fake.phase.store(2, Ordering::SeqCst);
    assert!(driver.refresh_now().await.is_err());
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT sum(sessions) FROM ga4.daily").await),
        150
    );
    // No temp file is left behind.
    let leftovers: Vec<_> = std::fs::read_dir(driver.store().dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty());
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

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
        if rows == 5 && pages == 25 && !lock(&REFRESHING).contains(driver.store().dir()) {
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
async fn wait_for_first_refresh(driver: &GoogleDriver<Ga4Source>) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(driver.store().has("devices") && !lock(&REFRESHING).contains(driver.store().dir())) {
        assert!(Instant::now() < deadline, "the first refresh never ended");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn ga4_new_driver_starts_the_first_refresh() {
    let server = serve(Fake::new()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    let driver = GoogleDriver::new(Ga4Source::new(config(&env).unwrap())).unwrap();
    // No query: creating it was enough.
    wait_for_first_refresh(&driver).await;
    assert_eq!(
        as_i64(&scalar(&driver, "SELECT sum(sessions) FROM ga4.daily").await),
        150
    );
    driver.release().await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn ga4_test_connection_starts_the_first_refresh() {
    let server = serve(Fake::new()).await;
    let cache = scratch_dir();
    let driver = driver(&server.endpoint, &cache);
    assert!(!driver.store().has("daily"));
    driver.test_connection().await.unwrap();
    wait_for_first_refresh(&driver).await;
    assert!(TABLES_ALL.iter().all(|t| driver.store().has(t)));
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
    driver
        .store()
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
