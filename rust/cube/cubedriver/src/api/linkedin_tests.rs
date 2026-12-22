//! `linkedin` against an in-process fake of LinkedIn's token endpoint and
//! the Marketing API (`/rest/…`). Nothing here calls LinkedIn.

use std::collections::HashMap;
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

const ACCESS_TOKEN: &str = "AQV-static-linkedin-token-secret";
const CLIENT_ID: &str = "86abcdefclient";
const CLIENT_SECRET: &str = "WPL_AP1.client-secret-xyz";
const REFRESH_TOKEN: &str = "AQX-refresh-token-secret";
const REFRESHED_TOKEN: &str = "AQV-refreshed-access-token";
const VERSION: &str = "202610";
/// Organizations and ad accounts.
const O1: &str = "1001";
const O2: &str = "1002";
const A1: &str = "501";
const A2: &str = "502";

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
}

fn day(back: i64) -> NaiveDate {
    today() - chrono::Duration::days(back)
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn ms(d: NaiveDate) -> i64 {
    d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis()
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-linkedin-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "linkedin".to_string()),
        ("CUBEJS_DB_LINKEDIN_ACCESS_TOKEN", ACCESS_TOKEN.to_string()),
        (
            "CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS",
            format!("{O1}, urn:li:organization:{O2}"),
        ),
        (
            "CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS",
            format!("{A1},urn:li:sponsoredAccount:{A2}"),
        ),
        ("CUBEJS_DB_LINKEDIN_API_URL", endpoint.to_string()),
        (
            "CUBEJS_DB_LINKEDIN_TOKEN_URL",
            format!("{endpoint}/oauth/v2/accessToken"),
        ),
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

fn config(env: &HashMap<String, String>) -> Result<LinkedInConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    LinkedInConfig::from_env_source(driver, env)
}

fn driver_with(env: &HashMap<String, String>, page_size: usize) -> ApiDriver<LinkedInSource> {
    let mut config = config(env).unwrap();
    config.page_size = page_size;
    let source = LinkedInSource::new(config);
    source.set_today(Some(today()));
    ApiDriver::idle(source).unwrap()
}

fn driver_for(endpoint: &str, cache: &Path) -> ApiDriver<LinkedInSource> {
    driver_with(&env_for(endpoint, cache), 100)
}

/// Rows the fake leaves out: (org or account, one campaign or all, first
/// day, last day).
type Hidden = (String, Option<String>, NaiveDate, NaiveDate);

/// One API call the fake received.
#[derive(Debug, Clone)]
struct Call {
    /// `shares`, `followers`, `analytics`, `campaigns`, `organization`,
    /// `network`, `account`.
    kind: &'static str,
    entity: String,
    /// The raw query string, as sent.
    query: String,
    window: Option<(NaiveDate, NaiveDate)>,
}

/// The fake LinkedIn API. Organic statistics exist for every day from
/// `day(200)` to yesterday; ad analytics from `day(200)` to today, for
/// campaigns `<account>1` and `<account>2`.
struct Fake {
    /// 0: the first values; 1, 2…: changed ones.
    phase: AtomicUsize,
    /// Org or account → the status and body each of its calls gets.
    fail: Mutex<HashMap<String, (u16, Value)>>,
    /// Answer this many calls 429 first.
    limited: AtomicUsize,
    /// Campaigns of account A1.
    campaigns: AtomicUsize,
    /// The bearer token every API call must carry.
    bearer: Mutex<String>,
    token_calls: AtomicUsize,
    calls: Mutex<Vec<Call>>,
    hidden: Mutex<Vec<Hidden>>,
    /// Ad analytics of a window longer than this many days answer 15,000
    /// elements, LinkedIn's most, the later days cut off (`usize::MAX`:
    /// never; 0: always).
    full_over_days: AtomicUsize,
}

/// The raw (still encoded) value of `name` in `query`.
fn param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
}

fn decode(raw: &str) -> String {
    url::form_urlencoded::parse(format!("x={raw}").as_bytes())
        .next()
        .unwrap()
        .1
        .into_owned()
}

