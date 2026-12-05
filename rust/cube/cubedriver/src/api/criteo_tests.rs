//! `criteo` against an in-process fake of Criteo's token endpoint and the
//! Marketing Solutions API. Nothing here calls Criteo.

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

const SECRET: &str = "criteo-client-secret-xyz";
const TOKEN: &str = "criteo-access-token-abc";

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 5).unwrap()
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-criteo-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &Path, extra: &[(&str, &str)]) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = [
        ("CUBEJS_DB_TYPE", "criteo"),
        ("CUBEJS_DB_CRITEO_CLIENT_ID", "app-1"),
        ("CUBEJS_DB_CRITEO_CLIENT_SECRET", SECRET),
        ("CUBEJS_DB_CRITEO_API_URL", endpoint),
        ("CUBEJS_DB_CRITEO_DAYS", "40"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    env.insert("CUBEJS_API_CACHE_DIR".into(), cache.display().to_string());
    for (k, v) in extra {
        env.insert(k.to_string(), v.to_string());
    }
    env
}

fn config(env: &HashMap<String, String>) -> Result<CriteoConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    CriteoConfig::from_env_source(driver, env)
}

fn driver_with(endpoint: &str, cache: &Path, extra: &[(&str, &str)]) -> ApiDriver<CriteoSource> {
    let source = CriteoSource::new(config(&env_for(endpoint, cache, extra)).unwrap());
    source.set_today(Some(today()));
    ApiDriver::idle(source).unwrap()
}

/// The fake: two advertisers (11 and 22) and a report per advertiser.
struct Fake {
    reports: Mutex<Vec<Value>>,
    tokens: AtomicUsize,
    refuse_token: bool,
}

impl Fake {
    fn answer(&self, request: &MockRequest) -> MockResponse {
        let json_ok = |v: Value| MockResponse::json(200, "application/json", v);
        let path = request.target.split('?').next().unwrap_or_default();
        if path == "/oauth2/token" {
            self.tokens.fetch_add(1, Ordering::SeqCst);
            let body = String::from_utf8_lossy(&request.body).to_string();
            if self.refuse_token || !body.contains("grant_type=client_credentials") {
                return MockResponse::json(401, "application/json", json!({"error": "invalid_client"}));
            }
            return json_ok(json!({"access_token": TOKEN, "token_type": "Bearer", "expires_in": 900}));
        }
        if request.header("authorization") != Some(&format!("Bearer {TOKEN}")) {
            return MockResponse::json(401, "application/json", json!({"errors": [{"title": "unauthorized"}]}));
        }
        match path {
            "/2026-01/advertisers/me" => json_ok(json!({"data": [
                {"type": "advertiser", "id": "11", "attributes": {"advertiserName": "Loja A"}},
                {"type": "advertiser", "id": "22", "attributes": {"advertiserName": "Loja B"}},
            ], "errors": [], "warnings": []})),
            "/2026-01/marketing-solutions/campaigns/search" => {
                let adv = request.json()["filters"]["advertiserIds"][0].as_str().unwrap_or_default().to_string();
                json_ok(json!({"data": [
                    {"id": format!("{adv}01"), "type": "Campaign", "attributes": {"advertiserId": adv, "name": format!("Campanha {adv}"), "goal": "Conversions"}},
                ]}))
            }
            "/2026-01/statistics/report" => {
                let body = request.json();
                self.reports.lock().unwrap().push(body.clone());
                let adv = body["advertiserIds"].as_str().unwrap_or_default();
                let start = &body["startDate"].as_str().unwrap_or_default()[..10];
                // A semicolon-separated report with quoted names and a BOM.
                let csv = format!(
                    "\u{feff}AdvertiserId;Advertiser;CampaignId;Campaign;AdsetId;Adset;Day;Displays;Clicks;AdvertiserCost;Visits;SalesClientAttribution;RevenueGeneratedClientAttribution\r\n\
                     {adv};Loja;{adv}01;\"Campanha; \"\"Natal\"\"\";9{adv};Retargeting;{start};1000;25;12.5;20;2;199.9\r\n"
                );
                MockResponse { status: 200, headers: vec![("Content-Type".into(), "text/csv".into())], body: csv.into_bytes() }
            }
            _ => MockResponse::json(404, "application/json", json!({"errors": [{"title": "not found"}]})),
        }
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

fn fake(refuse_token: bool) -> Arc<Fake> {
    Arc::new(Fake { reports: Mutex::new(Vec::new()), tokens: AtomicUsize::new(0), refuse_token })
}

async fn rows(driver: &ApiDriver<CriteoSource>, sql: &str) -> Vec<Vec<Value>> {
    driver.query(sql, &[], &QueryOptions::default()).await.unwrap().rows
}

fn text(v: &Value) -> String {
    v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())
}

#[test]
fn reads_its_settings() {
    let cache = scratch_dir();
    let c = config(&env_for("http://x", &cache, &[("CUBEJS_DB_CRITEO_ADVERTISER_IDS", " 11, 22 "), ("CUBEJS_DB_CRITEO_CURRENCY", "brl")])).unwrap();
    assert_eq!(c.advertiser_ids, ["11", "22"]);
    assert_eq!(c.currency, "BRL");
    assert_eq!(c.api_version, "2026-01");
    assert!(!format!("{c:?}").contains(SECRET));
    for (var, value) in [
        ("CUBEJS_DB_CRITEO_ADVERTISER_IDS", "abc"),
        ("CUBEJS_DB_CRITEO_CURRENCY", "REAIS"),
        ("CUBEJS_DB_CRITEO_DAYS", "900"),
    ] {
        assert!(config(&env_for("http://x", &cache, &[(var, value)])).is_err(), "{var}={value}");
    }
    let mut env = env_for("http://x", &cache, &[]);
    env.remove("CUBEJS_DB_CRITEO_CLIENT_SECRET");
    let err = config(&env).unwrap_err().to_string();
    assert!(err.contains("CUBEJS_DB_CRITEO_CLIENT_SECRET"), "{err}");
}

#[test]
fn reads_a_report_by_its_header() {
    let csv = "Day,AdsetId,Clicks,AdvertiserCost,Campaign\n2026-12-01,7,\"1,234\",3.5,\"A, B\"\n\n";
    let rows = report_rows(csv, "11").unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row[0], json!("2026-12-01"));
    assert_eq!(row[1], json!("11"), "the advertiser of the call when the report has none");
    assert_eq!(row[3], json!("A, B"));
    assert_eq!(row[4], json!("7"));
    assert_eq!(row[7], json!(1234));
    assert_eq!(row[8], json!(3.5));
    assert_eq!(row[6], Value::Null, "a metric the report lacks");
    assert!(report_rows("Clicks\n3\n", "11").is_err(), "no Day column");
    assert!(report_rows("", "11").unwrap().is_empty());
}

