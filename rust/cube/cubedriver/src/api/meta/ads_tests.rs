//! `metaads` against an in-process fake of the Marketing API. Nothing here
//! calls Meta.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use serde_json::{json, Value};

use super::*;
use crate::api::ApiDriver;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::driver::Driver;
use crate::types::QueryOptions;

const TOKEN: &str = "EAAads-secret-token";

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
        "cube-metaads-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &std::path::Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "metaads"),
        ("CUBEJS_DB_METAADS_ACCESS_TOKEN", TOKEN),
        ("CUBEJS_DB_METAADS_API_URL", endpoint),
        ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn config(env: &HashMap<String, String>) -> Result<MetaAdsConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    MetaAdsConfig::from_env_source(driver, env)
}

fn driver_for(env: &HashMap<String, String>) -> ApiDriver<MetaAdsSource> {
    let source = MetaAdsSource::new(config(env).unwrap());
    source.set_today(Some(today()));
    ApiDriver::idle(source).unwrap()
}

/// Rows the fake leaves out: (entity, one id or all, first day, last day).
type Hidden = (String, Option<String>, NaiveDate, NaiveDate);

/// The fake Marketing API: accounts act_1 (BRL, ads 11 and 12, 5
/// campaigns) and act_2 (USD, ad 21, 1 campaign); delivery on
/// `day(40)..=day(1)`.
struct Fake {
    phase: AtomicUsize,
    fail: Mutex<Vec<(String, u16, Value)>>,
    limited: AtomicUsize,
    /// Campaigns of act_1.
    campaigns: AtomicUsize,
    /// Insights left out: (account, ad or every ad, first day, last day).
    hidden: Mutex<Vec<Hidden>>,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: AtomicUsize::new(0),
            fail: Mutex::new(Vec::new()),
            limited: AtomicUsize::new(0),
            campaigns: AtomicUsize::new(5),
            hidden: Mutex::new(Vec::new()),
        })
    }

    fn fail(&self, prefix: &str, status: u16, body: Value) {
        self.fail
            .lock()
            .unwrap()
            .push((prefix.to_string(), status, body));
    }

    fn hide(&self, act: &str, ad: Option<&str>, from: NaiveDate, to: NaiveDate) {
        self.hidden
            .lock()
            .unwrap()
            .push((act.to_string(), ad.map(str::to_string), from, to));
    }

    fn is_hidden(&self, act: &str, ad: &str, d: NaiveDate) -> bool {
        self.hidden
            .lock()
            .unwrap()
            .iter()
            .any(|(a, hidden_ad, from, to)| {
                a == act && d >= *from && d <= *to && hidden_ad.as_deref().is_none_or(|h| h == ad)
            })
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        let base = format!("http://{}", request.header("host").unwrap());
        assert!(
            !request.target.contains("access_token"),
            "a token in a URL: {}",
            request.target
        );
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {TOKEN}").as_str())
        );
        let url = url::Url::parse(&format!("{base}{}", request.target)).unwrap();
        let path = url.path().strip_prefix("/v21.0/").unwrap().to_string();
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let ok = |body: Value| MockResponse::json(200, "application/json", body);
        for (prefix, status, body) in self.fail.lock().unwrap().iter() {
            if path.starts_with(prefix.as_str()) {
                return MockResponse::json(*status, "application/json", body.clone());
            }
        }
        if self
            .limited
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return MockResponse::json(
                400,
                "application/json",
                json!({"error": {"message": "(#17) User request limit reached", "code": 17,
                    "error_subcode": 2446079}}),
            );
        }
        let phase = self.phase.load(Ordering::SeqCst) as i64;
        let account = |id: &str| {
            json!({"id": format!("act_{id}"), "account_id": id, "name": format!("Account {id}"),
                "currency": if id == "1" { "BRL" } else { "USD" }})
        };
        let segments: Vec<&str> = path.split('/').collect();
        match segments.as_slice() {
            ["me", "adaccounts"] => ok(json!({"data": [account("1"), account("2")]})),
            [act] if act.starts_with("act_") => ok(account(&act[4..])),
            [act, "campaigns"] => {
                let n = if *act == "act_1" {
                    self.campaigns.load(Ordering::SeqCst)
                } else {
                    1
                };
                let campaign = |i: usize| {
                    json!({"id": format!("{act}-c{i}"), "name": format!("Campaign {i}"),
                        "status": "ACTIVE", "effective_status": "ACTIVE", "objective": "OUTCOME_SALES",
                        "daily_budget": "5000", "created_time": "2026-01-01T10:00:00-0300",
                        "start_time": "2026-01-02T00:00:00+0000"})
                };
                // 2 per page.
                let after: usize = q.get("after").map_or(0, |a| a.parse().unwrap());
                let data: Vec<Value> = (after..(after + 2).min(n)).map(campaign).collect();
                let mut body = json!({"data": data});
                if after + 2 < n {
                    body["paging"] = json!({"cursors": {"after": "x"}, "next": format!(
                        "https://graph.facebook.com/v21.0/{act}/campaigns?access_token={TOKEN}&limit=2&after={}",
                        after + 2)});
                }
                ok(body)
            }
            [act, "adsets"] => ok(json!({"data": [{"id": format!("{act}-s1"),
                "campaign_id": format!("{act}-c0"), "name": "Set", "status": "ACTIVE",
                "effective_status": "ACTIVE", "optimization_goal": "OFFSITE_CONVERSIONS",
                "billing_event": "IMPRESSIONS", "lifetime_budget": "100000",
                "created_time": "2026-01-01T10:00:00+0000"}]})),
            [act, "ads"] => {
                let ads: Vec<Value> = ads_of(act)
                    .iter()
                    .map(|ad| {
                        json!({"id": ad, "campaign_id": format!("{act}-c0"),
                        "adset_id": format!("{act}-s1"), "name": format!("Ad {ad}"),
                        "status": "ACTIVE", "effective_status": "ACTIVE",
                        "creative": {"id": format!("cr{ad}")},
                        "created_time": "2026-01-01T10:00:00+0000"})
                    })
                    .collect();
                ok(json!({"data": ads}))
            }
            [act, "insights"] => {
                assert_eq!(q.get("level").map(String::as_str), Some("ad"));
                assert_eq!(q.get("time_increment").map(String::as_str), Some("1"));
                let range: Value = serde_json::from_str(&q["time_range"]).unwrap();
                let date = |k: &str| {
                    NaiveDate::parse_from_str(range[k].as_str().unwrap(), "%Y-%m-%d").unwrap()
                };
                let (since, until) = (date("since"), date("until"));
                assert!(
                    until - since < chrono::Duration::days(30),
                    "{since}..{until}"
                );
                let mut rows = Vec::new();
                for d in (1..=40)
                    .rev()
                    .map(day)
                    .filter(|d| *d >= since && *d <= until)
                {
                    for ad in ads_of(act) {
                        if self.is_hidden(act, &ad, d) {
                            continue;
                        }
                        rows.push(json!({
                            "date_start": ymd(d), "date_stop": ymd(d),
                            "account_id": &act[4..], "campaign_id": format!("{act}-c0"),
                            "adset_id": format!("{act}-s1"), "ad_id": ad,
                            "impressions": "1000", "reach": "800", "clicks": "50",
                            "spend": format!("{}.5", 12 + 100 * phase), "cpc": "0.25",
                            "cpm": "12.5", "ctr": "5.0",
                            "account_currency": if *act == "act_1" { "BRL" } else { "USD" },
                            "actions": [
                                {"action_type": "offsite_conversion.fb_pixel_purchase", "value": "2"},
                                {"action_type": "lead", "value": "1"},
                                {"action_type": "link_click", "value": "50"}
                            ],
                            "action_values": [
                                {"action_type": "offsite_conversion.fb_pixel_purchase", "value": "99.5"}
                            ],
                        }));
                    }
                }
                // 25 rows per answer, followed with paging.next.
                let after: usize = q.get("after").map_or(0, |a| a.parse().unwrap());
                let page: Vec<Value> = rows.iter().skip(after).take(25).cloned().collect();
                let mut body = json!({"data": page});
                if after + 25 < rows.len() {
                    let mut pairs: Vec<(String, String)> = q
                        .iter()
                        .filter(|(k, _)| *k != "after")
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    pairs.sort();
                    pairs.push(("access_token".into(), TOKEN.into()));
                    pairs.push(("after".into(), (after + 25).to_string()));
                    let mut next =
                        url::Url::parse(&format!("https://graph.facebook.com/v21.0/{path}"))
                            .unwrap();
                    next.query_pairs_mut().extend_pairs(pairs);
                    body["paging"] = json!({"next": next.to_string()});
                }
                ok(body)
            }
            _ => MockResponse::json(
                400,
                "application/json",
                json!({"error": {"message": format!("Unsupported get request: {path}"), "code": 100}}),
            ),
        }
    }
}

