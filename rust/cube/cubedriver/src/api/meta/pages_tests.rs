//! `meta` against an in-process fake of the Graph API. Nothing here calls
//! Meta.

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

const USER_TOKEN: &str = "EAAuser-secret-token";

fn page_token(page: &str) -> String {
    format!("EAApage-{page}-secret")
}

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
        "cube-meta-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &std::path::Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "meta"),
        ("CUBEJS_DB_META_ACCESS_TOKEN", USER_TOKEN),
        ("CUBEJS_DB_META_API_URL", endpoint),
        ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn config(env: &HashMap<String, String>) -> Result<MetaConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    MetaConfig::from_env_source(driver, env)
}

fn driver_for(env: &HashMap<String, String>) -> ApiDriver<MetaSource> {
    let source = MetaSource::new(config(env).unwrap());
    source.set_today(Some(today()));
    ApiDriver::idle(source).unwrap()
}

/// The fake Graph API: pages 111 (with Instagram account 900) and 222.
struct Fake {
    /// Added to every insight value (a later refresh sees new values).
    phase: AtomicUsize,
    /// Answer every request whose path starts with one of these with the
    /// status and body.
    fail: Mutex<Vec<(String, u16, Value)>>,
    /// Answer this many requests with error code 17 first.
    limited: AtomicUsize,
    /// Pages looked up without their own `access_token` (the token does
    /// not manage them: a public page).
    no_token: Mutex<Vec<String>>,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: AtomicUsize::new(0),
            fail: Mutex::new(Vec::new()),
            limited: AtomicUsize::new(0),
            no_token: Mutex::new(Vec::new()),
        })
    }

    fn fail(&self, prefix: &str, status: u16, body: Value) {
        self.fail
            .lock()
            .unwrap()
            .push((prefix.to_string(), status, body));
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        let base = format!("http://{}", request.header("host").unwrap());
        let url = url::Url::parse(&format!("{base}{}", request.target)).unwrap();
        assert!(
            !url.query_pairs().any(|(k, _)| k == "access_token")
                && !request.target.contains("secret"),
            "a token in a URL: {}",
            request.target
        );
        let path = url
            .path()
            .strip_prefix("/v21.0/")
            .unwrap_or_else(|| panic!("no version: {}", url.path()))
            .to_string();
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
                json!({"error": {"message": "(#17) User request limit reached", "code": 17}}),
            );
        }
        let auth = request.header("authorization").unwrap_or("").to_string();
        let phase = self.phase.load(Ordering::SeqCst) as i64;
        let segments: Vec<&str> = path.split('/').collect();
        let no_token = self.no_token.lock().unwrap().clone();
        let without_token = |mut body: Value| {
            let strip = |p: &mut Value| {
                if p["id"].as_str().is_some_and(|id| no_token.iter().any(|n| n == id)) {
                    p.as_object_mut().unwrap().remove("access_token");
                }
            };
            strip(&mut body);
            if let Some(data) = body["data"].as_array_mut() {
                data.iter_mut().for_each(strip);
            }
            ok(body)
        };
        match segments.as_slice() {
            ["me"] => ok(json!({"id": "1", "name": "System User"})),
            ["me", "accounts"] => {
                assert_eq!(auth, format!("Bearer {USER_TOKEN}"));
                let page = |id: &str, ig: Option<&str>| {
                    let mut p = json!({
                        "id": id, "name": format!("Page {id}"), "category": "Brand",
                        "link": format!("https://facebook.com/{id}"),
                        "fan_count": 1000, "followers_count": 1200,
                        "access_token": page_token(id),
                    });
                    if let Some(ig) = ig {
                        p["instagram_business_account"] = json!({"id": ig});
                    }
                    p
                };
                if q.get("after").map(String::as_str) == Some("c1") {
                    without_token(json!({"data": [page("222", None)]}))
                } else {
                    without_token(json!({
                        "data": [page("111", Some("900"))],
                        "paging": {"cursors": {"after": "c1"},
                            "next": format!("https://graph.facebook.com/v21.0/me/accounts?access_token={USER_TOKEN}&limit=100&after=c1")}
                    }))
                }
            }
            // The engine's check of a page: with the page's own token.
            // (A public page answers any token too.)
            [page] if q.get("fields").map(String::as_str) == Some("id") => {
                if auth != format!("Bearer {USER_TOKEN}") {
                    assert_eq!(auth, format!("Bearer {}", page_token(page)));
                }
                ok(json!({"id": page}))
            }
            [page] if page.chars().all(|c| c.is_ascii_digit()) && *page != "900" => {
                assert_eq!(auth, format!("Bearer {USER_TOKEN}"));
                without_token(json!({
                    "id": page, "name": format!("Page {page}"), "category": "Brand",
                    "fan_count": 10, "followers_count": 12,
                    "access_token": page_token(page),
                    "instagram_business_account": if *page == "111" { json!({"id": "900"}) } else { Value::Null },
                }))
            }
            [page, "insights"] if *page == "111" || *page == "222" => {
                assert_eq!(auth, format!("Bearer {}", page_token(page)), "{path}");
                self.insights(&q, phase, &["page_bad"])
            }
            [page, "posts"] => {
                assert_eq!(auth, format!("Bearer {}", page_token(page)));
                let post = |n: i64| {
                    json!({
                        "id": format!("{page}_{n}"),
                        "created_time": format!("{}T12:00:00+0000", ymd(day(n))),
                        "message": format!("post {n}"),
                        "permalink_url": format!("https://facebook.com/{page}/posts/{n}"),
                        "shares": {"count": n},
                        "reactions": {"data": [], "summary": {"total_count": 10 * n + phase}},
                        "comments": {"data": [], "summary": {"total_count": n}},
                    })
                };
                if *page == "222" {
                    return ok(json!({"data": [post(1)]}));
                }
                // 5 posts, 2 per page: 3 pages.
                let after: i64 = q.get("after").map_or(0, |a| a.parse().unwrap());
                let data: Vec<Value> = (after + 1..=(after + 2).min(5)).map(post).collect();
                let mut body = json!({"data": data});
                if after + 2 < 5 {
                    body["paging"] = json!({"next": format!(
                        "{base}/v21.0/{page}/posts?access_token={}&limit=2&after={}",
                        page_token(page), after + 2)});
                }
                ok(body)
            }
            ["900"] => {
                assert_eq!(auth, format!("Bearer {}", page_token("111")));
                ok(json!({
                    "id": "900", "username": "brand", "name": "Brand",
                    "followers_count": 5000, "follows_count": 10, "media_count": 3,
                }))
            }
            ["900", "insights"] => {
                assert_eq!(auth, format!("Bearer {}", page_token("111")));
                self.insights(&q, phase, &["ig_bad"])
            }
            ["900", "media"] => {
                let media = |id: &str, back: i64, kind: &str| {
                    json!({
                        "id": id, "timestamp": format!("{}T10:00:00+0000", ymd(day(back))),
                        "media_type": kind, "media_product_type": "FEED",
                        "caption": format!("caption {id}"),
                        "permalink": format!("https://instagram.com/p/{id}"),
                        "like_count": 7, "comments_count": 2,
                    })
                };
                if q.get("after").map(String::as_str) == Some("m") {
                    ok(
                        json!({"data": [media("m1", 200, "IMAGE"), media("m0", 300, "IMAGE")],
                        "paging": {"next": format!("{base}/v21.0/900/media?after=never")}}),
                    )
                } else {
                    assert_ne!(q.get("after").map(String::as_str), Some("never"));
                    ok(
                        json!({"data": [media("m3", 2, "IMAGE"), media("m2", 5, "CAROUSEL_ALBUM")],
                        "paging": {"next": format!("{base}/v21.0/900/media?limit=100&after=m")}}),
                    )
                }
            }
            [media, "insights"] if media.starts_with('m') => {
                let metrics: Vec<&str> = q["metric"].split(',').collect();
                if metrics.contains(&"bad") {
                    return MockResponse::json(
                        400,
                        "application/json",
                        json!({"error": {
                        "message": "(#100) metric[0] must be one of the following values: reach, saved", "code": 100}}),
                    );
                }
                let data: Vec<Value> = metrics
                    .iter()
                    .enumerate()
                    .map(|(i, m)| {
                        json!({"name": m, "period": "lifetime",
                        "values": [{"value": 100 * (i as i64 + 1) + phase}]})
                    })
                    .collect();
                ok(json!({"data": data}))
            }
            _ => MockResponse::json(
                400,
                "application/json",
                json!({"error": {"message": format!("Unsupported get request: {path}"), "code": 100}}),
            ),
        }
    }

    /// Daily values of each metric asked for, on every day of
    /// `day(10)..=day(1)` within `[since, until)`; `invalid` metrics are
    /// refused with code 100.
    fn insights(&self, q: &HashMap<String, String>, phase: i64, invalid: &[&str]) -> MockResponse {
        assert_eq!(q.get("period").map(String::as_str), Some("day"));
        let metrics: Vec<&str> = q["metric"].split(',').collect();
        if metrics.iter().any(|m| invalid.contains(m)) {
            return MockResponse::json(
                400,
                "application/json",
                json!({"error": {"message": "(#100) The value must be a valid insights metric", "code": 100}}),
            );
        }
        let time =
            |k: &str| chrono::DateTime::from_timestamp(q[k].parse::<i64>().unwrap(), 0).unwrap();
        let (since, until) = (time("since"), time("until"));
        // As Instagram does: follower_count covers the last 30 days only.
        if metrics.contains(&"follower_count") && since.date_naive() < day(30) {
            return MockResponse::json(
                400,
                "application/json",
                json!({"error": {"message": "(#100) follower_count metric only supports querying data for the last 30 days", "code": 100}}),
            );
        }
        assert!(
            until - since <= chrono::Duration::days(30),
            "{since}..{until}"
        );
        // As Meta does: a day's value ends at 07:00 UTC the next day, and
        // the values whose end is within (since, until] are given.
        let end_of = |d: NaiveDate| {
            (d + chrono::Duration::days(1))
                .and_hms_opt(7, 0, 0)
                .unwrap()
                .and_utc()
        };
        let data: Vec<Value> = metrics
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let values: Vec<Value> = (1..=10)
                    .rev()
                    .map(day)
                    .filter(|d| end_of(*d) > since && end_of(*d) <= until)
                    .map(|d| {
                        json!({
                            "value": 10 * (i as i64 + 1) + 1000 * phase,
                            "end_time": format!("{}T07:00:00+0000", ymd(d + chrono::Duration::days(1))),
                        })
                    })
                    .collect();
                json!({"name": m, "period": "day", "values": values})
            })
            .collect();
        MockResponse::json(200, "application/json", json!({"data": data}))
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

