//! `gbp` against an in-process fake of Google's token endpoint and the
//! Business Profile APIs (Account Management, Business Information,
//! Performance and My Business v4 reviews), all served at one base URL.
//! Nothing here calls Google.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use super::*;
use crate::api::ApiDriver;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::driver::Driver;
use crate::types::QueryOptions;

const CLIENT_ID: &str = "123-abc.apps.googleusercontent.com";
const CLIENT_SECRET: &str = "GOCSPX-gbp-client-secret";
const REFRESH_TOKEN: &str = "1//gbp-refresh-secret-token";
const ACCESS_TOKEN: &str = "ya29.fake-gbp-token";

/// Accounts 101 (locations 1001, 1002, 1003, one per page), 102 (2004)
/// and 103 (none), one account per page of `accounts.list`.
const ACCOUNTS: [&str; 3] = ["101", "102", "103"];
const L1: &str = "1001";
const L2: &str = "1002";
const L3: &str = "1003";
const L4: &str = "2004";
const STARS: [&str; 3] = ["ONE", "FOUR", "FIVE"];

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
        "cube-gbp-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "gbp".to_string()),
        ("CUBEJS_DB_GBP_CLIENT_ID", CLIENT_ID.to_string()),
        ("CUBEJS_DB_GBP_CLIENT_SECRET", CLIENT_SECRET.to_string()),
        ("CUBEJS_DB_GBP_REFRESH_TOKEN", REFRESH_TOKEN.to_string()),
        ("CUBEJS_DB_GBP_DAYS", "60".to_string()),
        ("CUBEJS_DB_GBP_API_URL", endpoint.to_string()),
        ("CUBEJS_DB_GOOGLE_TOKEN_URL", format!("{endpoint}/token")),
        ("CUBEJS_API_CACHE_DIR", cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn config(env: &HashMap<String, String>) -> Result<GbpConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    GbpConfig::from_env_source(driver, env)
}

fn driver_of(env: &HashMap<String, String>) -> ApiDriver<GbpSource> {
    let source = GbpSource::new(config(env).unwrap());
    source.set_today(Some(today()));
    ApiDriver::idle(source).unwrap()
}

fn driver_for(endpoint: &str, cache: &Path) -> ApiDriver<GbpSource> {
    driver_of(&env_for(endpoint, cache))
}

/// The query pairs of a request target, decoded.
fn query_of(target: &str) -> Vec<(String, String)> {
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}

fn param(query: &[(String, String)], name: &str) -> Option<String> {
    query
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
}

fn date_param(query: &[(String, String)], prefix: &str) -> NaiveDate {
    let part = |p: &str| {
        param(query, &format!("{prefix}.{p}"))
            .unwrap_or_else(|| panic!("no {prefix}.{p} in {query:?}"))
            .parse::<u32>()
            .unwrap()
    };
    let d = if prefix.contains("month") && !prefix.contains("date") {
        1
    } else {
        part("day")
    };
    NaiveDate::from_ymd_opt(part("year") as i32, part("month"), d).unwrap()
}

/// The page index a `pageToken` names (`p1`, `p2`…); 0 without one.
fn page_of(query: &[(String, String)]) -> usize {
    param(query, "pageToken")
        .and_then(|t| t.strip_prefix('p').and_then(|n| n.parse().ok()))
        .unwrap_or(0)
}

/// A page of `items`, one element per page, with the next page's token.
fn paged(key: &str, items: Vec<Value>, page: usize) -> Value {
    let mut out = json!({ key: items.get(page).cloned().into_iter().collect::<Vec<_>>() });
    if page + 1 < items.len() {
        out["nextPageToken"] = json!(format!("p{}", page + 1));
    }
    out
}

/// The fake APIs. Each location has data on every day but the 13th of each
/// month (no datedValue at all), `CALL_CLICKS` = the day of the month,
/// `WEBSITE_CLICKS` with no value (zero) on even days, and no
/// `BUSINESS_BOOKINGS` series at all.
struct Fake {
    /// 0: first values; 1: changed ones (calls + 100).
    phase: AtomicUsize,
    /// Location or account id → the status and body every call naming it gets.
    fail: Mutex<HashMap<String, (u16, Value)>>,
    /// Paths (without query) of every call but the token's, with the query.
    calls: Mutex<Vec<(String, Vec<(String, String)>)>>,
    /// The second page of reviews names itself as the next one.
    looping_reviews: std::sync::atomic::AtomicBool,
}

