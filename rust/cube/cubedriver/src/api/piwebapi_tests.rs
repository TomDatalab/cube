//! `piwebapi` against an in-process fake of PI Web API. Nothing here calls
//! a PI server.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use super::*;
use crate::api::ApiDriver;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::driver::Driver;
use crate::types::QueryOptions;

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-piwebapi-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_with(pairs: &[(&str, &str)], cache: &Path) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    env.insert("CUBEJS_DB_TYPE".into(), "piwebapi".into());
    env.insert("CUBEJS_API_CACHE_DIR".into(), cache.display().to_string());
    env
}

fn config(env: &HashMap<String, String>) -> Result<PiConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    PiConfig::from_env_source(driver, env)
}

/// A PI server: two tags of `SINUSOID`, `BA:TEMP.1`, and a digital
/// `BA:PHASE.1`; a value every 10 minutes from `base`.
struct Fake {
    base: DateTime<Utc>,
    /// Values each stream has.
    values: usize,
    /// Answer every call with this status and body.
    fail: Mutex<Option<(u16, Value)>>,
}

const POINTS: &[(&str, &str, &str, &str)] = &[
    ("P1", "SINUSOID", "Float32", "%"),
    ("P2", "BA:TEMP.1", "Float32", "°C"),
    ("P3", "BA:PHASE.1", "Digital", ""),
];

impl Fake {
    fn new(values: usize) -> Arc<Self> {
        Arc::new(Self {
            base: Utc::now() - chrono::Duration::minutes(10 * values as i64),
            values,
            fail: Mutex::new(None),
        })
    }

    fn at(&self, i: usize) -> DateTime<Utc> {
        self.base + chrono::Duration::minutes(10 * i as i64)
    }