async fn rows(driver: &ApiDriver<MetaSource>, sql: &str) -> Vec<Vec<Value>> {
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

async fn count(driver: &ApiDriver<MetaSource>, table: &str) -> i64 {
    as_i64(&rows(driver, &format!("SELECT count(*) FROM meta.{table}")).await[0][0])
}

fn assert_no_secret(text: &str) {
    for secret in [USER_TOKEN, &page_token("111"), &page_token("222")] {
        assert!(!text.contains(secret), "{text}");
    }
}

fn paths(server: &MockServer) -> Vec<String> {
    server
        .requests()
        .iter()
        .map(|r| r.target.split('?').next().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn meta_fetches_six_tables_with_page_tokens() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();

    let structure = driver.tables_schema().await.unwrap();
    let mut tables: Vec<String> = structure.get("meta").unwrap().keys().cloned().collect();
    tables.sort();
    assert_eq!(
        tables,
        [
            "ig_accounts",
            "ig_daily",
            "ig_media",
            "page_daily",
            "page_posts",
            "pages"
        ]
    );
    let types = rows(
        &driver,
        "SELECT column_name, data_type FROM information_schema.columns \
         WHERE table_schema = 'meta' AND table_name = 'page_daily' ORDER BY ordinal_position",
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
            "page_id VARCHAR",
            "page_media_view BIGINT",
            "page_total_media_view_unique BIGINT",
            "page_post_engagements BIGINT",
            "page_video_views BIGINT",
            "page_daily_follows_unique BIGINT",
            "page_daily_unfollows_unique BIGINT",
        ]
    );

    // Both pages from the two pages of /me/accounts.
    let pages = rows(
        &driver,
        "SELECT id, name, fan_count, followers_count, instagram_business_account_id FROM meta.pages ORDER BY id",
    )
    .await;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0][0], json!("111"));
    assert_eq!(as_i64(&pages[0][2]), 1000);
    assert_eq!(pages[0][4], json!("900"));
    assert_eq!(pages[1][4], Value::Null);

    // 10 days of data per page.
    assert_eq!(count(&driver, "page_daily").await, 20);
    let first = rows(
        &driver,
        "SELECT CAST(date AS VARCHAR), page_media_view, page_post_engagements FROM meta.page_daily \
         WHERE page_id = '111' ORDER BY date LIMIT 1",
    )
    .await;
    assert_eq!(first[0][0], json!(ymd(day(10))));
    assert_eq!(as_i64(&first[0][1]), 10);
    assert_eq!(as_i64(&first[0][2]), 30);

    assert_eq!(count(&driver, "page_posts").await, 6);
    let post = rows(
        &driver,
        "SELECT page_id, CAST(created_time AS VARCHAR), message, reactions, comments, shares \
         FROM meta.page_posts WHERE id = '111_3'",
    )
    .await;
    assert_eq!(post[0][0], json!("111"));
    assert_eq!(post[0][1], json!(format!("{} 12:00:00", ymd(day(3)))));
    assert_eq!(post[0][2], json!("post 3"));
    assert_eq!(
        [
            as_i64(&post[0][3]),
            as_i64(&post[0][4]),
            as_i64(&post[0][5])
        ],
        [30, 3, 3]
    );

    let ig = rows(
        &driver,
        "SELECT id, page_id, username, followers_count, media_count FROM meta.ig_accounts",
    )
    .await;
    assert_eq!(ig.len(), 1);
    assert_eq!(ig[0][1], json!("111"));
    assert_eq!(as_i64(&ig[0][3]), 5000);
    assert_eq!(count(&driver, "ig_daily").await, 10);
    let ig_day = rows(
        &driver,
        "SELECT ig_user_id, reach, follower_count FROM meta.ig_daily LIMIT 1",
    )
    .await;
    assert_eq!(ig_day[0][0], json!("900"));
    assert_eq!([as_i64(&ig_day[0][1]), as_i64(&ig_day[0][2])], [10, 20]);

    // m3 and m2 are within 90 days; m1 is older and stops the listing.
    let media = rows(
        &driver,
        "SELECT id, media_type, like_count, reach, views FROM meta.ig_media ORDER BY id",
    )
    .await;
    assert_eq!(media.len(), 2);
    assert_eq!(media[0][0], json!("m2"));
    assert_eq!(media[0][1], json!("CAROUSEL_ALBUM"));
    assert_eq!(
        [
            as_i64(&media[1][2]),
            as_i64(&media[1][3]),
            as_i64(&media[1][4])
        ],
        [7, 100, 500]
    );
    assert!(!paths(&server).iter().any(|p| p == "/v21.0/m1/insights"));

    // Page insights: 4 chunks (91 days, 28 per call) per page.
    let insight_calls = paths(&server)
        .iter()
        .filter(|p| *p == "/v21.0/111/insights")
        .count();
    assert_eq!(insight_calls, 4);
    // Every request carried a token in its header only (the fake asserts
    // the page token for page calls and that no URL holds a token).
    for r in server.requests() {
        assert!(r.header("authorization").is_some());
    }
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn meta_follows_paging_next_over_three_pages() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    let posts_calls: Vec<String> = server
        .requests()
        .iter()
        .filter(|r| r.target.starts_with("/v21.0/111/posts"))
        .map(|r| r.target.clone())
        .collect();
    assert_eq!(posts_calls.len(), 3, "{posts_calls:?}");
    assert!(posts_calls[1].contains("after=2"));
    assert!(posts_calls[2].contains("after=4"));
    let ids = rows(
        &driver,
        "SELECT count(*), count(DISTINCT id) FROM meta.page_posts WHERE page_id = '111'",
    )
    .await;
    assert_eq!([as_i64(&ids[0][0]), as_i64(&ids[0][1])], [5, 5]);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn meta_invalid_metric_is_dropped_and_the_others_kept() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert(
        "CUBEJS_DB_META_PAGE_METRICS".into(),
        "page_post_engagements,page_bad,page_video_views".into(),
    );
    env.insert("CUBEJS_DB_META_IG_MEDIA_METRICS".into(), "reach,bad".into());
    let driver = driver_for(&env);
    driver.refresh_now().await.unwrap();
    let got = rows(
        &driver,
        "SELECT count(*), count(page_post_engagements), count(page_bad), count(page_video_views) \
         FROM meta.page_daily",
    )
    .await;
    assert_eq!(
        got[0].iter().map(as_i64).collect::<Vec<_>>(),
        [20, 20, 0, 20]
    );
    let media = rows(
        &driver,
        "SELECT count(reach), count(bad) FROM meta.ig_media",
    )
    .await;
    assert_eq!([as_i64(&media[0][0]), as_i64(&media[0][1])], [2, 0]);
    // The other tables fill.
    assert_eq!(count(&driver, "ig_daily").await, 10);
    assert_eq!(count(&driver, "page_posts").await, 6);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn meta_rate_limit_code_17_is_retried_then_succeeds() {
    let fake = Fake::new();
    fake.limited.store(2, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, "pages").await, 2);
    assert_eq!(count(&driver, "page_daily").await, 20);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn meta_190_reaches_test_connection_without_the_token() {
    let fake = Fake::new();
    fake.fail(
        "",
        400,
        json!({"error": {"message": format!("Malformed access token {USER_TOKEN}"),
            "type": "OAuthException", "code": 190}}),
    );
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    let err = driver.test_connection().await.unwrap_err();
    let shown = format!("{err} {err:?}");
    assert!(shown.contains("Meta (400)"), "{shown}");
    assert!(shown.contains("code 190"), "{shown}");
    assert!(shown.contains("Malformed access token"), "{shown}");
    assert_no_secret(&shown);
    assert_eq!(server.requests().len(), 1, "not retried");

    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert_no_secret(&err);
    assert_no_secret(&driver.last_refresh_error().unwrap());
    assert_eq!(count(&driver, "pages").await, 0);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn meta_window_per_page_and_a_failing_page_keeps_its_rows() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    let before = server.requests().len();

    fake.phase.store(1, Ordering::SeqCst);
    fake.fail(
        "222/insights",
        500,
        json!({"error": {"message": "An unexpected error has occurred.", "code": 2}}),
    );
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("(500)"), "{err}");
    // Page 111 re-read from its newest date (day 1) − 3: day(4)..today,
    // asked from the day before (a day's value ends the next morning).
    let since: Vec<NaiveDate> = server.requests()[before..]
        .iter()
        .filter(|r| r.target.starts_with("/v21.0/111/insights"))
        .map(|r| {
            let url = url::Url::parse(&format!("http://x{}", r.target)).unwrap();
            let since = url
                .query_pairs()
                .find(|(k, _)| k == "since")
                .unwrap()
                .1
                .parse::<i64>()
                .unwrap();
            chrono::DateTime::from_timestamp(since, 0)
                .unwrap()
                .date_naive()
        })
        .collect();
    assert_eq!(since, [day(5)]);
    let by_page = rows(
        &driver,
        "SELECT page_id, CAST(date AS VARCHAR), page_media_view FROM meta.page_daily ORDER BY 1, 2",
    )
    .await;
    assert_eq!(by_page.len(), 20, "no duplicates, page 222 kept");
    for r in &by_page {
        let (page, date, v) = (
            r[0].as_str().unwrap(),
            r[1].as_str().unwrap(),
            as_i64(&r[2]),
        );
        let in_window = date >= ymd(day(4)).as_str();
        let expected = if page == "111" && in_window { 1010 } else { 10 };
        assert_eq!(v, expected, "{page} {date}");
    }
    // The other tables refreshed.
    let reactions = rows(
        &driver,
        "SELECT reactions FROM meta.page_posts WHERE id = '111_1'",
    )
    .await;
    assert_eq!(as_i64(&reactions[0][0]), 11);

    // Idle 20 days: page 111's window still starts at its newest − 3.
    fake.fail.lock().unwrap().clear();
    driver
        .source()
        .set_today(Some(today() + chrono::Duration::days(20)));
    let before = server.requests().len();
    driver.refresh_now().await.unwrap();
    let firsts: Vec<String> = server.requests()[before..]
        .iter()
        .filter(|r| r.target.starts_with("/v21.0/111/insights"))
        .map(|r| r.target.clone())
        .collect();
    assert!(
        firsts[0].contains(&format!("since={}", unix_day(day(5)))),
        "{firsts:?}"
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn meta_a_chunk_refused_whole_is_skipped_and_later_ones_stored() {
    // follower_count alone, 90 days: Meta refuses it for every chunk
    // older than 30 days.
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_META_IG_METRICS".into(), "follower_count".into());
    let driver = driver_for(&env);
    driver.refresh_now().await.unwrap();
    let ig_calls = |from: usize| -> Vec<String> {
        server.requests()[from..]
            .iter()
            .filter(|r| r.target.starts_with("/v21.0/900/insights"))
            .map(|r| r.target.clone())
            .collect()
    };
    // 4 chunks; the 3 older are refused and skipped, the newest (day 27
    // to today) is stored.
    assert_eq!(ig_calls(0).len(), 4);
    let got = rows(
        &driver,
        "SELECT count(*), count(follower_count), CAST(min(date) AS VARCHAR), CAST(max(date) AS VARCHAR)          FROM meta.ig_daily",
    )
    .await;
    assert_eq!(as_i64(&got[0][0]), 10);
    assert_eq!(as_i64(&got[0][1]), 10);
    assert_eq!(got[0][2], json!(ymd(day(10))));
    assert_eq!(got[0][3], json!(ymd(day(1))));

    // The next refresh starts from the newest date stored − 3: the
    // refused old chunks are not asked again.
    let before = server.requests().len();
    driver.refresh_now().await.unwrap();
    let again = ig_calls(before);
    assert_eq!(again.len(), 1, "{again:?}");
    assert!(
        again[0].contains(&format!("since={}", unix_day(day(5)))),
        "{again:?}"
    );

    // Refused for the newest chunk too (not a range): the account fails.
    fake.fail(
        "900/insights",
        400,
        json!({"error": {"message": "(#100) Tried accessing nonexisting field", "code": 100}}),
    );
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("code 100"), "{err}");
    assert_eq!(count(&driver, "ig_daily").await, 10, "its rows stay");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn meta_configured_pages_use_their_own_tokens() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_META_PAGE_IDS".into(), "222".into());
    let driver = driver_for(&env);
    driver.refresh_now().await.unwrap();
    let p = paths(&server);
    assert!(!p.iter().any(|p| p == "/v21.0/me/accounts"));
    assert!(p.iter().any(|p| p == "/v21.0/222"));
    assert!(!p.iter().any(|p| p.starts_with("/v21.0/111")));
    assert_eq!(count(&driver, "pages").await, 1);
    assert_eq!(count(&driver, "page_daily").await, 10);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn meta_config_checks_its_settings() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let c = config(&env).unwrap();
    assert_eq!(c.days, 90);
    assert_eq!(c.api_version, "v21.0");
    assert!(c.page_ids.is_empty());
    assert_eq!(c.ig_metrics, ["reach", "follower_count"]);

    let mut missing = env.clone();
    missing.remove("CUBEJS_DB_META_ACCESS_TOKEN");
    assert!(config(&missing)
        .unwrap_err()
        .to_string()
        .contains("CUBEJS_DB_META_ACCESS_TOKEN"));

    for (key, value, ok) in [
        ("CUBEJS_DB_META_DAYS", "730", true),
        ("CUBEJS_DB_META_DAYS", "0", false),
        ("CUBEJS_DB_META_DAYS", "731", false),
        ("CUBEJS_DB_META_PAGE_IDS", "111, 222", true),
        ("CUBEJS_DB_META_PAGE_IDS", "111,abc", false),
        ("CUBEJS_DB_META_PAGE_METRICS", "page_x;drop", false),
        ("CUBEJS_DB_META_IG_METRICS", "ig_user_id", false),
        ("CUBEJS_DB_META_IG_MEDIA_METRICS", "caption", false),
        ("CUBEJS_DB_META_API_VERSION", "v22.0", true),
        ("CUBEJS_DB_META_API_VERSION", "latest", false),
    ] {
        let mut e = env.clone();
        e.insert(key.into(), value.into());
        assert_eq!(config(&e).is_ok(), ok, "{key}={value}");
        if let Err(err) = config(&e) {
            assert!(err.to_string().contains(key), "{err}");
        }
    }

    // The cache depends on the token and the metric lists.
    let mut other = env.clone();
    other.insert("CUBEJS_DB_META_ACCESS_TOKEN".into(), "EAAother".into());
    assert_ne!(config(&other).unwrap().cache_dir, c.cache_dir);
    let mut other = env.clone();
    other.insert("CUBEJS_DB_META_IG_METRICS".into(), "reach".into());
    assert_ne!(config(&other).unwrap().cache_dir, c.cache_dir);
    assert_eq!(config(&env).unwrap().cache_dir, c.cache_dir);
    assert!(!c.cache_dir.to_string_lossy().contains(USER_TOKEN));

    let shown = format!("{c:?} {:?}", MetaSource::new(c.clone()));
    assert_no_secret(&shown);
}