const DENIED: fn() -> Value = || {
    json!({"error": {"code": 403, "status": "PERMISSION_DENIED",
        "message": "The caller does not have permission"}})
};

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: AtomicUsize::new(0),
            fail: Mutex::new(HashMap::new()),
            calls: Mutex::new(Vec::new()),
            looping_reviews: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn fail(&self, id: &str, status: u16, body: Value) {
        self.fail
            .lock()
            .unwrap()
            .insert(id.to_string(), (status, body));
    }

    fn heal(&self, id: &str) {
        self.fail.lock().unwrap().remove(id);
    }

    fn calls(&self) -> Vec<(String, Vec<(String, String)>)> {
        self.calls.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }

    fn locations_of(account: &str) -> Vec<&'static str> {
        match account {
            "101" => vec![L1, L2, L3],
            "102" => vec![L4],
            _ => vec![],
        }
    }

    fn location(id: &str) -> Value {
        json!({
            "name": format!("locations/{id}"),
            "title": format!("Store {id}"),
            "storefrontAddress": {
                "regionCode": "BR",
                "postalCode": "01310-100",
                "administrativeArea": "SP",
                "locality": "São Paulo",
                "addressLines": ["Av. Paulista, 1000", "Sala 1"]
            },
            "categories": {"primaryCategory": {"name": "categories/gcid:pizza_restaurant", "displayName": "Pizza restaurant"}},
            "phoneNumbers": {"primaryPhone": "+55 11 5555-0000"},
            "websiteUri": format!("https://example.com/{id}"),
            "metadata": {"placeId": format!("place-{id}"), "mapsUri": format!("https://maps.google.com/?cid={id}")}
        })
    }

    fn daily(&self, location: &str, start: NaiveDate, end: NaiveDate) -> Value {
        let bump = if self.phase.load(Ordering::SeqCst) > 0 {
            100
        } else {
            0
        };
        let mut series = Vec::new();
        for metric in [
            "BUSINESS_IMPRESSIONS_DESKTOP_MAPS",
            "BUSINESS_IMPRESSIONS_DESKTOP_SEARCH",
            "BUSINESS_IMPRESSIONS_MOBILE_MAPS",
            "BUSINESS_IMPRESSIONS_MOBILE_SEARCH",
            "BUSINESS_DIRECTION_REQUESTS",
            "CALL_CLICKS",
            "WEBSITE_CLICKS",
            "MESSAGING_CLICKS",
            "BUSINESS_FOOD_MENU_CLICKS",
        ] {
            let mut values = Vec::new();
            let mut d = start;
            while d <= end {
                if d.day() != 13 {
                    let date = json!({"year": d.year(), "month": d.month(), "day": d.day()});
                    let value = match metric {
                        "CALL_CLICKS" => Some((d.day() as i64 + bump).to_string()),
                        "WEBSITE_CLICKS" if d.day() % 2 == 0 => None,
                        "WEBSITE_CLICKS" => Some("3".to_string()),
                        _ => Some(format!("{}", location.len() + 10)),
                    };
                    values.push(match value {
                        Some(v) => json!({"date": date, "value": v}),
                        None => json!({"date": date}),
                    });
                }
                d += chrono::Duration::days(1);
            }
            series.push(json!({"dailyMetric": metric, "timeSeries": {"datedValues": values}}));
        }
        json!({"multiDailyMetricTimeSeries": [{"dailyMetricTimeSeries": series}]})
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
        assert_eq!(request.method, "GET", "{}", request.target);
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {ACCESS_TOKEN}").as_str())
        );
        let path = request
            .target
            .split('?')
            .next()
            .unwrap()
            .replace("%3A", ":");
        let query = query_of(&request.target);
        self.calls
            .lock()
            .unwrap()
            .push((path.clone(), query.clone()));
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        for part in &parts {
            let id = part.split(':').next().unwrap();
            if let Some((status, body)) = self.fail.lock().unwrap().get(id) {
                return MockResponse::json(*status, "application/json", body.clone());
            }
        }
        let ok = |v: Value| MockResponse::json(200, "application/json", v);
        match parts.as_slice() {
            ["v1", "accounts"] => {
                let accounts = ACCOUNTS
                    .iter()
                    .map(|a| json!({"name": format!("accounts/{a}"), "accountName": format!("Account {a}"), "type": "LOCATION_GROUP"}))
                    .collect();
                ok(paged("accounts", accounts, page_of(&query)))
            }
            ["v1", "accounts", a] => {
                ok(json!({"name": format!("accounts/{a}"), "accountName": "A"}))
            }
            ["v1", "accounts", a, "locations"] => {
                assert!(param(&query, "readMask").is_some(), "a readMask");
                let locations = Self::locations_of(a)
                    .into_iter()
                    .map(Self::location)
                    .collect();
                ok(paged("locations", locations, page_of(&query)))
            }
            ["v1", "locations", l] if !l.contains(':') => {
                assert!(param(&query, "readMask").is_some());
                ok(json!({"name": format!("locations/{l}")}))
            }
            ["v1", "locations", lm] if lm.ends_with(":fetchMultiDailyMetricsTimeSeries") => {
                let l = lm.split(':').next().unwrap();
                let start = date_param(&query, "dailyRange.start_date");
                let end = date_param(&query, "dailyRange.end_date");
                assert!(start <= end);
                ok(self.daily(l, start, end))
            }
            ["v1", "locations", _l, "searchkeywords", "impressions", "monthly"] => {
                let start = date_param(&query, "monthlyRange.start_month");
                let end = date_param(&query, "monthlyRange.end_month");
                assert_eq!(start, end, "one month per call");
                let bump = if self.phase.load(Ordering::SeqCst) > 0 {
                    100
                } else {
                    0
                };
                let items = vec![
                    json!({"searchKeyword": "pizza", "insightsValue": {"value": format!("{}", start.month() as i64 * 10 + bump)}}),
                    json!({"searchKeyword": "pizza near me", "insightsValue": {"threshold": "15"}}),
                ];
                ok(paged("searchKeywordsCounts", items, page_of(&query)))
            }
            ["v4", "accounts", _a, "locations", l, "reviews"] => {
                let reviews: Vec<Value> = (1..=3)
                    .map(|n| {
                        let mut r = json!({
                            "name": format!("accounts/x/locations/{l}/reviews/r{l}-{n}"),
                            "reviewId": format!("r{l}-{n}"),
                            "reviewer": {"displayName": "Someone", "isAnonymous": false},
                            "starRating": STARS[n - 1],
                            "comment": format!("comment {n}"),
                            "createTime": "2026-05-01T12:30:00.123456Z",
                            "updateTime": "2026-05-02T08:00:00Z"
                        });
                        if n == 3 {
                            r["reviewReply"] =
                                json!({"comment": "Thanks!", "updateTime": "2026-05-03T09:15:00Z"});
                        }
                        r
                    })
                    .collect();
                let mut page = paged("reviews", reviews, page_of(&query));
                if self.looping_reviews.load(Ordering::SeqCst) && page_of(&query) == 1 {
                    page["nextPageToken"] = json!("p1");
                }
                page["averageRating"] = json!(3.3);
                page["totalReviewCount"] = json!(3);
                ok(page)
            }
            _ => MockResponse::json(
                404,
                "application/json",
                json!({"error": {"code": 404, "status": "NOT_FOUND", "message": format!("no {path}")}}),
            ),
        }
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

