//! `googleads` against an in-process fake of Google's token endpoint and
//! the Google Ads API's `googleAds:searchStream`. Nothing here calls
//! Google.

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

const DEVELOPER_TOKEN: &str = "dev-TOKEN-secret-123";
const CLIENT_ID: &str = "123-abc.apps.googleusercontent.com";
const CLIENT_SECRET: &str = "GOCSPX-client-secret";
const REFRESH_TOKEN: &str = "1//refresh-secret-token";
const ACCESS_TOKEN: &str = "ya29.fake-ads-token";
/// Customer A and B, as configured (with dashes) and as sent.
const A: &str = "1112223333";
const B: &str = "4445556666";
const LOGIN: &str = "9998887777";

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
        "cube-googleads-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "googleads".to_string()),
        (
            "CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN",
            DEVELOPER_TOKEN.to_string(),
        ),
        ("CUBEJS_DB_GOOGLEADS_CLIENT_ID", CLIENT_ID.to_string()),
        (
            "CUBEJS_DB_GOOGLEADS_CLIENT_SECRET",
            CLIENT_SECRET.to_string(),
        ),
        (
            "CUBEJS_DB_GOOGLEADS_REFRESH_TOKEN",
            REFRESH_TOKEN.to_string(),
        ),
        (
            "CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS",
            "111-222-3333, 444-555-6666".to_string(),
        ),
        (
            "CUBEJS_DB_GOOGLEADS_LOGIN_CUSTOMER_ID",
            "999-888-7777".to_string(),
        ),
        ("CUBEJS_DB_GOOGLEADS_API_URL", endpoint.to_string()),
        ("CUBEJS_DB_GOOGLE_TOKEN_URL", format!("{endpoint}/token")),
        ("CUBEJS_API_CACHE_DIR", cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn config(env: &HashMap<String, String>) -> Result<GoogleAdsConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    GoogleAdsConfig::from_env_source(driver, env)
}

fn driver_for(endpoint: &str, cache: &Path) -> ApiDriver<GoogleAdsSource> {
    let source = GoogleAdsSource::new(config(&env_for(endpoint, cache)).unwrap());
    source.set_today(Some(today()));
    ApiDriver::idle(source).unwrap()
}

/// Rows the fake leaves out: (entity, one id or all, first day, last day).
type Hidden = (String, Option<String>, NaiveDate, NaiveDate);

/// One searchStream call the fake received.
#[derive(Debug, Clone)]
struct Call {
    customer: String,
    from: String,
    query: String,
    window: Option<(NaiveDate, NaiveDate)>,
}

/// The fake Google Ads API. Each customer has campaigns `<cid>01..`, ad
/// groups `<cid>11`, `<cid>12` and keywords 701, 702 in each ad group;
/// delivery on every day from `day(200)` to today.
struct Fake {
    /// 0: the first values; 1, 2…: changed ones.
    phase: AtomicUsize,
    /// Customer → the status and body every call of it gets.
    fail: Mutex<HashMap<String, (u16, Value)>>,
    /// Answer this many calls 429 RESOURCE_EXHAUSTED first.
    limited: AtomicUsize,
    /// Campaigns of customer A.
    campaigns: AtomicUsize,
    /// Results per batch of the streamed answer.
    batch: usize,
    calls: Mutex<Vec<Call>>,
    /// Rows left out of dated answers: (customer, campaign or ad group id
    /// or every entity, first day, last day).
    hidden: Mutex<Vec<Hidden>>,
}

fn between(query: &str) -> Option<(NaiveDate, NaiveDate)> {
    let at = query.find("segments.date BETWEEN '")? + "segments.date BETWEEN '".len();
    let start = NaiveDate::parse_from_str(&query[at..at + 10], "%Y-%m-%d").ok()?;
    let rest = &query[at + 10..];
    let and = rest.find("' AND '")? + "' AND '".len();
    let end = NaiveDate::parse_from_str(&rest[and..and + 10], "%Y-%m-%d").ok()?;
    assert_eq!(&rest[and + 10..and + 11], "'", "{query}");
    Some((start, end))
}