fn number_after(text: &str, label: &str) -> i64 {
    let at = text
        .find(label)
        .unwrap_or_else(|| panic!("{label} in {text}"))
        + label.len();
    text[at..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap()
}

fn date_of_ms(ms: i64) -> NaiveDate {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap()
        .date_naive()
}

/// `(timeRange:(start:…,end:…),timeGranularityType:DAY)` → the days it
/// covers (end exclusive).
fn intervals_window(raw: &str) -> (NaiveDate, NaiveDate) {
    assert!(raw.starts_with("(timeRange:(start:"), "{raw}");
    assert!(raw.ends_with("),timeGranularityType:DAY)"), "{raw}");
    let start = number_after(raw, "start:");
    let end = number_after(raw, ",end:");
    assert_eq!(start % 86_400_000, 0, "{raw}");
    assert_eq!(end % 86_400_000, 0, "{raw}");
    (
        date_of_ms(start),
        date_of_ms(end) - chrono::Duration::days(1),
    )
}

/// `(start:(year:…,month:…,day:…),end:(…))` → its days (inclusive).
fn date_range_window(raw: &str) -> (NaiveDate, NaiveDate) {
    let end_at = raw.find(",end:").unwrap();
    let ymd_of = |s: &str| {
        NaiveDate::from_ymd_opt(
            number_after(s, "year:") as i32,
            number_after(s, "month:") as u32,
            number_after(s, "day:") as u32,
        )
        .unwrap()
    };
    (ymd_of(&raw[..end_at]), ymd_of(&raw[end_at..]))
}

fn days_in(window: (NaiveDate, NaiveDate), last: NaiveDate) -> Vec<NaiveDate> {
    (0..=200)
        .rev()
        .map(day)
        .filter(|d| *d >= window.0 && *d <= window.1 && *d <= last)
        .collect()
}

fn time_range(d: NaiveDate) -> Value {
    json!({"start": ms(d), "end": ms(d + chrono::Duration::days(1))})
}

fn ymd_obj(d: NaiveDate) -> Value {
    json!({"year": d.year(), "month": d.month(), "day": d.day()})
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: AtomicUsize::new(0),
            fail: Mutex::new(HashMap::new()),
            limited: AtomicUsize::new(0),
            campaigns: AtomicUsize::new(5),
            bearer: Mutex::new(ACCESS_TOKEN.to_string()),
            token_calls: AtomicUsize::new(0),
            calls: Mutex::new(Vec::new()),
            hidden: Mutex::new(Vec::new()),
            full_over_days: AtomicUsize::new(usize::MAX),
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

    /// The calls, but the engine's one-day checks of an entity
    /// (`day(2)` alone: no fetch window is that).
    fn calls(&self) -> Vec<Call> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.window != Some((day(2), day(2))))
            .cloned()
            .collect()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }

    fn hide(&self, entity: &str, campaign: Option<&str>, from: NaiveDate, to: NaiveDate) {
        self.hidden.lock().unwrap().push((
            entity.to_string(),
            campaign.map(str::to_string),
            from,
            to,
        ));
    }

    fn is_hidden(&self, entity: &str, campaign: Option<&str>, d: NaiveDate) -> bool {
        self.hidden.lock().unwrap().iter().any(|(e, c, from, to)| {
            e == entity
                && d >= *from
                && d <= *to
                && c.as_deref().is_none_or(|c| Some(c) == campaign)
        })
    }

    fn phase(&self) -> i64 {
        self.phase.load(Ordering::SeqCst) as i64
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        if request.target == "/oauth/v2/accessToken" {
            self.token_calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(request.method, "POST");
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
                json!({"access_token": REFRESHED_TOKEN, "expires_in": 5_184_000,
                    "refresh_token": REFRESH_TOKEN, "refresh_token_expires_in": 31_536_000}),
            );
        }
        assert_eq!(request.method, "GET");
        let bearer = self.bearer.lock().unwrap().clone();
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {bearer}").as_str())
        );
        assert_eq!(request.header("x-restli-protocol-version"), Some("2.0.0"));
        // Secrets never travel in a URL.
        for secret in [ACCESS_TOKEN, REFRESHED_TOKEN, CLIENT_SECRET, REFRESH_TOKEN] {
            assert!(!request.target.contains(secret), "{}", request.target);
        }
        if request.header("linkedin-version") != Some(VERSION) {
            let asked = request.header("linkedin-version").unwrap_or_default();
            return MockResponse::json(
                426,
                "application/json",
                json!({"status": 426, "code": "NONEXISTENT_VERSION",
                    "message": format!("Requested version {asked} is not active")}),
            );
        }
        let (path, query) = request
            .target
            .split_once('?')
            .map(|(p, q)| (p.to_string(), q.to_string()))
            .unwrap_or((request.target.clone(), String::new()));
        let (kind, entity, window) = if path == "/rest/organizationalEntityShareStatistics"
            || path == "/rest/organizationalEntityFollowerStatistics"
        {
            assert_eq!(param(&query, "q"), Some("organizationalEntity"));
            let urn = decode(param(&query, "organizationalEntity").unwrap());
            let org = urn
                .strip_prefix("urn:li:organization:")
                .unwrap_or_else(|| panic!("{urn}"))
                .to_string();
            let window = intervals_window(param(&query, "timeIntervals").unwrap());
            let kind = if path.ends_with("ShareStatistics") {
                "shares"
            } else {
                "followers"
            };
            (kind, org, Some(window))
        } else if path == "/rest/adAnalytics" {
            assert_eq!(param(&query, "q"), Some("analytics"));
            assert_eq!(param(&query, "pivot"), Some("CAMPAIGN"));
            assert_eq!(param(&query, "timeGranularity"), Some("DAILY"));
            let accounts = param(&query, "accounts").unwrap();
            let inner = accounts
                .strip_prefix("List(")
                .and_then(|a| a.strip_suffix(')'))
                .unwrap_or_else(|| panic!("{accounts}"));
            let account = decode(inner)
                .strip_prefix("urn:li:sponsoredAccount:")
                .unwrap()
                .to_string();
            let window = date_range_window(param(&query, "dateRange").unwrap());
            ("analytics", account, Some(window))
        } else if let Some(rest) = path.strip_prefix("/rest/adAccounts/") {
            match rest.split_once('/') {
                Some((account, "adCampaigns")) => ("campaigns", account.to_string(), None),
                None => ("account", rest.to_string(), None),
                _ => panic!("unexpected call {path}"),
            }
        } else if let Some(org) = path.strip_prefix("/rest/organizations/") {
            ("organization", org.to_string(), None)
        } else if let Some(urn) = path.strip_prefix("/rest/networkSizes/") {
            assert_eq!(
                param(&query, "edgeType"),
                Some("COMPANY_FOLLOWED_BY_MEMBER")
            );
            let org = decode(urn)
                .strip_prefix("urn:li:organization:")
                .unwrap()
                .to_string();
            ("network", org, None)
        } else {
            panic!("unexpected call {}", request.target)
        };
        if let Some((start, end)) = window {
            assert!(start <= end, "{query}");
            assert!(end - start < chrono::Duration::days(30), "{query}");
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
            return MockResponse::json(
                429,
                "application/json",
                json!({"status": 429, "message": "Resource level throttle limit for calls to this resource is reached."}),
            );
        }
        // LinkedIn keeps organic statistics for 12 months: an older start
        // (at the boundary included) is refused.
        if matches!(kind, "shares" | "followers")
            && window.is_some_and(|(start, _)| start <= day(365))
        {
            return MockResponse::json(
                400,
                "application/json",
                json!({"status": 400, "code": "PARAM_INVALID",
                    "message": "timeRange start must be within the past 12 months"}),
            );
        }
        if let Some((status, body)) = self.fail.lock().unwrap().get(&entity) {
            return MockResponse::json(*status, "application/json", body.clone());
        }
        let phase = self.phase();
        let body = match kind {
            "organization" => json!({"id": entity.parse::<i64>().unwrap(),
                "localizedName": format!("Org {entity}"), "vanityName": format!("org-{entity}")}),
            "network" => json!({"firstDegreeSize": 1000 + entity.parse::<i64>().unwrap() + phase}),
            "account" => {
                json!({"id": entity.parse::<i64>().unwrap(), "name": "Account", "currency": "USD"})
            }
            "shares" | "followers" => {
                let days = days_in(window.unwrap(), day(1));
                let mut elements: Vec<Value> = days
                    .iter()
                    .filter(|d| !self.is_hidden(&entity, None, **d))
                    .map(|d| {
                        let urn = format!("urn:li:organization:{entity}");
                        if kind == "shares" {
                            json!({"organizationalEntity": urn, "timeRange": time_range(*d),
                                "totalShareStatistics": {
                                    "impressionCount": 100 + phase * 10,
                                    "uniqueImpressionsCount": 80,
                                    "clickCount": 7, "likeCount": 5, "commentCount": 2,
                                    "shareCount": 1, "engagement": 0.05}})
                        } else {
                            json!({"organizationalEntity": urn, "timeRange": time_range(*d),
                                "followerGains": {"organicFollowerGain": 3 + phase,
                                    "paidFollowerGain": 1}})
                        }
                    })
                    .collect();
                let total = elements.len();
                let start = param(&query, "start")
                    .map(|s| s.parse::<usize>().unwrap())
                    .unwrap_or(0);
                let count = param(&query, "count")
                    .map(|s| s.parse::<usize>().unwrap())
                    .unwrap_or(10);
                elements = elements.into_iter().skip(start).take(count).collect();
                json!({"elements": elements,
                    "paging": {"start": start, "count": count, "total": total, "links": []}})
            }
            "analytics" => {
                let days = days_in(window.unwrap(), day(0));
                let mut elements = Vec::new();
                for d in days {
                    for i in 1..=2 {
                        let campaign = format!("{entity}{i}");
                        if self.is_hidden(&entity, Some(&campaign), d) {
                            continue;
                        }
                        elements.push(json!({
                            "dateRange": {"start": ymd_obj(d), "end": ymd_obj(d)},
                            "pivotValues": [format!("urn:li:sponsoredCampaign:{campaign}")],
                            "impressions": 1000 + i,
                            "clicks": 20,
                            "costInLocalCurrency": format!("{}", 12.5 + phase as f64),
                            "costInUsd": "2.5",
                            "externalWebsiteConversions": 3,
                            "conversionValueInLocalCurrency": "45.0",
                            "oneClickLeads": 1,
                        }));
                    }
                }
                let (start, end) = window.unwrap();
                let over = self.full_over_days.load(Ordering::SeqCst);
                if (end - start).num_days() as usize + 1 > over {
                    // Cut: the first day only, then elements LinkedIn
                    // counts toward its limit (of no day of the window).
                    elements.retain(|e| e["dateRange"]["start"] == ymd_obj(start));
                    let filler = json!({"dateRange": {"start": ymd_obj(day(400)), "end": ymd_obj(day(400))}});
                    elements.resize(15_000, filler);
                }
                json!({"elements": elements, "paging": {"start": 0, "count": 10, "links": []}})
            }
            "campaigns" => {
                assert_eq!(param(&query, "q"), Some("search"));
                let n = if entity == A1 {
                    self.campaigns.load(Ordering::SeqCst)
                } else {
                    1
                };
                let all: Vec<Value> = (1..=n)
                    .map(|i| {
                        json!({
                            "id": format!("{entity}{i}").parse::<i64>().unwrap(),
                            "name": format!("Campaign {i}"),
                            "status": "ACTIVE",
                            "type": "SPONSORED_UPDATES",
                            "objectiveType": "WEBSITE_VISIT",
                            "costType": "CPM",
                            "account": format!("urn:li:sponsoredAccount:{entity}"),
                            "campaignGroup": "urn:li:sponsoredCampaignGroup:77",
                            "dailyBudget": {"amount": "50", "currencyCode": "EUR"},
                            "unitCost": {"amount": "8.5", "currencyCode": "EUR"},
                        })
                    })
                    .collect();
                let size = param(&query, "pageSize")
                    .map(|s| s.parse::<usize>().unwrap())
                    .unwrap_or(100);
                let from = param(&query, "pageToken")
                    .map(|t| {
                        decode(t)
                            .strip_prefix("tok/")
                            .unwrap()
                            .parse::<usize>()
                            .unwrap()
                    })
                    .unwrap_or(0);
                let page: Vec<Value> = all.iter().skip(from).take(size).cloned().collect();
                let mut metadata = json!({});
                if from + size < all.len() {
                    // A token with characters that must be encoded.
                    metadata["nextPageToken"] = json!(format!("tok/{}", from + size));
                }
                json!({"elements": page, "metadata": metadata})
            }
            other => panic!("unexpected kind {other}"),
        };
        MockResponse::json(200, "application/json", body)
    }
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    MockServer::start(move |request| fake.answer(request)).await
}