    fn value(web_id: &str, i: usize) -> Value {
        if web_id == "P3" {
            json!({"Name": if i % 2 == 0 { "Running" } else { "Stopped" }, "Value": i % 2, "IsSystem": false})
        } else {
            json!(i as f64 + 0.5)
        }
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        if let Some((status, body)) = self.fail.lock().unwrap().clone() {
            return MockResponse::json(status, "application/json", body);
        }
        let url = url::Url::parse(&format!("http://pi{}", request.target)).unwrap();
        let query: Vec<(String, String)> = url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        let arg = |name: &str| query.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        let ok = |body: Value| MockResponse::json(200, "application/json; charset=utf-8", body);
        let path = url.path();
        if path == "/piwebapi/dataservers" {
            return ok(json!({"Items": [{"WebId": "DS1", "Name": "PISRV"}]}));
        }
        if path == "/piwebapi/dataservers/DS1/points" {
            let filter = arg("nameFilter").unwrap();
            let pattern = filter.trim_end_matches('*');
            let items: Vec<Value> = POINTS
                .iter()
                .filter(|(_, name, _, _)| if filter.ends_with('*') { name.starts_with(pattern) } else { *name == filter })
                .map(|(id, name, ty, units)| {
                    json!({"WebId": id, "Name": name, "Path": format!("\\\\PISRV\\{name}"), "Descriptor": format!("{name} test"),
                           "PointClass": "classic", "PointType": ty, "EngineeringUnits": units, "Step": *ty == "Digital", "Future": false})
                })
                .collect();
            return ok(json!({"Items": items}));
        }
        if path == "/piwebapi/streamsets/value" {
            let items: Vec<Value> = query
                .iter()
                .filter(|(k, _)| k == "webId")
                .map(|(_, id)| {
                    let last = self.values - 1;
                    json!({"WebId": id, "Value": {"Timestamp": self.at(last).to_rfc3339(), "Value": Self::value(id, last),
                           "UnitsAbbreviation": if id == "P2" { "°C" } else { "" }, "Good": true, "Questionable": false,
                           "Substituted": false, "Annotated": false}})
                })
                .collect();
            return ok(json!({"Items": items}));
        }
        if let Some(rest) = path.strip_prefix("/piwebapi/streams/") {
            let (web_id, kind) = rest.split_once('/').unwrap();
            let start = timestamp(&arg("startTime").unwrap()).unwrap();
            if kind == "recorded" {
                let max: usize = arg("maxCount").unwrap().parse().unwrap();
                let items: Vec<Value> = (0..self.values)
                    .filter(|i| self.at(*i) >= start)
                    .take(max)
                    .map(|i| json!({"Timestamp": self.at(i).to_rfc3339(), "Value": Self::value(web_id, i), "Good": true,
                                    "Questionable": false, "Substituted": false, "Annotated": false}))
                    .collect();
                return ok(json!({"Items": items}));
            }
            if kind == "interpolated" {
                let end = timestamp(&arg("endTime").unwrap()).unwrap();
                let step = interval_seconds(&arg("interval").unwrap()).unwrap();
                let mut items = Vec::new();
                let mut t = start;
                while t <= end {
                    items.push(json!({"Timestamp": t.to_rfc3339(), "Value": 1.25, "Good": true}));
                    t += chrono::Duration::seconds(step);
                }
                return ok(json!({"Items": items}));
            }
        }
        MockResponse::json(404, "application/json", json!({"Errors": [format!("no route {path}")]}))
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

fn driver_for(server: &MockServer, cache: &Path, extra: &[(&str, &str)], page: usize) -> ApiDriver<PiSource> {
    let url = format!("{}/piwebapi", server.endpoint);
    let mut pairs = vec![
        ("CUBEJS_DB_PI_URL", url.as_str()),
        ("CUBEJS_DB_USER", "CORP\\reader"),
        ("CUBEJS_DB_PASS", "s3cret"),
        ("CUBEJS_DB_PI_TAGS", "SINUSOID, BA:*"),
        ("CUBEJS_DB_PI_DAYS", "1"),
    ];
    pairs.extend_from_slice(extra);
    let mut config = config(&env_with(&pairs, cache)).unwrap();
    config.recorded_page = page;
    ApiDriver::idle(PiSource::new(config)).unwrap()
}

async fn rows(driver: &ApiDriver<PiSource>, sql: &str) -> Vec<Vec<Value>> {
    driver.query(sql, &[], &QueryOptions::default()).await.unwrap().rows
}

#[test]
fn reads_the_settings() {
    let cache = scratch_dir();
    let basic = config(&env_with(
        &[("CUBEJS_DB_PI_URL", "https://pi.corp/piwebapi/"), ("CUBEJS_DB_USER", "CORP\\u"), ("CUBEJS_DB_PASS", "p")],
        &cache,
    ))
    .unwrap();
    assert_eq!(basic.url, "https://pi.corp/piwebapi");
    assert_eq!(basic.auth, PiAuth::Basic { user: "CORP\\u".into(), password: "p".into() });
    assert_eq!(basic.tags, ["*"]);
    assert_eq!((basic.days, basic.interval.as_str(), basic.interval_s, basic.verify_tls), (7, "1h", 3600, true));
    let shown = format!("{basic:?}");
    assert!(shown.contains("CORP") && !shown.contains("\"p\""), "the password is not shown: {shown}");

    let bearer = config(&env_with(
        &[("CUBEJS_DB_PI_URL", "https://pi/piwebapi"), ("CUBEJS_DB_PI_TOKEN", "tok"), ("CUBEJS_DB_PI_VERIFY_TLS", "false"),
          ("CUBEJS_DB_PI_INTERVAL", "15m"), ("CUBEJS_DB_PI_DATA_SERVER", "PISRV")],
        &cache,
    ))
    .unwrap();
    assert_eq!(bearer.auth, PiAuth::Bearer("tok".into()));
    assert_eq!((bearer.interval_s, bearer.verify_tls, bearer.data_server.as_deref()), (900, false, Some("PISRV")));

    let kerberos = config(&env_with(
        &[("CUBEJS_DB_PI_URL", "https://pi/piwebapi"), ("CUBEJS_DB_PI_AUTH", "kerberos"), ("CUBEJS_DB_PI_KEYTAB", "/etc/pi.keytab")],
        &cache,
    ))
    .unwrap();
    assert_eq!(kerberos.auth, PiAuth::Kerberos { keytab: "/etc/pi.keytab".into() });

    let error = |pairs: &[(&str, &str)]| config(&env_with(pairs, &cache)).unwrap_err().to_string();
    assert!(error(&[]).contains("CUBEJS_DB_PI_URL"));
    assert!(error(&[("CUBEJS_DB_PI_URL", "pi.corp")]).contains("https://host/piwebapi"));
    assert!(error(&[("CUBEJS_DB_PI_URL", "https://pi/piwebapi"), ("CUBEJS_DB_USER", "u")]).contains("CUBEJS_DB_PASS"));
    assert!(error(&[("CUBEJS_DB_PI_URL", "https://pi/piwebapi"), ("CUBEJS_DB_PI_AUTH", "ntlm")]).contains("basic, bearer or kerberos"));
    assert!(error(&[("CUBEJS_DB_PI_URL", "https://pi/piwebapi"), ("CUBEJS_DB_PI_TOKEN", "t"), ("CUBEJS_DB_PI_INTERVAL", "1 hour")])
        .contains("CUBEJS_DB_PI_INTERVAL"));
}

#[test]
fn maps_pi_values_and_times() {
    assert_eq!(value_of(&json!(2.5)), (json!(2.5), Value::Null));
    assert_eq!(value_of(&json!(true)), (json!(1.0), json!("true")));
    assert_eq!(value_of(&json!("open")), (Value::Null, json!("open")));
    assert_eq!(value_of(&json!({"Name": "No Data", "Value": 248, "IsSystem": true})), (json!(248.0), json!("No Data")));
    // PI writes seven decimals.
    let t = timestamp("2024-07-16T23:16:24.1234567Z").unwrap();
    assert_eq!(stored(t), "2024-07-16 23:16:24.123456");
    assert_eq!(from_stored("2024-07-16 23:16:24.123456"), Some(timestamp("2024-07-16T23:16:24.123456Z").unwrap()));
    assert_eq!(interval_seconds("30s"), Some(30));
    assert_eq!(interval_seconds("2d"), Some(172_800));
    assert_eq!(interval_seconds("h"), None);
}

#[test]
fn kerberos_runs_curl_with_negotiate() {
    let args = curl_args("https://pi/piwebapi/dataservers", false);
    assert!(args.windows(3).any(|w| w == ["--negotiate", "--user", ":"]));
    assert!(args.contains(&"--insecure".to_string()));
    assert_eq!(args.last().unwrap(), "https://pi/piwebapi/dataservers");
    assert!(!curl_args("https://pi/x", true).contains(&"--insecure".to_string()));
    assert_eq!(curl_answer("{\"Items\":[]}\n200").unwrap(), json!({"Items": []}));
    let denied = curl_answer("{\"Errors\":[\"Access denied.\"]}\n401").unwrap_err().to_string();
    assert!(denied.contains("(401)") && denied.contains("Access denied."), "{denied}");
}

#[tokio::test]
async fn reads_points_snapshot_recorded_and_interpolated() {
    let fake = Fake::new(30);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server, &cache, &[], 1000);
    driver.refresh_now().await.unwrap();

    // Basic login on every call.
    let expected = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("CORP\\reader:s3cret"));
    assert!(server.requests().iter().all(|r| r.header("authorization") == Some(expected.as_str())));

