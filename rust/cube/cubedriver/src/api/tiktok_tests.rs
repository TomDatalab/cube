//! `tiktok` against an in-process fake of the TikTok API for Business
//! (`/open_api/v1.3/…`). Nothing here calls TikTok.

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

const ACCESS_TOKEN: &str = "act.ads-access-token-secret";
const BUSINESS_TOKEN: &str = "act.business-access-token-secret";
const APP_ID: &str = "7123456789app";
const APP_SECRET: &str = "tiktok-app-secret-xyz";
const REFRESH_TOKEN: &str = "rft.business-refresh-token-secret";
const REFRESHED_TOKEN: &str = "act.refreshed-business-token";
/// Refresh tokens the fake issues when it rotates them: `<prefix><n>`.
const ROTATED_PREFIX: &str = "rft.rotated-secret-";
/// Advertisers and the TikTok account (its open id).
const A1: &str = "7001";
const A2: &str = "7002";
const BIZ: &str = "-000bizOpenId1";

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
        "cube-tiktok-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "tiktok".to_string()),
        ("CUBEJS_DB_TIKTOK_ACCESS_TOKEN", ACCESS_TOKEN.to_string()),
        ("CUBEJS_DB_TIKTOK_ADVERTISER_IDS", format!("{A1}, {A2}")),
        ("CUBEJS_DB_TIKTOK_BUSINESS_ID", BIZ.to_string()),
        (
            "CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN",
            BUSINESS_TOKEN.to_string(),
        ),
        ("CUBEJS_DB_TIKTOK_API_URL", endpoint.to_string()),
        ("CUBEJS_API_CACHE_DIR", cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn with(
    base: &HashMap<String, String>,
    changes: &[(&str, Option<&str>)],
) -> HashMap<String, String> {
    let mut env = base.clone();
    for (k, v) in changes {
        match v {
            Some(v) => env.insert(k.to_string(), v.to_string()),
            None => env.remove(*k),
        };
    }
    env
}

fn refresh_env(base: &HashMap<String, String>) -> HashMap<String, String> {
    with(
        base,
        &[
            ("CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN", None),
            ("CUBEJS_DB_TIKTOK_APP_ID", Some(APP_ID)),
            ("CUBEJS_DB_TIKTOK_APP_SECRET", Some(APP_SECRET)),
            ("CUBEJS_DB_TIKTOK_REFRESH_TOKEN", Some(REFRESH_TOKEN)),
        ],
    )
}

fn config(env: &HashMap<String, String>) -> Result<TikTokConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    TikTokConfig::from_env_source(driver, env)
}

fn driver_with(
    env: &HashMap<String, String>,
    page_size: usize,
    video_page_size: usize,
) -> ApiDriver<TikTokSource> {
    let mut config = config(env).unwrap();
    config.page_size = page_size;
    config.video_page_size = video_page_size;
    let source = TikTokSource::new(config);
    source.set_today(Some(today()));
    ApiDriver::idle(source).unwrap()
}

fn driver_for(endpoint: &str, cache: &Path) -> ApiDriver<TikTokSource> {
    driver_with(&env_for(endpoint, cache), 1000, 20)
}

/// One API call the fake received.
#[derive(Debug, Clone)]
struct Call {
    /// `advertiser`, `campaigns`, `report`, `business`, `videos`, `refresh`.
    kind: &'static str,
    entity: String,
    /// The decoded query.
    query: HashMap<String, String>,
    window: Option<(NaiveDate, NaiveDate)>,
}

/// Rows the fake leaves out: (advertiser or business, one ad or all,
/// first day, last day).
type Hidden = (String, Option<String>, NaiveDate, NaiveDate);

