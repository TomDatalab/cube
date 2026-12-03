//! Google Business Profile (`CUBEJS_DB_TYPE=gbp`): the locations a user
//! manages, their daily performance, monthly search keywords and reviews,
//! as tables of the `gbp` schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `locations` | location_id, account_id, title, address, locality, administrative_area, postal_code, region_code, primary_category, primary_category_id, phone, website, place_id, maps_uri | snapshot per location |
//! | `location_daily` | date, location_id, one BIGINT column per [`METRICS`] daily metric | per location and date range |
//! | `search_keywords_monthly` | month, location_id, keyword, impressions, impressions_threshold | per location and month |
//! | `reviews` | review_id, location_id, star_rating, comment, create_time, update_time, reply_comment, reply_update_time | snapshot per location |
//!
//! Each location (`locations/{id}`) is an entity: checked with a Business
//! Information `locations.get` of its own, stored on its own. The locations
//! are those of `CUBEJS_DB_GBP_LOCATION_IDS`, else every location of the
//! accounts (`CUBEJS_DB_GBP_ACCOUNT_IDS`, else every account the user has,
//! from the Account Management API), found again at each refresh. The
//! account of a location (for its reviews, My Business v4) and its
//! details come from that listing, read once per refresh.
//!
//! `location_daily` (Performance API `fetchMultiDailyMetricsTimeSeries`)
//! reads `days` days up to yesterday the first time; then from
//! [`REFETCH_DAYS`] before the newest date stored (the data arrives days
//! late), [`CHUNK_DAYS`] days per call, each chunk replacing that
//! location's rows of its dates. A day Google returns no value for has no
//! row; a value Google leaves out of a dated value is zero (the API omits
//! zeros); a metric with no dated value on a day that has others is null.
//! `search_keywords_monthly` reads one whole month per call (Google sums
//! a keyword over the months asked for), from the month `days` ago to the
//! last whole month, then again from the newest month stored. A count
//! under Google's privacy threshold has no `impressions`, only
//! `impressions_threshold` (the count is lower). A location that fails
//! keeps its rows and does not stop the others. Refreshed every 6 hours.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_GBP_CLIENT_ID` | | OAuth client (scope [`GBP_SCOPE`]) |
//! | `CUBEJS_DB_GBP_CLIENT_SECRET` | | |
//! | `CUBEJS_DB_GBP_REFRESH_TOKEN` | | of a user who manages the locations |
//! | `CUBEJS_DB_GBP_ACCOUNT_IDS` | every account | comma-separated (`123` or `accounts/123`) |
//! | `CUBEJS_DB_GBP_LOCATION_IDS` | every location | comma-separated (`456` or `locations/456`) |
//! | `CUBEJS_DB_GBP_DAYS` | `540` | 1 to 540 (Google keeps about 18 months) |
//! | `CUBEJS_DB_GBP_API_URL` | each API's own host | one base URL for every API (tests) |
//! | `CUBEJS_DB_GOOGLE_TOKEN_URL` | `https://oauth2.googleapis.com/token` | |
//!
//! The client secret and the refresh token go only in the token request's
//! form; neither reaches a message, a log line or `Debug`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use super::auth::{RefreshTokenProvider, DEFAULT_TOKEN_URI};
use super::http::{ApiHttp, Auth, HttpPolicy};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

/// The OAuth scope the refresh token must have been granted.
pub const GBP_SCOPE: &str = "https://www.googleapis.com/auth/business.manage";
pub const DEFAULT_ACCOUNT_URL: &str = "https://mybusinessaccountmanagement.googleapis.com";
pub const DEFAULT_INFO_URL: &str = "https://mybusinessbusinessinformation.googleapis.com";
pub const DEFAULT_PERFORMANCE_URL: &str = "https://businessprofileperformance.googleapis.com";
pub const DEFAULT_REVIEWS_URL: &str = "https://mybusiness.googleapis.com";
pub const DEFAULT_DAYS: u32 = 540;
pub const MAX_DAYS: u32 = 540;
/// Days before the newest date stored read again on each later refresh.
pub const REFETCH_DAYS: i64 = 7;
/// Days asked for per Performance API call.
pub const CHUNK_DAYS: i64 = 90;
/// Time between two refreshes.
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);
/// The most pages read of one list (a token that never ends stops there).
const MAX_PAGES: usize = 10_000;

const SERVICE: &str = "Google Business Profile";
const POOL: &str = "gbp";

const POLICY: HttpPolicy = HttpPolicy::new(SERVICE, POOL)
    .rate_limited(gbp_rate_limited)
    .with_message(gbp_message);