async fn rows(driver: &ApiDriver<LinkedInSource>, sql: &str) -> Vec<Vec<Value>> {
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

async fn count(driver: &ApiDriver<LinkedInSource>, sql: &str) -> i64 {
    as_i64(&rows(driver, sql).await[0][0])
}

fn assert_no_secret(text: &str) {
    for secret in [ACCESS_TOKEN, CLIENT_SECRET, REFRESH_TOKEN, REFRESHED_TOKEN] {
        assert!(!text.contains(secret), "{text}");
    }
}

/// The windows asked for `kind` of `entity`, in order.
fn windows(fake: &Fake, entity: &str, kind: &str) -> Vec<(NaiveDate, NaiveDate)> {
    let mut out: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    for c in fake.calls() {
        if c.entity == entity && c.kind == kind {
            let w = c.window.unwrap();
            // Pages of one window count once.
            if out.last() != Some(&w) {
                out.push(w);
            }
        }
    }
    out
}

#[test]
fn rest_li_values_are_encoded_exactly() {
    assert_eq!(
        encode_urn("urn:li:sponsoredAccount:501"),
        "urn%3Ali%3AsponsoredAccount%3A501"
    );
    assert_eq!(
        rest_list(&["urn:li:sponsoredAccount:501", "urn:li:sponsoredAccount:502"]),
        "List(urn%3Ali%3AsponsoredAccount%3A501,urn%3Ali%3AsponsoredAccount%3A502)"
    );
    let start = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
    let end = NaiveDate::from_ymd_opt(2026, 5, 30).unwrap();
    // End exclusive: the day after the last one, at 00:00 UTC.
    assert_eq!(
        time_intervals(start, end),
        "(timeRange:(start:1777593600000,end:1780185600000),timeGranularityType:DAY)"
    );
    assert_eq!(
        date_range(start, end),
        "(start:(year:2026,month:5,day:1),end:(year:2026,month:5,day:30))"
    );
}

#[tokio::test]
async fn linkedin_fetches_five_tables() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    // The exact Rest.li query strings.
    let calls = fake.calls();
    let first = |kind: &str| {
        calls
            .iter()
            .find(|c| {
                c.kind == kind
                    && c.entity
                        == if kind == "analytics" || kind == "campaigns" {
                            A1
                        } else {
                            O1
                        }
            })
            .unwrap_or_else(|| panic!("no {kind} call"))
            .query
            .clone()
    };
    let intervals = format!(
        "(timeRange:(start:{},end:{}),timeGranularityType:DAY)",
        ms(day(90)),
        ms(day(60))
    );
    assert_eq!(
        first("shares"),
        format!(
            "q=organizationalEntity&organizationalEntity=urn%3Ali%3Aorganization%3A{O1}\
             &timeIntervals={intervals}&start=0&count=100"
        )
    );
    assert_eq!(
        first("followers"),
        format!(
            "q=organizationalEntity&organizationalEntity=urn%3Ali%3Aorganization%3A{O1}\
             &timeIntervals={intervals}&start=0&count=100"
        )
    );
    let (s, e) = (day(90), day(61));
    assert_eq!(
        first("analytics"),
        format!(
            "q=analytics&pivot=CAMPAIGN&timeGranularity=DAILY\
             &dateRange=(start:(year:{},month:{},day:{}),end:(year:{},month:{},day:{}))\
             &accounts=List(urn%3Ali%3AsponsoredAccount%3A{A1})\
             &fields=dateRange,pivotValues,impressions,clicks,costInLocalCurrency,costInUsd,\
             externalWebsiteConversions,conversionValueInLocalCurrency,oneClickLeads",
            s.year(),
            s.month(),
            s.day(),
            e.year(),
            e.month(),
            e.day()
        )
    );
    assert_eq!(first("campaigns"), "q=search&pageSize=100");

    // Organic: 90 days back to yesterday; ads: to today. 30 days a call,
    // oldest first, per organization / account.
    for org in [O1, O2] {
        for kind in ["shares", "followers"] {
            assert_eq!(
                windows(&fake, org, kind),
                vec![(day(90), day(61)), (day(60), day(31)), (day(30), day(1))],
                "{org} {kind}"
            );
        }
    }
    for account in [A1, A2] {
        assert_eq!(
            windows(&fake, account, "analytics"),
            vec![
                (day(90), day(61)),
                (day(60), day(31)),
                (day(30), day(1)),
                (day(0), day(0)),
            ],
            "{account}"
        );
    }

    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.page_daily").await,
        180
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.follower_daily").await,
        180
    );
    // 91 days × 2 campaigns × 2 accounts.
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.ad_daily").await,
        364
    );
    assert_eq!(
        count(
            &driver,
            "SELECT count(*) FROM (SELECT DISTINCT account_id, campaign_id, date FROM linkedin.ad_daily)"
        )
        .await,
        364
    );

    let r = rows(
        &driver,
        &format!(
            "SELECT organization_id, impressions, unique_impressions, clicks, likes, comments, shares, \
             engagement, typeof(date), typeof(impressions), typeof(engagement) \
             FROM linkedin.page_daily WHERE date = DATE '{}' AND organization_id = '{O2}'",
            ymd(day(3))
        ),
    )
    .await;
    assert_eq!(r.len(), 1);
    let r = &r[0];
    assert_eq!(r[0], json!(O2));
    assert_eq!(as_i64(&r[1]), 100);
    assert_eq!(as_i64(&r[2]), 80);
    assert_eq!(as_i64(&r[3]), 7);
    assert_eq!(as_i64(&r[4]), 5);
    assert_eq!(as_i64(&r[5]), 2);
    assert_eq!(as_i64(&r[6]), 1);
    assert!((as_f64(&r[7]) - 0.05).abs() < 1e-9);
    assert_eq!(r[8], json!("DATE"));
    assert_eq!(r[9], json!("BIGINT"));
    assert_eq!(r[10], json!("DOUBLE"));

    let r = rows(
        &driver,
        &format!(
            "SELECT organization_id, organic_follower_gain, paid_follower_gain \
             FROM linkedin.follower_daily WHERE date = DATE '{}' AND organization_id = '{O1}'",
            ymd(day(1))
        ),
    )
    .await;
    assert_eq!(r.len(), 1);
    assert_eq!(as_i64(&r[0][1]), 3);
    assert_eq!(as_i64(&r[0][2]), 1);

    let r = rows(
        &driver,
        &format!(
            "SELECT account_id, campaign_id, impressions, clicks, cost, cost_usd, conversions, \
             conversion_value, leads, typeof(cost) FROM linkedin.ad_daily \
             WHERE date = DATE '{}' AND campaign_id = '{A2}2'",
            ymd(day(0))
        ),
    )
    .await;
    assert_eq!(r.len(), 1);
    let r = &r[0];
    assert_eq!(r[0], json!(A2));
    assert_eq!(r[1], json!(format!("{A2}2")));
    assert_eq!(as_i64(&r[2]), 1002);
    assert_eq!(as_i64(&r[3]), 20);
    assert!((as_f64(&r[4]) - 12.5).abs() < 1e-9);
    assert!((as_f64(&r[5]) - 2.5).abs() < 1e-9);
    assert!((as_f64(&r[6]) - 3.0).abs() < 1e-9);
    assert!((as_f64(&r[7]) - 45.0).abs() < 1e-9);
    assert_eq!(as_i64(&r[8]), 1);
    assert_eq!(r[9], json!("DOUBLE"));

    let r = rows(
        &driver,
        "SELECT organization_id, name, vanity_name, followers FROM linkedin.organizations \
         ORDER BY organization_id",
    )
    .await;
    assert_eq!(r.len(), 2);
    assert_eq!(r[0][0], json!(O1));
    assert_eq!(r[0][1], json!("Org 1001"));
    assert_eq!(r[0][2], json!("org-1001"));
    assert_eq!(as_i64(&r[0][3]), 2001);

    let r = rows(
        &driver,
        "SELECT account_id, id, name, status, type, objective_type, cost_type, campaign_group_id, \
         daily_budget, currency FROM linkedin.ad_campaigns ORDER BY id",
    )
    .await;
    assert_eq!(r.len(), 6);
    assert_eq!(r[0][0], json!(A1));
    assert_eq!(r[0][1], json!(format!("{A1}1")));
    assert_eq!(r[0][2], json!("Campaign 1"));
    assert_eq!(r[0][3], json!("ACTIVE"));
    assert_eq!(r[0][4], json!("SPONSORED_UPDATES"));
    assert_eq!(r[0][5], json!("WEBSITE_VISIT"));
    assert_eq!(r[0][6], json!("CPM"));
    assert_eq!(r[0][7], json!("77"));
    assert!((as_f64(&r[0][8]) - 50.0).abs() < 1e-9);
    assert_eq!(r[0][9], json!("EUR"));
    assert_eq!(r[5][0], json!(A2));
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_pages_with_start_count_and_page_tokens() {
    let fake = Fake::new();
    fake.campaigns.store(25, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_with(&env_for(&server.endpoint, &cache), 10);
    driver.refresh_now().await.unwrap();

    // A 30-day window is 3 pages of 10, each asked once.
    let pages: Vec<String> = fake
        .calls()
        .iter()
        .filter(|c| c.kind == "shares" && c.entity == O1 && c.window == Some((day(90), day(61))))
        .map(|c| {
            format!(
                "{}/{}",
                param(&c.query, "start").unwrap(),
                param(&c.query, "count").unwrap()
            )
        })
        .collect();
    assert_eq!(pages, ["0/10", "10/10", "20/10"]);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.page_daily").await,
        180
    );
    assert_eq!(
        count(
            &driver,
            "SELECT count(*) FROM (SELECT DISTINCT organization_id, date FROM linkedin.page_daily)"
        )
        .await,
        180
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.follower_daily").await,
        180
    );

    // Campaigns follow the page token: 25 campaigns, 10 a page, 3 pages.
    let tokens: Vec<Option<String>> = fake
        .calls()
        .iter()
        .filter(|c| c.kind == "campaigns" && c.entity == A1)
        .map(|c| param(&c.query, "pageToken").map(str::to_string))
        .collect();
    assert_eq!(
        tokens,
        [
            None,
            Some("tok%2F10".to_string()),
            Some("tok%2F20".to_string())
        ]
    );
    assert_eq!(
        count(
            &driver,
            &format!(
                "SELECT count(DISTINCT id) FROM linkedin.ad_campaigns WHERE account_id = '{A1}'"
            )
        )
        .await,
        25
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.ad_campaigns").await,
        26
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_refetches_7_organic_and_30_ad_days_and_replaces_ranges() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();

    // Second refresh, new values: from newest − 7 per entity.
    fake.clear();
    fake.phase.store(1, Ordering::SeqCst);
    // Campaign A1-2 is gone on day−5..day−3; O2 stops answering days in its window.
    fake.hide(A1, Some(&format!("{A1}2")), day(5), day(3));
    fake.hide(O2, None, day(8), day(1));
    driver.refresh_now().await.unwrap();
    for org in [O1, O2] {
        for kind in ["shares", "followers"] {
            assert_eq!(
                windows(&fake, org, kind),
                vec![(day(8), day(1))],
                "{org} {kind}"
            );
        }
    }
    for account in [A1, A2] {
        assert_eq!(
            windows(&fake, account, "analytics"),
            // Conversions arrive up to 30 days after the click.
            vec![(day(30), day(1)), (day(0), day(0))],
            "{account}"
        );
    }
    // day−9 keeps its old value, day−8 has the new one; no duplicates.
    let impressions = |d: NaiveDate, org: &'static str| {
        let driver = &driver;
        async move {
            rows(
                driver,
                &format!(
                    "SELECT impressions FROM linkedin.page_daily WHERE organization_id = '{org}' \
                     AND date = DATE '{}'",
                    ymd(d)
                ),
            )
            .await
        }
    };
    assert_eq!(as_i64(&impressions(day(9), O1).await[0][0]), 100);
    assert_eq!(as_i64(&impressions(day(8), O1).await[0][0]), 110);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.page_daily").await,
        180 - 8
    );
    // O2's range is emptied; its older days stay.
    assert!(impressions(day(8), O2).await.is_empty());
    assert_eq!(as_i64(&impressions(day(9), O2).await[0][0]), 100);
    // A1-2 is removed on the 3 days it is gone; the rest is updated.
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.ad_daily").await,
        364 - 3
    );
    let cost = rows(
        &driver,
        &format!(
            "SELECT cost FROM linkedin.ad_daily WHERE campaign_id = '{A1}1' AND date = DATE '{}'",
            ymd(day(7))
        ),
    )
    .await;
    assert!((as_f64(&cost[0][0]) - 13.5).abs() < 1e-9);
    // A conversion-window day (day−30) is updated too; day−31 is not.
    let cost_on = |d: NaiveDate| {
        let driver = &driver;
        async move {
            as_f64(
                &rows(
                    driver,
                    &format!(
                        "SELECT cost FROM linkedin.ad_daily WHERE campaign_id = '{A1}1' AND date = DATE '{}'",
                        ymd(d)
                    ),
                )
                .await[0][0],
            )
        }
    };
    assert!((cost_on(day(30)).await - 13.5).abs() < 1e-9);
    assert!((cost_on(day(31)).await - 12.5).abs() < 1e-9);

    // O2 now resumes from its own newest date (day−9) − 7, so an idle
    // connection has no gap; O1 from day−1 − 7, to a later today.
    fake.clear();
    let later = today() + chrono::Duration::days(20);
    driver.source().set_today(Some(later));
    driver.refresh_now().await.unwrap();
    // later − 1 is day(−19).
    assert_eq!(
        windows(&fake, O2, "shares"),
        vec![(day(16), day(-13)), (day(-14), day(-19))]
    );
    assert_eq!(windows(&fake, O1, "shares"), vec![(day(8), day(-19))]);
    assert_eq!(
        windows(&fake, A1, "analytics"),
        vec![(day(30), day(1)), (day(0), day(-20))]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_organic_windows_stop_at_360_days() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = with(
        &env_for(&server.endpoint, &cache),
        &[("CUBEJS_DB_LINKEDIN_DAYS", Some("365"))],
    );
    let driver = driver_with(&env, 100);
    // Organic statistics start 360 days back (inside LinkedIn's 12
    // months), so no organization fails at the boundary; ads read 365.
    driver.refresh_now().await.unwrap();
    for org in [O1, O2] {
        let w = windows(&fake, org, "shares");
        assert_eq!(w.first().map(|w| w.0), Some(day(360)), "{org}");
        assert_eq!(w.last().map(|w| w.1), Some(day(1)), "{org}");
        assert_eq!(
            windows(&fake, org, "followers").first().map(|w| w.0),
            Some(day(360))
        );
    }
    assert_eq!(
        windows(&fake, A1, "analytics").first().map(|w| w.0),
        Some(day(365))
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.page_daily").await,
        400
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_one_failing_entity_keeps_the_others() {
    let fake = Fake::new();
    let server_error = json!({"status": 500, "message": "Internal Server Error"});
    fake.fail(O2, 500, server_error.clone());
    fake.fail(A2, 500, server_error);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);

    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("Internal Server Error"), "{err}");
    assert_no_secret(&err);
    let by = |sql: String| {
        let driver = &driver;
        async move { count(driver, &sql).await }
    };
    for table in ["page_daily", "follower_daily"] {
        assert_eq!(
            by(format!(
                "SELECT count(*) FROM linkedin.{table} WHERE organization_id = '{O1}'"
            ))
            .await,
            90
        );
        assert_eq!(
            by(format!(
                "SELECT count(*) FROM linkedin.{table} WHERE organization_id = '{O2}'"
            ))
            .await,
            0
        );
    }
    assert_eq!(
        by(format!(
            "SELECT count(*) FROM linkedin.ad_daily WHERE account_id = '{A1}'"
        ))
        .await,
        182
    );
    assert_eq!(
        by("SELECT count(*) FROM linkedin.organizations".into()).await,
        1
    );
    assert_eq!(
        by("SELECT count(*) FROM linkedin.ad_campaigns".into()).await,
        5
    );

    // Both recover, then O1 and A1 fail (LinkedIn cannot answer; a
    // refusal, 401/403, would hide their rows from this credential, see
    // `gate_tests`): their rows stay, the others update.
    fake.heal(O2);
    fake.heal(A2);
    driver.refresh_now().await.unwrap();
    fake.phase.store(1, Ordering::SeqCst);
    let unavailable = json!({"status": 503, "code": "SERVICE_UNAVAILABLE",
        "message": "Service temporarily unavailable"});
    fake.fail(O1, 503, unavailable.clone());
    fake.fail(A1, 503, unavailable);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("LinkedIn (503)"), "{err}");
    let value = |sql: String| {
        let driver = &driver;
        async move { as_i64(&rows(driver, &sql).await[0][0]) }
    };
    let d1 = ymd(day(1));
    assert_eq!(
        value(format!("SELECT impressions FROM linkedin.page_daily WHERE organization_id = '{O1}' AND date = DATE '{d1}'")).await,
        100
    );
    assert_eq!(
        value(format!("SELECT impressions FROM linkedin.page_daily WHERE organization_id = '{O2}' AND date = DATE '{d1}'")).await,
        110
    );
    assert_eq!(
        value(format!(
            "SELECT followers FROM linkedin.organizations WHERE organization_id = '{O1}'"
        ))
        .await,
        2001
    );
    assert_eq!(
        value(format!(
            "SELECT followers FROM linkedin.organizations WHERE organization_id = '{O2}'"
        ))
        .await,
        2003
    );
    assert_eq!(
        by("SELECT count(*) FROM linkedin.ad_campaigns".into()).await,
        6
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_campaigns_are_replaced_whole() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    fake.campaigns.store(2, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    let ids = rows(&driver, "SELECT id FROM linkedin.ad_campaigns ORDER BY id").await;
    let ids: Vec<&str> = ids.iter().map(|r| r[0].as_str().unwrap()).collect();
    assert_eq!(ids, ["5011", "5012", "5021"]);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_unauthorized_reaches_test_connection() {
    let fake = Fake::new();
    let unauthorized = json!({"status": 401, "serviceErrorCode": 65600,
        "code": "INVALID_ACCESS_TOKEN", "message": "Invalid access token"});
    for e in [O1, O2, A1, A2] {
        fake.fail(e, 401, unauthorized.clone());
    }
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);

    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("LinkedIn (401)"), "{err}");
    assert!(err.contains("INVALID_ACCESS_TOKEN"), "{err}");
    assert!(err.contains("Invalid access token"), "{err}");
    assert!(err.contains(O1), "{err}");
    assert_no_secret(&err);
    // One small call, not retried.
    let calls = fake.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].kind, "organization");

    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("INVALID_ACCESS_TOKEN"), "{err}");
    assert_no_secret(&err);
    assert_no_secret(&driver.last_refresh_error().unwrap_or_default());
    assert_no_secret(&format!("{:?}", driver.source()));
    for table in [
        "organizations",
        "page_daily",
        "follower_daily",
        "ad_campaigns",
        "ad_daily",
    ] {
        assert_eq!(
            count(&driver, &format!("SELECT count(*) FROM linkedin.{table}")).await,
            0,
            "{table}"
        );
    }
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_test_connection_succeeds() {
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
            ("organization", O1.to_string()),
            ("organization", O2.to_string()),
            ("account", A1.to_string()),
            ("account", A2.to_string()),
        ]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_rate_limit_is_retried() {
    let fake = Fake::new();
    fake.limited.store(2, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.page_daily").await,
        180
    );

    // Throttled past every retry: that refresh fails, the data stays.
    fake.limited.store(1000, Ordering::SeqCst);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("LinkedIn (429)"), "{err}");
    fake.limited.store(0, Ordering::SeqCst);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.page_daily").await,
        180
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_unsupported_version_names_the_setting() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = with(
        &env_for(&server.endpoint, &cache),
        &[("CUBEJS_DB_LINKEDIN_API_VERSION", Some("202301"))],
    );
    let driver = driver_with(&env, 100);
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("LinkedIn (426)"), "{err}");
    assert!(err.contains("CUBEJS_DB_LINKEDIN_API_VERSION"), "{err}");
    assert!(err.contains("202301"), "{err}");
    assert_no_secret(&err);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_uses_the_refresh_token_when_configured() {
    let fake = Fake::new();
    *fake.bearer.lock().unwrap() = REFRESHED_TOKEN.to_string();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = with(
        &env_for(&server.endpoint, &cache),
        &[
            ("CUBEJS_DB_LINKEDIN_ACCESS_TOKEN", None),
            ("CUBEJS_DB_LINKEDIN_CLIENT_ID", Some(CLIENT_ID)),
            ("CUBEJS_DB_LINKEDIN_CLIENT_SECRET", Some(CLIENT_SECRET)),
            ("CUBEJS_DB_LINKEDIN_REFRESH_TOKEN", Some(REFRESH_TOKEN)),
        ],
    );
    let driver = driver_with(&env, 100);
    driver.refresh_now().await.unwrap();
    assert!(fake.token_calls.load(Ordering::SeqCst) >= 1);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.ad_daily").await,
        364
    );
    assert_no_secret(&format!("{:?}", driver.source()));
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn linkedin_tables_of_a_missing_kind_stay_empty() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = with(
        &env_for(&server.endpoint, &cache),
        &[("CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS", None)],
    );
    let driver = driver_with(&env, 100);
    driver.refresh_now().await.unwrap();
    assert!(fake
        .calls()
        .iter()
        .all(|c| !["analytics", "campaigns", "account"].contains(&c.kind)));
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.ad_daily").await,
        0
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.ad_campaigns").await,
        0
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM linkedin.page_daily").await,
        180
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn linkedin_errors_and_messages() {
    let body = json!({"status": 401, "serviceErrorCode": 65600,
        "code": "INVALID_ACCESS_TOKEN", "message": "Invalid access token"})
    .to_string();
    assert_eq!(
        linkedin_message(&body),
        "INVALID_ACCESS_TOKEN: Invalid access token"
    );
    assert_eq!(
        linkedin_message(&json!({"status": 500, "message": "Oops"}).to_string()),
        "Oops"
    );
    assert_eq!(linkedin_message("not json"), "not json");
    assert!(version_refused(426, ""));
    assert!(version_refused(
        400,
        &json!({"status": 400, "code": "VERSION_MISSING", "message": "A version must be present"})
            .to_string()
    ));
    assert!(version_refused(
        400,
        &json!({"status": 400, "code": "NONEXISTENT_VERSION", "message": "Requested version 202301 is not active"}).to_string()
    ));
    assert!(!version_refused(
        401,
        &json!({"status": 401, "code": "INVALID_ACCESS_TOKEN", "message": "Invalid access token"})
            .to_string()
    ));
}