fn from_of(query: &str) -> String {
    let at = query.find(" FROM ").expect("a FROM") + " FROM ".len();
    query[at..].split_whitespace().next().unwrap().to_string()
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: AtomicUsize::new(0),
            fail: Mutex::new(HashMap::new()),
            limited: AtomicUsize::new(0),
            campaigns: AtomicUsize::new(3),
            batch: 7,
            calls: Mutex::new(Vec::new()),
            hidden: Mutex::new(Vec::new()),
        })
    }

    fn fail(&self, customer: &str, status: u16, body: Value) {
        self.fail
            .lock()
            .unwrap()
            .insert(customer.to_string(), (status, body));
    }

    fn heal(&self, customer: &str) {
        self.fail.lock().unwrap().remove(customer);
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn hide(&self, customer: &str, entity: Option<&str>, from: NaiveDate, to: NaiveDate) {
        self.hidden.lock().unwrap().push((
            customer.to_string(),
            entity.map(str::to_string),
            from,
            to,
        ));
    }

    fn is_hidden(&self, customer: &str, result: &Value) -> bool {
        let Some(date) = result["segments"]["date"].as_str() else {
            return false;
        };
        let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap();
        self.hidden
            .lock()
            .unwrap()
            .iter()
            .any(|(c, entity, from, to)| {
                c == customer
                    && date >= *from
                    && date <= *to
                    && entity.as_deref().is_none_or(|e| {
                        result["campaign"]["id"].as_str() == Some(e)
                            || result["adGroup"]["id"].as_str() == Some(e)
                    })
            })
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }

    fn metrics(&self, d: NaiveDate, n: i64) -> Value {
        let phase = self.phase.load(Ordering::SeqCst) as i64;
        let mut m = json!({
            "impressions": format!("{}", 1000 + n),
            "clicks": "50",
            // 1.23 (+ 1 per phase) in the account's currency.
            "costMicros": format!("{}", 1_230_000 + 1_000_000 * phase),
            "conversions": 2.5,
            "conversionsValue": 150.25,
        });
        // proto3 JSON leaves zero values out: a day with no conversions.
        if d == day(5) {
            m.as_object_mut().unwrap().remove("conversions");
            m.as_object_mut().unwrap().remove("conversionsValue");
        }
        m
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        if request.target == "/token" {
            let form: HashMap<String, String> = url::form_urlencoded::parse(&request.body)
                .into_owned()
                .collect();
            assert_eq!(form["grant_type"], "refresh_token");
            assert_eq!(form["refresh_token"], REFRESH_TOKEN);
            assert_eq!(form["client_id"], CLIENT_ID);
            assert_eq!(form["client_secret"], CLIENT_SECRET);
            return MockResponse::json(
                200,
                "application/json",
                json!({"access_token": ACCESS_TOKEN, "expires_in": 3600, "token_type": "Bearer"}),
            );
        }
        assert_eq!(request.method, "POST");
        let path = request.target.clone();
        if !path.starts_with("/v26/") {
            return MockResponse::json(
                404,
                "application/json",
                json!({"error": {"code": 404, "status": "NOT_FOUND",
                    "message": "The requested URL was not found on this server."}}),
            );
        }
        let customer = path
            .strip_prefix("/v26/customers/")
            .and_then(|p| p.strip_suffix("/googleAds:searchStream"))
            .unwrap_or_else(|| panic!("unexpected call {path}"))
            .to_string();
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {ACCESS_TOKEN}").as_str())
        );
        assert_eq!(request.header("developer-token"), Some(DEVELOPER_TOKEN));
        assert_eq!(request.header("login-customer-id"), Some(LOGIN));
        let body = request.json();
        let query = body["query"].as_str().expect("a query").to_string();
        let from = from_of(&query);
        let window = between(&query);
        self.calls.lock().unwrap().push(Call {
            customer: customer.clone(),
            from: from.clone(),
            query: query.clone(),
            window,
        });
        if self
            .limited
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return MockResponse::json(
                429,
                "application/json",
                json!([{"error": {"code": 429, "status": "RESOURCE_EXHAUSTED",
                    "message": "Resource has been exhausted (e.g. check quota).",
                    "details": [{"@type": "type.googleapis.com/google.ads.googleads.v26.errors.GoogleAdsFailure",
                        "errors": [{"errorCode": {"quotaError": "RESOURCE_EXHAUSTED"},
                            "message": "Too many requests. Retry in 1 seconds."}]}]}}]),
            );
        }
        if let Some((status, body)) = self.fail.lock().unwrap().get(&customer) {
            return MockResponse::json(*status, "application/json", body.clone());
        }
        let currency = if customer == A { "BRL" } else { "USD" };
        let days: Vec<NaiveDate> = match window {
            Some((start, end)) => {
                assert!(start <= end, "{query}");
                assert!(end - start < chrono::Duration::days(30), "{query}");
                (0..=200)
                    .rev()
                    .map(day)
                    .filter(|d| *d >= start && *d <= end)
                    .collect()
            }
            None => Vec::new(),
        };
        let mut results = Vec::new();
        match from.as_str() {
            "customer" => results.push(json!({"customer": {"id": customer}})),
            "campaign" if window.is_none() => {
                let n = if customer == A {
                    self.campaigns.load(Ordering::SeqCst)
                } else {
                    1
                };
                for i in 1..=n {
                    results.push(json!({
                        "customer": {"currencyCode": currency},
                        "campaign": {"id": format!("{customer}0{i}"), "name": format!("Campaign {i}"),
                            "status": "ENABLED", "servingStatus": "SERVING",
                            "advertisingChannelType": "SEARCH", "biddingStrategyType": "MAXIMIZE_CONVERSIONS"},
                        "campaignBudget": {"amountMicros": "50000000"},
                    }));
                }
            }
            "campaign" => {
                for d in &days {
                    for i in 1..=2 {
                        results.push(json!({
                            "segments": {"date": ymd(*d)},
                            "customer": {"currencyCode": currency},
                            "campaign": {"id": format!("{customer}0{i}"), "name": format!("Campaign {i}")},
                            "metrics": self.metrics(*d, i),
                        }));
                    }
                }
            }
            "ad_group" => {
                for d in &days {
                    for g in 1..=2 {
                        results.push(json!({
                            "segments": {"date": ymd(*d)},
                            "customer": {"currencyCode": currency},
                            "campaign": {"id": format!("{customer}01")},
                            "adGroup": {"id": format!("{customer}1{g}"), "name": format!("Group {g}")},
                            "metrics": self.metrics(*d, g),
                        }));
                    }
                }
            }
            "keyword_view" => {
                for d in &days {
                    for g in 1..=2 {
                        for k in 1..=2 {
                            results.push(json!({
                                "segments": {"date": ymd(*d)},
                                "customer": {"currencyCode": currency},
                                "campaign": {"id": format!("{customer}01")},
                                "adGroup": {"id": format!("{customer}1{g}")},
                                "adGroupCriterion": {"criterionId": format!("70{k}"),
                                    "keyword": {"text": format!("shoes {k}"), "matchType": "PHRASE"}},
                                "metrics": self.metrics(*d, k),
                            }));
                        }
                    }
                }
            }
            other => panic!("unexpected FROM {other}"),
        }
        results.retain(|r| !self.is_hidden(&customer, r));
        // searchStream answers a JSON array of batches.
        let mut batches: Vec<Value> = results
            .chunks(self.batch)
            .map(|c| json!({"results": c, "fieldMask": "x", "requestId": "r"}))
            .collect();
        if batches.is_empty() {
            batches.push(json!({"fieldMask": "x", "requestId": "r"}));
        }
        MockResponse::json(200, "application/json", Value::Array(batches))
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

