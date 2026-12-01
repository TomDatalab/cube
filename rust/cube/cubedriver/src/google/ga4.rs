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
//! last `CUBEJS_DB_GA4_DAYS` days (90); later ones the last 3 (GA4 revises
//! data for up to 72 h), replacing those dates.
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
//! | `CUBEJS_GOOGLE_CACHE_DIR` | `google-cache` | |
//!
//! The service account's e-mail must be a Viewer of the property.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use super::auth::{parse_service_account, ServiceAccount, TokenProvider};
use super::{cache_root, connection_cache_dir, GoogleSource, TableStore};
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
    /// This property's cache directory.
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
        let cache_dir = connection_cache_dir(&cache_root(env), &format!("ga4\0{property_id}"));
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

/// The GA4 Data API as a [`GoogleSource`].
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
        let token = TokenProvider::with_scopes(
            config.credentials.clone(),
            client.clone(),
            &[GA4_SCOPE],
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
            return Err(ga4_error(format!(
                "Google Analytics ({}): {}",
                status.as_u16(),
                google_message(&text)
            )));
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
impl GoogleSource for Ga4Source {
    fn schema(&self) -> &'static str {
        "ga4"
    }

    fn tables(&self) -> &'static [&'static str] {
        TABLES
    }

    /// The whole history the first time; then the last days, merged by date.
    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let report = REPORTS
            .iter()
            .find(|r| r.table == table)
            .ok_or_else(|| DriverError::Config(format!("GA4 has no table {table}")))?;
        let columns = report.columns();
        if store.has(table) {
            let rows = self.rows(report, &format!("{REFRESH_DAYS}daysAgo")).await?;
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
        self.run_report(&json!({
            "dateRanges": [{ "startDate": "yesterday", "endDate": "today" }],
            "dimensions": [{ "name": "date" }],
            "metrics": [{ "name": "sessions" }],
            "limit": 1,
        }))
        .await
        .map(drop)
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }
}