/// The fake TikTok API. Ad reports exist for every day from `day(200)` to
/// today, for ads `<advertiser>1` and `<advertiser>2`; account metrics from
/// `day(200)` to yesterday.
struct Fake {
    /// 0: the first values; 1, 2…: changed ones.
    phase: AtomicUsize,
    /// Advertiser or business → the HTTP status and body its calls get.
    fail: Mutex<HashMap<String, (u16, Value)>>,
    /// Answer this many calls with TikTok's rate limit (code 51010) first.
    limited: AtomicUsize,
    /// The rate-limit code answered.
    limit_code: AtomicUsize,
    /// Campaigns of advertiser A1.
    campaigns: AtomicUsize,
    /// Videos of the account.
    videos: AtomicUsize,
    /// The token the business calls must carry.
    business_token: Mutex<String>,
    /// The body of a refused refresh, when set.
    refuse_refresh: Mutex<Option<Value>>,
    /// The refresh token the fake accepts (others are refused, code 10002).
    valid_refresh: Mutex<String>,
    /// Issue a new refresh token on each renewal (and stop accepting the
    /// one sent).
    rotate: std::sync::atomic::AtomicBool,
    rotations: AtomicUsize,
    /// `expires_in` of an issued access token (60: renewed on each use).
    expires_in: AtomicUsize,
    calls: Mutex<Vec<Call>>,
    hidden: Mutex<Vec<Hidden>>,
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

fn json_list(text: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(text).unwrap_or_else(|_| panic!("not a list: {text}"))
}

fn date(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap_or_else(|_| panic!("{text}"))
}

fn ok(data: Value) -> MockResponse {
    MockResponse::json(
        200,
        "application/json",
        json!({"code": 0, "message": "OK", "request_id": "req-1", "data": data}),
    )
}

/// The page `page` (from 1) of `all`, with TikTok's `page_info`.
fn paged(all: Vec<Value>, query: &HashMap<String, String>) -> Value {
    let page = query
        .get("page")
        .map(|p| p.parse::<usize>().unwrap())
        .unwrap_or(1);
    let size = query
        .get("page_size")
        .map(|p| p.parse::<usize>().unwrap())
        .unwrap_or(10);
    assert!(page >= 1);
    let total = all.len();
    let list: Vec<Value> = all.into_iter().skip((page - 1) * size).take(size).collect();
    json!({"list": list, "page_info": {"page": page, "page_size": size,
        "total_number": total, "total_page": total.div_ceil(size)}})
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: AtomicUsize::new(0),
            fail: Mutex::new(HashMap::new()),
            limited: AtomicUsize::new(0),
            limit_code: AtomicUsize::new(51010),
            campaigns: AtomicUsize::new(3),
            videos: AtomicUsize::new(5),
            business_token: Mutex::new(BUSINESS_TOKEN.to_string()),
            refuse_refresh: Mutex::new(None),
            valid_refresh: Mutex::new(REFRESH_TOKEN.to_string()),
            rotate: std::sync::atomic::AtomicBool::new(false),
            rotations: AtomicUsize::new(0),
            expires_in: AtomicUsize::new(86400),
            calls: Mutex::new(Vec::new()),
            hidden: Mutex::new(Vec::new()),
        })
    }

    fn fail(&self, entity: &str, status: u16, body: Value) {
        self.fail
            .lock()
            .unwrap()
            .insert(entity.to_string(), (status, body));
    }

    fn heal(&self, entity: &str) {
        self.fail.lock().unwrap().remove(entity);
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }

    fn hide(&self, entity: &str, ad: Option<&str>, from: NaiveDate, to: NaiveDate) {
        self.hidden
            .lock()
            .unwrap()
            .push((entity.to_string(), ad.map(str::to_string), from, to));
    }

    fn is_hidden(&self, entity: &str, ad: Option<&str>, d: NaiveDate) -> bool {
        self.hidden.lock().unwrap().iter().any(|(e, a, from, to)| {
            e == entity && d >= *from && d <= *to && a.as_deref().is_none_or(|a| Some(a) == ad)
        })
    }

    fn phase(&self) -> i64 {
        self.phase.load(Ordering::SeqCst) as i64
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        // Secrets never travel in a URL.
        for secret in [
            ACCESS_TOKEN,
            BUSINESS_TOKEN,
            APP_SECRET,
            REFRESH_TOKEN,
            REFRESHED_TOKEN,
            ROTATED_PREFIX,
        ] {
            assert!(!request.target.contains(secret), "{}", request.target);
        }
        let (path, query) = query_of(&request.target);
        let path = path
            .strip_prefix("/open_api/v1.3")
            .unwrap_or_else(|| panic!("unexpected call {}", request.target))
            .to_string();
        if path == "/tt_user/oauth2/refresh_token/" {
            assert_eq!(request.method, "POST");
            let body = request.json();
            assert_eq!(body["client_id"], APP_ID);
            assert_eq!(body["client_secret"], APP_SECRET);
            assert_eq!(body["grant_type"], "refresh_token");
            let sent = body["refresh_token"].as_str().unwrap().to_string();
            self.calls.lock().unwrap().push(Call {
                kind: "refresh",
                entity: String::new(),
                query: HashMap::from([("refresh_token".to_string(), sent.clone())]),
                window: None,
            });
            if let Some(refused) = self.refuse_refresh.lock().unwrap().clone() {
                return MockResponse::json(200, "application/json", refused);
            }
            let mut valid = self.valid_refresh.lock().unwrap();
            if sent != *valid {
                return MockResponse::json(
                    200,
                    "application/json",
                    json!({"code": 10002, "message": "refresh_token is invalid or expired",
                        "request_id": "req-6", "data": {}}),
                );
            }
            if self.rotate.load(Ordering::SeqCst) {
                let n = self.rotations.fetch_add(1, Ordering::SeqCst) + 1;
                *valid = format!("{ROTATED_PREFIX}{n}");
            }
            return ok(json!({"access_token": REFRESHED_TOKEN,
                "expires_in": self.expires_in.load(Ordering::SeqCst),
                "refresh_token": valid.clone(), "refresh_token_expires_in": 31_536_000,
                "open_id": BIZ, "scope": "user.info.basic,video.list"}));
        }
        assert_eq!(request.method, "GET");
        let business_call = path.starts_with("/business/");
        let token = if business_call {
            self.business_token.lock().unwrap().clone()
        } else {
            ACCESS_TOKEN.to_string()
        };
        assert_eq!(
            request.header("access-token"),
            Some(token.as_str()),
            "{path}"
        );
        assert_eq!(request.header("authorization"), None);
        let (kind, entity, window) = match path.as_str() {
            "/advertiser/info/" => {
                let ids = json_list(&query["advertiser_ids"]);
                assert_eq!(ids.len(), 1, "one advertiser per call");
                ("advertiser", ids[0].clone(), None)
            }
            "/campaign/get/" => ("campaigns", query["advertiser_id"].clone(), None),
            "/report/integrated/get/" => {
                assert_eq!(query["report_type"], "BASIC");
                assert_eq!(query["data_level"], "AUCTION_AD");
                assert_eq!(json_list(&query["dimensions"]), ["ad_id", "stat_time_day"]);
                let window = (date(&query["start_date"]), date(&query["end_date"]));
                ("report", query["advertiser_id"].clone(), Some(window))
            }
            "/business/get/" => {
                let window = query
                    .get("start_date")
                    .map(|s| (date(s), date(&query["end_date"])));
                ("business", query["business_id"].clone(), window)
            }
            "/business/video/list/" => ("videos", query["business_id"].clone(), None),
            other => panic!("unexpected call {other}"),
        };
        if let Some((start, end)) = window {
            assert!(start <= end, "{query:?}");
            assert!(end - start < chrono::Duration::days(30), "{query:?}");
        }
        self.calls.lock().unwrap().push(Call {
            kind,
            entity: entity.clone(),
            query: query.clone(),
            window,
        });
        if self
            .limited
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            // TikTok answers 200 with its own code.
            return MockResponse::json(
                200,
                "application/json",
                json!({"code": self.limit_code.load(Ordering::SeqCst), "message": "Too many requests. Please retry in some time.", "request_id": "req-2", "data": {}}),
            );
        }
        if let Some((status, body)) = self.fail.lock().unwrap().get(&entity) {
            return MockResponse::json(*status, "application/json", body.clone());
        }
        let phase = self.phase();
        match kind {
            "advertiser" => ok(
                json!({"list": [{"advertiser_id": entity, "name": format!("Adv {entity}"),
                "currency": "BRL", "timezone": "America/Sao_Paulo", "status": "STATUS_ENABLE",
                "company": "Acme"}]}),
            ),
            "campaigns" => {
                let n = if entity == A1 {
                    self.campaigns.load(Ordering::SeqCst)
                } else {
                    1
                };
                let all = (1..=n)
                    .map(|i| {
                        json!({"advertiser_id": entity, "campaign_id": format!("{entity}c{i}"),
                            "campaign_name": format!("Campaign {i}"), "objective_type": "TRAFFIC",
                            "operation_status": "ENABLE", "secondary_status": "CAMPAIGN_STATUS_ENABLE",
                            "budget_mode": "BUDGET_MODE_DAY", "budget": 50.5 + phase as f64,
                            "create_time": "2026-01-02 03:04:05", "modify_time": "2026-02-03 04:05:06"})
                    })
                    .collect();
                ok(paged(all, &query))
            }
            "report" => {
                let metrics = json_list(&query["metrics"]);
                for m in [
                    "campaign_id",
                    "adgroup_id",
                    "spend",
                    "impressions",
                    "clicks",
                    "reach",
                    "conversion",
                    "video_play_actions",
                    "video_watched_2s",
                    "video_watched_6s",
                ] {
                    assert!(metrics.iter().any(|x| x == m), "{m} in {metrics:?}");
                }
                let (start, end) = window.unwrap();
                let mut all = Vec::new();
                let mut d = start;
                while d <= end.min(day(0)) {
                    if d >= day(200) {
                        for i in 1..=2 {
                            let ad = format!("{entity}{i}");
                            if self.is_hidden(&entity, Some(&ad), d) {
                                continue;
                            }
                            all.push(json!({
                                "dimensions": {"ad_id": ad, "stat_time_day": format!("{} 00:00:00", ymd(d))},
                                "metrics": {"campaign_id": format!("{entity}c1"),
                                    "adgroup_id": format!("{entity}g{i}"),
                                    "spend": format!("{}", 12.5 + phase as f64),
                                    "impressions": format!("{}", 1000 + i), "clicks": "20",
                                    "reach": "900", "conversion": "3",
                                    "video_play_actions": "500", "video_watched_2s": "300",
                                    "video_watched_6s": "120"}}));
                        }
                    }
                    d += chrono::Duration::days(1);
                }
                ok(paged(all, &query))
            }
            "business" => {
                let mut data = json!({"username": "acme", "display_name": "Acme"});
                if let Some((start, end)) = window {
                    let fields = json_list(&query["fields"]);
                    for f in [
                        "followers_count",
                        "profile_views",
                        "video_views",
                        "likes",
                        "comments",
                        "shares",
                    ] {
                        assert!(fields.iter().any(|x| x == f), "{f} in {fields:?}");
                    }
                    let mut metrics = Vec::new();
                    let mut d = start;
                    while d <= end.min(day(1)) {
                        if d >= day(200) && !self.is_hidden(&entity, None, d) {
                            metrics.push(json!({"date": ymd(d), "followers_count": 5000 + phase,
                                "profile_views": 40, "video_views": 900 + phase * 10,
                                "likes": 70, "comments": 8, "shares": 3}));
                        }
                        d += chrono::Duration::days(1);
                    }
                    data["metrics"] = json!(metrics);
                }
                ok(data)
            }
            "videos" => {
                let n = self.videos.load(Ordering::SeqCst);
                let max = query["max_count"].parse::<usize>().unwrap();
                let from = query
                    .get("cursor")
                    .map(|c| c.parse::<usize>().unwrap())
                    .unwrap_or(0);
                let fields = json_list(&query["fields"]);
                for f in [
                    "item_id",
                    "create_time",
                    "caption",
                    "video_views",
                    "likes",
                    "comments",
                    "shares",
                ] {
                    assert!(fields.iter().any(|x| x == f), "{f} in {fields:?}");
                }
                let videos: Vec<Value> = (from..n.min(from + max))
                    .map(|i| {
                        json!({"item_id": format!("v{i}"), "create_time": 1_780_000_000 + i as i64,
                            "caption": format!("Video {i}"), "share_url": format!("https://www.tiktok.com/@acme/video/{i}"),
                            "video_views": 100 + phase, "likes": 10, "comments": 2, "shares": 1})
                    })
                    .collect();
                let next = from + videos.len();
                ok(json!({"videos": videos, "cursor": next, "has_more": next < n}))
            }
            other => panic!("unexpected kind {other}"),
        }
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

