//! `whatsapp` against an in-process fake of the WhatsApp Business
//! Management API. Nothing here calls Meta.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use serde_json::{json, Value};

use super::*;
use crate::api::ApiDriver;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::driver::Driver;
use crate::types::QueryOptions;

const TOKEN: &str = "EAAwhatsapp-secret-token";

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
}

fn day(back: i64) -> NaiveDate {
    today() - chrono::Duration::days(back)
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn unix(d: NaiveDate) -> i64 {
    d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp()
}

fn date_of(ts: i64) -> NaiveDate {
    chrono::DateTime::from_timestamp(ts, 0)
        .unwrap()
        .date_naive()
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-whatsapp-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &std::path::Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "whatsapp"),
        ("CUBEJS_DB_WHATSAPP_ACCESS_TOKEN", TOKEN),
        ("CUBEJS_DB_WHATSAPP_WABA_IDS", "111, 222"),
        ("CUBEJS_DB_WHATSAPP_API_URL", endpoint),
        ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn config(env: &HashMap<String, String>) -> Result<WhatsAppConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    WhatsAppConfig::from_env_source(driver, env)
}

fn driver_for(env: &HashMap<String, String>) -> ApiDriver<WhatsAppSource> {
    let source = WhatsAppSource::new(config(env).unwrap());
    source.set_today(Some(today()));
    ApiDriver::idle(source).unwrap()
}

/// Phone numbers of a WABA: 5 for 111, 1 for 222.
fn phones_of(waba: &str) -> Vec<(String, String)> {
    let n = if waba == "111" { 5 } else { 1 };
    (0..n)
        .map(|i| {
            (
                format!("{waba}-ph{i}"),
                format!("+1 631-555-{}{i}", &waba[..3]),
            )
        })
        .collect()
}

/// Template ids of a WABA: 12 for 111, 1 for 222.
fn templates_of(waba: &str) -> Vec<String> {
    let n = if waba == "111" { 12 } else { 1 };
    (0..n).map(|i| format!("{waba}{i:03}")).collect()
}

/// The digits of a display phone number.
fn digits(display: &str) -> String {
    display.chars().filter(char::is_ascii_digit).collect()
}

/// The argument of `name(...)` in a field expansion.
fn arg<'a>(fields: &'a str, name: &str) -> Option<&'a str> {
    let at = fields.find(&format!(".{name}("))? + name.len() + 2;
    let end = fields[at..].find(')')? + at;
    Some(&fields[at..end])
}