async fn rows(driver: &ApiDriver<GoogleAdsSource>, sql: &str) -> Vec<Vec<Value>> {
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

fn as_f64(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or_else(|| panic!("not a number: {v}"))
}

async fn count(driver: &ApiDriver<GoogleAdsSource>, sql: &str) -> i64 {
    as_i64(&rows(driver, sql).await[0][0])
}

fn assert_no_secret(text: &str) {
    for secret in [DEVELOPER_TOKEN, CLIENT_SECRET, REFRESH_TOKEN, ACCESS_TOKEN] {
        assert!(!text.contains(secret), "{text}");
    }
}

/// The windows asked for `from` of `customer`, in order.
fn windows(fake: &Fake, customer: &str, from: &str) -> Vec<(NaiveDate, NaiveDate)> {
    fake.calls()
        .iter()
        .filter(|c| c.customer == customer && c.from == from)
        .filter_map(|c| c.window)
        .collect()
}

#[tokio::test]
async fn googleads_fetches_four_tables_with_gaql() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    // The GAQL of each table.
    let calls = fake.calls();
    let query_of = |from: &str, dated: bool| {
        calls
            .iter()
            .find(|c| c.from == from && c.window.is_some() == dated)
            .unwrap_or_else(|| panic!("no {from} query"))
            .query
            .clone()
    };
    let snapshot = query_of("campaign", false);
    for field in [
        "campaign.id",
        "campaign.name",
        "campaign.status",
        "campaign.advertising_channel_type",
        "campaign_budget.amount_micros",
        "customer.currency_code",
    ] {
        assert!(snapshot.contains(field), "{snapshot}");
    }
    assert!(!snapshot.contains("segments.date"), "{snapshot}");
    for (from, fields) in [
        ("campaign", &["campaign.id", "campaign.name"][..]),
        (
            "ad_group",
            &["campaign.id", "ad_group.id", "ad_group.name"][..],
        ),
        (
            "keyword_view",
            &[
                "ad_group.id",
                "ad_group_criterion.criterion_id",
                "ad_group_criterion.keyword.text",
                "ad_group_criterion.keyword.match_type",
            ][..],
        ),
    ] {
        let query = query_of(from, true);
        assert!(query.starts_with("SELECT segments.date, "), "{query}");
        for field in fields.iter().chain(&[
            "metrics.impressions",
            "metrics.clicks",
            "metrics.cost_micros",
            "metrics.conversions",
            "metrics.conversions_value",
            "customer.currency_code",
        ]) {
            assert!(query.contains(field), "{from}: {query}");
        }
        assert!(
            query.contains(&format!(
                "WHERE segments.date BETWEEN '{}' AND '{}'",
                ymd(day(90)),
                ymd(day(61))
            )),
            "{query}"
        );
    }

    // 90 days back to today, 30 days a call, oldest first, per customer.
    for customer in [A, B] {
        for from in ["campaign", "ad_group", "keyword_view"] {
            assert_eq!(
                windows(&fake, customer, from),
                vec![
                    (day(90), day(61)),
                    (day(60), day(31)),
                    (day(30), day(1)),
                    (day(0), day(0)),
                ],
                "{customer} {from}"
            );
        }
    }

    // Every batch of the stream was read: 91 days × 2 × 2 customers.
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.campaign_daily").await,
        364
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.ad_group_daily").await,
        364
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.keyword_daily").await,
        728
    );
    assert_eq!(
        count(
            &driver,
            "SELECT count(*) FROM (SELECT DISTINCT customer_id, campaign_id, date FROM googleads.campaign_daily)"
        )
        .await,
        364
    );

    // Values and types: cost is cost_micros / 1e6, as a DOUBLE.
    let r = rows(
        &driver,
        &format!(
            "SELECT customer_id, campaign_id, campaign_name, impressions, clicks, cost, conversions, \
             conversions_value, currency, typeof(cost), typeof(impressions), typeof(date) \
             FROM googleads.campaign_daily WHERE date = DATE '{}' AND campaign_id = '{A}01'",
            ymd(day(3))
        ),
    )
    .await;
    assert_eq!(r.len(), 1);
    let r = &r[0];
    assert_eq!(r[0], json!(A));
    assert_eq!(r[1], json!(format!("{A}01")));
    assert_eq!(r[2], json!("Campaign 1"));
    assert_eq!(as_i64(&r[3]), 1001);
    assert_eq!(as_i64(&r[4]), 50);
    assert!((as_f64(&r[5]) - 1.23).abs() < 1e-9, "{:?}", r[5]);
    assert!((as_f64(&r[6]) - 2.5).abs() < 1e-9);
    assert!((as_f64(&r[7]) - 150.25).abs() < 1e-9);
    assert_eq!(r[8], json!("BRL"));
    assert_eq!(r[9], json!("DOUBLE"));
    assert_eq!(r[10], json!("BIGINT"));
    assert_eq!(r[11], json!("DATE"));

    // A metric left out of the answer (zero in proto3 JSON) is 0.
    let r = rows(
        &driver,
        &format!(
            "SELECT conversions, conversions_value FROM googleads.ad_group_daily \
             WHERE date = DATE '{}' AND ad_group_id = '{B}11'",
            ymd(day(5))
        ),
    )
    .await;
    assert_eq!(as_f64(&r[0][0]), 0.0);
    assert_eq!(as_f64(&r[0][1]), 0.0);

    let r = rows(
        &driver,
        &format!(
            "SELECT customer_id, campaign_id, ad_group_id, criterion_id, keyword_text, match_type, cost, currency \
             FROM googleads.keyword_daily WHERE date = DATE '{}' AND ad_group_id = '{B}12' AND criterion_id = '702'",
            ymd(day(10))
        ),
    )
    .await;
    assert_eq!(r.len(), 1);
    assert_eq!(r[0][0], json!(B));
    assert_eq!(r[0][1], json!(format!("{B}01")));
    assert_eq!(r[0][4], json!("shoes 2"));
    assert_eq!(r[0][5], json!("PHRASE"));
    assert!((as_f64(&r[0][6]) - 1.23).abs() < 1e-9);
    assert_eq!(r[0][7], json!("USD"));

    let r = rows(
        &driver,
        "SELECT customer_id, id, name, status, serving_status, advertising_channel_type, \
         bidding_strategy_type, budget_amount, currency FROM googleads.campaigns ORDER BY id",
    )
    .await;
    assert_eq!(r.len(), 4);
    assert_eq!(r[0][0], json!(A));
    assert_eq!(r[0][1], json!(format!("{A}01")));
    assert_eq!(r[0][3], json!("ENABLED"));
    assert_eq!(r[0][5], json!("SEARCH"));
    assert_eq!(r[0][6], json!("MAXIMIZE_CONVERSIONS"));
    assert!((as_f64(&r[0][7]) - 50.0).abs() < 1e-9);
    assert_eq!(r[0][8], json!("BRL"));
    assert_eq!(r[3][0], json!(B));
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn search_stream_batches_are_all_read() {
    let answer = json!([
        {"results": [{"campaign": {"id": "1"}}, {"campaign": {"id": "2"}}], "fieldMask": "campaign.id"},
        {"results": [{"campaign": {"id": "3"}}], "fieldMask": "campaign.id"},
        {"fieldMask": "campaign.id", "requestId": "x"},
    ]);
    let results = stream_results(&answer).unwrap();
    let ids: Vec<&str> = results
        .iter()
        .map(|r| r["campaign"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["1", "2", "3"]);
    // An answer that is one object (not streamed) too.
    let one = json!({"results": [{"campaign": {"id": "9"}}]});
    assert_eq!(stream_results(&one).unwrap().len(), 1);
    // An error after some batches fails the whole answer.
    let broken = json!([
        {"results": [{"campaign": {"id": "1"}}]},
        {"error": {"code": 500, "status": "INTERNAL", "message": "Internal error encountered."}},
    ]);
    let err = stream_results(&broken).unwrap_err();
    assert!(err.contains("Internal error"), "{err}");
}

#[test]
fn cost_micros_and_fields_are_read() {
    let result = json!({
        "segments": {"date": "2026-06-01"},
        "campaign": {"id": "42", "name": "C"},
        "adGroupCriterion": {"keyword": {"matchType": "EXACT"}},
        "metrics": {"costMicros": "12345678", "impressions": "7"},
    });
    assert_eq!(field(&result, "segments.date"), &json!("2026-06-01"));
    assert_eq!(
        field(&result, "ad_group_criterion.keyword.match_type"),
        &json!("EXACT")
    );
    assert_eq!(
        micros(field(&result, "metrics.cost_micros")),
        json!(12.345678)
    );
    assert_eq!(micros(&Value::Null), json!(0.0));
    assert_eq!(micros(&json!(2_500_000)), json!(2.5));
    assert_eq!(camel("ad_group_criterion"), "adGroupCriterion");
    assert_eq!(camel("cost_micros"), "costMicros");
}

#[test]
fn google_ads_errors_and_rate_limits() {
    let exhausted = json!([{"error": {"code": 429, "status": "RESOURCE_EXHAUSTED",
        "message": "Resource has been exhausted"}}])
    .to_string();
    assert!(googleads_rate_limited(429, &exhausted));
    assert!(googleads_rate_limited(400, &exhausted));
    let quota = json!({"error": {"code": 400, "status": "INVALID_ARGUMENT", "message": "x",
        "details": [{"errors": [{"errorCode": {"quotaError": "RESOURCE_TEMPORARILY_EXHAUSTED"},
            "message": "Too many requests"}]}]}})
    .to_string();
    assert!(googleads_rate_limited(400, &quota));
    let denied = json!([{"error": {"code": 403, "status": "PERMISSION_DENIED",
        "message": "The caller does not have permission",
        "details": [{"@type": "type.googleapis.com/google.ads.googleads.v26.errors.GoogleAdsFailure",
            "errors": [{"errorCode": {"authorizationError": "USER_PERMISSION_DENIED"},
                "message": "User doesn't have permission to access customer."}]}]}}])
    .to_string();
    assert!(!googleads_rate_limited(403, &denied));
    assert!(!googleads_rate_limited(200, "[]"));
    let message = googleads_message(&denied);
    assert!(message.contains("PERMISSION_DENIED"), "{message}");
    assert!(message.contains("USER_PERMISSION_DENIED"), "{message}");
    assert!(
        message.contains("User doesn't have permission to access customer."),
        "{message}"
    );
    assert_eq!(googleads_message("not json"), "not json");
}

#[tokio::test]
async fn googleads_one_failing_customer_keeps_the_others() {
    let fake = Fake::new();
    fake.fail(
        B,
        500,
        json!([{"error": {"code": 500, "status": "INTERNAL", "message": "Internal error encountered."}}]),
    );
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);

    // B fails on a new cache: A's rows are stored all the same.
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains(B), "{err}");
    assert!(err.contains("Internal error"), "{err}");
    assert_no_secret(&err);
    let by_customer = |table: &'static str| {
        let driver = &driver;
        async move {
            rows(
                driver,
                &format!(
                    "SELECT customer_id, count(*) FROM googleads.{table} GROUP BY 1 ORDER BY 1"
                ),
            )
            .await
            .iter()
            .map(|r| (r[0].as_str().unwrap().to_string(), as_i64(&r[1])))
            .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        by_customer("campaign_daily").await,
        vec![(A.to_string(), 182)]
    );
    assert_eq!(
        by_customer("keyword_daily").await,
        vec![(A.to_string(), 364)]
    );
    assert_eq!(by_customer("campaigns").await, vec![(A.to_string(), 3)]);

    // B recovers: its full window is read, A's from its newest − 14.
    fake.heal(B);
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(
        windows(&fake, A, "campaign"),
        vec![(day(14), day(0))],
        "A re-reads 14 days"
    );
    assert_eq!(
        windows(&fake, B, "campaign").first(),
        Some(&(day(90), day(61)))
    );
    assert_eq!(
        by_customer("campaign_daily").await,
        vec![(A.to_string(), 182), (B.to_string(), 182)]
    );
    assert_eq!(
        by_customer("campaigns").await,
        vec![(A.to_string(), 3), (B.to_string(), 1)]
    );

    // A fails now (Google cannot answer; a refusal, 401/403, would hide
    // A's rows from this credential, see `gate_tests`): its rows (daily
    // and snapshot) stay, B's are updated.
    fake.phase.store(1, Ordering::SeqCst);
    fake.fail(
        A,
        500,
        json!([{"error": {"code": 500, "status": "INTERNAL", "message": "Internal error encountered."}}]),
    );
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains(A), "{err}");
    assert_eq!(
        by_customer("campaign_daily").await,
        vec![(A.to_string(), 182), (B.to_string(), 182)]
    );
    assert_eq!(
        by_customer("campaigns").await,
        vec![(A.to_string(), 3), (B.to_string(), 1)]
    );
    let costs = rows(
        &driver,
        &format!(
            "SELECT customer_id, max(cost) FROM googleads.campaign_daily WHERE date = DATE '{}' \
             GROUP BY 1 ORDER BY 1",
            ymd(day(2))
        ),
    )
    .await;
    assert!(
        (as_f64(&costs[0][1]) - 1.23).abs() < 1e-9,
        "A kept its old cost"
    );
    assert!((as_f64(&costs[1][1]) - 2.23).abs() < 1e-9, "B was updated");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn googleads_refetches_14_days_per_customer_and_merges() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    // New values: only the last 14 days (and today) are read again.
    fake.phase.store(1, Ordering::SeqCst);
    fake.clear();
    driver.refresh_now().await.unwrap();
    for customer in [A, B] {
        for from in ["campaign", "ad_group", "keyword_view"] {
            assert_eq!(windows(&fake, customer, from), vec![(day(14), day(0))]);
        }
    }
    let r = rows(
        &driver,
        &format!(
            "SELECT date, max(cost) FROM googleads.campaign_daily WHERE date IN (DATE '{}', DATE '{}') \
             GROUP BY 1 ORDER BY 1",
            ymd(day(15)),
            ymd(day(14))
        ),
    )
    .await;
    assert!(
        (as_f64(&r[0][1]) - 1.23).abs() < 1e-9,
        "day 15 keeps its value"
    );
    assert!((as_f64(&r[1][1]) - 2.23).abs() < 1e-9, "day 14 is replaced");
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.campaign_daily").await,
        364
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.keyword_daily").await,
        728
    );

    // Idle 20 days: the window still starts 14 days before the newest
    // date stored, so there is no gap.
    let later = today() + chrono::Duration::days(20);
    driver.source().set_today(Some(later));
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(
        windows(&fake, A, "ad_group"),
        vec![
            (day(14), day(0) + chrono::Duration::days(15)),
            (day(0) + chrono::Duration::days(16), later)
        ]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn googleads_campaigns_are_replaced_whole() {
    let fake = Fake::new();
    fake.campaigns.store(5, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.campaigns").await,
        6
    );
    fake.campaigns.store(2, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.campaigns").await,
        3
    );
    assert_eq!(
        count(
            &driver,
            &format!("SELECT count(*) FROM googleads.campaigns WHERE id = '{A}05'")
        )
        .await,
        0
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn googleads_resource_exhausted_is_retried() {
    let fake = Fake::new();
    fake.limited.store(2, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    // 2 customers × (the engine's check + 1 snapshot + 3 tables × 4
    // chunks), and the 2 refused.
    assert_eq!(fake.calls().len(), 2 * (1 + 1 + 3 * 4) + 2);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.campaign_daily").await,
        364
    );

    // Exhausted past every retry: that call fails, the data stays.
    fake.limited.store(1000, Ordering::SeqCst);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("Google Ads (429)"), "{err}");
    assert!(err.contains("RESOURCE_EXHAUSTED"), "{err}");
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.campaign_daily").await,
        364
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn googleads_permission_denied_reaches_test_connection() {
    let fake = Fake::new();
    let denied = json!([{"error": {"code": 403, "status": "PERMISSION_DENIED",
        "message": "The caller does not have permission",
        "details": [{"@type": "type.googleapis.com/google.ads.googleads.v26.errors.GoogleAdsFailure",
            "errors": [{"errorCode": {"authorizationError": "USER_PERMISSION_DENIED"},
                "message": "User doesn't have permission to access customer. Note: If you're accessing a client customer, the manager's customer id must be set in the 'login-customer-id' header."}]}],
        "requestId": "abc"}}]);
    fake.fail(A, 403, denied.clone());
    fake.fail(B, 403, denied);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);

    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("Google Ads (403)"), "{err}");
    assert!(err.contains("PERMISSION_DENIED"), "{err}");
    assert!(err.contains("login-customer-id"), "{err}");
    assert!(err.contains(A), "{err}");
    assert_no_secret(&err);
    // The probe is one small query, not retried.
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].from, "customer");

    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("PERMISSION_DENIED"), "{err}");
    assert_no_secret(&err);
    assert_no_secret(&driver.last_refresh_error().unwrap_or_default());
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.campaign_daily").await,
        0
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM googleads.campaigns").await,
        0
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn googleads_test_connection_succeeds() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.test_connection().await.unwrap();
    let calls = fake.calls();
    assert_eq!(calls.len(), 2, "each customer is checked");
    assert!(calls.iter().all(|c| c.from == "customer"));
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn googleads_config_checks_its_settings() {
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
    assert_eq!(ok.customer_ids, vec![A.to_string(), B.to_string()]);
    assert_eq!(ok.login_customer_id.as_deref(), Some(LOGIN));
    assert_eq!(ok.days, 90);
    assert_eq!(ok.api_version, "v26");
    assert!(ok.cache_dir.starts_with(&cache));

    for var in [
        "CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN",
        "CUBEJS_DB_GOOGLEADS_CLIENT_ID",
        "CUBEJS_DB_GOOGLEADS_CLIENT_SECRET",
        "CUBEJS_DB_GOOGLEADS_REFRESH_TOKEN",
        "CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS",
    ] {
        let err = with(&[(var, None)]).unwrap_err().to_string();
        assert!(err.contains(var), "{var}: {err}");
    }
    let none = with(&[("CUBEJS_DB_GOOGLEADS_LOGIN_CUSTOMER_ID", None)]).unwrap();
    assert_eq!(none.login_customer_id, None);
    let err = with(&[("CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS", Some("123-abc"))])
        .unwrap_err()
        .to_string();
    assert!(err.contains("123-abc"), "{err}");
    let err = with(&[("CUBEJS_DB_GOOGLEADS_LOGIN_CUSTOMER_ID", Some("x"))])
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("CUBEJS_DB_GOOGLEADS_LOGIN_CUSTOMER_ID"),
        "{err}"
    );
    let dup = with(&[(
        "CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS",
        Some("111-222-3333,1112223333"),
    )])
    .unwrap();
    assert_eq!(dup.customer_ids, vec![A.to_string()]);
    assert_eq!(
        with(&[("CUBEJS_DB_GOOGLEADS_DAYS", Some("1095"))])
            .unwrap()
            .days,
        1095
    );
    for bad in ["0", "1096", "x"] {
        let err = with(&[("CUBEJS_DB_GOOGLEADS_DAYS", Some(bad))])
            .unwrap_err()
            .to_string();
        assert!(err.contains("CUBEJS_DB_GOOGLEADS_DAYS"), "{err}");
    }
    assert_eq!(
        with(&[("CUBEJS_DB_GOOGLEADS_API_VERSION", Some("v21"))])
            .unwrap()
            .api_version,
        "v21"
    );
    let err = with(&[("CUBEJS_DB_GOOGLEADS_API_VERSION", Some("21"))])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_GOOGLEADS_API_VERSION"), "{err}");

    // The cache belongs to the credentials: another developer token,
    // refresh token or client starts another one; the same settings share it.
    assert_eq!(with(&[]).unwrap().cache_dir, ok.cache_dir);
    for (var, value) in [
        ("CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN", "other-dev"),
        ("CUBEJS_DB_GOOGLEADS_REFRESH_TOKEN", "1//other"),
        (
            "CUBEJS_DB_GOOGLEADS_CLIENT_ID",
            "other.apps.googleusercontent.com",
        ),
        ("CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS", "1112223333"),
    ] {
        assert_ne!(
            with(&[(var, Some(value))]).unwrap().cache_dir,
            ok.cache_dir,
            "{var}"
        );
    }

    // A named data source reads its own variables.
    let mut named = base.clone();
    named.insert("CUBEJS_DATASOURCES".into(), "default,ads".into());
    for (k, v) in [
        ("DEVELOPER_TOKEN", DEVELOPER_TOKEN),
        ("CLIENT_ID", CLIENT_ID),
        ("CLIENT_SECRET", CLIENT_SECRET),
        ("REFRESH_TOKEN", REFRESH_TOKEN),
        ("CUSTOMER_IDS", "555-666-7777"),
    ] {
        named.insert(format!("CUBEJS_DS_ADS_DB_GOOGLEADS_{k}"), v.to_string());
    }
    let driver = DriverConfig::from_env_source(&named, Some("ads"), false).unwrap();
    let ads = GoogleAdsConfig::from_env_source(driver, &named).unwrap();
    assert_eq!(ads.customer_ids, vec!["5556667777".to_string()]);
}