    let points = rows(&driver, "SELECT tag, point_type, engineering_units, step, data_server FROM pi.points ORDER BY tag").await;
    assert_eq!(
        points,
        vec![
            vec![json!("BA:PHASE.1"), json!("Digital"), json!(""), json!(true), json!("PISRV")],
            vec![json!("BA:TEMP.1"), json!("Float32"), json!("°C"), json!(false), json!("PISRV")],
            vec![json!("SINUSOID"), json!("Float32"), json!("%"), json!(false), json!("PISRV")],
        ]
    );
    let snapshot = rows(&driver, "SELECT tag, value, value_text, units FROM pi.snapshot ORDER BY tag").await;
    assert_eq!(snapshot[0], vec![json!("BA:PHASE.1"), json!("1"), json!("Stopped"), Value::Null]);
    assert_eq!(snapshot[1], vec![json!("BA:TEMP.1"), json!("29.5"), Value::Null, json!("°C")]);

    let recorded = rows(&driver, "SELECT tag, count(*), min(value), max(value) FROM pi.recorded GROUP BY tag ORDER BY tag").await;
    assert_eq!(recorded[1], vec![json!("BA:TEMP.1"), json!("30"), json!("0.5"), json!("29.5")]);
    let digital = rows(&driver, "SELECT value_text, count(*) FROM pi.recorded WHERE tag = 'BA:PHASE.1' GROUP BY 1 ORDER BY 1").await;
    assert_eq!(digital, vec![vec![json!("Running"), json!("15")], vec![json!("Stopped"), json!("15")]]);