/// The fake WhatsApp Business Management API: data on `day(40)..=day(1)`.
struct Fake {
    phase: AtomicUsize,
    fail: Mutex<Vec<(String, u16, Value)>>,
    limited: AtomicUsize,
    /// Whether template insights are on (`is_enabled_for_insights`).
    insights: AtomicBool,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: AtomicUsize::new(0),
            fail: Mutex::new(Vec::new()),
            limited: AtomicUsize::new(0),
            insights: AtomicBool::new(true),
        })
    }

    fn fail(&self, prefix: &str, status: u16, body: Value) {
        self.fail
            .lock()
            .unwrap()
            .push((prefix.to_string(), status, body));
    }

    /// A list of `items` 2 (or `per`) per page, with `paging.next` links
    /// that carry the token (as Meta's do).
    fn page(path: &str, q: &HashMap<String, String>, items: Vec<Value>, per: usize) -> Value {
        let after: usize = q.get("after").map_or(0, |a| a.parse().unwrap());
        let data: Vec<Value> = items.iter().skip(after).take(per).cloned().collect();
        let mut body = json!({"data": data});
        if after + per < items.len() {
            let mut pairs: Vec<(String, String)> = q
                .iter()
                .filter(|(k, _)| *k != "after")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            pairs.sort();
            pairs.push(("access_token".into(), TOKEN.into()));
            pairs.push(("after".into(), (after + per).to_string()));
            let mut next =
                url::Url::parse(&format!("https://graph.facebook.com/v26.0/{path}")).unwrap();
            next.query_pairs_mut().extend_pairs(pairs);
            body["paging"] =
                json!({"cursors": {"before": "b", "after": "a"}, "next": next.to_string()});
        } else {
            body["paging"] = json!({"cursors": {"before": "b", "after": "a"}});
        }
        body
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
        let path = url.path().strip_prefix("/v26.0/").unwrap().to_string();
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
                json!({"error": {"message": "(#80008) There have been too many calls to this WhatsApp Business account.",
                    "type": "OAuthException", "code": 80008}}),
            );
        }
        let phase = self.phase.load(Ordering::SeqCst) as i64;
        let days_in = |start: i64, end: i64| -> Vec<NaiveDate> {
            (1..=40)
                .rev()
                .map(day)
                .filter(|d| unix(*d) >= start && unix(*d) < end)
                .collect()
        };
        let segments: Vec<&str> = path.split('/').collect();
        match segments.as_slice() {
            [waba] => {
                let fields = q.get("fields").map(String::as_str).unwrap_or("");
                if fields == "id" {
                    return ok(json!({"id": waba}));
                }
                let start: i64 = arg(fields, "start").unwrap().parse().unwrap();
                let end: i64 = arg(fields, "end").unwrap().parse().unwrap();
                assert!(end - start <= 31 * 86_400, "{fields}");
                if fields.starts_with("analytics.") {
                    assert_eq!(arg(fields, "granularity"), Some("DAY"), "{fields}");
                    let numbers: Vec<String> =
                        serde_json::from_str(arg(fields, "phone_numbers").unwrap()).unwrap();
                    assert_eq!(numbers.len(), 1, "{fields}");
                    assert!(
                        phones_of(waba).iter().any(|(_, d)| digits(d) == numbers[0]),
                        "{fields}"
                    );
                    let points: Vec<Value> = days_in(start, end)
                        .into_iter()
                        .map(|d| {
                            json!({"start": unix(d), "end": unix(d) + 86_400,
                                "sent": 10 + 100 * phase, "delivered": 9})
                        })
                        .collect();
                    return ok(json!({"analytics": {"phone_numbers": numbers,
                        "granularity": "DAY", "data_points": points}, "id": waba}));
                }
                if fields.starts_with("pricing_analytics.") {
                    assert_eq!(arg(fields, "granularity"), Some("DAILY"), "{fields}");
                    // As Meta documents it: bare names, no array.
                    assert_eq!(
                        arg(fields, "dimensions"),
                        Some("PRICING_CATEGORY,PRICING_TYPE,COUNTRY"),
                        "{fields}"
                    );
                    let mut points = Vec::new();
                    for d in days_in(start, end) {
                        points.push(json!({"start": unix(d), "end": unix(d) + 86_400,
                            "country": "BR", "pricing_type": "REGULAR",
                            "pricing_category": "MARKETING", "volume": 5 + phase,
                            "cost": 0.3125, "tier": "0:MAX"}));
                        points.push(json!({"start": unix(d), "end": unix(d) + 86_400,
                            "country": "US", "pricing_type": "FREE_CUSTOMER_SERVICE",
                            "pricing_category": "SERVICE", "volume": 2, "cost": 0}));
                    }
                    return ok(
                        json!({"pricing_analytics": {"data": [{"data_points": points}]},
                        "id": waba}),
                    );
                }
                panic!("unexpected fields {fields}")
            }
            [waba, "phone_numbers"] => {
                let fields = &q["fields"];
                assert!(fields.contains("display_phone_number"), "{fields}");
                let items = phones_of(waba)
                    .into_iter()
                    .map(|(id, display)| {
                        json!({"id": id, "display_phone_number": display,
                            "verified_name": format!("Shop {waba}"), "quality_rating": "GREEN",
                            "whatsapp_business_manager_messaging_limit": "TIER_1K"})
                    })
                    .collect();
                ok(Self::page(&path, &q, items, 2))
            }
            [waba, "message_templates"] => {
                let items = templates_of(waba)
                    .into_iter()
                    .map(|id| {
                        json!({"id": id, "name": format!("tpl_{id}"), "language": "pt_BR",
                            "category": "MARKETING", "status": "APPROVED",
                            "components": [{"type": "BODY", "text": "Oi"}]})
                    })
                    .collect();
                ok(Self::page(&path, &q, items, 5))
            }
            [waba, "template_analytics"] => {
                if !self.insights.load(Ordering::SeqCst) {
                    return MockResponse::json(
                        400,
                        "application/json",
                        json!({"error": {"message": "Template Insights have not been enabled for this WhatsApp Business Account",
                            "type": "OAuthException", "code": 200007}}),
                    );
                }
                assert_eq!(q.get("granularity").map(String::as_str), Some("daily"));
                let ids: Vec<Value> = serde_json::from_str(&q["template_ids"]).unwrap();
                assert!(!ids.is_empty() && ids.len() <= 10, "{ids:?}");
                let start: i64 = q["start"].parse().unwrap();
                let end: i64 = q["end"].parse().unwrap();
                assert!(
                    start >= unix(day(90)),
                    "template analytics look back 90 days"
                );
                let mut points = Vec::new();
                for d in days_in(start, end) {
                    for id in &ids {
                        let id = id.as_str().map(str::to_string).unwrap_or(id.to_string());
                        assert!(templates_of(waba).contains(&id), "{id}");
                        points.push(json!({"template_id": id, "start": unix(d),
                            "end": unix(d) + 86_400, "sent": 3 + phase, "delivered": 3, "read": 2,
                            "clicked": [{"type": "url_button", "button_content": "Buy", "count": 1},
                                        {"type": "quick_reply_button", "button_content": "No", "count": 2}],
                            "cost": [{"type": "amount_spent", "value": 0.1}]}));
                    }
                }
                // 25 points per page, each page one `data` entry.
                let after: usize = q.get("after").map_or(0, |a| a.parse().unwrap());
                let page: Vec<Value> = points.iter().skip(after).take(25).cloned().collect();
                let mut body = json!({"data": [{"granularity": "DAILY",
                    "product_type": "cloud_api", "data_points": page}]});
                if page.is_empty() {
                    body = json!({"data": []});
                }
                if after + 25 < points.len() {
                    let mut next =
                        url::Url::parse(&format!("https://graph.facebook.com/v26.0/{path}"))
                            .unwrap();
                    let mut pairs: Vec<(String, String)> = q
                        .iter()
                        .filter(|(k, _)| *k != "after")
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    pairs.sort();
                    pairs.push(("access_token".into(), TOKEN.into()));
                    pairs.push(("after".into(), (after + 25).to_string()));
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

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

async fn rows(driver: &ApiDriver<WhatsAppSource>, sql: &str) -> Vec<Vec<Value>> {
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

async fn count(driver: &ApiDriver<WhatsAppSource>, sql_where: &str) -> i64 {
    as_i64(
        &rows(
            driver,
            &format!("SELECT count(*) FROM whatsapp.{sql_where}"),
        )
        .await[0][0],
    )
}

/// The requests of `server` from `from` on whose path starts with
/// `/v26.0/{prefix}` and whose fields start with `field` (when given).
fn calls(server: &MockServer, from: usize, prefix: &str, field: Option<&str>) -> Vec<String> {
    server.requests()[from..]
        .iter()
        .map(|r| r.target.clone())
        .filter(|t| t.starts_with(&format!("/v26.0/{prefix}")))
        .filter(|t| {
            field.is_none_or(|f| {
                let url = url::Url::parse(&format!("http://x{t}")).unwrap();
                url.query_pairs()
                    .any(|(k, v)| k == "fields" && v.starts_with(f))
            })
        })
        .collect()
}

/// The first day each field-expansion call of `waba` asks for.
fn starts(server: &MockServer, from: usize, waba: &str, field: &str) -> Vec<NaiveDate> {
    let mut out: Vec<NaiveDate> = calls(server, from, waba, Some(field))
        .iter()
        .filter(|t| !t.contains(&format!("/v26.0/{waba}/")))
        .map(|t| {
            let url = url::Url::parse(&format!("http://x{t}")).unwrap();
            let fields = url
                .query_pairs()
                .find(|(k, _)| k == "fields")
                .unwrap()
                .1
                .into_owned();
            date_of(arg(&fields, "start").unwrap().parse().unwrap())
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

#[tokio::test]
async fn whatsapp_fetches_five_tables() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();

    let structure = driver.tables_schema().await.unwrap();
    let mut tables: Vec<String> = structure.get("whatsapp").unwrap().keys().cloned().collect();
    tables.sort();
    assert_eq!(
        tables,
        [
            "message_daily",
            "phone_numbers",
            "pricing_daily",
            "template_daily",
            "templates"
        ]
    );
    let types = |table: &str| {
        let driver = &driver;
        let sql = format!(
            "SELECT column_name, data_type FROM information_schema.columns \
             WHERE table_schema = 'whatsapp' AND table_name = '{table}' ORDER BY ordinal_position"
        );
        async move {
            rows(driver, &sql)
                .await
                .iter()
                .map(|r| format!("{} {}", r[0].as_str().unwrap(), r[1].as_str().unwrap()))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        types("phone_numbers").await,
        [
            "waba_id VARCHAR",
            "id VARCHAR",
            "display_phone_number VARCHAR",
            "verified_name VARCHAR",
            "quality_rating VARCHAR",
            "messaging_limit VARCHAR",
        ]
    );
    assert_eq!(
        types("message_daily").await,
        [
            "date DATE",
            "waba_id VARCHAR",
            "phone_number_id VARCHAR",
            "display_phone_number VARCHAR",
            "sent BIGINT",
            "delivered BIGINT",
        ]
    );
    assert_eq!(
        types("pricing_daily").await,
        [
            "date DATE",
            "waba_id VARCHAR",
            "country VARCHAR",
            "pricing_category VARCHAR",
            "pricing_type VARCHAR",
            "volume BIGINT",
            "cost DOUBLE",
        ]
    );
    assert_eq!(
        types("templates").await,
        [
            "waba_id VARCHAR",
            "id VARCHAR",
            "name VARCHAR",
            "language VARCHAR",
            "category VARCHAR",
            "status VARCHAR",
        ]
    );
    assert_eq!(
        types("template_daily").await,
        [
            "date DATE",
            "waba_id VARCHAR",
            "template_id VARCHAR",
            "sent BIGINT",
            "delivered BIGINT",
            "read BIGINT",
            "clicked BIGINT",
        ]
    );

    assert_eq!(count(&driver, "phone_numbers").await, 6);
    let p = rows(
        &driver,
        "SELECT waba_id, display_phone_number, verified_name, quality_rating, messaging_limit \
         FROM whatsapp.phone_numbers WHERE id = '222-ph0'",
    )
    .await;
    assert_eq!(
        p[0],
        [
            json!("222"),
            json!("+1 631-555-2220"),
            json!("Shop 222"),
            json!("GREEN"),
            json!("TIER_1K")
        ]
    );
    assert_eq!(count(&driver, "templates").await, 13);
    let t = rows(
        &driver,
        "SELECT waba_id, name, language, category, status FROM whatsapp.templates WHERE id = '111011'",
    )
    .await;
    assert_eq!(
        t[0],
        [
            json!("111"),
            json!("tpl_111011"),
            json!("pt_BR"),
            json!("MARKETING"),
            json!("APPROVED")
        ]
    );

    // 40 days × 6 numbers; nothing for the 50 days without data.
    assert_eq!(count(&driver, "message_daily").await, 240);
    let m = rows(
        &driver,
        &format!(
            "SELECT waba_id, display_phone_number, sent, delivered FROM whatsapp.message_daily \
             WHERE phone_number_id = '111-ph3' AND date = DATE '{}'",
            ymd(day(1))
        ),
    )
    .await;
    assert_eq!(m[0][0], json!("111"));
    assert_eq!(m[0][1], json!("+1 631-555-1113"));
    assert_eq!([as_i64(&m[0][2]), as_i64(&m[0][3])], [10, 9]);
    assert_eq!(
        count(
            &driver,
            &format!("message_daily WHERE date < DATE '{}'", ymd(day(40)))
        )
        .await,
        0
    );

    // 40 days × 2 (country, category, type) × 2 WABAs.
    assert_eq!(count(&driver, "pricing_daily").await, 160);
    let r = rows(
        &driver,
        &format!(
            "SELECT country, pricing_category, pricing_type, volume, cost FROM whatsapp.pricing_daily \
             WHERE waba_id = '222' AND date = DATE '{}' ORDER BY country",
            ymd(day(7))
        ),
    )
    .await;
    assert_eq!(r.len(), 2);
    assert_eq!(
        [r[0][0].clone(), r[0][1].clone(), r[0][2].clone()],
        [json!("BR"), json!("MARKETING"), json!("REGULAR")]
    );
    assert_eq!(as_i64(&r[0][3]), 5);
    assert_eq!(as_f64(&r[0][4]), 0.3125);
    assert_eq!(as_f64(&r[1][4]), 0.0, "a zero the API gives is kept");

    // 40 days × 13 templates; clicks add up every button.
    assert_eq!(count(&driver, "template_daily").await, 520);
    let r = rows(
        &driver,
        &format!(
            "SELECT waba_id, sent, delivered, read, clicked FROM whatsapp.template_daily \
             WHERE template_id = '111011' AND date = DATE '{}'",
            ymd(day(2))
        ),
    )
    .await;
    assert_eq!(r[0][0], json!("111"));
    assert_eq!(
        r[0][1..].iter().map(as_i64).collect::<Vec<_>>(),
        [3, 3, 2, 3]
    );

    // 91 days in calls of at most 31 days, oldest first.
    assert_eq!(
        starts(&server, 0, "111", "pricing_analytics"),
        [day(90), day(60), day(30), day(0)]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn whatsapp_follows_paging_and_batches_template_ids() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();

    // 5 numbers 2 per page, 12 templates 5 per page: 3 pages each, read
    // once per table that needs them.
    let pages = |edge: &str| {
        let mut targets = calls(&server, 0, &format!("111/{edge}"), None);
        targets.sort();
        targets.dedup();
        targets
    };
    assert_eq!(
        pages("phone_numbers").len(),
        3,
        "{:?}",
        pages("phone_numbers")
    );
    assert_eq!(pages("message_templates").len(), 3);
    let dup = rows(
        &driver,
        "SELECT (SELECT count(*) - count(DISTINCT id) FROM whatsapp.phone_numbers) + \
                (SELECT count(*) - count(DISTINCT id) FROM whatsapp.templates) + \
                (SELECT count(*) - count(DISTINCT (template_id, date)) FROM whatsapp.template_daily) + \
                (SELECT count(*) - count(DISTINCT (phone_number_id, date)) FROM whatsapp.message_daily)",
    )
    .await;
    assert_eq!(as_i64(&dup[0][0]), 0);

    // 12 templates: batches of 10 and 2 per date chunk.
    let batches: Vec<usize> = calls(&server, 0, "111/template_analytics", None)
        .iter()
        .filter(|t| !t.contains("after="))
        .map(|t| {
            let url = url::Url::parse(&format!("http://x{t}")).unwrap();
            let ids = url
                .query_pairs()
                .find(|(k, _)| k == "template_ids")
                .unwrap()
                .1
                .into_owned();
            serde_json::from_str::<Vec<Value>>(&ids).unwrap().len()
        })
        .collect();
    assert!(!batches.is_empty());
    assert!(batches.iter().all(|n| *n == 10 || *n == 2), "{batches:?}");
    assert_eq!(batches.iter().sum::<usize>() % 12, 0, "{batches:?}");
    // Template analytics pages too (25 points per page).
    assert!(calls(&server, 0, "111/template_analytics", None)
        .iter()
        .any(|t| t.contains("after=25")));
    // One messaging analytics series per number.
    assert_eq!(
        calls(&server, 0, "111", Some("analytics."))
            .iter()
            .filter(|t| !t.contains("/111/"))
            .count(),
        5 * 4
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn whatsapp_daily_tables_reread_seven_days() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    let before = server.requests().len();

    fake.phase.store(1, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    // The newest date stored is day(1): re-read from day(8).
    assert_eq!(starts(&server, before, "111", "analytics."), [day(8)]);
    assert_eq!(
        starts(&server, before, "222", "pricing_analytics"),
        [day(8)]
    );
    let t: Vec<NaiveDate> = calls(&server, before, "111/template_analytics", None)
        .iter()
        .map(|t| {
            let url = url::Url::parse(&format!("http://x{t}")).unwrap();
            let start = url.query_pairs().find(|(k, _)| k == "start").unwrap().1;
            date_of(start.parse().unwrap())
        })
        .collect();
    assert!(t.iter().all(|d| *d == day(8)), "{t:?}");
    assert_eq!(count(&driver, "message_daily").await, 240, "no duplicates");
    assert_eq!(count(&driver, "pricing_daily").await, 160);
    assert_eq!(count(&driver, "template_daily").await, 520);
    let sent = rows(
        &driver,
        "SELECT CAST(date AS VARCHAR), min(sent), max(sent) FROM whatsapp.message_daily \
         GROUP BY 1 ORDER BY 1",
    )
    .await;
    for r in &sent {
        let date = r[0].as_str().unwrap();
        let expected = if date >= ymd(day(8)).as_str() {
            110
        } else {
            10
        };
        assert_eq!(
            (as_i64(&r[1]), as_i64(&r[2])),
            (expected, expected),
            "{date}"
        );
    }
    let tsent = rows(
        &driver,
        &format!(
            "SELECT max(sent) FROM whatsapp.template_daily WHERE date >= DATE '{}'",
            ymd(day(8))
        ),
    )
    .await;
    assert_eq!(as_i64(&tsent[0][0]), 4);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn whatsapp_template_analytics_look_back_ninety_days_at_most() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_WHATSAPP_DAYS".into(), "364".into());
    let driver = driver_for(&env);
    driver.refresh_now().await.unwrap();
    assert_eq!(starts(&server, 0, "222", "analytics.")[0], day(364));
    let first = calls(&server, 0, "222/template_analytics", None)
        .iter()
        .map(|t| {
            let url = url::Url::parse(&format!("http://x{t}")).unwrap();
            let start = url.query_pairs().find(|(k, _)| k == "start").unwrap().1;
            date_of(start.parse().unwrap())
        })
        .min()
        .unwrap();
    assert_eq!(first, day(89));
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn whatsapp_template_insights_not_enabled_leave_only_that_table_empty() {
    let fake = Fake::new();
    fake.insights.store(false, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, "template_daily").await, 0);
    assert_eq!(count(&driver, "templates").await, 13);
    assert_eq!(count(&driver, "message_daily").await, 240);
    assert_eq!(count(&driver, "pricing_daily").await, 160);
    // Asked once per WABA: the refusal is not repeated for each batch
    // and date chunk.
    assert_eq!(calls(&server, 0, "111/template_analytics", None).len(), 1);
    assert_eq!(calls(&server, 0, "222/template_analytics", None).len(), 1);
    assert_eq!(
        driver
            .source()
            .template_insights_off()
            .into_iter()
            .collect::<Vec<_>>(),
        ["111", "222"]
    );

    // Turned on: filled on the next refresh.
    fake.insights.store(true, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, "template_daily").await, 520);
    assert!(driver.source().template_insights_off().is_empty());
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn whatsapp_one_failing_waba_keeps_the_others_rows() {
    let fake = Fake::new();
    fake.fail(
        "222",
        500,
        json!({"error": {"message": "An unknown error occurred", "code": 1}}),
    );
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("WhatsApp Business (500)"), "{err}");
    assert_eq!(count(&driver, "phone_numbers").await, 5);
    assert_eq!(count(&driver, "message_daily").await, 200);
    assert_eq!(count(&driver, "template_daily").await, 480);

    fake.fail.lock().unwrap().clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, "phone_numbers").await, 6);
    assert_eq!(count(&driver, "pricing_daily").await, 160);

    // 111 fails: 222 is refreshed, 111 keeps its rows (snapshots too).
    fake.phase.store(1, Ordering::SeqCst);
    fake.fail(
        "111/",
        400,
        json!({"error": {"message": "(#100) Unknown error", "code": 1}}),
    );
    fake.fail(
        "111",
        400,
        json!({"error": {"message": "(#1) An unknown error occurred", "code": 1}}),
    );
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("WhatsApp Business (400)"), "{err}");
    let sent = rows(
        &driver,
        "SELECT waba_id, max(sent) FROM whatsapp.message_daily GROUP BY 1 ORDER BY 1",
    )
    .await;
    assert_eq!(sent[0][0], json!("111"));
    assert_eq!(as_i64(&sent[0][1]), 10);
    assert_eq!(as_i64(&sent[1][1]), 110);
    assert_eq!(count(&driver, "phone_numbers").await, 6);
    assert_eq!(count(&driver, "templates").await, 13);
    assert_eq!(count(&driver, "template_daily").await, 520);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn whatsapp_rate_limit_code_80008_is_retried_then_succeeds() {
    let fake = Fake::new();
    fake.limited.store(2, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, "phone_numbers").await, 6);
    assert_eq!(count(&driver, "message_daily").await, 240);
    assert!(meta_rate_limited(
        400,
        r#"{"error":{"code":80008,"message":"too many calls"}}"#
    ));
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn whatsapp_190_reaches_test_connection_without_the_token() {
    let fake = Fake::new();
    fake.fail(
        "",
        400,
        json!({"error": {"message": format!("Error validating access token: {TOKEN} has expired"),
            "type": "OAuthException", "code": 190, "error_subcode": 463}}),
    );
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    let err = driver.test_connection().await.unwrap_err();
    let shown = format!("{err} {err:?}");
    assert!(shown.contains("WhatsApp Business (400)"), "{shown}");
    assert!(shown.contains("code 190"), "{shown}");
    assert!(!shown.contains(TOKEN), "{shown}");
    // The check is the first WABA's id.
    assert_eq!(server.requests().len(), 1);
    assert_eq!(server.requests()[0].target, "/v26.0/111?fields=id");
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(!err.contains(TOKEN), "{err}");
    assert_eq!(count(&driver, "phone_numbers").await, 0);
    assert!(driver.source().denies_access(&DriverError::Connection {
        pool_name: "whatsapp".into(),
        message: "WhatsApp Business (400): Error validating access token (code 190)".into(),
    }));
    assert!(!driver.source().denies_access(&DriverError::Connection {
        pool_name: "whatsapp".into(),
        message: "WhatsApp Business (400): too many calls (code 80008) [rate limited]".into(),
    }));
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn whatsapp_config_checks_its_settings() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1/", &cache);
    let c = config(&env).unwrap();
    assert_eq!(c.days, 90);
    assert_eq!(c.waba_ids, ["111", "222"]);
    assert_eq!(c.api_url, "http://127.0.0.1:1");
    assert_eq!(c.api_version, "v26.0");
    for missing in [
        "CUBEJS_DB_WHATSAPP_ACCESS_TOKEN",
        "CUBEJS_DB_WHATSAPP_WABA_IDS",
    ] {
        let mut e = env.clone();
        e.remove(missing);
        let err = config(&e).unwrap_err().to_string();
        assert!(err.contains(missing), "{err}");
    }
    for (key, value, ok) in [
        ("CUBEJS_DB_WHATSAPP_WABA_IDS", "12a", false),
        ("CUBEJS_DB_WHATSAPP_WABA_IDS", " , ", false),
        ("CUBEJS_DB_WHATSAPP_WABA_IDS", "1,1, 2", true),
        ("CUBEJS_DB_WHATSAPP_DAYS", "364", true),
        ("CUBEJS_DB_WHATSAPP_DAYS", "365", false),
        ("CUBEJS_DB_WHATSAPP_DAYS", "0", false),
        ("CUBEJS_DB_WHATSAPP_API_VERSION", "v25.0", true),
        ("CUBEJS_DB_WHATSAPP_API_VERSION", "25", false),
    ] {
        let mut e = env.clone();
        e.insert(key.into(), value.into());
        assert_eq!(config(&e).is_ok(), ok, "{key}={value}");
        if let Err(err) = config(&e) {
            assert!(err.to_string().contains(key), "{err}");
        }
    }
    let mut e = env.clone();
    e.insert("CUBEJS_DB_WHATSAPP_WABA_IDS".into(), "1,1, 2".into());
    assert_eq!(config(&e).unwrap().waba_ids, ["1", "2"]);

    let mut other = env.clone();
    other.insert("CUBEJS_DB_WHATSAPP_ACCESS_TOKEN".into(), "EAAother".into());
    assert_ne!(config(&other).unwrap().cache_dir, c.cache_dir);
    assert_eq!(config(&env).unwrap().cache_dir, c.cache_dir);
    let source = WhatsAppSource::new(c.clone());
    let shown = format!("{c:?} {source:?}");
    assert!(!shown.contains(TOKEN), "{shown}");
    assert_eq!(source.entities(), ["111", "222"]);
    assert!(!source.discovers_entities());
    assert_eq!(
        source.refresh_ttl(),
        std::time::Duration::from_secs(6 * 3600)
    );
    assert_eq!(
        source.credential_fingerprint("111"),
        token_fingerprint(TOKEN)
    );
}

#[tokio::test]
async fn the_factory_builds_whatsapp() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("whatsapp", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

/// The longest window asks for no day more than a year back (today and
/// the 364 before): Meta refuses a start past one year.
#[tokio::test]
async fn whatsapp_the_longest_window_stays_within_one_year() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert("CUBEJS_DB_WHATSAPP_DAYS".into(), MAX_DAYS.to_string());
    let driver = driver_for(&env);
    driver.refresh_now().await.unwrap();
    let year_ago = today() - chrono::Months::new(12);
    for field in ["analytics.", "pricing_analytics."] {
        let oldest = starts(&server, 0, "222", field)[0];
        assert!(oldest > year_ago, "{field} starts {oldest}");
        assert_eq!(oldest, day(364), "{field}");
    }
    let mut e = env.clone();
    e.insert("CUBEJS_DB_WHATSAPP_DAYS".into(), "365".into());
    assert!(config(&e).is_err());
    let _ = std::fs::remove_dir_all(&cache);
}

/// A WABA the token cannot load for missing permissions (code 100,
/// subcode 33) is refused; code 100 alone (a bad parameter) is not.
#[tokio::test]
async fn whatsapp_a_waba_the_token_cannot_load_is_refused() {
    let fake = Fake::new();
    fake.fail(
        "222",
        400,
        json!({"error": {"message": "Unsupported get request. Object with ID '222' does not exist, \
            cannot be loaded due to missing permissions, or does not support this operation.",
            "type": "GraphMethodException", "code": 100, "error_subcode": 33}}),
    );
    fake.fail(
        "333",
        400,
        json!({"error": {"message": "Invalid parameter", "type": "OAuthException", "code": 100}}),
    );
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&env_for(&server.endpoint, &cache));
    let err = driver.source().verify_entity("222").await.unwrap_err();
    assert!(driver.source().denies_access(&err), "{err}");
    assert!(!err.to_string().contains(TOKEN), "{err}");
    let err = driver.source().verify_entity("333").await.unwrap_err();
    assert!(!driver.source().denies_access(&err), "{err}");
    driver.source().verify_entity("111").await.unwrap();
    let _ = std::fs::remove_dir_all(&cache);
}