#[test]
fn googleads_debug_hides_secrets() {
    let cache = scratch_dir();
    let config = config(&env_for("http://127.0.0.1:1", &cache)).unwrap();
    let source = GoogleAdsSource::new(config.clone());
    let shown = format!("{config:?} {source:?}");
    assert!(shown.contains(A), "{shown}");
    assert_no_secret(&shown);
}

#[tokio::test]
async fn the_factory_builds_googleads() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("googleads", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

#[tokio::test]
async fn googleads_rows_google_stops_returning_are_removed_in_the_window() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    let campaign_days = |campaign: String| {
        let driver = &driver;
        async move {
            count(
                driver,
                &format!("SELECT count(*) FROM googleads.campaign_daily WHERE campaign_id = '{campaign}'"),
            )
            .await
        }
    };
    assert_eq!(campaign_days(format!("{A}02")).await, 91);

    // A's campaign 02 and ad group 11 are no longer returned for day−10
    // to day−5 (all-zero rows are left out); B returns nothing at all in
    // its re-fetch window.
    fake.hide(A, Some(&format!("{A}02")), day(10), day(5));
    fake.hide(A, Some(&format!("{A}11")), day(10), day(5));
    fake.hide(B, None, day(14), day(0));
    driver.refresh_now().await.unwrap();

    // Gone for those days only; older and later days, and the other
    // campaign, stay.
    assert_eq!(campaign_days(format!("{A}02")).await, 91 - 6);
    assert_eq!(campaign_days(format!("{A}01")).await, 91);
    let r = rows(
        &driver,
        &format!(
            "SELECT min(date), max(date) FROM googleads.campaign_daily \
             WHERE campaign_id = '{A}02' AND date BETWEEN DATE '{}' AND DATE '{}'",
            ymd(day(10)),
            ymd(day(5))
        ),
    )
    .await;
    assert_eq!(r[0][0], Value::Null);
    assert_eq!(
        count(
            &driver,
            &format!(
                "SELECT count(*) FROM googleads.ad_group_daily WHERE ad_group_id = '{A}11' \
                 AND date BETWEEN DATE '{}' AND DATE '{}'",
                ymd(day(10)),
                ymd(day(5))
            )
        )
        .await,
        0
    );
    // An empty chunk clears B's rows of that range, B's older days stay,
    // and A is untouched by B.
    for table in ["campaign_daily", "ad_group_daily", "keyword_daily"] {
        let r = rows(
            &driver,
            &format!(
                "SELECT count(*), CAST(max(date) AS VARCHAR) FROM googleads.{table} WHERE customer_id = '{B}'"
            ),
        )
        .await;
        let per_day = if table == "keyword_daily" { 4 } else { 2 };
        assert_eq!(as_i64(&r[0][0]), per_day * (91 - 15), "{table}");
        assert_eq!(r[0][1], json!(ymd(day(15))), "{table}");
    }
    assert_eq!(
        count(
            &driver,
            &format!("SELECT count(*) FROM googleads.keyword_daily WHERE customer_id = '{A}'")
        )
        .await,
        // Ad group 11's 2 keywords are gone on those 6 days too.
        364 - 6 * 2
    );

    // B's newest date is now day−15: the next refresh reads from day−29.
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(windows(&fake, B, "campaign"), vec![(day(29), day(0))]);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn googleads_unknown_api_version_names_the_setting() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_GOOGLEADS_API_VERSION".into(), "v15".into());
    let source = GoogleAdsSource::new(config(&env).unwrap());
    source.set_today(Some(today()));
    let driver = ApiDriver::idle(source).unwrap();
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("Google Ads (404)"), "{err}");
    assert!(err.contains("CUBEJS_DB_GOOGLEADS_API_VERSION"), "{err}");
    assert!(err.contains("v15"), "{err}");
    assert_no_secret(&err);
    let _ = std::fs::remove_dir_all(&cache);
}