fn ads_of(act: &str) -> Vec<String> {
    if act == "act_1" {
        vec!["11".into(), "12".into()]
    } else {
        vec!["21".into()]
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

async fn rows(driver: &ApiDriver<MetaAdsSource>, sql: &str) -> Vec<Vec<Value>> {
    driver
        .query(sql, &[], &QueryOptions::default())
        .await
        .unwrap()
        .rows
}

fn as_f64(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or_else(|| panic!("not a number: {v}"))
}

fn as_i64(v: &Value) -> i64 {
    as_f64(v) as i64
}

async fn count(driver: &ApiDriver<MetaAdsSource>, table: &str) -> i64 {
    as_i64(&rows(driver, &format!("SELECT count(*) FROM metaads.{table}")).await[0][0])
}

/// `time_range.since` of the insights calls of `act` from request `from` on.
fn insight_sinces(server: &MockServer, act: &str, from: usize) -> Vec<NaiveDate> {
    server.requests()[from..]
        .iter()
        .filter(|r| r.target.starts_with(&format!("/v21.0/{act}/insights")))
        .filter(|r| !r.target.contains("after="))
        .map(|r| {
            let url = url::Url::parse(&format!("http://x{}", r.target)).unwrap();
            let range = url
                .query_pairs()
                .find(|(k, _)| k == "time_range")
                .unwrap()
                .1;
            let range: Value = serde_json::from_str(&range).unwrap();
            NaiveDate::parse_from_str(range["since"].as_str().unwrap(), "%Y-%m-%d").unwrap()
        })
        .collect()
}

#[tokio::test]
async fn metaads_fetches_four_tables() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();

    let structure = driver.tables_schema().await.unwrap();
    let mut tables: Vec<String> = structure.get("metaads").unwrap().keys().cloned().collect();
    tables.sort();
    assert_eq!(tables, ["ads", "adsets", "campaigns", "insights_daily"]);
    let types = rows(
        &driver,
        "SELECT column_name, data_type FROM information_schema.columns \
         WHERE table_schema = 'metaads' AND table_name = 'insights_daily' ORDER BY ordinal_position",
    )
    .await;
    let types: Vec<String> = types
        .iter()
        .map(|r| format!("{} {}", r[0].as_str().unwrap(), r[1].as_str().unwrap()))
        .collect();
    assert_eq!(
        types,
        [
            "date DATE",
            "account_id VARCHAR",
            "campaign_id VARCHAR",
            "adset_id VARCHAR",
            "ad_id VARCHAR",
            "impressions BIGINT",
            "reach BIGINT",
            "clicks BIGINT",
            "spend DOUBLE",
            "cpc DOUBLE",
            "cpm DOUBLE",
            "ctr DOUBLE",
            "conversions DOUBLE",
            "conversion_value DOUBLE",
            "currency VARCHAR",
        ]
    );

    assert_eq!(count(&driver, "campaigns").await, 6);
    let c = rows(
        &driver,
        "SELECT account_id, objective, daily_budget, currency, CAST(created_time AS VARCHAR) \
         FROM metaads.campaigns WHERE id = 'act_1-c0'",
    )
    .await;
    assert_eq!(c[0][0], json!("1"));
    assert_eq!(c[0][1], json!("OUTCOME_SALES"));
    assert_eq!(as_i64(&c[0][2]), 5000);
    assert_eq!(c[0][3], json!("BRL"));
    assert_eq!(c[0][4], json!("2026-01-01 13:00:00"));
    assert_eq!(count(&driver, "adsets").await, 2);
    let ads = rows(
        &driver,
        "SELECT id, account_id, adset_id, creative_id FROM metaads.ads ORDER BY id",
    )
    .await;
    assert_eq!(ads.len(), 3);
    assert_eq!(
        ads[0],
        [json!("11"), json!("1"), json!("act_1-s1"), json!("cr11")]
    );

    // 40 days × 3 ads.
    assert_eq!(count(&driver, "insights_daily").await, 120);
    let r = rows(
        &driver,
        "SELECT account_id, campaign_id, impressions, spend, conversions, conversion_value, currency \
         FROM metaads.insights_daily WHERE ad_id = '21' AND date = DATE '2026-06-14'",
    )
    .await;
    assert_eq!(r[0][0], json!("2"));
    assert_eq!(r[0][1], json!("act_2-c0"));
    assert_eq!(as_i64(&r[0][2]), 1000);
    assert_eq!(as_f64(&r[0][3]), 12.5);
    assert_eq!(as_f64(&r[0][4]), 3.0, "purchase 2 + lead 1, not link_click");
    assert_eq!(as_f64(&r[0][5]), 99.5);
    assert_eq!(r[0][6], json!("USD"));

    // 91 days in chunks of at most 30, oldest first, per account.
    let sinces = insight_sinces(&server, "act_1", 0);
    assert_eq!(sinces, [day(90), day(60), day(30), day(0)]);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn metaads_follows_paging_next_over_three_pages() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    let calls: Vec<String> = server
        .requests()
        .iter()
        .filter(|r| r.target.starts_with("/v21.0/act_1/campaigns"))
        .map(|r| r.target.clone())
        .collect();
    assert_eq!(calls.len(), 3, "{calls:?}");
    let ids = rows(
        &driver,
        "SELECT count(*), count(DISTINCT id) FROM metaads.campaigns WHERE account_id = '1'",
    )
    .await;
    assert_eq!([as_i64(&ids[0][0]), as_i64(&ids[0][1])], [5, 5]);
    // Insights pages too: 40 days × 2 ads of act_1 in its last chunks.
    let dup = rows(
        &driver,
        "SELECT count(*) - count(DISTINCT (ad_id, date)) FROM metaads.insights_daily",
    )
    .await;
    assert_eq!(as_i64(&dup[0][0]), 0);
    assert!(server
        .requests()
        .iter()
        .any(|r| r.target.starts_with("/v21.0/act_1/insights") && r.target.contains("after=25")));
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn metaads_insights_merge_by_ad_and_date_within_28_days() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    let before = server.requests().len();

    fake.phase.store(1, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    // The newest date stored is day(1): re-read from day(29).
    assert_eq!(insight_sinces(&server, "act_1", before), [day(29)]);
    assert_eq!(insight_sinces(&server, "act_2", before), [day(29)]);
    assert_eq!(count(&driver, "insights_daily").await, 120, "no duplicates");
    let spend = rows(
        &driver,
        "SELECT CAST(date AS VARCHAR), min(spend), max(spend) FROM metaads.insights_daily \
         GROUP BY 1 ORDER BY 1",
    )
    .await;
    for r in &spend {
        let date = r[0].as_str().unwrap();
        let expected = if date >= ymd(day(29)).as_str() {
            112.5
        } else {
            12.5
        };
        assert_eq!(
            (as_f64(&r[1]), as_f64(&r[2])),
            (expected, expected),
            "{date}"
        );
    }

    // Idle 40 days: still from each account's newest − 28, no gap.
    driver
        .source()
        .set_today(Some(today() + chrono::Duration::days(40)));
    let before = server.requests().len();
    driver.refresh_now().await.unwrap();
    assert_eq!(insight_sinces(&server, "act_1", before)[0], day(29));
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn metaads_one_failing_account_keeps_the_others_rows() {
    let fake = Fake::new();
    fake.fail(
        "act_2/",
        500,
        json!({"error": {"message": "An unknown error occurred", "code": 1}}),
    );
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    // A new cache: act_2 fails everywhere, act_1 is stored.
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("Meta Ads (500)"), "{err}");
    assert_eq!(count(&driver, "insights_daily").await, 80);
    assert_eq!(count(&driver, "campaigns").await, 5);
    assert_eq!(count(&driver, "ads").await, 2);

    // act_2 answers: everything is stored.
    fake.fail.lock().unwrap().clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, "insights_daily").await, 120);
    assert_eq!(count(&driver, "campaigns").await, 6);

    // act_1 fails: act_2 is refreshed, act_1 keeps its rows (snapshots too).
    fake.phase.store(1, Ordering::SeqCst);
    fake.fail(
        "act_1/",
        400,
        json!({"error": {"message": "(#200) Ad account owner has NOT grant ads_management or ads_read permission", "code": 200}}),
    );
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("code 200"), "{err}");
    let spend = rows(
        &driver,
        "SELECT account_id, max(spend) FROM metaads.insights_daily GROUP BY 1 ORDER BY 1",
    )
    .await;
    assert_eq!(spend[0][0], json!("1"));
    assert_eq!(as_f64(&spend[0][1]), 12.5);
    assert_eq!(as_f64(&spend[1][1]), 112.5);
    assert_eq!(count(&driver, "insights_daily").await, 120);
    assert_eq!(count(&driver, "campaigns").await, 6);
    assert_eq!(count(&driver, "ads").await, 3);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn metaads_snapshots_are_replaced_whole() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, "campaigns").await, 6);
    fake.campaigns.store(3, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    assert_eq!(
        count(&driver, "campaigns").await,
        4,
        "removed campaigns are gone"
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn metaads_rate_limit_code_17_is_retried_then_succeeds() {
    let fake = Fake::new();
    fake.limited.store(2, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, "campaigns").await, 6);
    assert_eq!(count(&driver, "insights_daily").await, 120);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn metaads_190_reaches_test_connection_without_the_token() {
    let fake = Fake::new();
    fake.fail(
        "",
        400,
        json!({"error": {"message": format!("Error validating access token: {TOKEN} has expired"),
            "type": "OAuthException", "code": 190, "error_subcode": 463}}),
    );
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_METAADS_ACCOUNT_IDS".into(), "act_1, 2".into());
    let driver = driver_for(&env);
    let err = driver.test_connection().await.unwrap_err();
    let shown = format!("{err} {err:?}");
    assert!(shown.contains("Meta Ads (400)"), "{shown}");
    assert!(shown.contains("code 190"), "{shown}");
    assert!(!shown.contains(TOKEN), "{shown}");
    assert_eq!(server.requests().len(), 1);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(!err.contains(TOKEN), "{err}");
    assert_eq!(count(&driver, "campaigns").await, 0);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn metaads_config_checks_its_settings() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1/", &cache);
    let c = config(&env).unwrap();
    assert_eq!(c.days, 90);
    assert_eq!(c.api_url, "http://127.0.0.1:1");
    assert_eq!(c.api_version, "v21.0");
    assert_eq!(
        c.conversion_actions,
        [
            "offsite_conversion.fb_pixel_purchase",
            "lead",
            "complete_registration"
        ]
    );
    let mut missing = env.clone();
    missing.remove("CUBEJS_DB_METAADS_ACCESS_TOKEN");
    assert!(config(&missing)
        .unwrap_err()
        .to_string()
        .contains("CUBEJS_DB_METAADS_ACCESS_TOKEN"));
    let mut ids = env.clone();
    ids.insert(
        "CUBEJS_DB_METAADS_ACCOUNT_IDS".into(),
        "act_1, 2,act_1".into(),
    );
    assert_eq!(config(&ids).unwrap().account_ids, ["act_1", "act_2"]);
    for (key, value, ok) in [
        ("CUBEJS_DB_METAADS_ACCOUNT_IDS", "act_x", false),
        ("CUBEJS_DB_METAADS_DAYS", "1095", true),
        ("CUBEJS_DB_METAADS_DAYS", "1096", false),
        ("CUBEJS_DB_METAADS_API_VERSION", "v22.0", true),
        ("CUBEJS_DB_METAADS_API_VERSION", "22", false),
    ] {
        let mut e = env.clone();
        e.insert(key.into(), value.into());
        assert_eq!(config(&e).is_ok(), ok, "{key}={value}");
        if let Err(err) = config(&e) {
            assert!(err.to_string().contains(key), "{err}");
        }
    }
    // The Meta variables serve as fallbacks.
    let mut e = env.clone();
    e.remove("CUBEJS_DB_METAADS_API_URL");
    e.insert("CUBEJS_DB_META_API_URL".into(), "http://meta.local".into());
    e.insert("CUBEJS_DB_META_API_VERSION".into(), "v23.0".into());
    let fallback = config(&e).unwrap();
    assert_eq!(fallback.api_url, "http://meta.local");
    assert_eq!(fallback.api_version, "v23.0");

    let mut other = env.clone();
    other.insert("CUBEJS_DB_METAADS_ACCESS_TOKEN".into(), "EAAother".into());
    assert_ne!(config(&other).unwrap().cache_dir, c.cache_dir);
    assert_eq!(config(&env).unwrap().cache_dir, c.cache_dir);
    let shown = format!("{c:?} {:?}", MetaAdsSource::new(c.clone()));
    assert!(!shown.contains(TOKEN), "{shown}");
}

#[tokio::test]
async fn the_factory_builds_metaads() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("metaads", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

#[tokio::test]
async fn metaads_rows_meta_stops_returning_are_removed_in_the_window() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, "insights_daily").await, 120);

    // Ad 12 has no delivery any more on day−10..day−5; act_2 returns
    // nothing at all in its window (day−29 on).
    fake.hide("act_1", Some("12"), day(10), day(5));
    fake.hide("act_2", None, day(29), day(0));
    driver.refresh_now().await.unwrap();
    let per = |sql: &str| {
        let driver = &driver;
        let sql = sql.to_string();
        async move { as_i64(&rows(driver, &sql).await[0][0]) }
    };
    assert_eq!(
        per("SELECT count(*) FROM metaads.insights_daily WHERE ad_id = '12'").await,
        40 - 6
    );
    assert_eq!(
        per(&format!(
            "SELECT count(*) FROM metaads.insights_daily WHERE ad_id = '12' \
             AND date BETWEEN DATE '{}' AND DATE '{}'",
            ymd(day(10)),
            ymd(day(5))
        ))
        .await,
        0
    );
    assert_eq!(
        per("SELECT count(*) FROM metaads.insights_daily WHERE ad_id = '11'").await,
        40
    );
    // act_2: its range is emptied, its older days stay.
    let r = rows(
        &driver,
        "SELECT count(*), CAST(max(date) AS VARCHAR) FROM metaads.insights_daily WHERE account_id = '2'",
    )
    .await;
    assert_eq!(as_i64(&r[0][0]), 40 - 29);
    assert_eq!(r[0][1], json!(ymd(day(30))));
    let _ = std::fs::remove_dir_all(&cache);
}