/// The Performance API's daily metrics read, and their columns. Left out:
/// `BUSINESS_CONVERSATIONS` and `BUSINESS_FOOD_ORDERS` (deprecated by
/// Google; `MESSAGING_CLICKS` counts conversations started).
pub const METRICS: &[(&str, &str)] = &[
    (
        "BUSINESS_IMPRESSIONS_DESKTOP_MAPS",
        "business_impressions_desktop_maps",
    ),
    (
        "BUSINESS_IMPRESSIONS_DESKTOP_SEARCH",
        "business_impressions_desktop_search",
    ),
    (
        "BUSINESS_IMPRESSIONS_MOBILE_MAPS",
        "business_impressions_mobile_maps",
    ),
    (
        "BUSINESS_IMPRESSIONS_MOBILE_SEARCH",
        "business_impressions_mobile_search",
    ),
    ("BUSINESS_DIRECTION_REQUESTS", "business_direction_requests"),
    ("CALL_CLICKS", "call_clicks"),
    ("WEBSITE_CLICKS", "website_clicks"),
    ("MESSAGING_CLICKS", "messaging_clicks"),
    ("BUSINESS_BOOKINGS", "business_bookings"),
    ("BUSINESS_FOOD_MENU_CLICKS", "business_food_menu_clicks"),
];

const LOCATION_COLUMNS: &[(&str, &str)] = &[
    ("location_id", "VARCHAR"),
    ("account_id", "VARCHAR"),
    ("title", "VARCHAR"),
    ("address", "VARCHAR"),
    ("locality", "VARCHAR"),
    ("administrative_area", "VARCHAR"),
    ("postal_code", "VARCHAR"),
    ("region_code", "VARCHAR"),
    ("primary_category", "VARCHAR"),
    ("primary_category_id", "VARCHAR"),
    ("phone", "VARCHAR"),
    ("website", "VARCHAR"),
    ("place_id", "VARCHAR"),
    ("maps_uri", "VARCHAR"),
];

const KEYWORD_COLUMNS: &[(&str, &str)] = &[
    ("month", "DATE"),
    ("location_id", "VARCHAR"),
    ("keyword", "VARCHAR"),
    ("impressions", "BIGINT"),
    ("impressions_threshold", "BIGINT"),
];

const REVIEW_COLUMNS: &[(&str, &str)] = &[
    ("review_id", "VARCHAR"),
    ("location_id", "VARCHAR"),
    ("star_rating", "INTEGER"),
    ("comment", "VARCHAR"),
    ("create_time", "TIMESTAMP"),
    ("update_time", "TIMESTAMP"),
    ("reply_comment", "VARCHAR"),
    ("reply_update_time", "TIMESTAMP"),
];

const TABLES: &[&str] = &[
    "locations",
    "location_daily",
    "search_keywords_monthly",
    "reviews",
];

/// The fields of a location read by `accounts.locations.list`.
const LOCATION_MASK: &str =
    "name,title,storefrontAddress,categories,phoneNumbers,websiteUri,metadata";

/// `STATUS: message` of a Google error body, else its message.
pub fn gbp_message(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    if let Some(error) = parsed.as_ref().map(|v| &v["error"]) {
        let message = error["message"].as_str().unwrap_or_default().trim();
        match error["status"].as_str() {
            Some(status) if !message.is_empty() => return format!("{status}: {message}"),
            Some(status) => return status.to_string(),
            None => {}
        }
    }
    super::http::error_message(body)
}

/// Google's rate limits (429, `RESOURCE_EXHAUSTED`, `rateLimitExceeded`).
pub fn gbp_rate_limited(status: u16, body: &str) -> bool {
    super::http::google_rate_limited(status, body)
}

fn sha256_hex(text: &str) -> String {
    super::gate::hex_sha256(text)
}

/// Ids of `raw` (comma-separated, each digits, optionally `prefix`ed), in
/// order, without repeats.
fn parse_ids(raw: &str, var: &str, prefix: &str, what: &str) -> Result<Vec<String>> {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let id = part.strip_prefix(prefix).unwrap_or(part);
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
            return Err(DriverError::Config(format!(
                "{var}: {part} is not a {what} id ({prefix}123 or 123)"
            )));
        }
        if seen.insert(id.to_string()) {
            ids.push(id.to_string());
        }
    }
    Ok(ids)
}