async fn rows(driver: &ApiDriver<TikTokSource>, sql: &str) -> Vec<Vec<Value>> {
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

async fn count(driver: &ApiDriver<TikTokSource>, sql: &str) -> i64 {
    as_i64(&rows(driver, sql).await[0][0])
}

fn assert_no_secret(text: &str) {
    for secret in [
        ACCESS_TOKEN,
        BUSINESS_TOKEN,
        APP_SECRET,
        REFRESH_TOKEN,
        REFRESHED_TOKEN,
        ROTATED_PREFIX,
    ] {
        assert!(!text.contains(secret), "{text}");
    }
}

/// The windows asked for `kind` of `entity`, in order (pages of one window
/// count once).
fn windows(fake: &Fake, entity: &str, kind: &str) -> Vec<(NaiveDate, NaiveDate)> {
    let mut out: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    for c in fake.calls() {
        if c.entity == entity && c.kind == kind {
            if let Some(w) = c.window {
                if out.last() != Some(&w) {
                    out.push(w);
                }
            }
        }
    }
    out
}

#[tokio::test]
async fn tiktok_fetches_every_table() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    let calls = fake.calls();
    let report = calls
        .iter()
        .find(|c| c.kind == "report" && c.entity == A1)
        .unwrap();
    assert_eq!(report.query["page"], "1");
    assert_eq!(report.query["page_size"], "1000");
    assert_eq!(
        json_list(&report.query["metrics"]),
        [
            "campaign_id",
            "adgroup_id",
            "spend",
            "impressions",
            "clicks",
            "reach",
            "conversion",
            "video_play_actions",
            "video_watched_2s",
            "video_watched_6s"
        ]
    );
    let campaigns = calls.iter().find(|c| c.kind == "campaigns").unwrap();
    assert_eq!(campaigns.query["page"], "1");

    // Ads: 90 days back to today, 30 days a call, oldest first, per
    // advertiser. The account: 60 days (TikTok's limit) to yesterday.
    for adv in [A1, A2] {
        assert_eq!(
            windows(&fake, adv, "report"),
            vec![
                (day(90), day(61)),
                (day(60), day(31)),
                (day(30), day(1)),
                (day(0), day(0)),
            ],
            "{adv}"
        );
    }
    assert_eq!(
        windows(&fake, BIZ, "business"),
        vec![(day(60), day(31)), (day(30), day(1))]
    );

    // 91 days × 2 ads × 2 advertisers.
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.ad_daily").await,
        364
    );
    assert_eq!(
        count(
            &driver,
            "SELECT count(*) FROM (SELECT DISTINCT ad_id, date FROM tiktok.ad_daily)"
        )
        .await,
        364
    );
    let r = rows(
        &driver,
        &format!(
            "SELECT advertiser_id, campaign_id, adgroup_id, ad_id, spend, impressions, clicks, reach, \
             conversions, video_play_actions, video_watched_2s, video_watched_6s, typeof(date), \
             typeof(spend), typeof(impressions) FROM tiktok.ad_daily \
             WHERE date = DATE '{}' AND ad_id = '{A2}2'",
            ymd(day(0))
        ),
    )
    .await;
    assert_eq!(r.len(), 1);
    let r = &r[0];
    assert_eq!(r[0], json!(A2));
    assert_eq!(r[1], json!(format!("{A2}c1")));
    assert_eq!(r[2], json!(format!("{A2}g2")));
    assert_eq!(r[3], json!(format!("{A2}2")));
    assert!((as_f64(&r[4]) - 12.5).abs() < 1e-9);
    assert_eq!(as_i64(&r[5]), 1002);
    assert_eq!(as_i64(&r[6]), 20);
    assert_eq!(as_i64(&r[7]), 900);
    assert!((as_f64(&r[8]) - 3.0).abs() < 1e-9);
    assert_eq!(as_i64(&r[9]), 500);
    assert_eq!(as_i64(&r[10]), 300);
    assert_eq!(as_i64(&r[11]), 120);
    assert_eq!(r[12], json!("DATE"));
    assert_eq!(r[13], json!("DOUBLE"));
    assert_eq!(r[14], json!("BIGINT"));

    let r = rows(
        &driver,
        "SELECT advertiser_id, name, currency, timezone, status FROM tiktok.advertisers \
         ORDER BY advertiser_id",
    )
    .await;
    assert_eq!(r.len(), 2);
    assert_eq!(
        r[0],
        vec![
            json!(A1),
            json!("Adv 7001"),
            json!("BRL"),
            json!("America/Sao_Paulo"),
            json!("STATUS_ENABLE")
        ]
    );

    let r = rows(
        &driver,
        "SELECT advertiser_id, campaign_id, campaign_name, objective_type, operation_status, \
         secondary_status, budget_mode, budget, CAST(create_time AS VARCHAR), typeof(create_time) \
         FROM tiktok.campaigns ORDER BY campaign_id",
    )
    .await;
    assert_eq!(r.len(), 4);
    assert_eq!(r[0][0], json!(A1));
    assert_eq!(r[0][1], json!(format!("{A1}c1")));
    assert_eq!(r[0][2], json!("Campaign 1"));
    assert_eq!(r[0][3], json!("TRAFFIC"));
    assert_eq!(r[0][4], json!("ENABLE"));
    assert_eq!(r[0][5], json!("CAMPAIGN_STATUS_ENABLE"));
    assert_eq!(r[0][6], json!("BUDGET_MODE_DAY"));
    assert!((as_f64(&r[0][7]) - 50.5).abs() < 1e-9);
    assert_eq!(r[0][8], json!("2026-01-02 03:04:05"));
    assert_eq!(r[0][9], json!("TIMESTAMP"));

    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.account_daily").await,
        60
    );
    let r = rows(
        &driver,
        &format!(
            "SELECT business_id, followers_count, profile_views, video_views, likes, comments, shares \
             FROM tiktok.account_daily WHERE date = DATE '{}'",
            ymd(day(1))
        ),
    )
    .await;
    assert_eq!(r.len(), 1);
    assert_eq!(r[0][0], json!(BIZ));
    assert_eq!(
        r[0][1..].iter().map(as_i64).collect::<Vec<_>>(),
        [5000, 40, 900, 70, 8, 3]
    );

    let r = rows(
        &driver,
        "SELECT business_id, video_id, CAST(create_time AS VARCHAR), caption, share_url, \
         video_views, likes, comments, shares FROM tiktok.videos ORDER BY video_id",
    )
    .await;
    assert_eq!(r.len(), 5);
    assert_eq!(r[0][0], json!(BIZ));
    assert_eq!(r[0][1], json!("v0"));
    // 1780000000 s since the epoch, UTC.
    assert_eq!(r[0][2], json!("2026-05-28 20:26:40"));
    assert_eq!(r[0][3], json!("Video 0"));
    assert_eq!(r[0][4], json!("https://www.tiktok.com/@acme/video/0"));
    assert_eq!(
        r[0][5..].iter().map(as_i64).collect::<Vec<_>>(),
        [100, 10, 2, 1]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn tiktok_pages_campaigns_reports_and_videos() {
    let fake = Fake::new();
    fake.campaigns.store(25, Ordering::SeqCst);
    fake.videos.store(25, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&env_for(&server.endpoint, &cache), 10, 10);
    driver.refresh_now().await.unwrap();
    // Campaigns: pages 1..=total_page (25 of 10 a page: 3).
    let pages: Vec<String> = fake
        .calls()
        .iter()
        .filter(|c| c.kind == "campaigns" && c.entity == A1)
        .map(|c| format!("{}/{}", c.query["page"], c.query["page_size"]))
        .collect();
    assert_eq!(pages, ["1/10", "2/10", "3/10"]);
    assert_eq!(
        count(
            &driver,
            &format!("SELECT count(DISTINCT campaign_id) FROM tiktok.campaigns WHERE advertiser_id = '{A1}'")
        )
        .await,
        25
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.campaigns").await,
        26
    );
    // A 30-day report chunk has 60 rows: 6 pages of 10, each asked once.
    let report_pages: Vec<String> = fake
        .calls()
        .iter()
        .filter(|c| c.kind == "report" && c.entity == A1 && c.window == Some((day(90), day(61))))
        .map(|c| c.query["page"].clone())
        .collect();
    assert_eq!(report_pages, ["1", "2", "3", "4", "5", "6"]);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.ad_daily").await,
        364
    );
    assert_eq!(
        count(
            &driver,
            "SELECT count(*) FROM (SELECT DISTINCT ad_id, date FROM tiktok.ad_daily)"
        )
        .await,
        364
    );
    // Videos follow the cursor while has_more: 25 of 10 a page, 3 pages.
    let cursors: Vec<Option<String>> = fake
        .calls()
        .iter()
        .filter(|c| c.kind == "videos")
        .map(|c| c.query.get("cursor").cloned())
        .collect();
    assert_eq!(
        cursors,
        [None, Some("10".to_string()), Some("20".to_string())]
    );
    assert_eq!(
        count(
            &driver,
            "SELECT count(DISTINCT video_id) FROM tiktok.videos"
        )
        .await,
        25
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.videos").await,
        25
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn tiktok_refetches_28_ad_days_and_7_account_days_and_replaces_ranges() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    fake.clear();
    fake.phase.store(1, Ordering::SeqCst);
    // Ad A1-2 is gone on day−5..day−3; the account stops answering
    // day−4..day−1.
    fake.hide(A1, Some(&format!("{A1}2")), day(5), day(3));
    fake.hide(BIZ, None, day(4), day(1));
    driver.refresh_now().await.unwrap();
    for adv in [A1, A2] {
        // Conversions are attributed up to 28 days after the click.
        assert_eq!(
            windows(&fake, adv, "report"),
            vec![(day(28), day(0))],
            "{adv}"
        );
    }
    assert_eq!(windows(&fake, BIZ, "business"), vec![(day(8), day(1))]);
    let spend = |d: NaiveDate, ad: String| {
        let driver = &driver;
        async move {
            rows(
                driver,
                &format!(
                    "SELECT spend FROM tiktok.ad_daily WHERE ad_id = '{ad}' AND date = DATE '{}'",
                    ymd(d)
                ),
            )
            .await
        }
    };
    assert!((as_f64(&spend(day(28), format!("{A1}1")).await[0][0]) - 13.5).abs() < 1e-9);
    assert!((as_f64(&spend(day(29), format!("{A1}1")).await[0][0]) - 12.5).abs() < 1e-9);
    // A1-2 is removed on the 3 days it is gone; no duplicates.
    assert!(spend(day(4), format!("{A1}2")).await.is_empty());
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.ad_daily").await,
        364 - 3
    );
    // The account's range is replaced: hidden days are gone, day−5..−8
    // updated, day−9 kept.
    let views = |d: NaiveDate| {
        let driver = &driver;
        async move {
            rows(
                driver,
                &format!(
                    "SELECT video_views FROM tiktok.account_daily WHERE date = DATE '{}'",
                    ymd(d)
                ),
            )
            .await
        }
    };
    assert!(views(day(1)).await.is_empty());
    assert_eq!(as_i64(&views(day(5)).await[0][0]), 910);
    assert_eq!(as_i64(&views(day(9)).await[0][0]), 900);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.account_daily").await,
        60 - 4
    );

    // Idle for 20 days: each resumes from its own newest date − margin, in
    // chunks of at most 30 days.
    fake.clear();
    driver
        .source()
        .set_today(Some(today() + chrono::Duration::days(20)));
    driver.refresh_now().await.unwrap();
    assert_eq!(
        windows(&fake, A1, "report"),
        vec![(day(28), day(-1)), (day(-2), day(-20))]
    );
    // The account's newest stored day is day−5.
    assert_eq!(
        windows(&fake, BIZ, "business"),
        vec![(day(12), day(-17)), (day(-18), day(-19))]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn tiktok_one_failing_advertiser_keeps_the_others() {
    let fake = Fake::new();
    let denied = json!({"code": 40001, "message": "No permission to operate advertiser 7002",
        "request_id": "req-3", "data": {}});
    fake.fail(A2, 200, denied.clone());
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("40001"), "{err}");
    assert!(err.contains(&format!("advertiser {A2}")), "{err}");
    assert_no_secret(&err);
    assert_eq!(
        count(
            &driver,
            &format!("SELECT count(*) FROM tiktok.ad_daily WHERE advertiser_id = '{A1}'")
        )
        .await,
        182
    );
    assert_eq!(
        count(
            &driver,
            &format!("SELECT count(*) FROM tiktok.ad_daily WHERE advertiser_id = '{A2}'")
        )
        .await,
        0
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.campaigns").await,
        3
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.advertisers").await,
        1
    );
    // The account is not an advertiser: it fills.
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.account_daily").await,
        60
    );

    // A2 recovers, then A1 fails (TikTok cannot answer; a refusal such as
    // 40001 would hide A1's rows from this token, see `gate_tests`): A1
    // keeps its rows, A2 updates.
    let _ = denied;
    fake.heal(A2);
    driver.refresh_now().await.unwrap();
    fake.phase.store(1, Ordering::SeqCst);
    fake.fail(A1, 200, json!({"code": 50000, "message": "System error", "data": {}}));
    driver.refresh_now().await.unwrap_err();
    let spend = |adv: &'static str| {
        let driver = &driver;
        async move {
            as_f64(
                &rows(
                    driver,
                    &format!(
                        "SELECT spend FROM tiktok.ad_daily WHERE ad_id = '{adv}1' AND date = DATE '{}'",
                        ymd(day(1))
                    ),
                )
                .await[0][0],
            )
        }
    };
    assert!((spend(A1).await - 12.5).abs() < 1e-9);
    assert!((spend(A2).await - 13.5).abs() < 1e-9);
    let budget = |adv: &'static str| {
        let driver = &driver;
        async move {
            as_f64(
                &rows(
                    driver,
                    &format!("SELECT budget FROM tiktok.campaigns WHERE campaign_id = '{adv}c1'"),
                )
                .await[0][0],
            )
        }
    };
    assert!((budget(A1).await - 50.5).abs() < 1e-9);
    assert!((budget(A2).await - 51.5).abs() < 1e-9);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.campaigns").await,
        4
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.advertisers").await,
        2
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn tiktok_campaigns_and_videos_are_replaced_whole() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.campaigns").await,
        4
    );
    fake.campaigns.store(1, Ordering::SeqCst);
    fake.videos.store(2, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.campaigns").await,
        2
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.videos").await,
        2
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn tiktok_auth_error_reaches_test_connection() {
    let fake = Fake::new();
    fake.fail(
        A1,
        200,
        json!({"code": 40001, "message": "Authentication failed: access token is invalid",
            "request_id": "req-4", "data": {}}),
    );
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("TikTok"), "{err}");
    assert!(err.contains("40001"), "{err}");
    assert!(err.contains("access token is invalid"), "{err}");
    assert!(err.contains(&format!("advertiser {A1}")), "{err}");
    assert_no_secret(&err);
    // Not retried: one call.
    assert_eq!(fake.calls().len(), 1);
    assert_no_secret(&format!("{:?}", driver.source()));
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.ad_daily").await,
        0
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn tiktok_test_connection_succeeds() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.test_connection().await.unwrap();
    let kinds: Vec<(&str, String)> = fake
        .calls()
        .iter()
        .map(|c| (c.kind, c.entity.clone()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("advertiser", A1.to_string()),
            ("advertiser", A2.to_string()),
            ("business", BIZ.to_string()),
        ]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn tiktok_rate_limit_is_retried() {
    let fake = Fake::new();
    fake.limited.store(2, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.ad_daily").await,
        364
    );
    // 40100 (too many requests) is a rate limit too.
    fake.limit_code.store(40100, Ordering::SeqCst);
    fake.limited.store(2, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();

    // Throttled past every retry: that refresh fails, the data stays.
    fake.limit_code.store(51010, Ordering::SeqCst);
    fake.limited.store(1000, Ordering::SeqCst);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("51010"), "{err}");
    fake.limited.store(0, Ordering::SeqCst);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.ad_daily").await,
        364
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn tiktok_organic_tables_stay_empty_when_not_configured() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = with(
        &env_for(&server.endpoint, &cache),
        &[
            ("CUBEJS_DB_TIKTOK_BUSINESS_ID", None),
            ("CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN", None),
        ],
    );
    let driver = driver_with(&env, 1000, 20);
    driver.refresh_now().await.unwrap();
    assert!(fake
        .calls()
        .iter()
        .all(|c| !["business", "videos", "refresh"].contains(&c.kind)));
    for table in ["account_daily", "videos"] {
        assert_eq!(
            count(&driver, &format!("SELECT count(*) FROM tiktok.{table}")).await,
            0
        );
    }
    let r = rows(
        &driver,
        "SELECT column_name, data_type FROM information_schema.columns \
         WHERE table_schema = 'tiktok' AND table_name = 'account_daily' ORDER BY ordinal_position",
    )
    .await;
    assert_eq!(r[0], vec![json!("date"), json!("DATE")]);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.ad_daily").await,
        364
    );
    driver.test_connection().await.unwrap();

    // Only the account: the ad tables stay empty.
    fake.clear();
    let cache2 = scratch_dir();
    let env = with(
        &env_for(&server.endpoint, &cache2),
        &[
            ("CUBEJS_DB_TIKTOK_ACCESS_TOKEN", None),
            ("CUBEJS_DB_TIKTOK_ADVERTISER_IDS", None),
        ],
    );
    let driver = driver_with(&env, 1000, 20);
    driver.refresh_now().await.unwrap();
    assert!(fake
        .calls()
        .iter()
        .all(|c| ["business", "videos"].contains(&c.kind)));
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.ad_daily").await,
        0
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.account_daily").await,
        60
    );
    let _ = std::fs::remove_dir_all(&cache);
    let _ = std::fs::remove_dir_all(&cache2);
}