#[tokio::test]
async fn reads_every_advertiser_of_the_app() {
    let fake = fake(false);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, &[]);
    driver.refresh_now().await.unwrap();

    let tables: Vec<String> = driver.tables_schema().await.unwrap()["criteo"].keys().cloned().collect();
    assert_eq!(tables, ["ad_set_daily", "advertisers", "campaigns"]);

    let advertisers = rows(&driver, "SELECT advertiser_id, name FROM criteo.advertisers ORDER BY 1").await;
    assert_eq!(advertisers.iter().map(|r| (text(&r[0]), text(&r[1]))).collect::<Vec<_>>(), [("11".into(), "Loja A".into()), ("22".into(), "Loja B".into())]);
    let campaigns = rows(&driver, "SELECT campaign_id, name FROM criteo.campaigns ORDER BY 1").await;
    assert_eq!(campaigns.len(), 2);
    assert_eq!(text(&campaigns[0][1]), "Campanha 11");

    let daily = rows(&driver, "SELECT advertiser_id, campaign, ad_set_id, clicks, cost, revenue FROM criteo.ad_set_daily WHERE advertiser_id = '11' ORDER BY date LIMIT 1").await;
    assert_eq!(text(&daily[0][1]), "Campanha; \"Natal\"");
    assert_eq!(text(&daily[0][2]), "911");
    assert_eq!(daily[0][3].as_i64().or_else(|| text(&daily[0][3]).parse().ok()), Some(25));

    // 40 days in chunks of 30: two calls per advertiser, oldest first, in USD, as CSV.
    let reports = fake.reports.lock().unwrap().clone();
    let of_11: Vec<&Value> = reports.iter().filter(|r| r["advertiserIds"] == "11").collect();
    assert_eq!(of_11.len(), 2);
    assert_eq!(&of_11[0]["startDate"].as_str().unwrap()[..10], "2026-10-26");
    assert_eq!(&of_11[1]["endDate"].as_str().unwrap()[..10], "2026-12-05");
    assert_eq!(of_11[0]["currency"], "USD");
    assert_eq!(of_11[0]["format"], "csv");
    assert_eq!(of_11[0]["dimensions"], json!(["AdvertiserId", "CampaignId", "AdsetId", "Day"]));

    // The token is asked for once and kept; the secret is only in its body.
    let tokens = fake.tokens.load(Ordering::SeqCst);
    assert!(tokens <= 2, "tokens asked for: {tokens}");
    for r in server.requests() {
        assert!(!r.target.contains(SECRET));
    }
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn an_advertiser_the_app_may_not_read_is_said() {
    let fake = fake(false);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, &[("CUBEJS_DB_CRITEO_ADVERTISER_IDS", "11,99")]);
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("may not read advertiser 99"), "{err}");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn refused_credentials_are_said_without_the_secret() {
    let fake = fake(true);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&server.endpoint, &cache, &[]);
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("Criteo refused the client credentials (401)"), "{err}");
    assert!(err.contains("invalid_client"), "{err}");
    assert!(!err.contains(SECRET));
    let _ = std::fs::remove_dir_all(&cache);
}