/// Configuration of the `gbp` connector. `Debug` never shows the client
/// secret or the refresh token.
#[derive(Clone)]
pub struct GbpConfig {
    pub driver: DriverConfig,
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    /// Digits only; empty: every account of the user.
    pub account_ids: Vec<String>,
    /// Digits only; empty: every location of the accounts.
    pub location_ids: Vec<String>,
    pub days: u32,
    /// Account Management API, without a trailing `/`.
    pub account_url: String,
    /// Business Information API.
    pub info_url: String,
    /// Business Profile Performance API.
    pub performance_url: String,
    /// My Business API v4 (reviews).
    pub reviews_url: String,
    pub token_url: String,
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for GbpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GbpConfig")
            .field("account_ids", &self.account_ids)
            .field("location_ids", &self.location_ids)
            .field("days", &self.days)
            .field("account_url", &self.account_url)
            .field("info_url", &self.info_url)
            .field("performance_url", &self.performance_url)
            .field("reviews_url", &self.reviews_url)
            .field("token_url", &self.token_url)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

impl GbpConfig {
    /// Reads the settings of `driver`'s data source from `env`.
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let declared = data_sources(env);
        let ds = driver.data_source.data_source.clone();
        let pre_aggs = driver.data_source.pre_aggregations;
        let read = |origin: &str| -> Result<Option<String>> {
            let key = env_key(origin, &declared, Some(&ds), pre_aggs)?;
            Ok(env
                .get(&key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()))
        };
        let required = |var: &str, what: &str| -> Result<String> {
            read(var)?.ok_or_else(|| {
                DriverError::Config(format!("Google Business Profile needs {var} ({what})"))
            })
        };
        let client_id = required("CUBEJS_DB_GBP_CLIENT_ID", "the OAuth client id")?;
        let client_secret = required("CUBEJS_DB_GBP_CLIENT_SECRET", "the OAuth client secret")?;
        let refresh_token = required(
            "CUBEJS_DB_GBP_REFRESH_TOKEN",
            "a refresh token with the business.manage scope",
        )?;
        let account_ids = match read("CUBEJS_DB_GBP_ACCOUNT_IDS")? {
            None => Vec::new(),
            Some(raw) => parse_ids(&raw, "CUBEJS_DB_GBP_ACCOUNT_IDS", "accounts/", "account")?,
        };
        let location_ids = match read("CUBEJS_DB_GBP_LOCATION_IDS")? {
            None => Vec::new(),
            Some(raw) => parse_ids(&raw, "CUBEJS_DB_GBP_LOCATION_IDS", "locations/", "location")?,
        };
        let days = match read("CUBEJS_DB_GBP_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v
                .parse::<u32>()
                .ok()
                .filter(|d| (1..=MAX_DAYS).contains(d))
                .ok_or_else(|| {
                    DriverError::Config(format!(
                        "CUBEJS_DB_GBP_DAYS must be a whole number of days from 1 to {MAX_DAYS}, not {v}"
                    ))
                })?,
        };
        let base = read("CUBEJS_DB_GBP_API_URL")?.map(|u| u.trim_end_matches('/').to_string());
        let url = |default: &str| base.clone().unwrap_or_else(|| default.to_string());
        let account_url = url(DEFAULT_ACCOUNT_URL);
        let info_url = url(DEFAULT_INFO_URL);
        let performance_url = url(DEFAULT_PERFORMANCE_URL);
        let reviews_url = url(DEFAULT_REVIEWS_URL);
        let token_url =
            read("CUBEJS_DB_GOOGLE_TOKEN_URL")?.unwrap_or_else(|| DEFAULT_TOKEN_URI.to_string());
        let sorted = |ids: &[String]| {
            let mut ids = ids.to_vec();
            ids.sort();
            ids.join(",")
        };
        // The credentials only as SHA-256.
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "gbp\0{account_url}\0{info_url}\0{performance_url}\0{reviews_url}\0{}\0{}\0{}\0{}",
                sorted(&account_ids),
                sorted(&location_ids),
                sha256_hex(&client_id),
                sha256_hex(&refresh_token)
            ),
        );
        Ok(Self {
            driver,
            client_id,
            client_secret,
            refresh_token,
            account_ids,
            location_ids,
            days,
            account_url,
            info_url,
            performance_url,
            reviews_url,
            token_url,
            cache_dir,
        })
    }
}

/// The locations of the accounts, read once per refresh.
#[derive(Default)]
struct Listing {
    /// (account id, location) in the order listed, each location once.
    found: Vec<(String, Value)>,
    /// (account id, or `accounts` for the account list, message).
    failed: Vec<(String, String)>,
}