#[tokio::test]
async fn tiktok_uses_the_business_refresh_token_when_configured() {
    let fake = Fake::new();
    *fake.business_token.lock().unwrap() = REFRESHED_TOKEN.to_string();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = refresh_env(&env_for(&server.endpoint, &cache));
    let driver = driver_with(&env, 1000, 20);
    driver.refresh_now().await.unwrap();
    let refreshes = fake.calls().iter().filter(|c| c.kind == "refresh").count();
    // Asked once, kept until it nears its expiry.
    assert_eq!(refreshes, 1);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.account_daily").await,
        60
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.videos").await,
        5
    );
    assert_no_secret(&format!("{:?}", driver.source()));

    // A refused refresh token: the organic tables fail naming TikTok, the
    // ad tables still refresh.
    let fake = Fake::new();
    *fake.refuse_refresh.lock().unwrap() = Some(json!({"code": 10002,
        "message": format!("refresh_token {REFRESH_TOKEN} is invalid or expired"),
        "request_id": "req-5", "data": {}}));
    let server = serve(fake.clone()).await;
    let cache2 = scratch_dir();
    let env = refresh_env(&env_for(&server.endpoint, &cache2));
    let driver = driver_with(&env, 1000, 20);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("TikTok"), "{err}");
    assert!(err.contains("refresh token"), "{err}");
    assert!(err.contains("10002"), "{err}");
    assert_no_secret(&err);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.ad_daily").await,
        364
    );
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("refresh token"), "{err}");
    assert_no_secret(&err);
    let _ = std::fs::remove_dir_all(&cache);
    let _ = std::fs::remove_dir_all(&cache2);
}

