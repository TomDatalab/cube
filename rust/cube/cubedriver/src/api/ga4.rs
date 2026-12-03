//! Google Analytics 4 (`CUBEJS_DB_TYPE=ga4`): six daily reports of a
//! property, from the Analytics Data API's `runReport`, as tables of the
//! `ga4` schema.
//!
//! | Table | Dimensions | Metrics |
//! |---|---|---|
//! | `daily` | date | sessions, totalUsers, newUsers, screenPageViews, engagedSessions, averageSessionDuration, bounceRate, conversions, eventCount |
//! | `pages` | date, pagePath, pageTitle | screenPageViews, totalUsers, userEngagementDuration |
//! | `traffic_sources` | date, sessionSource, sessionMedium, sessionCampaignName | sessions, totalUsers, conversions |
//! | `events` | date, eventName | eventCount, totalUsers |
//! | `geo` | date, country, region, city | sessions, totalUsers |
//! | `devices` | date, deviceCategory, operatingSystem, browser | sessions, totalUsers |
//!
//! `conversions` is GA4's `keyEvents` metric. The first fetch reads the
//! last `CUBEJS_DB_GA4_DAYS` days (90); later ones from 3 days before the
//! newest date stored (GA4 revises data for up to 72 h; a connection idle
//! for days is caught up), replacing those dates.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_GA4_PROPERTY_ID` | | the property's number (`properties/123` also read) |
//! | `CUBEJS_DB_GA4_CREDENTIALS` | | the service account's JSON key, raw or base64 |
//! | `CUBEJS_DB_GA4_DAYS` | `90` | days of history read the first time |
//! | `CUBEJS_DB_GA4_API_URL` | `https://analyticsdata.googleapis.com` | |
//! | `CUBEJS_DB_GOOGLE_TOKEN_URL` | the key's `token_uri` | |
//! | `CUBEJS_API_CACHE_DIR` | `api-cache` | (`CUBEJS_GOOGLE_CACHE_DIR` also read) |
//!
//! The service account's e-mail must be a Viewer of the property.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use super::auth::{
    parse_service_account, service_account_fingerprint, service_account_token, ServiceAccount,
    TokenProvider,
};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const GA4_SCOPE: &str = "https://www.googleapis.com/auth/analytics.readonly";
pub const DEFAULT_API_URL: &str = "https://analyticsdata.googleapis.com";
pub const DEFAULT_DAYS: u32 = 90;
/// Days read again on each later refresh.
pub const REFRESH_DAYS: u32 = 3;
/// Rows asked for per `runReport` page.
pub const PAGE_LIMIT: u64 = 100_000;
const POOL_NAME: &str = "ga4";

/// A report: its table, its dimensions, and its metrics as
/// (API name, column name, DuckDB type).
struct Report {
    table: &'static str,
    dimensions: &'static [&'static str],
    metrics: &'static [(&'static str, &'static str, &'static str)],
}

const SESSIONS: (&str, &str, &str) = ("sessions", "sessions", "BIGINT");
const TOTAL_USERS: (&str, &str, &str) = ("totalUsers", "totalUsers", "BIGINT");
const CONVERSIONS: (&str, &str, &str) = ("keyEvents", "conversions", "DOUBLE");
const EVENT_COUNT: (&str, &str, &str) = ("eventCount", "eventCount", "BIGINT");
const PAGE_VIEWS: (&str, &str, &str) = ("screenPageViews", "screenPageViews", "BIGINT");