impl Listing {
    fn find(&self, location: &str) -> Option<&(String, Value)> {
        let name = location_name(location);
        self.found
            .iter()
            .find(|(_, l)| l["name"].as_str() == Some(name.as_str()))
    }
}

fn location_name(id: &str) -> String {
    format!("locations/{id}")
}

/// The location id of an entity (`locations/123` → `123`).
fn location_of(entity: &str) -> &str {
    entity.strip_prefix("locations/").unwrap_or(entity)
}

/// The id of a resource name (`accounts/123` → `123`).
fn last_segment(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

fn first_of_month(d: NaiveDate) -> NaiveDate {
    d.with_day(1).unwrap_or(d)
}

fn next_month(d: NaiveDate) -> NaiveDate {
    let (y, m) = if d.month() == 12 {
        (d.year() + 1, 1)
    } else {
        (d.year(), d.month() + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(d)
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// A Google `Date` (`{year, month, day}`) with every part.
fn date_of(v: &Value) -> Option<NaiveDate> {
    let part = |k: &str| v[k].as_i64();
    NaiveDate::from_ymd_opt(
        i32::try_from(part("year")?).ok()?,
        u32::try_from(part("month")?).ok()?,
        u32::try_from(part("day")?).ok()?,
    )
}

/// An int64 as JSON gives it (a string or a number).
fn int_of(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn text_of(v: &Value) -> Value {
    match v {
        Value::String(s) if !s.is_empty() => v.clone(),
        _ => Value::Null,
    }
}

/// An RFC 3339 UTC time as DuckDB's TIMESTAMP reads it (without the `Z`).
fn utc_time(v: &Value) -> Value {
    match v.as_str() {
        Some(s) if !s.is_empty() => Value::String(s.trim_end_matches('Z').to_string()),
        _ => Value::Null,
    }
}

fn star_rating(v: &Value) -> Value {
    match v.as_str() {
        Some("ONE") => json!(1),
        Some("TWO") => json!(2),
        Some("THREE") => json!(3),
        Some("FOUR") => json!(4),
        Some("FIVE") => json!(5),
        _ => Value::Null,
    }
}

/// The `locations` row of `location` (of `account`).
fn location_row(account: &str, location: &Value) -> Vec<Value> {
    let address = &location["storefrontAddress"];
    let lines: Vec<&str> = address["addressLines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect();
    let category = &location["categories"]["primaryCategory"];
    vec![
        json!(last_segment(location["name"].as_str().unwrap_or_default())),
        json!(account),
        text_of(&location["title"]),
        if lines.is_empty() {
            Value::Null
        } else {
            json!(lines.join(", "))
        },
        text_of(&address["locality"]),
        text_of(&address["administrativeArea"]),
        text_of(&address["postalCode"]),
        text_of(&address["regionCode"]),
        text_of(&category["displayName"]),
        text_of(&category["name"]),
        text_of(&location["phoneNumbers"]["primaryPhone"]),
        text_of(&location["websiteUri"]),
        text_of(&location["metadata"]["placeId"]),
        text_of(&location["metadata"]["mapsUri"]),
    ]
}

/// The `location_daily` rows of a `fetchMultiDailyMetricsTimeSeries`
/// answer, within `start..=end`, by date.
fn daily_rows(location: &str, answer: &Value, start: NaiveDate, end: NaiveDate) -> Vec<Vec<Value>> {
    let mut days: BTreeMap<NaiveDate, Vec<Option<i64>>> = BTreeMap::new();
    let series = answer["multiDailyMetricTimeSeries"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| m["dailyMetricTimeSeries"].as_array().into_iter().flatten());
    for s in series {
        let Some(index) = METRICS
            .iter()
            .position(|(metric, _)| s["dailyMetric"].as_str() == Some(*metric))
        else {
            continue;
        };
        for dated in s["timeSeries"]["datedValues"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let Some(date) = date_of(&dated["date"]) else {
                continue;
            };
            if date < start || date > end {
                continue;
            }
            // Google leaves the value out when it is zero.
            let value = int_of(&dated["value"]).unwrap_or(0);
            let row = days
                .entry(date)
                .or_insert_with(|| vec![None; METRICS.len()]);
            row[index] = Some(row[index].unwrap_or(0) + value);
        }
    }
    days.into_iter()
        .map(|(date, values)| {
            let mut row = vec![json!(ymd(date)), json!(location)];
            row.extend(
                values
                    .into_iter()
                    .map(|v| v.map_or(Value::Null, |v| json!(v))),
            );
            row
        })
        .collect()
}

/// The Google Business Profile APIs as an [`ApiSource`].
pub struct GbpSource {
    config: GbpConfig,
    http: ApiHttp,
    token: RefreshTokenProvider,
    listing: tokio::sync::Mutex<Option<Arc<Listing>>>,
    today: std::sync::Mutex<Option<NaiveDate>>,
}

impl std::fmt::Debug for GbpSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GbpSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

type Pairs = Vec<(&'static str, String)>;

impl GbpSource {
    pub fn new(config: GbpConfig) -> Self {
        let http = ApiHttp::new(POLICY, &config.cache_dir);
        let token = RefreshTokenProvider::new(
            config.token_url.clone(),
            config.client_id.clone(),
            config.client_secret.clone(),
            config.refresh_token.clone(),
            http.client().clone(),
        );
        Self {
            config,
            http,
            token,
            listing: tokio::sync::Mutex::new(None),
            today: std::sync::Mutex::new(None),
        }
    }

    pub fn gbp_config(&self) -> &GbpConfig {
        &self.config
    }

    /// The day the windows end before (tests); UTC today when `None`.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *super::lock(&self.today) = day;
    }

    fn today(&self) -> NaiveDate {
        super::lock(&self.today).unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    /// `text` without any of this connection's secrets.
    fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        for secret in [&self.config.client_secret, &self.config.refresh_token] {
            if secret.len() >= 4 {
                out = out.replace(secret.as_str(), "[redacted]");
            }
        }
        out
    }

    /// `GET url?query` with the user's access token: its JSON, or a message
    /// safe to show.
    async fn get(
        &self,
        url: String,
        query: &[(&'static str, String)],
    ) -> std::result::Result<Value, String> {
        let token = self.token.access_token().await.map_err(|e| {
            self.redact(&match e {
                DriverError::Connection { message, .. } => message,
                other => other.to_string(),
            })
        })?;
        self.http
            .send_json(
                self.http.client().get(url).query(query),
                Auth::Bearer(&token),
            )
            .await
            .map_err(|e| self.redact(&e.message))
    }

    /// Every element of `key` in every page of `url` (`pageToken` /
    /// `nextPageToken`).
    async fn pages(
        &self,
        url: String,
        query: Pairs,
        key: &str,
    ) -> std::result::Result<Vec<Value>, String> {
        let mut items = Vec::new();
        let mut token: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..MAX_PAGES {
            let mut q = query.clone();
            if let Some(t) = &token {
                q.push(("pageToken", t.clone()));
            }
            let page = self.get(url.clone(), &q).await?;
            items.extend(page[key].as_array().into_iter().flatten().cloned());
            // A token that comes back, or too many pages, is an error: a
            // partial list would replace a snapshot with fewer rows.
            match page["nextPageToken"].as_str().filter(|t| !t.is_empty()) {
                Some(next) if seen.insert(next.to_string()) => token = Some(next.to_string()),
                Some(_) => return Err(format!("{SERVICE}: the same page token came back twice")),
                None => return Ok(items),
            }
        }
        Err(format!("{SERVICE}: more than {MAX_PAGES} pages"))
    }

    /// The accounts read: the configured ones, else every account listed.
    async fn account_ids(&self) -> std::result::Result<Vec<String>, String> {
        if !self.config.account_ids.is_empty() {
            return Ok(self.config.account_ids.clone());
        }
        let accounts = self
            .pages(
                format!("{}/v1/accounts", self.config.account_url),
                vec![("pageSize", "20".to_string())],
                "accounts",
            )
            .await?;
        let mut ids = Vec::new();
        for a in &accounts {
            if let Some(name) = a["name"].as_str() {
                let id = last_segment(name).to_string();
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        Ok(ids)
    }

    /// Every location of the accounts, once per refresh.
    async fn listing(&self) -> Arc<Listing> {
        let mut cached = self.listing.lock().await;
        if let Some(listing) = cached.as_ref() {
            return listing.clone();
        }
        let mut listing = Listing::default();
        match self.account_ids().await {
            Err(e) => listing.failed.push(("accounts".to_string(), e)),
            Ok(accounts) => {
                let mut seen = HashSet::new();
                for account in accounts {
                    let found = self
                        .pages(
                            format!("{}/v1/accounts/{account}/locations", self.config.info_url),
                            vec![
                                ("readMask", LOCATION_MASK.to_string()),
                                ("pageSize", "100".to_string()),
                            ],
                            "locations",
                        )
                        .await;
                    match found {
                        Ok(locations) => {
                            for l in locations {
                                let Some(name) = l["name"].as_str() else {
                                    continue;
                                };
                                if seen.insert(name.to_string()) {
                                    listing.found.push((account.clone(), l));
                                }
                            }
                        }
                        Err(e) => listing.failed.push((account, e)),
                    }
                }
            }
        }
        let listing = Arc::new(listing);
        *cached = Some(listing.clone());
        listing
    }

    /// The account and listed details of `location`.
    async fn listed(&self, location: &str) -> std::result::Result<(String, Value), String> {
        let listing = self.listing().await;
        if let Some((account, l)) = listing.find(location) {
            return Ok((account.clone(), l.clone()));
        }
        Err(match listing.failed.first() {
            Some((what, e)) if what == "accounts" => {
                format!("the accounts could not be listed: {e}")
            }
            Some((account, e)) => format!(
                "not among the locations listed (account {account} could not be listed: {e})"
            ),
            None => "not among the locations of the accounts this user manages \
                     (CUBEJS_DB_GBP_ACCOUNT_IDS)"
                .to_string(),
        })
    }

    async fn fetch_location(
        &self,
        location: &str,
        store: &TableStore,
    ) -> std::result::Result<(), Fail> {
        let (account, l) = self.listed(location).await?;
        store
            .write(
                "locations",
                LOCATION_COLUMNS,
                vec![location_row(&account, &l)],
            )
            .await?;
        Ok(())
    }

    async fn fetch_daily(
        &self,
        location: &str,
        store: &TableStore,
    ) -> std::result::Result<(), Fail> {
        let columns = daily_columns();
        let today = self.today();
        let end = today - chrono::Duration::days(1);
        let floor = today - chrono::Duration::days(i64::from(self.config.days.max(1)));
        let newest = store.max_date("location_daily", "date").await?;
        let mut start = match newest {
            None => floor,
            Some(n) => (n - chrono::Duration::days(REFETCH_DAYS)).max(floor),
        };
        while start <= end {
            let chunk_end = (start + chrono::Duration::days(CHUNK_DAYS - 1)).min(end);
            let mut query: Pairs = METRICS
                .iter()
                .map(|(metric, _)| ("dailyMetrics", metric.to_string()))
                .collect();
            for (prefix, d) in [
                ("dailyRange.start_date", start),
                ("dailyRange.end_date", chunk_end),
            ] {
                query.push((date_key(prefix, "year"), d.year().to_string()));
                query.push((date_key(prefix, "month"), d.month().to_string()));
                query.push((date_key(prefix, "day"), d.day().to_string()));
            }
            let answer = self
                .get(
                    format!(
                        "{}/v1/locations/{location}:fetchMultiDailyMetricsTimeSeries",
                        self.config.performance_url
                    ),
                    &query,
                )
                .await?;
            let rows = daily_rows(location, &answer, start, chunk_end);
            store
                .replace_range(
                    "location_daily",
                    "location_id",
                    location,
                    "date",
                    start,
                    chunk_end,
                    &columns,
                    rows,
                )
                .await?;
            start = chunk_end + chrono::Duration::days(1);
        }
        Ok(())
    }

    async fn fetch_keywords(
        &self,
        location: &str,
        store: &TableStore,
    ) -> std::result::Result<(), Fail> {
        let table = "search_keywords_monthly";
        let today = self.today();
        let floor =
            first_of_month(today - chrono::Duration::days(i64::from(self.config.days.max(1))));
        // The last whole month.
        let last = first_of_month(first_of_month(today) - chrono::Duration::days(1));
        let newest = store.max_date(table, "month").await?;
        let mut month = newest.map_or(floor, |n| first_of_month(n).max(floor));
        while month <= last {
            let mut query: Pairs = vec![("pageSize", "100".to_string())];
            for prefix in ["monthlyRange.start_month", "monthlyRange.end_month"] {
                query.push((date_key(prefix, "year"), month.year().to_string()));
                query.push((date_key(prefix, "month"), month.month().to_string()));
            }
            let counts = self
                .pages(
                    format!(
                        "{}/v1/locations/{location}/searchkeywords/impressions/monthly",
                        self.config.performance_url
                    ),
                    query,
                    "searchKeywordsCounts",
                )
                .await?;
            let rows: Vec<Vec<Value>> = counts
                .iter()
                .filter_map(|c| {
                    let keyword = c["searchKeyword"].as_str()?;
                    let value = &c["insightsValue"];
                    Some(vec![
                        json!(ymd(month)),
                        json!(location),
                        json!(keyword),
                        int_of(&value["value"]).map_or(Value::Null, |v| json!(v)),
                        int_of(&value["threshold"]).map_or(Value::Null, |v| json!(v)),
                    ])
                })
                .collect();
            let month_end = next_month(month) - chrono::Duration::days(1);
            store
                .replace_range(
                    table,
                    "location_id",
                    location,
                    "month",
                    month,
                    month_end,
                    KEYWORD_COLUMNS,
                    rows,
                )
                .await?;
            month = next_month(month);
        }
        Ok(())
    }

    async fn fetch_reviews(
        &self,
        location: &str,
        store: &TableStore,
    ) -> std::result::Result<(), Fail> {
        let (account, _) = self.listed(location).await?;
        let reviews = self
            .pages(
                format!(
                    "{}/v4/accounts/{account}/locations/{location}/reviews",
                    self.config.reviews_url
                ),
                vec![("pageSize", "50".to_string())],
                "reviews",
            )
            .await?;
        let mut seen = HashSet::new();
        let rows: Vec<Vec<Value>> = reviews
            .iter()
            .filter_map(|r| {
                let id = r["reviewId"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| r["name"].as_str().map(|n| last_segment(n).to_string()))?;
                seen.insert(id.clone()).then(|| {
                    vec![
                        json!(id),
                        json!(location),
                        star_rating(&r["starRating"]),
                        text_of(&r["comment"]),
                        utc_time(&r["createTime"]),
                        utc_time(&r["updateTime"]),
                        text_of(&r["reviewReply"]["comment"]),
                        utc_time(&r["reviewReply"]["updateTime"]),
                    ]
                })
            })
            .collect();
        store.write("reviews", REVIEW_COLUMNS, rows).await?;
        Ok(())
    }
}

/// `dailyRange.start_date.year` and the like (static: they are few).
fn date_key(prefix: &str, part: &str) -> &'static str {
    match (prefix, part) {
        ("dailyRange.start_date", "year") => "dailyRange.start_date.year",
        ("dailyRange.start_date", "month") => "dailyRange.start_date.month",
        ("dailyRange.start_date", _) => "dailyRange.start_date.day",
        ("dailyRange.end_date", "year") => "dailyRange.end_date.year",
        ("dailyRange.end_date", "month") => "dailyRange.end_date.month",
        ("dailyRange.end_date", _) => "dailyRange.end_date.day",
        ("monthlyRange.start_month", "year") => "monthlyRange.start_month.year",
        ("monthlyRange.start_month", _) => "monthlyRange.start_month.month",
        ("monthlyRange.end_month", "year") => "monthlyRange.end_month.year",
        _ => "monthlyRange.end_month.month",
    }
}

fn daily_columns() -> Vec<(&'static str, &'static str)> {
    let mut columns = vec![("date", "DATE"), ("location_id", "VARCHAR")];
    columns.extend(METRICS.iter().map(|(_, c)| (*c, "BIGINT")));
    columns
}

/// A failed fetch: a platform message, or the store's error.
enum Fail {
    Api(String),
    Store(DriverError),
}

impl From<String> for Fail {
    fn from(message: String) -> Self {
        Fail::Api(message)
    }
}

impl From<DriverError> for Fail {
    fn from(e: DriverError) -> Self {
        Fail::Store(e)
    }
}

/// The error of `location`: its id and the platform's message.
fn location_error(location: &str, message: String) -> DriverError {
    DriverError::Connection {
        pool_name: POOL.to_string(),
        message: format!("location {location}: {message}"),
    }
}

#[async_trait]
impl ApiSource for GbpSource {
    fn schema(&self) -> &'static str {
        "gbp"
    }

    fn service_name(&self) -> &'static str {
        SERVICE
    }

    fn refresh_ttl(&self) -> Duration {
        REFRESH_TTL
    }

    fn tables(&self) -> &'static [&'static str] {
        TABLES
    }

    fn columns(&self, table: &str) -> Vec<(&'static str, &'static str)> {
        match table {
            "locations" => LOCATION_COLUMNS.to_vec(),
            "location_daily" => daily_columns(),
            "search_keywords_monthly" => KEYWORD_COLUMNS.to_vec(),
            "reviews" => REVIEW_COLUMNS.to_vec(),
            _ => Vec::new(),
        }
    }

    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let entity = store.entity().ok_or_else(|| {
            DriverError::Config(format!("{SERVICE}: {table} is stored per location"))
        })?;
        let location = location_of(entity).to_string();
        // A refused refresh token fails every location alike: said once.
        self.token.access_token().await?;
        let result = match table {
            "locations" => self.fetch_location(&location, store).await,
            "location_daily" => self.fetch_daily(&location, store).await,
            "search_keywords_monthly" => self.fetch_keywords(&location, store).await,
            "reviews" => self.fetch_reviews(&location, store).await,
            _ => {
                return Err(DriverError::Config(format!(
                    "{SERVICE} has no table {table}"
                )))
            }
        };
        match result {
            Ok(()) => Ok(()),
            Err(Fail::Api(message)) => Err(location_error(&location, message)),
            Err(Fail::Store(e)) => Err(e),
        }
    }

    /// The accounts (the configured ones, each read; else the first page
    /// of the list), then each configured location's check, or the first
    /// account's first location.
    async fn probe(&self) -> Result<()> {
        let connection = |message: String| DriverError::Connection {
            pool_name: POOL.to_string(),
            message,
        };
        let first_account = if self.config.account_ids.is_empty() {
            let page = self
                .get(
                    format!("{}/v1/accounts", self.config.account_url),
                    &[("pageSize", "20".to_string())],
                )
                .await
                .map_err(connection)?;
            page["accounts"][0]["name"]
                .as_str()
                .map(|n| last_segment(n).to_string())
        } else {
            for account in &self.config.account_ids {
                self.get(
                    format!("{}/v1/accounts/{account}", self.config.account_url),
                    &[],
                )
                .await
                .map_err(|e| connection(format!("account {account}: {e}")))?;
            }
            self.config.account_ids.first().cloned()
        };
        if !self.config.location_ids.is_empty() {
            for location in &self.config.location_ids {
                self.verify_entity(&location_name(location)).await?;
            }
        } else if let Some(account) = first_account {
            self.get(
                format!("{}/v1/accounts/{account}/locations", self.config.info_url),
                &[
                    ("readMask", "name".to_string()),
                    ("pageSize", "1".to_string()),
                ],
            )
            .await
            .map_err(|e| connection(format!("account {account}: {e}")))?;
        }
        Ok(())
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The configured locations (`locations/{id}`).
    fn entities(&self) -> Vec<String> {
        self.config
            .location_ids
            .iter()
            .map(|id| location_name(id))
            .collect()
    }

    /// Without configured locations: every location of the accounts.
    fn discovers_entities(&self) -> bool {
        self.config.location_ids.is_empty()
    }

    /// Every location listed; an account that could not be listed fails
    /// the whole list (the engine keeps the last one found).
    async fn discover_entities(&self) -> Result<Vec<String>> {
        let listing = self.listing().await;
        if let Some((what, e)) = listing.failed.first() {
            let what = if what == "accounts" {
                "the accounts".to_string()
            } else {
                format!("account {what}")
            };
            return Err(DriverError::Connection {
                pool_name: POOL.to_string(),
                message: format!("{what} could not be listed: {e}"),
            });
        }
        Ok(listing
            .found
            .iter()
            .filter_map(|(_, l)| l["name"].as_str())
            .map(str::to_string)
            .collect())
    }

    /// The location read through Business Information (`locations.get`):
    /// only a user who manages it gets it.
    async fn verify_entity(&self, entity: &str) -> Result<()> {
        let location = location_of(entity);
        self.get(
            format!("{}/v1/locations/{location}", self.config.info_url),
            &[("readMask", "name".to_string())],
        )
        .await
        .map(drop)
        .map_err(|message| location_error(location, message))
    }

    /// HTTP 401/403, or a refresh token Google refuses (`invalid_grant`,
    /// answered 400); never a rate limit nor an outage.
    fn denies_access(&self, error: &DriverError) -> bool {
        let message = error.to_string();
        super::http_denied(&message)
            || message.contains("refused the refresh token")
                && message.contains("invalid_grant")
                && !super::says_limited(&message)
    }

    /// The locations are listed again for each refresh.
    fn begin_refresh(&self) {
        if let Ok(mut cached) = self.listing.try_lock() {
            *cached = None;
        }
    }

    /// The OAuth client and the refresh token, as SHA-256.
    fn credential_fingerprint(&self, _entity: &str) -> String {
        format!(
            "{}\0{}",
            sha256_hex(&self.config.client_id),
            sha256_hex(&self.config.refresh_token)
        )
    }

    fn entity_scope(&self, _entity: &str) -> String {
        format!(
            "{}\0{}\0{}\0{}",
            self.config.account_url,
            self.config.info_url,
            self.config.performance_url,
            self.config.reviews_url
        )
    }
}

#[cfg(test)]
#[path = "gbp_tests.rs"]
mod tests;