#[tokio::test]
async fn the_factory_builds_meta() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("meta", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

/// A metric taken out of the list (or a connection on the same page with
/// a shorter list): the merge keeps that column of the rows stored before,
/// and when the metric is listed again its history is there.
#[tokio::test]
async fn a_metric_removed_from_the_list_keeps_its_history() {
    let dir = scratch_dir();
    let store = crate::api::TableStore::for_entity(&dir, "73011");
    let both = [
        ("date", "DATE"),
        ("page_id", "VARCHAR"),
        ("page_impressions", "BIGINT"),
        ("page_fans", "BIGINT"),
    ];
    let one = [("date", "DATE"), ("page_id", "VARCHAR"), ("page_impressions", "BIGINT")];
    let row = |d: i64, values: &[i64]| -> Vec<Value> {
        let mut r = vec![json!(ymd(day(d))), json!("73011")];
        r.extend(values.iter().map(|v| json!(v)));
        r
    };
    store
        .merge_by_keys("page_daily", &["page_id", "date"], &both, vec![row(3, &[10, 7]), row(2, &[11, 8])])
        .await
        .unwrap();
    // page_fans no longer listed.
    store
        .merge_by_keys("page_daily", &["page_id", "date"], &one, vec![row(1, &[12])])
        .await
        .unwrap();
    let fans = || async {
        let duck = crate::duckdb::DuckDbDriver::new(crate::duckdb::DuckDbConfig::default()).unwrap();
        let sql = format!(
            "SELECT CAST(date AS VARCHAR), page_fans FROM read_parquet('{}') ORDER BY date",
            store.parquet("page_daily").display()
        );
        let result = duck.query(&sql, &[], &QueryOptions::default()).await;
        let _ = duck.release().await;
        result.map(|r| r.rows).map_err(|e| e.to_string())
    };
    let rows = fans().await.expect("page_fans was dropped from the file");
    assert_eq!(rows.len(), 3);
    assert_eq!(as_i64(&rows[0][1]), 7);
    assert_eq!(as_i64(&rows[1][1]), 8);
    assert!(rows[2][1].is_null());
    // Listed again: the history of before is there, the new rows add to it.
    store
        .merge_by_keys("page_daily", &["page_id", "date"], &both, vec![row(0, &[13, 9])])
        .await
        .unwrap();
    let rows = fans().await.unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(as_i64(&rows[0][1]), 7);
    assert_eq!(as_i64(&rows[1][1]), 8);
    assert!(rows[2][1].is_null());
    assert_eq!(as_i64(&rows[3][1]), 9);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A page the token does not manage is looked up without its own token;
/// the user token reads a public page's `id` all the same. That is no
/// proof the credential may read the page's (and its Instagram account's)
/// insights: the page is not verified, and that is a refusal.
#[tokio::test]
async fn meta_a_page_without_its_own_token_is_not_verified() {
    for configured in [true, false] {
        let fake = Fake::new();
        fake.no_token.lock().unwrap().push("222".to_string());
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let mut env = env_for(&server.endpoint, &cache);
        if configured {
            env.insert("CUBEJS_DB_META_PAGE_IDS".into(), "222".into());
        }
        let driver = driver_for(&env);
        let err = driver.verify_now().await.expect_err("a page without its token was verified");
        assert!(driver.source().denies_access(&err), "not a refusal: {err}");
        assert!(err.to_string().contains("222"), "{err}");
        assert_no_secret(&err.to_string());
        let visible = driver.visible_entities();
        assert!(!visible.contains(&"222".to_string()), "{visible:?}");
        if !configured {
            assert_eq!(visible, vec!["111".to_string()]);
        }
        let _ = std::fs::remove_dir_all(&cache);
    }
}