const REPORTS: &[Report] = &[
    Report {
        table: "daily",
        dimensions: &["date"],
        metrics: &[
            SESSIONS,
            TOTAL_USERS,
            ("newUsers", "newUsers", "BIGINT"),
            PAGE_VIEWS,
            ("engagedSessions", "engagedSessions", "BIGINT"),
            ("averageSessionDuration", "averageSessionDuration", "DOUBLE"),
            ("bounceRate", "bounceRate", "DOUBLE"),
            CONVERSIONS,
            EVENT_COUNT,
        ],
    },
    Report {
        table: "pages",
        dimensions: &["date", "pagePath", "pageTitle"],
        metrics: &[
            PAGE_VIEWS,
            TOTAL_USERS,
            ("userEngagementDuration", "userEngagementDuration", "DOUBLE"),
        ],
    },
    Report {
        table: "traffic_sources",
        dimensions: &[
            "date",
            "sessionSource",
            "sessionMedium",
            "sessionCampaignName",
        ],
        metrics: &[SESSIONS, TOTAL_USERS, CONVERSIONS],
    },
    Report {
        table: "events",
        dimensions: &["date", "eventName"],
        metrics: &[EVENT_COUNT, TOTAL_USERS],
    },
    Report {
        table: "geo",
        dimensions: &["date", "country", "region", "city"],
        metrics: &[SESSIONS, TOTAL_USERS],
    },
    Report {
        table: "devices",
        dimensions: &["date", "deviceCategory", "operatingSystem", "browser"],
        metrics: &[SESSIONS, TOTAL_USERS],
    },
];

const TABLES: &[&str] = &[
    "daily",
    "pages",
    "traffic_sources",
    "events",
    "geo",
    "devices",
];

impl Report {
    fn columns(&self) -> Vec<(&'static str, &'static str)> {
        self.dimensions
            .iter()
            .map(|d| (*d, if *d == "date" { "DATE" } else { "VARCHAR" }))
            .chain(self.metrics.iter().map(|(_, column, ty)| (*column, *ty)))
            .collect()
    }
}

/// Configuration of the `ga4` connector. `Debug` shows only the service
/// account's e-mail.
#[derive(Clone)]
pub struct Ga4Config {
    pub driver: DriverConfig,
    /// The property's number.
    pub property_id: String,
    pub credentials: ServiceAccount,
    /// Days read by the first fetch.
    pub days: u32,
    /// The Data API's base URL, without a trailing `/`.
    pub api_url: String,
    /// This connection's own directory (named by the property and the
    /// credential, as the cache was before data was kept per property).
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for Ga4Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ga4Config")
            .field("property_id", &self.property_id)
            .field("client_email", &self.credentials.client_email)
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

impl Ga4Config {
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
        let property_id = read("CUBEJS_DB_GA4_PROPERTY_ID")?
            .map(|p| p.trim_start_matches("properties/").trim().to_string())
            .ok_or_else(|| {
                DriverError::Config(
                    "Google Analytics 4 needs CUBEJS_DB_GA4_PROPERTY_ID".to_string(),
                )
            })?;
        if !property_id.chars().all(|c| c.is_ascii_digit()) || property_id.is_empty() {
            return Err(DriverError::Config(
                "CUBEJS_DB_GA4_PROPERTY_ID must be the property's number (Admin → Property details)"
                    .to_string(),
            ));
        }
        let raw = read("CUBEJS_DB_GA4_CREDENTIALS")?.ok_or_else(|| {
            DriverError::Config(
                "Google Analytics 4 needs CUBEJS_DB_GA4_CREDENTIALS (the service account's JSON key)"
                    .to_string(),
            )
        })?;
        let mut credentials = parse_service_account(&raw, "CUBEJS_DB_GA4_CREDENTIALS")?;
        if let Some(url) = read("CUBEJS_DB_GOOGLE_TOKEN_URL")? {
            credentials.token_uri = Some(url);
        }
        let days = match read("CUBEJS_DB_GA4_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v.parse::<u32>().ok().filter(|d| *d >= 1).ok_or_else(|| {
                DriverError::Config(format!(
                    "CUBEJS_DB_GA4_DAYS must be a whole number of days, not {v}"
                ))
            })?,
        };
        let api_url = read("CUBEJS_DB_GA4_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &cache_identity(&property_id, &credentials),
        );
        Ok(Self {
            driver,
            property_id,
            credentials,
            days,
            api_url,
            cache_dir,
        })
    }
}

