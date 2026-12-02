//! `pinterest` against an in-process fake of the Pinterest API v5
//! (`/v5/…`, `/v5/oauth/token`). Nothing here calls Pinterest.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use super::*;
use crate::api::ApiDriver;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::driver::Driver;
use crate::types::QueryOptions;

const CLIENT_ID: &str = "1484362";
const CLIENT_SECRET: &str = "pin-client-secret-0123456789";
/// The configured refresh token.
const REFRESH: &str = "pinr.configured-refresh-secret";
/// A configured access token (the access-token-only settings).
const ACCESS: &str = "pina.configured-access-secret";
/// Access tokens the fake issues: `<prefix><n>`.
const ISSUED_AT: &str = "pina.issued-access-secret-";
/// Refresh tokens the fake rotates to: `<prefix><n>`.
const ISSUED_RT: &str = "pinr.rotated-refresh-secret-";
const USER: &str = "549755885175";
const USERNAME: &str = "cube_pins";
const ADS: [&str; 3] = ["549755885001", "549755885002", "549755885003"];
const PINS: [&str; 5] = ["8130001", "8130002", "8130003", "8130004", "8130005"];
/// A Unix time of the tests' clock.
const T0: u64 = 1_780_000_000;
/// The lifetimes the fake gives: 30 days (access), 60 days (refresh).
const EXPIRES_IN: u64 = 2_592_000;
const RT_EXPIRES_IN: u64 = 5_184_000;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
}