#[test]
fn linkedin_config_checks_its_settings() {
    let cache = scratch_dir();
    let base = env_for("http://127.0.0.1:1", &cache);
    let cfg = |changes: &[(&str, Option<&str>)]| config(&with(&base, changes));
    let ok = cfg(&[]).unwrap();
    assert_eq!(ok.organization_ids, vec![O1.to_string(), O2.to_string()]);
    assert_eq!(ok.ad_account_ids, vec![A1.to_string(), A2.to_string()]);
    assert_eq!(ok.days, 90);
    assert_eq!(ok.api_version, DEFAULT_API_VERSION);
    assert_eq!(DEFAULT_API_VERSION, "202610");
    assert_eq!(ok.page_size, 100);
    assert!(ok.cache_dir.starts_with(&cache));
    assert!(!ok.uses_refresh_token());

    // A credential is needed: the token, or all three refresh settings.
    let err = cfg(&[("CUBEJS_DB_LINKEDIN_ACCESS_TOKEN", None)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("CUBEJS_DB_LINKEDIN_ACCESS_TOKEN"), "{err}");
    let err = cfg(&[
        ("CUBEJS_DB_LINKEDIN_CLIENT_ID", Some(CLIENT_ID)),
        ("CUBEJS_DB_LINKEDIN_REFRESH_TOKEN", Some(REFRESH_TOKEN)),
    ])
    .unwrap_err()
    .to_string();
    assert!(err.contains("CUBEJS_DB_LINKEDIN_CLIENT_SECRET"), "{err}");
    assert_no_secret(&err);
    let refresh = cfg(&[
        ("CUBEJS_DB_LINKEDIN_ACCESS_TOKEN", None),
        ("CUBEJS_DB_LINKEDIN_CLIENT_ID", Some(CLIENT_ID)),
        ("CUBEJS_DB_LINKEDIN_CLIENT_SECRET", Some(CLIENT_SECRET)),
        ("CUBEJS_DB_LINKEDIN_REFRESH_TOKEN", Some(REFRESH_TOKEN)),
    ])
    .unwrap();
    assert!(refresh.uses_refresh_token());
    assert_ne!(refresh.cache_dir, ok.cache_dir);
    assert_eq!(
        config(&with(
            &env_for("http://x", &cache),
            &[("CUBEJS_DB_LINKEDIN_TOKEN_URL", None)]
        ))
        .unwrap()
        .token_url,
        DEFAULT_TOKEN_URL
    );

    // At least one organization or ad account; ids are numbers or URNs.
    let err = cfg(&[
        ("CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS", None),
        ("CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS", None),
    ])
    .unwrap_err()
    .to_string();
    assert!(err.contains("CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS"), "{err}");
    assert!(err.contains("CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS"), "{err}");
    let only_ads = cfg(&[("CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS", None)]).unwrap();
    assert!(only_ads.organization_ids.is_empty());
    for (var, bad) in [
        ("CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS", "acme"),
        ("CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS", "urn:li:organization:5"),
    ] {
        let err = cfg(&[(var, Some(bad))]).unwrap_err().to_string();
        assert!(err.contains(var) && err.contains(bad), "{err}");
    }
    let dup = cfg(&[(
        "CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS",
        Some("1001,urn:li:organization:1001"),
    )])
    .unwrap();
    assert_eq!(dup.organization_ids, vec![O1.to_string()]);

    assert_eq!(
        cfg(&[("CUBEJS_DB_LINKEDIN_DAYS", Some("365"))])
            .unwrap()
            .days,
        365
    );
    for bad in ["0", "366", "x"] {
        let err = cfg(&[("CUBEJS_DB_LINKEDIN_DAYS", Some(bad))])
            .unwrap_err()
            .to_string();
        assert!(err.contains("CUBEJS_DB_LINKEDIN_DAYS"), "{err}");
    }
    assert_eq!(
        cfg(&[("CUBEJS_DB_LINKEDIN_API_VERSION", Some("202509.01"))])
            .unwrap()
            .api_version,
        "202509.01"
    );
    for bad in ["v2", "2025-09", "20250"] {
        let err = cfg(&[("CUBEJS_DB_LINKEDIN_API_VERSION", Some(bad))])
            .unwrap_err()
            .to_string();
        assert!(err.contains("CUBEJS_DB_LINKEDIN_API_VERSION"), "{err}");
    }

    // The cache belongs to the credential and the entities.
    assert_eq!(cfg(&[]).unwrap().cache_dir, ok.cache_dir);
    for (var, value) in [
        ("CUBEJS_DB_LINKEDIN_ACCESS_TOKEN", "AQV-other"),
        ("CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS", "1001"),
        ("CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS", "501"),
    ] {
        assert_ne!(
            cfg(&[(var, Some(value))]).unwrap().cache_dir,
            ok.cache_dir,
            "{var}"
        );
    }

    // A named data source reads its own variables.
    let mut named = base.clone();
    named.insert("CUBEJS_DATASOURCES".into(), "default,li".into());
    named.insert(
        "CUBEJS_DS_LI_DB_LINKEDIN_ACCESS_TOKEN".into(),
        ACCESS_TOKEN.into(),
    );
    named.insert(
        "CUBEJS_DS_LI_DB_LINKEDIN_AD_ACCOUNT_IDS".into(),
        "777".into(),
    );
    let driver = DriverConfig::from_env_source(&named, Some("li"), false).unwrap();
    let li = LinkedInConfig::from_env_source(driver, &named).unwrap();
    assert_eq!(li.ad_account_ids, vec!["777".to_string()]);
    assert!(li.organization_ids.is_empty());
}

#[test]
fn linkedin_debug_hides_secrets() {
    let cache = scratch_dir();
    let env = with(
        &env_for("http://127.0.0.1:1", &cache),
        &[
            ("CUBEJS_DB_LINKEDIN_ACCESS_TOKEN", None),
            ("CUBEJS_DB_LINKEDIN_CLIENT_ID", Some(CLIENT_ID)),
            ("CUBEJS_DB_LINKEDIN_CLIENT_SECRET", Some(CLIENT_SECRET)),
            ("CUBEJS_DB_LINKEDIN_REFRESH_TOKEN", Some(REFRESH_TOKEN)),
        ],
    );
    let text = format!("{:?}", config(&env).unwrap());
    assert_no_secret(&text);
    assert!(text.contains(O1), "{text}");
    let text = format!(
        "{:?}",
        config(&env_for("http://127.0.0.1:1", &cache)).unwrap()
    );
    assert_no_secret(&text);
}

#[tokio::test]
async fn the_factory_builds_linkedin() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("linkedin", driver_config, &env).unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

/// adAnalytics answers at most 15,000 elements and cuts the rest without a
/// word: a full answer is asked again in two halves (down to one day), so
/// no day of the range is lost; a single day still full fails its chunk,
/// whose stored rows stay (never replaced by a cut answer).
#[tokio::test]
async fn linkedin_a_full_ad_analytics_answer_never_drops_rows() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    let all = "SELECT count(*) FROM linkedin.ad_daily";
    let stored = count(&driver, all).await;
    let cost_on = |d: NaiveDate| {
        let driver = &driver;
        async move {
            as_f64(
                &rows(
                    driver,
                    &format!(
                        "SELECT cost FROM linkedin.ad_daily WHERE campaign_id = '{A1}1' AND date = DATE '{}'",
                        ymd(d)
                    ),
                )
                .await[0][0],
            )
        }
    };

    // Windows of over 3 days are full: split until they are not.
    fake.clear();
    fake.phase.store(1, Ordering::SeqCst);
    fake.full_over_days.store(3, Ordering::SeqCst);
    driver.refresh_now().await.unwrap();
    assert_eq!(count(&driver, all).await, stored, "rows lost to a cut answer");
    for d in [day(30), day(16), day(2), day(1), day(0)] {
        assert!((cost_on(d).await - 13.5).abs() < 1e-9, "{d} not refreshed");
    }
    let asked = windows(&fake, A1, "analytics");
    assert!(asked.contains(&(day(30), day(1))), "{asked:?}");
    assert!(asked.iter().any(|(s, e)| (*e - *s).num_days() < 3), "{asked:?}");

    // Even one day is full: that chunk fails, its rows stay as they were.
    fake.phase.store(2, Ordering::SeqCst);
    fake.full_over_days.store(0, Ordering::SeqCst);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("15000"), "{err}");
    assert_no_secret(&err);
    assert_eq!(count(&driver, all).await, stored, "a cut answer removed rows");
    for d in [day(30), day(1), day(0)] {
        assert!((cost_on(d).await - 13.5).abs() < 1e-9, "{d} replaced by a cut answer");
    }
    let _ = std::fs::remove_dir_all(&cache);
}