    // One value an hour over the last day, on the hour.
    let interpolated = rows(
        &driver,
        "SELECT count(*), bool_and(minute(timestamp) = 0 AND second(timestamp) = 0) FROM pi.interpolated WHERE tag = 'SINUSOID'",
    )
    .await;
    let n: i64 = interpolated[0][0].as_str().unwrap().parse().unwrap();
    assert!((24..=25).contains(&n), "{n}");
    assert_eq!(interpolated[0][1], json!(true));
}

#[tokio::test]
async fn pages_recorded_values_and_resumes_after_the_newest() {
    let fake = Fake::new(25);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server, &cache, &[("CUBEJS_DB_PI_TAGS", "SINUSOID")], 10);
    driver.refresh_now().await.unwrap();

    let recorded_calls = |server: &MockServer| -> Vec<String> {
        server.requests().iter().filter(|r| r.target.contains("/recorded")).map(|r| r.target.clone()).collect()
    };
    // 25 values, 10 a call: 3 calls, each from the last value of the one before.
    assert_eq!(recorded_calls(&server).len(), 3);
    let count = rows(&driver, "SELECT count(*), count(DISTINCT timestamp) FROM pi.recorded").await;
    assert_eq!(count, vec![vec![json!("25"), json!("25")]]);

    // The next refresh starts at the newest stored value and stores nothing twice.
    driver.refresh_now().await.unwrap();
    let calls = recorded_calls(&server);
    assert_eq!(calls.len(), 4);
    let start = url::Url::parse(&format!("http://pi{}", calls[3]))
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "startTime")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    assert_eq!(timestamp(&start).unwrap(), timestamp(&fake.at(24).to_rfc3339()).unwrap());
    let count = rows(&driver, "SELECT count(*) FROM pi.recorded").await;
    assert_eq!(count, vec![vec![json!("25")]]);
}

#[tokio::test]
async fn bearer_login_and_pi_errors() {
    let fake = Fake::new(3);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let url = format!("{}/piwebapi", server.endpoint);
    let source = PiSource::new(config(&env_with(&[("CUBEJS_DB_PI_URL", &url), ("CUBEJS_DB_PI_TOKEN", "tok-1")], &cache)).unwrap());
    source.probe().await.unwrap();
    assert_eq!(server.requests()[0].header("authorization"), Some("Bearer tok-1"));

    *fake.fail.lock().unwrap() = Some((401, json!({"Errors": ["Authorization has been denied for this request."]})));
    let error = source.probe().await.unwrap_err().to_string();
    assert!(error.contains("401") && error.contains("denied"), "{error}");
}

#[tokio::test]
async fn names_the_data_archives_when_the_configured_one_is_missing() {
    let fake = Fake::new(3);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server, &cache, &[("CUBEJS_DB_PI_DATA_SERVER", "OTHER")], 1000);
    let error = driver.source().probe().await.unwrap_err().to_string();
    assert!(error.contains("OTHER") && error.contains("PISRV"), "{error}");
}