fn day(back: i64) -> NaiveDate {
    today() - chrono::Duration::days(back)
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn ymd_parse(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-pinterest-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The refresh-token settings.
fn env_for(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "pinterest".to_string()),
        ("CUBEJS_DB_PINTEREST_CLIENT_ID", CLIENT_ID.to_string()),
        ("CUBEJS_DB_PINTEREST_CLIENT_SECRET", CLIENT_SECRET.to_string()),
        ("CUBEJS_DB_PINTEREST_REFRESH_TOKEN", REFRESH.to_string()),
        ("CUBEJS_DB_PINTEREST_API_URL", endpoint.to_string()),
        ("CUBEJS_API_CACHE_DIR", cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// The access-token-only settings.
fn token_env(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "pinterest".to_string()),
        ("CUBEJS_DB_PINTEREST_ACCESS_TOKEN", ACCESS.to_string()),
        ("CUBEJS_DB_PINTEREST_API_URL", endpoint.to_string()),
        ("CUBEJS_API_CACHE_DIR", cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn config(env: &HashMap<String, String>) -> Result<PinterestConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    PinterestConfig::from_env_source(driver, env)
}

/// A driver of `env` whose clock says `now` and today is [`today`]; two
/// items per page, two campaigns per analytics call.
fn driver_at(env: &HashMap<String, String>, now: u64) -> ApiDriver<PinterestSource> {
    let mut config = config(env).unwrap();
    config.page_size = 2;
    config.campaign_batch = 2;
    let source = PinterestSource::new(config);
    source.set_today(Some(today()));
    source.set_now(Some(now));
    ApiDriver::idle(source).unwrap()
}

fn driver_for(endpoint: &str, cache: &Path) -> ApiDriver<PinterestSource> {
    driver_at(&env_for(endpoint, cache), T0)
}

/// One call the fake received.
#[derive(Debug, Clone)]
struct Call {
    method: String,
    path: String,
    query: HashMap<String, String>,
    /// The Bearer token, if any.
    bearer: Option<String>,
    /// The `Authorization: Basic` value, if any.
    basic: Option<String>,
    /// The form of a POST.
    form: HashMap<String, String>,
    target: String,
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

fn pin_error(status: u16, code: i64, message: &str) -> MockResponse {
    MockResponse::json(status, "application/json", json!({"code": code, "message": message}))
}

fn ok(body: Value) -> MockResponse {
    MockResponse::json(200, "application/json", body)
}

/// The campaigns of each ad account (the third has none).
fn campaigns_of(account: &str) -> Vec<&'static str> {
    match account {
        a if a == ADS[0] => vec!["6870011", "6870012", "6870013"],
        a if a == ADS[1] => vec!["6870021"],
        _ => vec![],
    }
}

fn currency_of(account: &str) -> &'static str {
    match account {
        a if a == ADS[0] => "USD",
        a if a == ADS[1] => "EUR",
        _ => "BRL",
    }
}

/// The fake Pinterest API.
struct Fake {
    /// Access tokens data calls accept.
    valid: Mutex<HashSet<String>>,
    /// Refresh tokens the token endpoint accepts.
    refreshable: Mutex<HashSet<String>>,
    /// Whether a refresh rotates the refresh token.
    rotate: AtomicBool,
    issued: AtomicUsize,
    expires_in: AtomicU64,
    rt_expires_in: AtomicU64,
    /// `/user_account` is refused with 403 (no user_accounts:read).
    user_forbidden: AtomicBool,
    /// The id `/user_account` answers.
    me: Mutex<String>,
    /// An ad account whose calls fail with 500.
    failing: Mutex<Option<String>>,
    phase: AtomicI64,
    calls: Mutex<Vec<Call>>,
    /// Run once when the token endpoint refuses a refresh token (another
    /// process renewing at the same time).
    on_refused: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    /// The token endpoint answers this status (an outage).
    token_down: Mutex<Option<u16>>,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            valid: Mutex::new(HashSet::new()),
            refreshable: Mutex::new([REFRESH.to_string()].into_iter().collect()),
            rotate: AtomicBool::new(true),
            issued: AtomicUsize::new(0),
            expires_in: AtomicU64::new(EXPIRES_IN),
            rt_expires_in: AtomicU64::new(RT_EXPIRES_IN),
            user_forbidden: AtomicBool::new(false),
            me: Mutex::new(USER.to_string()),
            failing: Mutex::new(None),
            phase: AtomicI64::new(0),
            calls: Mutex::new(Vec::new()),
            on_refused: Mutex::new(None),
            token_down: Mutex::new(None),
        })
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }

    /// The refresh tokens sent to the token endpoint, in order.
    fn refreshes(&self) -> Vec<String> {
        self.calls()
            .iter()
            .filter(|c| c.path == "/v5/oauth/token")
            .map(|c| c.form.get("refresh_token").cloned().unwrap_or_default())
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

    fn calls_to(&self, suffix: &str) -> Vec<Call> {
        self.calls()
            .into_iter()
            .filter(|c| c.path.ends_with(suffix))
            .collect()
    }

    fn impressions(&self, d: NaiveDate) -> i64 {
        d.ordinal() as i64 + 1000 * self.phase.load(Ordering::SeqCst)
    }

    fn ad_impressions(&self, campaign: &str, d: NaiveDate) -> i64 {
        campaign[5..].parse::<i64>().unwrap() * 100
            + d.day() as i64
            + 1000 * self.phase.load(Ordering::SeqCst)
    }

    fn token(&self, request: &MockRequest) -> MockResponse {
        if let Some(status) = *self.token_down.lock().unwrap() {
            return pin_error(status, 8, "Service unavailable, try again later.");
        }
        let form: HashMap<String, String> = url::form_urlencoded::parse(&request.body)
            .into_owned()
            .collect();
        use base64::Engine;
        let basic = base64::engine::general_purpose::STANDARD
            .encode(format!("{CLIENT_ID}:{CLIENT_SECRET}"));
        if request.header("authorization") != Some(&format!("Basic {basic}")) {
            return pin_error(401, 2, "Authentication failed.");
        }
        if form.get("grant_type").map(String::as_str) != Some("refresh_token") {
            return pin_error(400, 1, "Invalid grant type");
        }
        let sent = form.get("refresh_token").cloned().unwrap_or_default();
        if !self.refreshable.lock().unwrap().contains(&sent) {
            if let Some(hook) = self.on_refused.lock().unwrap().take() {
                hook();
            }
            // Pinterest's message may echo what it was sent.
            return pin_error(400, 1, &format!("Invalid refresh token: {sent}"));
        }
        let n = self.issued.fetch_add(1, Ordering::SeqCst) + 1;
        let access = format!("{ISSUED_AT}{n}");
        self.valid.lock().unwrap().insert(access.clone());
        let mut answer = json!({
            "access_token": access,
            "token_type": "bearer",
            "expires_in": self.expires_in.load(Ordering::SeqCst),
            "scope": "ads:read,pins:read,user_accounts:read",
            "response_type": "refresh_token",
        });
        if self.rotate.load(Ordering::SeqCst) {
            let rotated = format!("{ISSUED_RT}{n}");
            // The token sent is spent once rotated.
            let mut refreshable = self.refreshable.lock().unwrap();
            refreshable.remove(&sent);
            refreshable.insert(rotated.clone());
            answer["refresh_token"] = json!(rotated);
            answer["refresh_token_expires_in"] = json!(self.rt_expires_in.load(Ordering::SeqCst));
        }
        ok(answer)
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        let (path, query) = query_of(&request.target);
        let bearer = request
            .header("authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::to_string);
        let basic = request
            .header("authorization")
            .and_then(|v| v.strip_prefix("Basic "))
            .map(str::to_string);
        let form = if request.method == "POST" {
            url::form_urlencoded::parse(&request.body).into_owned().collect()
        } else {
            HashMap::new()
        };
        self.calls.lock().unwrap().push(Call {
            method: request.method.clone(),
            path: path.clone(),
            query: query.clone(),
            bearer: bearer.clone(),
            basic,
            form,
            target: request.target.clone(),
        });
        if path == "/v5/oauth/token" {
            if request.method != "POST" {
                return pin_error(405, 1, "POST only");
            }
            return self.token(request);
        }
        let Some(bearer) = bearer else {
            return pin_error(401, 2, "Authentication failed.");
        };
        if !self.valid.lock().unwrap().contains(&bearer) {
            return pin_error(401, 2, "Authentication failed.");
        }
        let page_size: usize = query
            .get("page_size")
            .and_then(|s| s.parse().ok())
            .unwrap_or(25);
        if page_size > 250 {
            return pin_error(400, 1, "page_size too large");
        }
        let page = |items: Vec<Value>| -> MockResponse {
            let from: usize = query
                .get("bookmark")
                .and_then(|b| b.strip_prefix('b'))
                .and_then(|b| b.parse().ok())
                .unwrap_or(0);
            let to = (from + page_size).min(items.len());
            let bookmark = if to < items.len() {
                json!(format!("b{to}"))
            } else {
                Value::Null
            };
            ok(json!({"items": items[from..to].to_vec(), "bookmark": bookmark}))
        };
        let parts: Vec<&str> = path.trim_start_matches("/v5/").split('/').collect();
        if let Some(account) = parts.get(1).filter(|_| parts[0] == "ad_accounts") {
            if self.failing.lock().unwrap().as_deref() == Some(*account) {
                return pin_error(500, 1, "Something went wrong");
            }
            if !ADS.contains(account) {
                return pin_error(404, 2, "AdAccount not found.");
            }
        }
        match parts.as_slice() {
            ["user_account"] => {
                if self.user_forbidden.load(Ordering::SeqCst) {
                    return pin_error(403, 3, "Not authorized to access the user account.");
                }
                ok(json!({
                    "account_type": "BUSINESS",
                    "id": *self.me.lock().unwrap(),
                    "username": USERNAME,
                    "follower_count": 10,
                }))
            }
            ["user_account", "analytics"] => {
                if self.user_forbidden.load(Ordering::SeqCst) {
                    return pin_error(403, 3, "Not authorized to access the user account.");
                }
                let start = ymd_parse(&query["start_date"]);
                let end = ymd_parse(&query["end_date"]);
                if start < day(90) {
                    return pin_error(400, 1, "start_date cannot be more than 90 days back");
                }
                if (end - start).num_days() > 90 || end < start {
                    return pin_error(400, 1, "end_date cannot be more than 90 days past start_date");
                }
                let mut daily = Vec::new();
                let mut d = start;
                while d <= end {
                    if d == day(20) {
                        // A day Pinterest has no data for.
                        daily.push(json!({"date": ymd(d), "data_status": "PROCESSING", "metrics": {}}));
                    } else {
                        daily.push(json!({
                            "date": ymd(d),
                            "data_status": "READY",
                            "metrics": {
                                "IMPRESSION": self.impressions(d),
                                "SAVE": 5,
                                "PIN_CLICK": 7,
                                "OUTBOUND_CLICK": 3,
                                "ENGAGEMENT": 15,
                                "ENGAGEMENT_RATE": 0.1,
                            }
                        }));
                    }
                    d += chrono::Duration::days(1);
                }
                ok(json!({"all": {"daily_metrics": daily, "summary_metrics": {"IMPRESSION": 1}}}))
            }
            ["pins"] => {
                let items = PINS
                    .iter()
                    .enumerate()
                    .map(|(i, id)| {
                        json!({
                            "id": id,
                            "created_at": format!("2026-06-0{}T10:00:00", i + 1),
                            "title": format!("pin {}", i + 1),
                            "description": "about it",
                            "link": format!("https://example.com/{}", i + 1),
                            "board_id": "9110001",
                            "creative_type": "REGULAR",
                        })
                    })
                    .collect();
                page(items)
            }
            ["ad_accounts"] => page(
                ADS.iter()
                    .map(|id| json!({"id": id, "name": format!("Account {id}")}))
                    .collect(),
            ),
            ["ad_accounts", account] => ok(json!({
                "id": account,
                "name": format!("Account {account}"),
                "owner": {"id": USER, "username": USERNAME},
                "country": "US",
                "currency": currency_of(account),
                "time_zone": "America/New_York",
                "created_time": 1_700_000_000,
            })),
            ["ad_accounts", account, "campaigns"] => {
                let statuses = query.get("entity_statuses").cloned().unwrap_or_default();
                if !statuses.contains("ARCHIVED") {
                    return pin_error(400, 1, "the test expects archived campaigns too");
                }
                page(
                    campaigns_of(account)
                        .iter()
                        .map(|id| {
                            json!({
                                "id": id,
                                "ad_account_id": account,
                                "name": format!("Campaign {id}"),
                                "status": "ACTIVE",
                                "summary_status": "RUNNING",
                                "objective_type": "AWARENESS",
                                "daily_spend_cap": 25_000_000,
                                "lifetime_spend_cap": null,
                                "start_time": 1_780_000_000,
                                "end_time": null,
                                "created_time": 1_770_000_000,
                                "updated_time": 1_775_000_000,
                            })
                        })
                        .collect(),
                )
            }
            ["ad_accounts", account, "campaigns", "analytics"] => {
                let start = ymd_parse(&query["start_date"]);
                let end = ymd_parse(&query["end_date"]);
                if start < day(90) {
                    return pin_error(400, 1, "start_date cannot be more than 90 days back");
                }
                if (end - start).num_days() > 90 || end < start {
                    return pin_error(400, 1, "end_date cannot be more than 90 days past start_date");
                }
                if query.get("granularity").map(String::as_str) != Some("DAY") {
                    return pin_error(400, 1, "granularity");
                }
                let ids: Vec<String> = query
                    .get("campaign_ids")
                    .map(|s| s.split(',').map(str::to_string).collect())
                    .unwrap_or_default();
                if ids.is_empty() || ids.len() > 250 {
                    return pin_error(400, 1, "campaign_ids: 1 to 250");
                }
                let columns = query.get("columns").cloned().unwrap_or_default();
                for c in [
                    "SPEND_IN_MICRO_DOLLAR",
                    "TOTAL_IMPRESSION",
                    "TOTAL_CLICKTHROUGH",
                    "TOTAL_CONVERSIONS",
                    "TOTAL_CHECKOUT_VALUE_IN_MICRO_DOLLAR",
                ] {
                    if !columns.split(',').any(|x| x == c) {
                        return pin_error(400, 1, &format!("missing column {c}"));
                    }
                }
                let mut rows = Vec::new();
                for id in &ids {
                    if !campaigns_of(account).contains(&id.as_str()) {
                        return pin_error(400, 1, "campaign of another account");
                    }
                    // The third campaign has no delivery: no rows at all.
                    if id == "6870013" {
                        continue;
                    }
                    let mut d = start;
                    while d <= end {
                        rows.push(json!({
                            "CAMPAIGN_ID": id.parse::<i64>().unwrap(),
                            "DATE": ymd(d),
                            "SPEND_IN_MICRO_DOLLAR": d.day() as i64 * 1_000_000 + 250_000,
                            "TOTAL_IMPRESSION": self.ad_impressions(id, d),
                            "TOTAL_CLICKTHROUGH": 10,
                            "TOTAL_CONVERSIONS": 2,
                            "TOTAL_CHECKOUT_VALUE_IN_MICRO_DOLLAR": 3_500_000,
                        }));
                        d += chrono::Duration::days(1);
                    }
                }
                ok(json!(rows))
            }
            _ => pin_error(404, 1, "Not found"),
        }
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

async fn rows(driver: &ApiDriver<PinterestSource>, sql: &str) -> Vec<Vec<Value>> {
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

async fn count(driver: &ApiDriver<PinterestSource>, sql: &str) -> i64 {
    as_i64(&rows(driver, sql).await[0][0])
}

fn assert_no_secret(text: &str) {
    for secret in [CLIENT_SECRET, REFRESH, ACCESS, ISSUED_AT, ISSUED_RT] {
        assert!(!text.contains(secret), "{text}");
    }
}

fn user() -> String {
    format!("user:{USER}")
}

fn ad(i: usize) -> String {
    format!("ad_account:{}", ADS[i])
}

#[tokio::test]
async fn pinterest_fetches_the_user_and_the_ad_accounts() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    // The user and every ad account found (two pages of ad accounts).
    let mut seen = driver.visible_entities();
    seen.sort();
    let mut expected = vec![user(), ad(0), ad(1), ad(2)];
    expected.sort();
    assert_eq!(seen, expected);
    let listing = fake.calls_to("/v5/ad_accounts");
    assert_eq!(listing.len(), 2);
    assert_eq!(listing[1].query["bookmark"], "b2");

    // user_daily: 89 days up to yesterday (the API serves 90 days back,
    // a day of margin), one row each but the day without data.
    assert_eq!(count(&driver, "SELECT count(*) FROM pinterest.user_daily").await, 88);
    let span = rows(
        &driver,
        "SELECT CAST(min(date) AS VARCHAR), CAST(max(date) AS VARCHAR) FROM pinterest.user_daily",
    )
    .await;
    assert_eq!(span[0], [json!(ymd(day(89))), json!(ymd(day(1)))]);
    assert_eq!(
        count(
            &driver,
            &format!("SELECT count(*) FROM pinterest.user_daily WHERE date = DATE '{}'", ymd(day(20)))
        )
        .await,
        0,
        "a day without data has a row"
    );
    let d = day(10);
    let r = rows(
        &driver,
        &format!(
            "SELECT user_id, impressions, saves, pin_clicks, outbound_clicks, engagements, data_status \
             FROM pinterest.user_daily WHERE date = DATE '{}'",
            ymd(d)
        ),
    )
    .await;
    assert_eq!(r[0][0], json!(USER));
    assert_eq!(as_i64(&r[0][1]), fake.impressions(d));
    assert_eq!(
        [as_i64(&r[0][2]), as_i64(&r[0][3]), as_i64(&r[0][4]), as_i64(&r[0][5])],
        [5, 7, 3, 15]
    );
    assert_eq!(r[0][6], json!("READY"));
    let analytics = fake.calls_to("/v5/user_account/analytics");
    for c in &analytics {
        let types: HashSet<&str> = c.query["metric_types"].split(',').collect();
        assert_eq!(
            types,
            ["IMPRESSION", "SAVE", "PIN_CLICK", "OUTBOUND_CLICK", "ENGAGEMENT"]
                .into_iter()
                .collect()
        );
    }

    // pins: five over three pages (bookmark), each once.
    assert_eq!(count(&driver, "SELECT count(*) FROM pinterest.pins").await, 5);
    assert_eq!(count(&driver, "SELECT count(DISTINCT pin_id) FROM pinterest.pins").await, 5);
    let pages = fake.calls_to("/v5/pins");
    let bookmarks: Vec<Option<&str>> = pages
        .iter()
        .map(|c| c.query.get("bookmark").map(String::as_str))
        .collect();
    assert_eq!(bookmarks, [None, Some("b2"), Some("b4")]);
    for c in &pages {
        assert_eq!(c.query["page_size"], "2");
    }
    let p = rows(
        &driver,
        &format!(
            "SELECT user_id, CAST(created_at AS VARCHAR), title, description, link, board_id, creative_type \
             FROM pinterest.pins WHERE pin_id = '{}'",
            PINS[2]
        ),
    )
    .await;
    assert_eq!(
        p[0],
        [
            json!(USER),
            json!("2026-06-03 10:00:00"),
            json!("pin 3"),
            json!("about it"),
            json!("https://example.com/3"),
            json!("9110001"),
            json!("REGULAR")
        ]
    );

    // ad_accounts and campaigns (archived ones asked too).
    assert_eq!(count(&driver, "SELECT count(*) FROM pinterest.ad_accounts").await, 3);
    let a = rows(
        &driver,
        &format!(
            "SELECT name, owner_user_id, owner_username, country, currency, time_zone \
             FROM pinterest.ad_accounts WHERE ad_account_id = '{}'",
            ADS[1]
        ),
    )
    .await;
    assert_eq!(
        a[0],
        [
            json!(format!("Account {}", ADS[1])),
            json!(USER),
            json!(USERNAME),
            json!("US"),
            json!("EUR"),
            json!("America/New_York")
        ]
    );
    assert_eq!(count(&driver, "SELECT count(*) FROM pinterest.campaigns").await, 4);
    let c = rows(
        &driver,
        "SELECT ad_account_id, name, status, summary_status, objective_type, daily_spend_cap, \
         lifetime_spend_cap, CAST(start_time AS VARCHAR) FROM pinterest.campaigns \
         WHERE campaign_id = '6870012'",
    )
    .await;
    assert_eq!(c[0][0], json!(ADS[0]));
    assert_eq!(c[0][1], json!("Campaign 6870012"));
    assert_eq!(c[0][2], json!("ACTIVE"));
    assert_eq!(c[0][3], json!("RUNNING"));
    assert_eq!(c[0][4], json!("AWARENESS"));
    assert_eq!(as_f64(&c[0][5]), 25.0, "micro → unit");
    assert_eq!(c[0][6], Value::Null);
    assert_eq!(c[0][7], json!("2026-05-28 20:26:40"));
    // The first page of campaigns of the first account, then the second.
    let listing = fake.calls_to(&format!("/v5/ad_accounts/{}/campaigns", ADS[0]));
    assert_eq!(listing.len(), 2);

    // campaign_daily: 90 days up to today for each campaign with
    // delivery; none for the one without; spend in units, the account's
    // currency.
    assert_eq!(
        count(&driver, "SELECT count(*) FROM pinterest.campaign_daily").await,
        3 * 90
    );
    assert_eq!(
        count(
            &driver,
            "SELECT count(*) FROM pinterest.campaign_daily WHERE campaign_id = '6870013'"
        )
        .await,
        0
    );
    let span = rows(
        &driver,
        "SELECT CAST(min(date) AS VARCHAR), CAST(max(date) AS VARCHAR) FROM pinterest.campaign_daily",
    )
    .await;
    assert_eq!(span[0], [json!(ymd(day(89))), json!(ymd(today()))]);
    let d = day(3);
    let r = rows(
        &driver,
        &format!(
            "SELECT ad_account_id, spend, impressions, clicks, conversions, conversion_value, currency \
             FROM pinterest.campaign_daily WHERE campaign_id = '6870021' AND date = DATE '{}'",
            ymd(d)
        ),
    )
    .await;
    assert_eq!(r[0][0], json!(ADS[1]));
    assert_eq!(as_f64(&r[0][1]), d.day() as f64 + 0.25);
    assert_eq!(as_i64(&r[0][2]), fake.ad_impressions("6870021", d));
    assert_eq!(as_i64(&r[0][3]), 10);
    assert_eq!(as_f64(&r[0][4]), 2.0);
    assert_eq!(as_f64(&r[0][5]), 3.5);
    assert_eq!(r[0][6], json!("EUR"));
    // At most `campaign_batch` (2) campaigns per call: the first account's
    // three in two calls per date chunk.
    let calls = fake.calls_to(&format!("/v5/ad_accounts/{}/campaigns/analytics", ADS[0]));
    assert!(!calls.is_empty());
    for c in &calls {
        assert!(c.query["campaign_ids"].split(',').count() <= 2, "{}", c.target);
    }
    let batches: HashSet<&str> = calls.iter().map(|c| c.query["campaign_ids"].as_str()).collect();
    assert_eq!(batches, ["6870011,6870012", "6870013"].into_iter().collect());
    // The account without campaigns asks no analytics.
    assert!(fake
        .calls_to(&format!("/v5/ad_accounts/{}/campaigns/analytics", ADS[2]))
        .is_empty());

    // Every analytics call inside the API's limits.
    for c in fake
        .calls()
        .iter()
        .filter(|c| c.path.ends_with("/analytics"))
    {
        let start = ymd_parse(&c.query["start_date"]);
        let end = ymd_parse(&c.query["end_date"]);
        assert!(start >= day(89), "{}", c.target);
        assert!((end - start).num_days() < 90, "{}", c.target);
    }
    // The secrets in headers and the token request's body only.
    for c in fake.calls() {
        assert_no_secret(&c.target);
    }
    if let Some(e) = driver.last_refresh_error() {
        panic!("{e}");
    }
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn pinterest_refetches_the_last_7_days() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    fake.clear();
    fake.phase.store(1, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    let starts = |suffix: &str| -> Vec<NaiveDate> {
        fake.calls_to(suffix)
            .iter()
            .map(|c| ymd_parse(&c.query["start_date"]))
            .collect()
    };
    // From the newest date stored minus 7.
    assert_eq!(starts("/v5/user_account/analytics"), [day(8)]);
    let ad_starts = starts(&format!("/v5/ad_accounts/{}/campaigns/analytics", ADS[1]));
    assert_eq!(ad_starts, [day(7)]);
    assert_eq!(count(&driver, "SELECT count(*) FROM pinterest.user_daily").await, 88);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM pinterest.campaign_daily").await,
        3 * 90
    );
    let imp = |d: NaiveDate| {
        format!(
            "SELECT impressions FROM pinterest.user_daily WHERE date = DATE '{}'",
            ymd(d)
        )
    };
    assert_eq!(count(&driver, &imp(day(5))).await, day(5).ordinal() as i64 + 1000);
    assert_eq!(count(&driver, &imp(day(30))).await, day(30).ordinal() as i64);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn pinterest_first_day_never_passes_the_apis_lookback() {
    let t = today();
    // 90 days asked: 89 back (a day of margin under the 90 days).
    assert_eq!(first_day(t, 90, None), day(89));
    assert_eq!(first_day(t, 30, None), day(30));
    // Stored data: from its newest date minus 7.
    assert_eq!(first_day(t, 90, Some(day(1))), day(8));
    // Stored data older than the API serves (an idle connection): the
    // oldest day served, never one Pinterest refuses forever.
    assert_eq!(first_day(t, 90, Some(day(300))), day(89));
    assert_eq!(first_day(t, 30, Some(day(80))), day(30));
}

#[tokio::test]
async fn pinterest_an_idle_connection_resumes_inside_the_lookback() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    // Rows of long ago only.
    let store = driver.entity_store(&user());
    let columns = driver.source().columns("user_daily");
    let mut old = vec![json!(ymd(day(200))), json!(USER)];
    old.extend((2..columns.len()).map(|_| Value::Null));
    store.write("user_daily", &columns, vec![old]).await.unwrap();
    driver.refresh_now().await.unwrap();
    let first = fake.calls_to("/v5/user_account/analytics");
    assert_eq!(ymd_parse(&first[0].query["start_date"]), day(89));
    if let Some(e) = driver.last_refresh_error() {
        panic!("{e}");
    }
    let _ = std::fs::remove_dir_all(&cache);
}

/// What the token file says.
fn kept(path: &Path) -> (String, String, u64) {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    (
        v["access_token"].as_str().unwrap().to_string(),
        v["refresh_token"].as_str().unwrap().to_string(),
        v["renew_at"].as_u64().unwrap(),
    )
}

#[tokio::test]
async fn pinterest_rotates_the_refresh_token_and_keeps_it_after_a_restart() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);

    // First sight: renewed at once with the configured refresh token, by
    // POST with Basic client id and secret.
    let driver = driver_at(&env, T0);
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [REFRESH]);
    let token_call = fake.calls_to("/v5/oauth/token").remove(0);
    assert_eq!(token_call.method, "POST");
    assert_eq!(token_call.form["grant_type"], "refresh_token");
    assert!(token_call.basic.is_some());
    let (at1, rt1) = (format!("{ISSUED_AT}1"), format!("{ISSUED_RT}1"));
    assert_eq!(fake.bearers(), [at1.clone()]);
    // The next renewal: at half of the shorter lifetime (the access
    // token's 30 days, the refresh token's 60).
    let config = driver.source().pinterest_config().clone();
    let path = config.secrets_dir.join(TOKEN_FILE);
    assert_eq!(kept(&path), (at1.clone(), rt1.clone(), T0 + EXPIRES_IN / 2));
    assert_no_secret(&format!("{:?}", driver.source()));

    // Outside every DuckDB directory, private.
    assert!(!config.secrets_dir.starts_with(&config.cache_dir));
    let own = driver.entity_dir(&user());
    assert!(own.is_dir(), "{}", own.display());
    assert!(!path.starts_with(own.parent().unwrap()), "{}", path.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&config.secrets_dir), 0o700);
    }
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

    // A restart before it is due: the kept access token, no renewal (the
    // configured refresh token is spent).
    assert!(!fake.refreshable.lock().unwrap().contains(REFRESH));
    fake.clear();
    let driver = driver_at(&env, T0 + EXPIRES_IN / 2 - 1);
    driver.refresh_now().await.unwrap();
    assert!(fake.refreshes().is_empty());
    assert_eq!(fake.bearers(), [at1.clone()]);
    assert_eq!(count(&driver, "SELECT count(*) FROM pinterest.pins").await, 5);

    // Due: the rotated refresh token is the one sent. This time the
    // refresh token has the shorter life (1000 s).
    fake.rt_expires_in.store(1000, Ordering::SeqCst);
    fake.clear();
    let t1 = T0 + EXPIRES_IN / 2;
    let driver = driver_at(&env, t1);
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [rt1]);
    let (at2, rt2) = (format!("{ISSUED_AT}2"), format!("{ISSUED_RT}2"));
    assert_eq!(fake.bearers(), [at2.clone()]);
    assert_eq!(kept(&path), (at2, rt2.clone(), t1 + 500));

    // A refresh that does not rotate keeps the refresh token it sent.
    fake.rotate.store(false, Ordering::SeqCst);
    fake.clear();
    driver_at(&env, t1 + 500).refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [rt2.clone()]);
    let (_, rt, _) = kept(&path);
    assert_eq!(rt, rt2);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn pinterest_a_failed_renewal_keeps_the_working_token() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    driver_at(&env, T0).refresh_now().await.unwrap();
    let at1 = format!("{ISSUED_AT}1");

    // Due, but the token endpoint refuses (and echoes the token): the
    // working access token is used, the error is redacted, the next
    // refresh tries again.
    fake.refreshable.lock().unwrap().clear();
    fake.clear();
    let due = T0 + EXPIRES_IN / 2;
    let driver = driver_at(&env, due);
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}1")]);
    assert_eq!(fake.bearers(), [at1.clone()]);
    assert_eq!(count(&driver, "SELECT count(*) FROM pinterest.pins").await, 5);
    let e = driver.source().last_renewal_error().expect("the renewal's error");
    assert!(e.contains("[redacted]"), "{e}");
    assert_no_secret(&e);
    assert!(driver.last_refresh_error().is_none());
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}1")]);
    // Accepted again: renewed.
    fake.refreshable.lock().unwrap().insert(format!("{ISSUED_RT}1"));
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.bearers(), [format!("{ISSUED_AT}2")]);
    assert!(driver.source().last_renewal_error().is_none());
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn pinterest_renews_an_access_token_refused_with_401() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    driver_at(&env, T0).refresh_now().await.unwrap();
    // The kept access token is revoked before it is due.
    fake.valid.lock().unwrap().clear();
    fake.clear();
    let driver = driver_at(&env, T0 + 10);
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}1")]);
    assert_eq!(
        fake.bearers(),
        [format!("{ISSUED_AT}1"), format!("{ISSUED_AT}2")]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn pinterest_auth_error_reaches_test_connection() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    // An access token Pinterest does not accept.
    let driver = driver_at(&token_env(&server.endpoint, &cache), T0);
    let err = driver.test_connection().await.unwrap_err();
    let text = err.to_string();
    assert!(text.contains("Pinterest (401)"), "{text}");
    assert!(text.contains("Authentication failed"), "{text}");
    assert_no_secret(&text);
    assert!(driver.source().denies_access(&err));
    // No renewal without a refresh token.
    assert!(fake.refreshes().is_empty());

    // A refused refresh token too.
    fake.refreshable.lock().unwrap().clear();
    let driver = driver_for(&server.endpoint, &cache);
    let err = driver.test_connection().await.unwrap_err();
    let text = err.to_string();
    assert!(text.contains("Pinterest"), "{text}");
    assert_no_secret(&text);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn pinterest_test_connection_succeeds() {
    let fake = Fake::new();
    fake.valid.lock().unwrap().insert(ACCESS.to_string());
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_at(&token_env(&server.endpoint, &cache), T0);
    driver.test_connection().await.unwrap();
    let first = fake.calls().remove(0);
    assert_eq!(first.path, "/v5/user_account");
    assert_eq!(first.bearer.as_deref(), Some(ACCESS));
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn pinterest_checks_each_entity_with_its_own_read() {
    let fake = Fake::new();
    fake.valid.lock().unwrap().insert(ACCESS.to_string());
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = token_env(&server.endpoint, &cache);
    env.insert(
        "CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS".into(),
        format!("{}, {}", ADS[0], ADS[1]),
    );
    let driver = driver_at(&env, T0);
    assert_eq!(driver.source().entities(), [ad(0), ad(1)]);
    driver.source().verify_entity(&ad(1)).await.unwrap();
    assert_eq!(fake.calls().last().unwrap().path, format!("/v5/ad_accounts/{}", ADS[1]));
    driver.source().verify_entity(&user()).await.unwrap();
    assert_eq!(fake.calls().last().unwrap().path, "/v5/user_account");

    // Configured ad accounts: only the user is found.
    fake.clear();
    let found = driver.source().discover_entities().await.unwrap();
    assert_eq!(found, [user()]);
    assert!(fake.calls_to("/v5/ad_accounts").is_empty());

    // The token is another user's: refused.
    *fake.me.lock().unwrap() = "555".to_string();
    let err = driver.source().verify_entity(&user()).await.unwrap_err();
    assert!(driver.source().denies_access(&err), "{err}");
    // An ad account the token cannot see (404): refused.
    let err = driver
        .source()
        .verify_entity("ad_account:549755880000")
        .await
        .unwrap_err();
    assert!(driver.source().denies_access(&err), "{err}");
    // An outage is no refusal.
    *fake.failing.lock().unwrap() = Some(ADS[0].to_string());
    let err = driver.source().verify_entity(&ad(0)).await.unwrap_err();
    assert!(!driver.source().denies_access(&err), "{err}");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn pinterest_a_token_without_the_user_scope_reads_the_ad_accounts() {
    let fake = Fake::new();
    fake.user_forbidden.store(true, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    let mut seen = driver.visible_entities();
    seen.sort();
    assert_eq!(seen, [ad(0), ad(1), ad(2)]);
    assert_eq!(count(&driver, "SELECT count(*) FROM pinterest.user_daily").await, 0);
    assert_eq!(count(&driver, "SELECT count(*) FROM pinterest.campaigns").await, 4);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn pinterest_a_failing_ad_account_keeps_its_rows_and_not_the_others() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    let before = count(
        &driver,
        &format!("SELECT count(*) FROM pinterest.campaign_daily WHERE ad_account_id = '{}'", ADS[0]),
    )
    .await;
    assert_eq!(before, 2 * 90);

    *fake.failing.lock().unwrap() = Some(ADS[0].to_string());
    fake.phase.store(1, Ordering::SeqCst);
    assert!(driver.refresh_now().await.is_err());
    // Its rows stay (an outage is no refusal); the other's are updated.
    assert_eq!(
        count(
            &driver,
            &format!("SELECT count(*) FROM pinterest.campaign_daily WHERE ad_account_id = '{}'", ADS[0]),
        )
        .await,
        before
    );
    assert_eq!(
        count(
            &driver,
            &format!(
                "SELECT impressions FROM pinterest.campaign_daily WHERE campaign_id = '6870021' \
                 AND date = DATE '{}'",
                ymd(day(2))
            ),
        )
        .await,
        fake.ad_impressions("6870021", day(2))
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn pinterest_errors_are_classified() {
    let cache = scratch_dir();
    let source = PinterestSource::new(config(&env_for("http://127.0.0.1:1", &cache)).unwrap());
    let err = |m: &str| DriverError::Connection {
        pool_name: "pinterest".into(),
        message: m.into(),
    };
    assert!(source.denies_access(&err("Pinterest (401): Authentication failed. (code 2)")));
    assert!(source.denies_access(&err("Pinterest (403): Not authorized (code 3)")));
    assert!(!source.denies_access(&err("Pinterest (429): Rate limit exceeded [rate limited]")));
    assert!(!source.denies_access(&err("Pinterest (500): oops")));
    assert!(pinterest_rate_limited(429, "{}"));
    assert!(!pinterest_rate_limited(403, r#"{"code":3,"message":"no"}"#));
    assert_eq!(
        pinterest_message(r#"{"code": 2, "message": "Authentication failed."}"#),
        "Authentication failed. (code 2)"
    );
}

#[tokio::test]
async fn pinterest_rate_limits_are_retried_and_marked() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let server = MockServer::start(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
        pin_error(429, 8, "Rate limit exceeded")
    })
    .await;
    let cache = scratch_dir();
    let driver = driver_at(&token_env(&server.endpoint, &cache), T0);
    let err = driver.test_connection().await.unwrap_err();
    assert!(err.to_string().contains(crate::api::http::LIMITED_MARK), "{err}");
    assert!(!driver.source().denies_access(&err));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn pinterest_config_checks_its_settings() {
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
    assert!(c.ad_account_ids.is_empty());
    assert!(c.uses_refresh_token());
    assert_eq!(c.api_url, "http://127.0.0.1:1");
    // The refresh grant needs its three settings; or an access token.
    let err = with(&[("CUBEJS_DB_PINTEREST_CLIENT_SECRET", None)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_PINTEREST_CLIENT_SECRET"), "{err}");
    assert_no_secret(&err);
    let none = with(&[
        ("CUBEJS_DB_PINTEREST_CLIENT_ID", None),
        ("CUBEJS_DB_PINTEREST_CLIENT_SECRET", None),
        ("CUBEJS_DB_PINTEREST_REFRESH_TOKEN", None),
    ])
    .unwrap_err()
    .to_string();
    assert!(none.contains("CUBEJS_DB_PINTEREST_ACCESS_TOKEN"), "{none}");
    let token = with(&[
        ("CUBEJS_DB_PINTEREST_CLIENT_ID", None),
        ("CUBEJS_DB_PINTEREST_CLIENT_SECRET", None),
        ("CUBEJS_DB_PINTEREST_REFRESH_TOKEN", None),
        ("CUBEJS_DB_PINTEREST_ACCESS_TOKEN", Some(ACCESS)),
    ])
    .unwrap();
    assert!(!token.uses_refresh_token());
    assert!(with(&[("CUBEJS_DB_PINTEREST_REFRESH_TOKEN", Some("a b"))]).is_err());
    assert!(with(&[("CUBEJS_DB_PINTEREST_DAYS", Some("0"))]).is_err());
    assert!(with(&[("CUBEJS_DB_PINTEREST_DAYS", Some("91"))]).is_err());
    assert_eq!(with(&[("CUBEJS_DB_PINTEREST_DAYS", Some("30"))]).unwrap().days, 30);
    assert!(with(&[("CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS", Some("12,x"))]).is_err());
    assert_eq!(
        with(&[("CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS", Some(" 12, 34,12 "))])
            .unwrap()
            .ad_account_ids,
        ["12", "34"]
    );
    // Another refresh token: another cache and secrets directory; the
    // same settings: the same.
    let other = with(&[("CUBEJS_DB_PINTEREST_REFRESH_TOKEN", Some("pinr.other"))]).unwrap();
    assert_ne!(other.cache_dir, c.cache_dir);
    assert_ne!(other.secrets_dir, c.secrets_dir);
    assert_eq!(with(&[]).unwrap().secrets_dir, c.secrets_dir);
    let unset = with(&[("CUBEJS_DB_PINTEREST_API_URL", None)]).unwrap();
    assert_eq!(unset.api_url, DEFAULT_API_URL);
    assert_eq!(DEFAULT_API_URL, "https://api.pinterest.com");
}

#[test]
fn pinterest_fingerprint_is_the_configured_credential() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let source = PinterestSource::new(config(&env).unwrap());
    let f = source.credential_fingerprint(&user());
    assert!(!f.is_empty());
    assert_eq!(f, source.credential_fingerprint(&ad(0)));
    assert_no_secret(&f);
    let mut other = env.clone();
    other.insert("CUBEJS_DB_PINTEREST_REFRESH_TOKEN".into(), "pinr.other".into());
    let source2 = PinterestSource::new(config(&other).unwrap());
    assert_ne!(f, source2.credential_fingerprint(&user()));
}

#[test]
fn pinterest_debug_hides_secrets() {
    let cache = scratch_dir();
    let config = config(&env_for("http://127.0.0.1:1", &cache)).unwrap();
    assert_no_secret(&format!("{config:?}"));
    assert_no_secret(&format!("{:?}", PinterestSource::new(config)));
}

#[tokio::test]
async fn the_factory_builds_pinterest() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("pinterest", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

/// Two drivers of the same settings (the running one and a
/// `test_connection` one): once one renews, Pinterest has spent the
/// refresh token the other holds in memory, so the other reads the kept
/// tokens before it renews and never sends the spent one.
#[tokio::test]
async fn pinterest_two_instances_do_not_strand_each_other() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    let running = driver_at(&env, T0);
    running.source().probe().await.unwrap();
    let checker = driver_at(&env, T0);
    checker.source().probe().await.unwrap();
    assert_eq!(fake.refreshes(), [REFRESH]);
    let rt1 = format!("{ISSUED_RT}1");

    // The running one renews (the refresh token rotates, the old one is
    // spent)...
    let t1 = T0 + EXPIRES_IN / 2;
    running.source().set_now(Some(t1));
    running.source().probe().await.unwrap();
    assert_eq!(fake.refreshes(), [REFRESH.to_string(), rt1.clone()]);
    // ...then the other, whose memory holds the spent refresh token: it
    // reads the kept tokens first and renews with the rotated one.
    let t2 = t1 + EXPIRES_IN / 2;
    checker.source().set_now(Some(t2));
    fake.clear();
    checker.source().probe().await.unwrap();
    assert!(!fake.refreshes().contains(&rt1), "{:?}", fake.refreshes());
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}2")]);
    assert_eq!(fake.bearers(), [format!("{ISSUED_AT}3")]);
    assert!(checker.source().last_renewal_error().is_none());
    // And the first one, in turn, takes the newest kept tokens.
    fake.clear();
    running.source().set_now(Some(t2 + 1));
    running.source().probe().await.unwrap();
    assert!(fake.refreshes().is_empty(), "{:?}", fake.refreshes());
    assert_eq!(fake.bearers(), [format!("{ISSUED_AT}3")]);
    let _ = std::fs::remove_dir_all(&cache);
}

/// A renewal refused while another process renewed: that process's kept
/// tokens are read again and used, as a success.
#[tokio::test]
async fn pinterest_a_refused_renewal_reads_the_kept_tokens_again() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    let driver = driver_at(&env, T0);
    driver.source().probe().await.unwrap();
    let path = driver.source().pinterest_config().secrets_dir.join(TOKEN_FILE);

    let (other_at, other_rt) = ("pina.issued-access-secret-other", "pinr.rotated-refresh-secret-other");
    fake.valid.lock().unwrap().insert(other_at.to_string());
    fake.refreshable.lock().unwrap().clear();
    fake.refreshable.lock().unwrap().insert(other_rt.to_string());
    let t1 = T0 + EXPIRES_IN / 2;
    let record = json!({
        "access_token": other_at,
        "refresh_token": other_rt,
        "renew_at": t1 + 100,
        "expires_at": t1 + 1000,
    });
    let file = path.clone();
    *fake.on_refused.lock().unwrap() = Some(Box::new(move || {
        std::fs::write(&file, record.to_string()).unwrap();
    }));
    fake.clear();
    driver.source().set_now(Some(t1));
    driver.source().probe().await.unwrap();
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}1")]);
    assert_eq!(fake.bearers(), [other_at.to_string()]);
    assert!(driver.source().last_renewal_error().is_none());

    // Due again: the other process's refresh token is the one sent.
    fake.clear();
    driver.source().set_now(Some(t1 + 100));
    driver.source().probe().await.unwrap();
    assert_eq!(fake.refreshes(), [other_rt.to_string()]);
    let _ = std::fs::remove_dir_all(&cache);
}

/// An access token past its expiry while the token endpoint is down (or
/// rate limited): never sent; the renewal's error is the answer, no
/// refusal, so the rows stay visible and the check is not forgotten.
#[tokio::test]
async fn pinterest_a_token_endpoint_outage_is_no_refusal() {
    for (status, limited) in [(503u16, false), (429, true)] {
        let fake = Fake::new();
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let env = env_for(&server.endpoint, &cache);
        let driver = driver_at(&env, T0);
        driver.refresh_now().await.unwrap();
        let path = driver.source().pinterest_config().secrets_dir.join(TOKEN_FILE);
        let kept_record: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(kept_record["expires_at"], json!(T0 + EXPIRES_IN));
        let n = "SELECT count(*) FROM pinterest.campaign_daily";
        let before = count(&driver, n).await;
        assert!(before > 0);
        let file = driver.entity_store(&ad(0)).parquet("campaign_daily");
        let raw = format!("SELECT count(*) FROM read_parquet('{}')", file.display());
        let raw_before = count(&driver, &raw).await;
        assert_eq!(raw_before, 2 * 90);

        // The access token has expired (Pinterest answers it 401) and the
        // token endpoint is down.
        fake.valid.lock().unwrap().clear();
        *fake.token_down.lock().unwrap() = Some(status);
        fake.phase.store(1, Ordering::SeqCst);
        fake.clear();
        let later = T0 + EXPIRES_IN + 10;
        driver.source().set_now(Some(later));
        let err = driver.refresh_now().await.unwrap_err();
        let text = err.to_string();
        assert!(!driver.source().denies_access(&err), "{text}");
        assert!(text.contains(&format!("({status})")), "{text}");
        assert_eq!(text.contains(crate::api::http::LIMITED_MARK), limited, "{text}");
        assert_no_secret(&text);
        // The expired token is not sent.
        assert!(fake.bearers().is_empty(), "{:?}", fake.bearers());
        let err = driver.source().verify_entity(&ad(0)).await.unwrap_err();
        assert!(!driver.source().denies_access(&err), "{err}");
        assert!(err.to_string().contains(&format!("({status})")), "{err}");
        // The engine's check (the user is discovered, so it fails the same
        // way) forgets nothing: the rows stay visible.
        if let Err(err) = driver.verify_now().await {
            assert!(!driver.source().denies_access(&err), "{err}");
        }
        assert_eq!(count(&driver, n).await, before);
        assert_eq!(count(&driver, &raw).await, raw_before);
        let again = driver_at(&env, later);
        assert_eq!(count(&again, n).await, before);
        assert_eq!(count(&again, &raw).await, raw_before);

        // Back: renewed with the kept refresh token, filled.
        *fake.token_down.lock().unwrap() = None;
        driver.refresh_now().await.unwrap();
        assert_eq!(fake.refreshes().last().unwrap(), &format!("{ISSUED_RT}1"));
        assert_eq!(
            count(
                &driver,
                &format!(
                    "SELECT impressions FROM pinterest.campaign_daily WHERE campaign_id = '6870021' \
                     AND date = DATE '{}'",
                    ymd(day(2))
                ),
            )
            .await,
            fake.ad_impressions("6870021", day(2))
        );
        let _ = std::fs::remove_dir_all(&cache);
    }
}

/// A token without `user_accounts:read` and no configured ad accounts:
/// the check lists one ad account instead of failing.
#[tokio::test]
async fn pinterest_test_connection_of_an_ads_only_token() {
    let fake = Fake::new();
    fake.user_forbidden.store(true, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.test_connection().await.unwrap();
    let listing = fake.calls_to("/v5/ad_accounts");
    assert_eq!(listing.len(), 1, "{listing:?}");
    assert_eq!(listing[0].query["page_size"], "1");
    let _ = std::fs::remove_dir_all(&cache);
}

/// A refresh token Pinterest refuses is a refusal of the credential: with
/// the access token expired, and with the access token revoked too (the
/// app's access taken away), the rows are hidden, views and raw files.
#[tokio::test]
async fn pinterest_a_refused_refresh_token_hides_the_rows() {
    for expired in [true, false] {
        let fake = Fake::new();
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let env = env_for(&server.endpoint, &cache);
        let driver = driver_at(&env, T0);
        driver.refresh_now().await.unwrap();
        let n = "SELECT count(*) FROM pinterest.campaign_daily";
        assert!(count(&driver, n).await > 0);
        let file = driver.entity_store(&ad(0)).parquet("campaign_daily");
        let raw = format!("SELECT count(*) FROM read_parquet('{}')", file.display());
        assert_eq!(count(&driver, &raw).await, 2 * 90);

        // Every token refused: data calls 401, the token endpoint 400.
        fake.valid.lock().unwrap().clear();
        fake.refreshable.lock().unwrap().clear();
        let at = if expired { T0 + EXPIRES_IN + 10 } else { T0 + 10 };
        driver.source().set_now(Some(at));
        let err = driver.refresh_now().await.unwrap_err();
        let text = err.to_string();
        assert!(driver.source().denies_access(&err), "expired {expired}: {text}");
        assert_no_secret(&text);
        let err = driver.source().verify_entity(&ad(0)).await.unwrap_err();
        assert!(driver.source().denies_access(&err), "expired {expired}: {err}");
        assert_eq!(count(&driver, n).await, 0, "expired {expired}");
        let raw_err = driver
            .query(&raw, &[], &QueryOptions::default())
            .await
            .expect_err(&raw)
            .to_string();
        assert!(
            raw_err.contains("Permission") || raw_err.contains("disabled"),
            "{raw_err}"
        );
        let again = driver_at(&env, at);
        assert_eq!(count(&again, n).await, 0, "expired {expired}");
        let _ = std::fs::remove_dir_all(&cache);
    }
}

/// A fresher kept token taken before renewing clears the last renewal's
/// error, as one taken after a failed renewal does.
#[tokio::test]
async fn pinterest_a_kept_token_taken_before_renewing_clears_the_error() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    let driver = driver_at(&env, T0);
    driver.source().probe().await.unwrap();
    let path = driver.source().pinterest_config().secrets_dir.join(TOKEN_FILE);

    // Due, and the token endpoint is down: the renewal's error is kept.
    let t1 = T0 + EXPIRES_IN / 2;
    *fake.token_down.lock().unwrap() = Some(503);
    driver.source().set_now(Some(t1));
    driver.source().probe().await.unwrap();
    assert!(driver.source().last_renewal_error().is_some());

    // Another process renewed: its tokens are taken at the next refresh,
    // before any renewal, and the error is gone.
    let other = "pina.issued-access-secret-other";
    fake.valid.lock().unwrap().insert(other.to_string());
    let record = json!({
        "access_token": other,
        "refresh_token": "pinr.rotated-refresh-secret-other",
        "renew_at": t1 + 100,
        "expires_at": t1 + 1000,
    });
    std::fs::write(&path, record.to_string()).unwrap();
    driver.source().begin_refresh();
    fake.clear();
    driver.source().probe().await.unwrap();
    assert!(fake.refreshes().is_empty(), "{:?}", fake.refreshes());
    assert_eq!(fake.bearers(), [other.to_string()]);
    assert!(driver.source().last_renewal_error().is_none());
    let _ = std::fs::remove_dir_all(&cache);
}