/// The refresh tokens sent, in order.
fn refreshes_sent(fake: &Fake) -> Vec<String> {
    fake.calls()
        .iter()
        .filter(|c| c.kind == "refresh")
        .map(|c| c.query["refresh_token"].clone())
        .collect()
}

#[tokio::test]
async fn tiktok_keeps_a_rotated_refresh_token_outside_duckdb() {
    let fake = Fake::new();
    *fake.business_token.lock().unwrap() = REFRESHED_TOKEN.to_string();
    fake.rotate.store(true, Ordering::SeqCst);
    // Each access token lives 60 s: renewed on each use, so one refresh
    // renews several times.
    fake.expires_in.store(60, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = refresh_env(&env_for(&server.endpoint, &cache));
    let driver = driver_with(&env, 1000, 20);
    driver.refresh_now().await.unwrap();
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.account_daily").await,
        60
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM tiktok.videos").await,
        5
    );
    // The first renewal sends the configured token; each later one the
    // token the previous renewal issued.
    let sent = refreshes_sent(&fake);
    assert!(sent.len() >= 3, "{sent:?}");
    assert_eq!(sent[0], REFRESH_TOKEN);
    for (i, token) in sent.iter().enumerate().skip(1) {
        assert_eq!(*token, format!("{ROTATED_PREFIX}{i}"));
    }
    let newest = format!("{ROTATED_PREFIX}{}", sent.len());

    // Kept outside the connection's DuckDB directory, private.
    let config = driver.source().tiktok_config().clone();
    let path = config.secrets_dir.join(REFRESH_TOKEN_FILE);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), newest);
    assert!(path.is_absolute());
    assert!(!path.starts_with(&config.cache_dir), "{}", path.display());
    assert!(!config.secrets_dir.starts_with(&config.cache_dir));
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
    assert_eq!(leftovers, [REFRESH_TOKEN_FILE]);

    // The connection's SQL cannot read it, though it reads a text file of
    // its own (an entity's) directory.
    let own = driver.entity_dir(&format!("business:{}", config.business_id.clone().unwrap()));
    assert!(own.is_dir(), "{}", own.display());
    assert!(!path.starts_with(own.parent().unwrap()), "{}", path.display());
    let inside = own.join("probe.txt");
    std::fs::write(&inside, "inside").unwrap();
    let r = rows(
        &driver,
        &format!("SELECT content FROM read_text('{}')", inside.display()),
    )
    .await;
    assert_eq!(r[0][0], json!("inside"));
    std::fs::remove_file(&inside).unwrap();
    let err = driver
        .query(
            &format!("SELECT * FROM read_text('{}')", path.display()),
            &[],
            &QueryOptions::default(),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(!err.contains(&newest), "{err}");

    // A restart (a new driver of the same settings) renews with the kept
    // token: the configured one is spent.
    fake.clear();
    let driver = driver_with(&env, 1000, 20);
    driver.refresh_now().await.unwrap();
    assert_eq!(refreshes_sent(&fake)[0], newest);
    assert_no_secret(&format!("{:?}", driver.source()));

    // A kept token that is refused: the configured one is tried once.
    fake.clear();
    fake.rotate.store(false, Ordering::SeqCst);
    fake.expires_in.store(86400, Ordering::SeqCst);
    *fake.valid_refresh.lock().unwrap() = REFRESH_TOKEN.to_string();
    let kept = std::fs::read_to_string(&path).unwrap();
    let driver = driver_with(&env, 1000, 20);
    driver.refresh_now().await.unwrap();
    assert_eq!(refreshes_sent(&fake), [kept, REFRESH_TOKEN.to_string()]);
    // The configured token that worked is the one kept now.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), REFRESH_TOKEN);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn tiktok_errors_and_messages() {
    let refused = json!({"code": 40001, "message": "No permission", "request_id": "r"});
    assert_eq!(
        tiktok_body_error(&refused).as_deref(),
        Some("40001: No permission")
    );
    assert_eq!(
        tiktok_body_error(&json!({"code": 0, "message": "OK", "data": {}})),
        None
    );
    assert!(tiktok_rate_limited(
        200,
        &json!({"code": 51010, "message": "x"}).to_string()
    ));
    assert!(tiktok_rate_limited(
        200,
        &json!({"code": 40100, "message": "x"}).to_string()
    ));
    assert!(tiktok_rate_limited(429, ""));
    assert!(!tiktok_rate_limited(
        200,
        &json!({"code": 40001, "message": "x"}).to_string()
    ));
    assert!(!tiktok_rate_limited(
        200,
        &json!({"code": 0, "message": "OK"}).to_string()
    ));
    assert_eq!(
        tiktok_message(&json!({"code": 50000, "message": "System error"}).to_string()),
        "50000: System error"
    );
    assert_eq!(tiktok_message("Bad Gateway"), "Bad Gateway");
}