/// What a connection's own directory is named by: the property and the
/// credential (its e-mail, key id and a SHA-256 of its key), as the cache
/// was before data was kept per property. Only the hash of this text names
/// the directory.
fn cache_identity(property_id: &str, credentials: &ServiceAccount) -> String {
    format!(
        "ga4\0{property_id}\0{}",
        service_account_fingerprint(credentials)
    )
}

/// Days a later fetch reads: from [`REFRESH_DAYS`] before the newest date
/// stored (GA4 revises that long), so days with no refresh leave no gap;
/// at least [`REFRESH_DAYS`], at most `days`; `days` with no date stored.
pub fn refresh_window(
    newest: Option<chrono::NaiveDate>,
    today: chrono::NaiveDate,
    days: u32,
) -> u32 {
    let days = days.max(1);
    match newest {
        None => days,
        Some(newest) => {
            let behind = (today - newest).num_days().max(0);
            let wanted = u32::try_from(behind)
                .unwrap_or(u32::MAX)
                .saturating_add(REFRESH_DAYS);
            wanted.min(days).max(REFRESH_DAYS.min(days))
        }
    }
}

/// The GA4 Data API as an [`ApiSource`].
pub struct Ga4Source {
    config: Ga4Config,
    client: reqwest::Client,
    token: TokenProvider,
}

impl std::fmt::Debug for Ga4Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ga4Source")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

fn ga4_error(message: String) -> DriverError {
    DriverError::Connection {
        pool_name: POOL_NAME.to_string(),
        message,
    }
}

/// Google's own message from an error body (`error.message`), else the
/// start of the body.
fn google_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.trim().chars().take(300).collect())
}

/// `YYYYMMDD` → `YYYY-MM-DD`; anything else (`(other)`) is null.
fn ga4_date(value: &str) -> Value {
    if value.len() == 8 && value.chars().all(|c| c.is_ascii_digit()) {
        Value::String(format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..]))
    } else {
        Value::Null
    }
}

impl Ga4Source {
    pub fn new(config: Ga4Config) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_default();
        let token = service_account_token(
            config.credentials.clone(),
            client.clone(),
            GA4_SCOPE,
            "Google Analytics",
        );
        Self {
            config,
            client,
            token,
        }
    }

    pub fn ga4_config(&self) -> &Ga4Config {
        &self.config
    }

    /// One `runReport` call.
    async fn run_report(&self, body: &Value) -> Result<Value> {
        let token = self.token.access_token().await?;
        let url = format!(
            "{}/v1beta/properties/{}:runReport",
            self.config.api_url, self.config.property_id
        );
        let response = self
            .client
            .post(&url)
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .map_err(|e| ga4_error(format!("Google Analytics: {}", e.without_url())))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| ga4_error(format!("Google Analytics: {}", e.without_url())))?;
        if !status.is_success() {
            let mut message = format!(
                "Google Analytics ({}): {}",
                status.as_u16(),
                google_message(&text)
            );
            if super::http::google_limited_or_quota(status.as_u16(), &text) {
                message.push(' ');
                message.push_str(super::http::LIMITED_MARK);
            }
            return Err(ga4_error(message));
        }
        serde_json::from_str(&text)
            .map_err(|e| ga4_error(format!("Google Analytics: unexpected answer: {e}")))
    }

    /// Every row of `report` since `start` (`90daysAgo`), page by page, in
    /// the order of [`Report::columns`].
    async fn rows(&self, report: &Report, start: &str) -> Result<Vec<Vec<Value>>> {
        let mut rows = Vec::new();
        let mut offset: u64 = 0;
        loop {
            let body = json!({
                "dateRanges": [{ "startDate": start, "endDate": "today" }],
                "dimensions": report.dimensions.iter().map(|d| json!({ "name": d })).collect::<Vec<_>>(),
                "metrics": report.metrics.iter().map(|(m, _, _)| json!({ "name": m })).collect::<Vec<_>>(),
                // Offset paging needs a stable order, else a page may
                // repeat or skip rows: every dimension, ascending.
                "orderBys": report.dimensions.iter().map(|d| json!({ "dimension": { "dimensionName": d } })).collect::<Vec<_>>(),
                "limit": PAGE_LIMIT,
                "offset": offset,
            });
            let answer = self.run_report(&body).await?;
            let page = answer["rows"].as_array().cloned().unwrap_or_default();
            let total = answer["rowCount"].as_u64().unwrap_or(0);
            for row in &page {
                let mut out = Vec::with_capacity(report.dimensions.len() + report.metrics.len());
                for (i, name) in report.dimensions.iter().enumerate() {
                    let value = row["dimensionValues"][i]["value"].as_str().unwrap_or("");
                    out.push(if *name == "date" {
                        ga4_date(value)
                    } else {
                        Value::String(value.to_string())
                    });
                }
                for i in 0..report.metrics.len() {
                    out.push(match row["metricValues"][i]["value"].as_str() {
                        Some(v) => Value::String(v.to_string()),
                        None => Value::Null,
                    });
                }
                rows.push(out);
            }
            offset += page.len() as u64;
            if page.is_empty() || offset >= total {
                return Ok(rows);
            }
        }
    }
}