async fn rows(driver: &ApiDriver<GbpSource>, sql: &str) -> Vec<Vec<Value>> {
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

async fn count(driver: &ApiDriver<GbpSource>, sql: &str) -> i64 {
    as_i64(&rows(driver, sql).await[0][0])
}

fn assert_no_secret(text: &str) {
    for secret in [CLIENT_SECRET, REFRESH_TOKEN, ACCESS_TOKEN] {
        assert!(!text.contains(secret), "{text}");
    }
}

fn text(v: &Value) -> String {
    v.as_str()
        .map(str::to_string)
        .unwrap_or_else(|| v.to_string())
}

/// (location_id, count) of `table`.
async fn by_location(driver: &ApiDriver<GbpSource>, table: &str) -> Vec<(String, i64)> {
    rows(
        driver,
        &format!("SELECT location_id, count(*) FROM gbp.{table} GROUP BY 1 ORDER BY 1"),
    )
    .await
    .iter()
    .map(|r| (text(&r[0]), as_i64(&r[1])))
    .collect()
}

/// Days from `from` to `to` but the 13ths.
fn days_with_data(from: NaiveDate, to: NaiveDate) -> i64 {
    let mut n = 0;
    let mut d = from;
    while d <= to {
        if d.day() != 13 {
            n += 1;
        }
        d += chrono::Duration::days(1);
    }
    n
}

/// The daily windows asked for `location`, in order.
fn daily_windows(fake: &Fake, location: &str) -> Vec<(NaiveDate, NaiveDate)> {
    fake.calls()
        .iter()
        .filter(|(p, _)| p == &format!("/v1/locations/{location}:fetchMultiDailyMetricsTimeSeries"))
        .map(|(_, q)| {
            (
                date_param(q, "dailyRange.start_date"),
                date_param(q, "dailyRange.end_date"),
            )
        })
        .collect()
}

#[tokio::test]
async fn gbp_discovers_accounts_and_locations_over_pages() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    // Three pages of accounts, three of account 101's locations.
    let calls = fake.calls();
    let tokens = |path: &str| -> Vec<Option<String>> {
        calls
            .iter()
            .filter(|(p, _)| p == path)
            .map(|(_, q)| param(q, "pageToken"))
            .collect()
    };
    assert_eq!(
        tokens("/v1/accounts"),
        vec![None, Some("p1".into()), Some("p2".into())],
        "accounts are listed once per refresh, every page"
    );
    assert_eq!(
        tokens("/v1/accounts/101/locations"),
        vec![None, Some("p1".into()), Some("p2".into())]
    );
    assert_eq!(tokens("/v1/accounts/102/locations"), vec![None]);
    assert_eq!(tokens("/v1/accounts/103/locations"), vec![None]);

    let mut entities = driver.visible_entities();
    entities.sort();
    assert_eq!(
        entities,
        vec![
            format!("locations/{L1}"),
            format!("locations/{L2}"),
            format!("locations/{L3}"),
            format!("locations/{L4}"),
        ]
    );
    let locations = rows(
        &driver,
        "SELECT location_id, account_id, title, address, locality, administrative_area, \
         postal_code, region_code, primary_category, primary_category_id, phone, website, \
         place_id, maps_uri FROM gbp.locations ORDER BY 1",
    )
    .await;
    assert_eq!(locations.len(), 4, "each location once: {locations:?}");
    let ids: Vec<(String, String)> = locations
        .iter()
        .map(|r| (text(&r[0]), text(&r[1])))
        .collect();
    assert_eq!(
        ids,
        vec![
            (L1.into(), "101".into()),
            (L2.into(), "101".into()),
            (L3.into(), "101".into()),
            (L4.into(), "102".into()),
        ]
    );
    let first: Vec<String> = locations[0].iter().map(text).collect();
    assert_eq!(
        first,
        vec![
            L1,
            "101",
            "Store 1001",
            "Av. Paulista, 1000, Sala 1",
            "São Paulo",
            "SP",
            "01310-100",
            "BR",
            "Pizza restaurant",
            "categories/gcid:pizza_restaurant",
            "+55 11 5555-0000",
            "https://example.com/1001",
            "place-1001",
            "https://maps.google.com/?cid=1001",
        ]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn gbp_daily_metrics_one_column_each_and_refetch_7_days() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_GBP_LOCATION_IDS".into(), L1.into());
    let driver = driver_of(&env);
    driver.refresh_now().await.unwrap();

    // 60 days back to yesterday, every daily metric asked for.
    let windows = daily_windows(&fake, L1);
    assert_eq!(windows, vec![(day(60), day(1))]);
    let (_, query) = fake
        .calls()
        .into_iter()
        .find(|(p, _)| p.ends_with(":fetchMultiDailyMetricsTimeSeries"))
        .unwrap();
    let metrics: BTreeSet<String> = query
        .iter()
        .filter(|(k, _)| k == "dailyMetrics")
        .map(|(_, v)| v.clone())
        .collect();
    let expected: BTreeSet<String> = [
        "BUSINESS_IMPRESSIONS_DESKTOP_MAPS",
        "BUSINESS_IMPRESSIONS_DESKTOP_SEARCH",
        "BUSINESS_IMPRESSIONS_MOBILE_MAPS",
        "BUSINESS_IMPRESSIONS_MOBILE_SEARCH",
        "BUSINESS_DIRECTION_REQUESTS",
        "CALL_CLICKS",
        "WEBSITE_CLICKS",
        "MESSAGING_CLICKS",
        "BUSINESS_BOOKINGS",
        "BUSINESS_FOOD_MENU_CLICKS",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(metrics, expected);

    // A row per day with data (no row for the 13ths), each metric a column.
    let n = days_with_data(day(60), day(1));
    assert_eq!(
        by_location(&driver, "location_daily").await,
        vec![(L1.into(), n)]
    );
    let cols: Vec<String> = driver
        .source()
        .columns("location_daily")
        .iter()
        .map(|(c, _)| c.to_string())
        .collect();
    assert_eq!(
        cols,
        vec![
            "date",
            "location_id",
            "business_impressions_desktop_maps",
            "business_impressions_desktop_search",
            "business_impressions_mobile_maps",
            "business_impressions_mobile_search",
            "business_direction_requests",
            "call_clicks",
            "website_clicks",
            "messaging_clicks",
            "business_bookings",
            "business_food_menu_clicks",
        ]
    );
    let d = NaiveDate::from_ymd_opt(2026, 6, 10).unwrap();
    let row = &rows(
        &driver,
        &format!(
            "SELECT call_clicks, website_clicks, business_bookings, business_impressions_mobile_maps \
             FROM gbp.location_daily WHERE date = DATE '{}'",
            ymd(d)
        ),
    )
    .await[0];
    assert_eq!(as_i64(&row[0]), 10);
    assert_eq!(as_i64(&row[1]), 0, "a dated value without value is zero");
    assert!(
        row[2].is_null(),
        "a metric Google did not return is null, not 0"
    );
    assert_eq!(as_i64(&row[3]), 14);
    let thirteenth = count(
        &driver,
        "SELECT count(*) FROM gbp.location_daily WHERE date = DATE '2026-06-13'",
    )
    .await;
    assert_eq!(thirteenth, 0, "no fake zero row for a day without data");

    // Next refresh: from the newest date stored − 7, rows replaced.
    fake.clear();
    fake.phase.store(1, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    assert_eq!(daily_windows(&fake, L1), vec![(day(8), day(1))]);
    assert_eq!(
        by_location(&driver, "location_daily").await,
        vec![(L1.into(), n)]
    );
    let calls = |d: NaiveDate| {
        let driver = &driver;
        async move {
            as_i64(
                &rows(
                    driver,
                    &format!(
                        "SELECT call_clicks FROM gbp.location_daily WHERE date = DATE '{}'",
                        ymd(d)
                    ),
                )
                .await[0][0],
            )
        }
    };
    assert_eq!(calls(day(5)).await, day(5).day() as i64 + 100, "re-read");
    assert_eq!(calls(day(20)).await, day(20).day() as i64, "kept");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn gbp_long_history_is_read_in_chunks() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_GBP_LOCATION_IDS".into(), L1.into());
    env.remove("CUBEJS_DB_GBP_DAYS");
    let driver = driver_of(&env);
    driver.refresh_now().await.unwrap();
    let windows = daily_windows(&fake, L1);
    assert_eq!(windows.first().unwrap().0, day(540));
    assert_eq!(windows.last().unwrap().1, day(1));
    for pair in windows.windows(2) {
        assert_eq!(
            pair[0].1 + chrono::Duration::days(1),
            pair[1].0,
            "{windows:?}"
        );
    }
    assert!(windows.len() > 1);
    assert_eq!(
        by_location(&driver, "location_daily").await,
        vec![(L1.into(), days_with_data(day(540), day(1)))]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn gbp_search_keywords_monthly_one_month_per_call_every_page() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_GBP_LOCATION_IDS".into(), L1.into());
    let driver = driver_of(&env);
    driver.refresh_now().await.unwrap();

    // 60 days before 2026-06-15 is in April; May is the last whole month.
    let months: Vec<(NaiveDate, Option<String>)> = fake
        .calls()
        .iter()
        .filter(|(p, _)| p.ends_with("/searchkeywords/impressions/monthly"))
        .map(|(_, q)| {
            (
                date_param(q, "monthlyRange.start_month"),
                param(q, "pageToken"),
            )
        })
        .collect();
    let april = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let may = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
    assert_eq!(
        months,
        vec![
            (april, None),
            (april, Some("p1".into())),
            (may, None),
            (may, Some("p1".into()))
        ]
    );
    let got = rows(
        &driver,
        "SELECT CAST(month AS VARCHAR), location_id, keyword, impressions, impressions_threshold \
         FROM gbp.search_keywords_monthly ORDER BY 1, 3",
    )
    .await;
    let got: Vec<Vec<String>> = got.iter().map(|r| r.iter().map(text).collect()).collect();
    assert_eq!(
        got,
        vec![
            vec!["2026-04-01", L1, "pizza", "40", "null"],
            vec!["2026-04-01", L1, "pizza near me", "null", "15"],
            vec!["2026-05-01", L1, "pizza", "50", "null"],
            vec!["2026-05-01", L1, "pizza near me", "null", "15"],
        ]
    );

    // Again: the newest month stored is read again, the older one kept.
    fake.clear();
    fake.phase.store(1, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    let again: BTreeSet<NaiveDate> = fake
        .calls()
        .iter()
        .filter(|(p, _)| p.ends_with("/searchkeywords/impressions/monthly"))
        .map(|(_, q)| date_param(q, "monthlyRange.start_month"))
        .collect();
    assert_eq!(again, BTreeSet::from([may]));
    let pizza = rows(
        &driver,
        "SELECT CAST(month AS VARCHAR), impressions FROM gbp.search_keywords_monthly \
         WHERE keyword = 'pizza' ORDER BY 1",
    )
    .await;
    assert_eq!(as_i64(&pizza[0][1]), 40);
    assert_eq!(as_i64(&pizza[1][1]), 150);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn gbp_reviews_every_page_with_their_reply() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert(
        "CUBEJS_DB_GBP_LOCATION_IDS".into(),
        format!("{L1},locations/{L4}"),
    );
    let driver = driver_of(&env);
    driver.refresh_now().await.unwrap();

    // The account of each location comes from the listing.
    let review_paths: Vec<(String, Option<String>)> = fake
        .calls()
        .iter()
        .filter(|(p, _)| p.ends_with("/reviews"))
        .map(|(p, q)| (p.clone(), param(q, "pageToken")))
        .collect();
    assert_eq!(
        review_paths,
        vec![
            (format!("/v4/accounts/101/locations/{L1}/reviews"), None),
            (
                format!("/v4/accounts/101/locations/{L1}/reviews"),
                Some("p1".into())
            ),
            (
                format!("/v4/accounts/101/locations/{L1}/reviews"),
                Some("p2".into())
            ),
            (format!("/v4/accounts/102/locations/{L4}/reviews"), None),
            (
                format!("/v4/accounts/102/locations/{L4}/reviews"),
                Some("p1".into())
            ),
            (
                format!("/v4/accounts/102/locations/{L4}/reviews"),
                Some("p2".into())
            ),
        ]
    );
    assert_eq!(
        by_location(&driver, "reviews").await,
        vec![(L1.into(), 3), (L4.into(), 3)]
    );
    let got = rows(
        &driver,
        &format!(
            "SELECT review_id, star_rating, comment, CAST(create_time AS VARCHAR), \
             CAST(update_time AS VARCHAR), reply_comment, CAST(reply_update_time AS VARCHAR) \
             FROM gbp.reviews WHERE location_id = '{L1}' ORDER BY 1"
        ),
    )
    .await;
    let got: Vec<Vec<String>> = got.iter().map(|r| r.iter().map(text).collect()).collect();
    assert_eq!(got[0][0], "r1001-1");
    assert_eq!(got[0][1], "1");
    assert_eq!(got[1][1], "4");
    assert_eq!(got[2][1], "5");
    assert_eq!(got[0][2], "comment 1");
    assert!(got[0][3].starts_with("2026-05-01 12:30:00"), "{:?}", got[0]);
    assert_eq!(got[0][4], "2026-05-02 08:00:00");
    assert_eq!(got[0][5], "null");
    assert_eq!(got[2][5], "Thanks!");
    assert_eq!(got[2][6], "2026-05-03 09:15:00");
    // Only the configured locations are entities; the others are not read.
    assert!(!fake
        .calls()
        .iter()
        .any(|(p, _)| p.contains(L2) || p.contains(L3)));
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn gbp_one_failing_location_keeps_the_others() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_GBP_LOCATION_IDS".into(), format!("{L1},{L2}"));
    let driver = driver_of(&env);
    driver.refresh_now().await.unwrap();
    let n = days_with_data(day(60), day(1));
    assert_eq!(
        by_location(&driver, "location_daily").await,
        vec![(L1.into(), n), (L2.into(), n)]
    );

    // L2 fails (Google cannot answer): its rows stay, L1's are updated.
    let internal = json!({"error": {"code": 500, "status": "INTERNAL", "message": "Internal error encountered."}});
    fake.fail(L2, 500, internal);
    fake.phase.store(1, Ordering::SeqCst);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains(L2), "{err}");
    assert!(err.contains("Internal error"), "{err}");
    assert_no_secret(&err);
    assert_eq!(
        by_location(&driver, "location_daily").await,
        vec![(L1.into(), n), (L2.into(), n)]
    );
    for table in ["locations", "reviews"] {
        let got = by_location(&driver, table).await;
        assert_eq!(got.len(), 2, "{table}: {got:?}");
    }
    let calls_of = |l: &str| {
        let driver = &driver;
        let l = l.to_string();
        async move {
            as_i64(
                &rows(
                    driver,
                    &format!(
                        "SELECT call_clicks FROM gbp.location_daily WHERE location_id = '{l}' \
                         AND date = DATE '{}'",
                        ymd(day(3))
                    ),
                )
                .await[0][0],
            )
        }
    };
    assert_eq!(calls_of(L1).await, day(3).day() as i64 + 100);
    assert_eq!(calls_of(L2).await, day(3).day() as i64);

    // Healed: read again from its own newest date.
    fake.heal(L2);
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(calls_of(L2).await, day(3).day() as i64 + 100);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn gbp_permission_denied_reaches_test_connection() {
    let fake = Fake::new();
    for a in ACCOUNTS {
        fake.fail(a, 403, DENIED());
    }
    fake.fail("accounts", 403, DENIED());
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("Google Business Profile (403)"), "{err}");
    assert!(err.contains("PERMISSION_DENIED"), "{err}");
    assert!(err.contains("does not have permission"), "{err}");
    assert_no_secret(&err);
    assert_eq!(fake.calls().len(), 1, "not retried");

    // A configured location refused: named.
    let fake = Fake::new();
    fake.fail(L1, 403, DENIED());
    let server = serve(fake.clone()).await;
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_GBP_LOCATION_IDS".into(), L1.into());
    let driver = driver_of(&env);
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("(403)"), "{err}");
    assert!(err.contains(L1), "{err}");
    assert_no_secret(&err);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn gbp_test_connection_succeeds() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_GBP_LOCATION_IDS".into(), format!("{L1},{L4}"));
    let driver = driver_of(&env);
    driver.test_connection().await.unwrap();
    let paths: Vec<String> = fake.calls().into_iter().map(|(p, _)| p).collect();
    assert!(paths.contains(&format!("/v1/locations/{L1}")), "{paths:?}");
    assert!(paths.contains(&format!("/v1/locations/{L4}")), "{paths:?}");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn gbp_rate_limits_are_retried() {
    let limited = Arc::new(AtomicUsize::new(2));
    let fake = Fake::new();
    let server = {
        let fake = fake.clone();
        let limited = limited.clone();
        MockServer::start(move |request| {
            if request.target != "/token"
                && limited
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
            {
                return MockResponse::json(
                    429,
                    "application/json",
                    json!({"error": {"code": 429, "status": "RESOURCE_EXHAUSTED",
                        "message": "Quota exceeded for quota metric 'Requests' and limit 'Requests per minute'"}}),
                );
            }
            fake.answer(request)
        })
        .await
    };
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.test_connection().await.unwrap();
    assert_eq!(limited.load(Ordering::SeqCst), 0);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn gbp_config_checks_its_settings() {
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
    assert!(ok.account_ids.is_empty());
    assert!(ok.location_ids.is_empty());
    assert_eq!(ok.days, 60);
    assert!(ok.cache_dir.starts_with(&cache));
    for url in [
        &ok.account_url,
        &ok.info_url,
        &ok.performance_url,
        &ok.reviews_url,
    ] {
        assert_eq!(url, "http://127.0.0.1:1");
    }
    let defaults = with(&[
        ("CUBEJS_DB_GBP_API_URL", None),
        ("CUBEJS_DB_GBP_DAYS", None),
    ])
    .unwrap();
    assert_eq!(defaults.days, 540);
    assert_eq!(
        defaults.account_url,
        "https://mybusinessaccountmanagement.googleapis.com"
    );
    assert_eq!(
        defaults.info_url,
        "https://mybusinessbusinessinformation.googleapis.com"
    );
    assert_eq!(
        defaults.performance_url,
        "https://businessprofileperformance.googleapis.com"
    );
    assert_eq!(defaults.reviews_url, "https://mybusiness.googleapis.com");

    for var in [
        "CUBEJS_DB_GBP_CLIENT_ID",
        "CUBEJS_DB_GBP_CLIENT_SECRET",
        "CUBEJS_DB_GBP_REFRESH_TOKEN",
    ] {
        let err = with(&[(var, None)]).unwrap_err().to_string();
        assert!(err.contains(var), "{var}: {err}");
    }
    let ids = with(&[
        ("CUBEJS_DB_GBP_ACCOUNT_IDS", Some("accounts/101, 102,101")),
        (
            "CUBEJS_DB_GBP_LOCATION_IDS",
            Some("locations/1001,1002 ,1001"),
        ),
    ])
    .unwrap();
    assert_eq!(ids.account_ids, vec!["101".to_string(), "102".to_string()]);
    assert_eq!(ids.location_ids, vec![L1.to_string(), L2.to_string()]);
    for (var, bad) in [
        ("CUBEJS_DB_GBP_ACCOUNT_IDS", "abc"),
        ("CUBEJS_DB_GBP_LOCATION_IDS", "accounts/1/locations/2"),
    ] {
        let err = with(&[(var, Some(bad))]).unwrap_err().to_string();
        assert!(err.contains(var) && err.contains(bad), "{err}");
    }
    for bad in ["0", "541", "x"] {
        let err = with(&[("CUBEJS_DB_GBP_DAYS", Some(bad))])
            .unwrap_err()
            .to_string();
        assert!(err.contains("CUBEJS_DB_GBP_DAYS"), "{err}");
    }

    // The cache belongs to the credentials and the ids.
    assert_eq!(with(&[]).unwrap().cache_dir, ok.cache_dir);
    for (var, value) in [
        ("CUBEJS_DB_GBP_REFRESH_TOKEN", "1//other"),
        (
            "CUBEJS_DB_GBP_CLIENT_ID",
            "other.apps.googleusercontent.com",
        ),
        ("CUBEJS_DB_GBP_LOCATION_IDS", "1001"),
        ("CUBEJS_DB_GBP_ACCOUNT_IDS", "101"),
    ] {
        assert_ne!(
            with(&[(var, Some(value))]).unwrap().cache_dir,
            ok.cache_dir,
            "{var}"
        );
    }

    // A named data source reads its own variables.
    let mut named = base.clone();
    named.insert("CUBEJS_DATASOURCES".into(), "default,maps".into());
    for (k, v) in [
        ("CLIENT_ID", CLIENT_ID),
        ("CLIENT_SECRET", CLIENT_SECRET),
        ("REFRESH_TOKEN", REFRESH_TOKEN),
        ("LOCATION_IDS", "777"),
    ] {
        named.insert(format!("CUBEJS_DS_MAPS_DB_GBP_{k}"), v.to_string());
    }
    let driver = DriverConfig::from_env_source(&named, Some("maps"), false).unwrap();
    let maps = GbpConfig::from_env_source(driver, &named).unwrap();
    assert_eq!(maps.location_ids, vec!["777".to_string()]);
}

#[test]
fn gbp_debug_hides_secrets() {
    let cache = scratch_dir();
    let mut env = env_for("http://127.0.0.1:1", &cache);
    env.insert("CUBEJS_DB_GBP_LOCATION_IDS".into(), L1.into());
    let config = config(&env).unwrap();
    let source = GbpSource::new(config.clone());
    let shown = format!("{config:?} {source:?}");
    assert!(shown.contains(L1), "{shown}");
    assert_no_secret(&shown);
}

#[test]
fn gbp_errors_and_rate_limits() {
    let denied = DENIED().to_string();
    assert_eq!(
        gbp_message(&denied),
        "PERMISSION_DENIED: The caller does not have permission"
    );
    assert_eq!(gbp_message("not json"), "not json");
    assert!(gbp_rate_limited(429, "{}"));
    assert!(gbp_rate_limited(
        403,
        r#"{"error": {"code": 403, "status": "RESOURCE_EXHAUSTED", "message": "Quota"}}"#
    ));
    assert!(!gbp_rate_limited(403, &denied));
}

#[tokio::test]
async fn the_factory_builds_gbp() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("gbp", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

/// A refresh token Google refuses (`invalid_grant`, HTTP 400) is a refusal
/// of the credential; an outage of the token endpoint is not.
#[tokio::test]
async fn gbp_a_refused_refresh_token_denies_access() {
    let cache = scratch_dir();
    for (status, body, denied) in [
        (400u16, json!({"error": "invalid_grant", "error_description": "Token has been expired or revoked."}), true),
        (503, json!({"error": "backend_error"}), false),
    ] {
        let token = MockServer::start(move |_| MockResponse::json(status, "application/json", body.clone())).await;
        let mut env = env_for("http://127.0.0.1:1", &cache);
        env.insert("CUBEJS_DB_GOOGLE_TOKEN_URL".into(), format!("{}/token", token.endpoint));
        let driver = driver_of(&env);
        let err = driver.source().verify_entity(&format!("locations/{L1}")).await.unwrap_err();
        assert_eq!(driver.source().denies_access(&err), denied, "{err}");
        assert!(err.to_string().contains(&format!("({status})")), "{err}");
        assert_no_secret(&err.to_string());
    }
    let _ = std::fs::remove_dir_all(&cache);
}

/// A listing whose page token comes back again is an error, not the pages
/// read so far: the reviews snapshot keeps its rows instead of being
/// replaced by a truncated list.
#[tokio::test]
async fn gbp_a_repeated_page_token_keeps_the_reviews() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_GBP_LOCATION_IDS".into(), L1.into());
    let driver = driver_of(&env);
    driver.refresh_now().await.unwrap();
    assert_eq!(by_location(&driver, "reviews").await, vec![(L1.into(), 3)]);

    fake.looping_reviews.store(true, Ordering::SeqCst);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("page"), "{err}");
    assert_eq!(by_location(&driver, "reviews").await, vec![(L1.into(), 3)]);
    let _ = std::fs::remove_dir_all(&cache);
}