#[test]
fn tiktok_config_checks_its_settings() {
    let cache = scratch_dir();
    let base = env_for("http://127.0.0.1:1/", &cache);
    let cfg = |changes: &[(&str, Option<&str>)]| config(&with(&base, changes));
    let ok = cfg(&[]).unwrap();
    assert_eq!(ok.advertiser_ids, vec![A1.to_string(), A2.to_string()]);
    assert_eq!(ok.business_id.as_deref(), Some(BIZ));
    assert_eq!(ok.days, 90);
    assert_eq!(ok.api_url, "http://127.0.0.1:1");
    assert_eq!(ok.page_size, 1000);
    assert_eq!(ok.video_page_size, 20);
    assert!(ok.cache_dir.starts_with(&cache));
    assert!(!ok.uses_refresh_token());
    assert_eq!(
        config(&with(
            &env_for("x", &cache),
            &[("CUBEJS_DB_TIKTOK_API_URL", None)]
        ))
        .unwrap()
        .api_url,
        DEFAULT_API_URL
    );

    // Advertisers need the access token and the other way round.
    let err = cfg(&[("CUBEJS_DB_TIKTOK_ACCESS_TOKEN", None)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_TIKTOK_ACCESS_TOKEN"), "{err}");
    let err = cfg(&[("CUBEJS_DB_TIKTOK_ADVERTISER_IDS", None)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_TIKTOK_ADVERTISER_IDS"), "{err}");
    // The account needs its id and a credential.
    let err = cfg(&[("CUBEJS_DB_TIKTOK_BUSINESS_ID", None)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_TIKTOK_BUSINESS_ID"), "{err}");
    let err = cfg(&[("CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN", None)])
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN"),
        "{err}"
    );
    // A partial refresh set names what is missing.
    let err = cfg(&[
        ("CUBEJS_DB_TIKTOK_APP_ID", Some(APP_ID)),
        ("CUBEJS_DB_TIKTOK_REFRESH_TOKEN", Some(REFRESH_TOKEN)),
    ])
    .unwrap_err()
    .to_string();
    assert!(err.contains("CUBEJS_DB_TIKTOK_APP_SECRET"), "{err}");
    assert_no_secret(&err);
    let refresh = config(&refresh_env(&base)).unwrap();
    assert!(refresh.uses_refresh_token());
    assert_ne!(refresh.cache_dir, ok.cache_dir);
    // Neither kind: an error naming both.
    let err = cfg(&[
        ("CUBEJS_DB_TIKTOK_ACCESS_TOKEN", None),
        ("CUBEJS_DB_TIKTOK_ADVERTISER_IDS", None),
        ("CUBEJS_DB_TIKTOK_BUSINESS_ID", None),
        ("CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN", None),
    ])
    .unwrap_err()
    .to_string();
    assert!(err.contains("CUBEJS_DB_TIKTOK_ADVERTISER_IDS"), "{err}");
    assert!(err.contains("CUBEJS_DB_TIKTOK_BUSINESS_ID"), "{err}");

    // Advertiser ids are numbers, without repeats.
    let err = cfg(&[("CUBEJS_DB_TIKTOK_ADVERTISER_IDS", Some("acme"))])
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("CUBEJS_DB_TIKTOK_ADVERTISER_IDS") && err.contains("acme"),
        "{err}"
    );
    assert_eq!(
        cfg(&[("CUBEJS_DB_TIKTOK_ADVERTISER_IDS", Some("7001,7001, 7002"))])
            .unwrap()
            .advertiser_ids,
        vec![A1.to_string(), A2.to_string()]
    );
    let err = cfg(&[("CUBEJS_DB_TIKTOK_ACCESS_TOKEN", Some("two words"))])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_TIKTOK_ACCESS_TOKEN"), "{err}");
    assert!(!err.contains("two words"), "{err}");

    assert_eq!(
        cfg(&[("CUBEJS_DB_TIKTOK_DAYS", Some("365"))]).unwrap().days,
        365
    );
    for bad in ["0", "366", "x"] {
        let err = cfg(&[("CUBEJS_DB_TIKTOK_DAYS", Some(bad))])
            .unwrap_err()
            .to_string();
        assert!(err.contains("CUBEJS_DB_TIKTOK_DAYS"), "{err}");
    }

    // The cache belongs to the credentials and the entities.
    assert_eq!(cfg(&[]).unwrap().cache_dir, ok.cache_dir);
    for (var, value) in [
        ("CUBEJS_DB_TIKTOK_ACCESS_TOKEN", "act.other"),
        (
            "CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN",
            "act.other-business",
        ),
        ("CUBEJS_DB_TIKTOK_ADVERTISER_IDS", "7001"),
        ("CUBEJS_DB_TIKTOK_BUSINESS_ID", "-000other"),
    ] {
        assert_ne!(
            cfg(&[(var, Some(value))]).unwrap().cache_dir,
            ok.cache_dir,
            "{var}"
        );
    }

    // A named data source reads its own variables.
    let mut named = base.clone();
    named.insert("CUBEJS_DATASOURCES".into(), "default,tt".into());
    named.insert(
        "CUBEJS_DS_TT_DB_TIKTOK_ACCESS_TOKEN".into(),
        ACCESS_TOKEN.into(),
    );
    named.insert("CUBEJS_DS_TT_DB_TIKTOK_ADVERTISER_IDS".into(), "777".into());
    let driver = DriverConfig::from_env_source(&named, Some("tt"), false).unwrap();
    let tt = TikTokConfig::from_env_source(driver, &named).unwrap();
    assert_eq!(tt.advertiser_ids, vec!["777".to_string()]);
    assert!(tt.business_id.is_none());
}

#[test]
fn tiktok_debug_hides_secrets() {
    let cache = scratch_dir();
    let base = env_for("http://127.0.0.1:1", &cache);
    for env in [base.clone(), refresh_env(&base)] {
        let config = config(&env).unwrap();
        let text = format!("{config:?}");
        assert_no_secret(&text);
        assert!(text.contains(A1), "{text}");
        assert_no_secret(&format!("{:?}", TikTokSource::new(config)));
    }
}

#[tokio::test]
async fn the_factory_builds_tiktok() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("tiktok", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}