#[async_trait]
impl ApiSource for Ga4Source {
    fn schema(&self) -> &'static str {
        "ga4"
    }

    fn service_name(&self) -> &'static str {
        "Google Analytics"
    }

    /// An hour.
    fn refresh_ttl(&self) -> Duration {
        Duration::from_secs(3600)
    }

    fn tables(&self) -> &'static [&'static str] {
        TABLES
    }

    fn columns(&self, table: &str) -> Vec<(&'static str, &'static str)> {
        REPORTS
            .iter()
            .find(|r| r.table == table)
            .map(Report::columns)
            .unwrap_or_default()
    }

    /// The whole history the first time; then from [`REFRESH_DAYS`] before
    /// the newest date stored ([`refresh_window`]), merged by date.
    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let report = REPORTS
            .iter()
            .find(|r| r.table == table)
            .ok_or_else(|| DriverError::Config(format!("GA4 has no table {table}")))?;
        let columns = report.columns();
        if store.has(table) {
            let newest = store.max_date(table, "date").await?;
            let today = chrono::Utc::now().date_naive();
            let window = refresh_window(newest, today, self.config.days);
            let rows = self.rows(report, &format!("{window}daysAgo")).await?;
            store.merge_by(table, "date", &columns, rows).await
        } else {
            let rows = self
                .rows(report, &format!("{}daysAgo", self.config.days))
                .await?;
            store.write(table, &columns, rows).await
        }
    }

    /// A one-row report of yesterday and today.
    async fn probe(&self) -> Result<()> {
        self.probe_report().await
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The property.
    fn entities(&self) -> Vec<String> {
        vec![self.config.property_id.clone()]
    }

    /// A one-row report of the property: only a service account that is a
    /// user of it gets one.
    async fn verify_entity(&self, _property: &str) -> Result<()> {
        self.probe_report().await
    }

    fn credential_fingerprint(&self, _property: &str) -> String {
        service_account_fingerprint(&self.config.credentials)
    }

    fn entity_scope(&self, _property: &str) -> String {
        self.config.api_url.clone()
    }

    /// Every row: the cache of before held this property alone.
    fn legacy_rows(&self, _property: &str, _table: &str, _legacy: &Path) -> Option<String> {
        Some("true".to_string())
    }
}

impl Ga4Source {
    async fn probe_report(&self) -> Result<()> {
        self.run_report(&json!({
            "dateRanges": [{ "startDate": "yesterday", "endDate": "today" }],
            "dimensions": [{ "name": "date" }],
            "metrics": [{ "name": "sessions" }],
            "limit": 1,
        }))
        .await
        .map(drop)
    }
}
