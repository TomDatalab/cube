//! Google Search Console (`CUBEJS_DB_TYPE=searchconsole`): a site's search
//! performance, from the Search Analytics `query` method, as tables of the
//! `searchconsole` schema.
//!
//! | Table | Columns |
//! |---|---|
//! | `daily` | date, clicks, impressions, ctr, position |
//! | `queries` | date, query, clicks, impressions, ctr, position |
//! | `pages` | date, page, clicks, impressions, ctr, position |
//! | `countries` | date, country (ISO 3166-1 alpha-3, lower case), clicks, impressions, ctr, position |
//! | `devices` | date, device (`DESKTOP`, `MOBILE`, `TABLET`), clicks, impressions, ctr, position |
//!
//! Web search only. The first fetch reads the last
//! `CUBEJS_DB_SEARCHCONSOLE_DAYS` days (90, at most 480: Search Console
//! keeps 16 months); later ones from 3 days before the newest date stored
//! (Google finalizes data for some days), replacing those dates. Rows come
//! [`ROW_LIMIT`] per call, paged with `startRow`, and are fetched and
//! stored [`CHUNK_DAYS`] days at a time. Refreshed every 6 hours.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_SEARCHCONSOLE_SITE_URL` | | the property: `https://example.com/` or `sc-domain:example.com` |
//! | `CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS` | | the service account's JSON key, raw or base64 |
//! | `CUBEJS_DB_SEARCHCONSOLE_DAYS` | `90` | days of history read the first time (1 to 480) |
//! | `CUBEJS_DB_SEARCHCONSOLE_API_URL` | `https://www.googleapis.com` | |
//! | `CUBEJS_DB_GOOGLE_TOKEN_URL` | the key's `token_uri` | |
//! | `CUBEJS_API_CACHE_DIR` | `api-cache` | |
//!
//! The service account's e-mail must be a user of the property in Search
//! Console (Settings → Users and permissions).

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use serde_json::{json, Value};

use super::auth::{
    parse_service_account, service_account_fingerprint, service_account_token, ServiceAccount,
    TokenProvider,
};
use super::http::{google_rate_limited, ApiHttp, Auth, HttpPolicy};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const SEARCHCONSOLE_SCOPE: &str = "https://www.googleapis.com/auth/webmasters.readonly";
pub const DEFAULT_API_URL: &str = "https://www.googleapis.com";
pub const DEFAULT_DAYS: u32 = 90;
/// The most days of history (Search Console keeps 16 months).
pub const MAX_DAYS: u32 = 480;
/// Days before the newest date stored read again on each later refresh.
pub const REFRESH_DAYS: i64 = 3;
/// Rows asked for per call (the API's most).
pub const ROW_LIMIT: u64 = 25_000;
/// Time between two refreshes.
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);
/// Days fetched and stored at a time: a long window is never held in
/// memory whole.
pub const CHUNK_DAYS: i64 = 30;

const POLICY: HttpPolicy =
    HttpPolicy::new("Google Search Console", "searchconsole").rate_limited(google_rate_limited);

const METRICS: [(&str, &str); 4] = [
    ("clicks", "BIGINT"),
    ("impressions", "BIGINT"),
    ("ctr", "DOUBLE"),
    ("position", "DOUBLE"),
];

/// Each table and the dimension besides `date` it is split by.
const REPORTS: &[(&str, Option<&str>)] = &[
    ("daily", None),
    ("queries", Some("query")),
    ("pages", Some("page")),
    ("countries", Some("country")),
    ("devices", Some("device")),
];

const TABLES: &[&str] = &["daily", "queries", "pages", "countries", "devices"];

fn report(table: &str) -> Option<Option<&'static str>> {
    REPORTS.iter().find(|(t, _)| *t == table).map(|(_, d)| *d)
}

fn columns_of(dimension: Option<&'static str>) -> Vec<(&'static str, &'static str)> {
    std::iter::once(("date", "DATE"))
        .chain(dimension.map(|d| (d, "VARCHAR")))
        .chain(METRICS)
        .collect()
}

/// Configuration of the `searchconsole` connector. `Debug` shows only the
/// service account's e-mail.
#[derive(Clone)]
pub struct SearchConsoleConfig {
    pub driver: DriverConfig,
    /// The property: `https://example.com/` or `sc-domain:example.com`.
    pub site_url: String,
    pub credentials: ServiceAccount,
    /// Days read by the first fetch.
    pub days: u32,
    /// The API's base URL, without a trailing `/`.
    pub api_url: String,
    /// Rows asked for per call ([`ROW_LIMIT`]; tests page with less).
    pub row_limit: u64,
    /// This property's cache directory.
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for SearchConsoleConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchConsoleConfig")
            .field("site_url", &self.site_url)
            .field("client_email", &self.credentials.client_email)
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

impl SearchConsoleConfig {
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
        let site_url = read("CUBEJS_DB_SEARCHCONSOLE_SITE_URL")?.ok_or_else(|| {
            DriverError::Config(
                "Google Search Console needs CUBEJS_DB_SEARCHCONSOLE_SITE_URL \
                 (https://example.com/ or sc-domain:example.com)"
                    .to_string(),
            )
        })?;
        if !(site_url.starts_with("sc-domain:")
            || site_url.starts_with("https://")
            || site_url.starts_with("http://"))
        {
            return Err(DriverError::Config(
                "CUBEJS_DB_SEARCHCONSOLE_SITE_URL must be the property as Search Console shows it: \
                 a URL prefix (https://example.com/) or sc-domain:example.com"
                    .to_string(),
            ));
        }
        let raw = read("CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS")?.ok_or_else(|| {
            DriverError::Config(
                "Google Search Console needs CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS \
                 (the service account's JSON key)"
                    .to_string(),
            )
        })?;
        let mut credentials = parse_service_account(&raw, "CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS")?;
        if let Some(url) = read("CUBEJS_DB_GOOGLE_TOKEN_URL")? {
            credentials.token_uri = Some(url);
        }
        let days = match read("CUBEJS_DB_SEARCHCONSOLE_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v
                .parse::<u32>()
                .ok()
                .filter(|d| (1..=MAX_DAYS).contains(d))
                .ok_or_else(|| {
                    DriverError::Config(format!(
                        "CUBEJS_DB_SEARCHCONSOLE_DAYS must be a whole number of days from 1 to {MAX_DAYS}, not {v}"
                    ))
                })?,
        };
        let api_url = read("CUBEJS_DB_SEARCHCONSOLE_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "searchconsole\0{site_url}\0{}",
                service_account_fingerprint(&credentials)
            ),
        );
        Ok(Self {
            driver,
            site_url,
            credentials,
            days,
            api_url,
            row_limit: ROW_LIMIT,
            cache_dir,
        })
    }
}

/// `text` percent-encoded but for RFC 3986's unreserved characters: a
/// site URL as one path segment.
fn path_segment(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The Search Analytics API as an [`ApiSource`].
pub struct SearchConsoleSource {
    config: SearchConsoleConfig,
    http: ApiHttp,
    token: TokenProvider,
    today: std::sync::Mutex<Option<NaiveDate>>,
}

impl std::fmt::Debug for SearchConsoleSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchConsoleSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl SearchConsoleSource {
    pub fn new(config: SearchConsoleConfig) -> Self {
        let http = ApiHttp::new(POLICY, &config.cache_dir);
        let token = service_account_token(
            config.credentials.clone(),
            http.client().clone(),
            SEARCHCONSOLE_SCOPE,
            "Google Search Console",
        );
        Self {
            config,
            http,
            token,
            today: std::sync::Mutex::new(None),
        }
    }

    pub fn searchconsole_config(&self) -> &SearchConsoleConfig {
        &self.config
    }

    /// The day the windows end at (tests); UTC today when `None`.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *super::lock(&self.today) = day;
    }

    fn today(&self) -> NaiveDate {
        super::lock(&self.today).unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    fn query_url(&self) -> String {
        format!(
            "{}/webmasters/v3/sites/{}/searchAnalytics/query",
            self.config.api_url,
            path_segment(&self.config.site_url)
        )
    }

    async fn query(&self, body: &Value) -> Result<Value> {
        let token = self.token.access_token().await?;
        Ok(self
            .http
            .post_json(&self.query_url(), body, Auth::Bearer(&token))
            .await?)
    }

    /// Every row of `dimension` (with `date`) from `start` to today, page by
    /// page, in the order of [`columns_of`].
    async fn rows(
        &self,
        dimension: Option<&str>,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Result<Vec<Vec<Value>>> {
        let dimensions: Vec<&str> = std::iter::once("date").chain(dimension).collect();
        let mut rows = Vec::new();
        let mut start_row: u64 = 0;
        loop {
            let body = json!({
                "startDate": start.format("%Y-%m-%d").to_string(),
                "endDate": end.format("%Y-%m-%d").to_string(),
                "dimensions": dimensions,
                "type": "web",
                "rowLimit": self.config.row_limit,
                "startRow": start_row,
            });
            let answer = self.query(&body).await?;
            let page = answer["rows"].as_array().cloned().unwrap_or_default();
            for row in &page {
                let mut out = Vec::with_capacity(dimensions.len() + METRICS.len());
                for i in 0..dimensions.len() {
                    out.push(match row["keys"][i].as_str() {
                        Some(k) => Value::String(k.to_string()),
                        None => Value::Null,
                    });
                }
                for (metric, _) in METRICS {
                    out.push(row[metric].clone());
                }
                rows.push(out);
            }
            start_row += page.len() as u64;
            if (page.len() as u64) < self.config.row_limit || page.is_empty() {
                return Ok(rows);
            }
        }
    }

    /// The first day a fetch reads: `days` back the first time; then
    /// [`REFRESH_DAYS`] before the newest date stored, never further back
    /// than `days`.
    pub fn window_start(&self, newest: Option<NaiveDate>) -> NaiveDate {
        let today = self.today();
        let floor = today - chrono::Duration::days(i64::from(self.config.days.max(1)));
        match newest {
            None => floor,
            Some(newest) => (newest - chrono::Duration::days(REFRESH_DAYS)).max(floor),
        }
    }
}

#[async_trait]
impl ApiSource for SearchConsoleSource {
    fn schema(&self) -> &'static str {
        "searchconsole"
    }

    fn service_name(&self) -> &'static str {
        "Google Search Console"
    }

    fn refresh_ttl(&self) -> Duration {
        REFRESH_TTL
    }

    fn tables(&self) -> &'static [&'static str] {
        TABLES
    }

    fn columns(&self, table: &str) -> Vec<(&'static str, &'static str)> {
        report(table).map(columns_of).unwrap_or_default()
    }

    /// `days` the first time; then from [`REFRESH_DAYS`] before the newest
    /// date stored; in chunks of [`CHUNK_DAYS`], each merged by date.
    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let dimension = report(table).ok_or_else(|| {
            DriverError::Config(format!("Google Search Console has no table {table}"))
        })?;
        let columns = columns_of(dimension);
        let newest = store.max_date(table, "date").await?;
        // [`CHUNK_DAYS`] at a time, oldest first, each stored before the
        // next is asked for: memory holds one chunk, and a failure keeps
        // the chunks already stored (the next refresh resumes from them).
        let today = self.today();
        let mut from = self.window_start(newest);
        while from <= today {
            let to = (from + chrono::Duration::days(CHUNK_DAYS - 1)).min(today);
            let rows = self.rows(dimension, from, to).await?;
            store.merge_by(table, "date", &columns, rows).await?;
            from = to + chrono::Duration::days(1);
        }
        Ok(())
    }

    /// A one-row query of the last 3 days.
    async fn probe(&self) -> Result<()> {
        self.probe_query().await
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The site.
    fn entities(&self) -> Vec<String> {
        vec![self.config.site_url.clone()]
    }

    /// A one-row query of the site: only a user of the property gets one.
    async fn verify_entity(&self, _site: &str) -> Result<()> {
        self.probe_query().await
    }

    fn credential_fingerprint(&self, _site: &str) -> String {
        service_account_fingerprint(&self.config.credentials)
    }

    fn entity_scope(&self, _site: &str) -> String {
        self.config.api_url.clone()
    }

    /// Every row: the cache of before held this site alone.
    fn legacy_rows(&self, _site: &str, _table: &str, _legacy: &Path) -> Option<String> {
        Some("true".to_string())
    }
}

impl SearchConsoleSource {
    async fn probe_query(&self) -> Result<()> {
        let today = self.today();
        self.query(&json!({
            "startDate": (today - chrono::Duration::days(3)).format("%Y-%m-%d").to_string(),
            "endDate": today.format("%Y-%m-%d").to_string(),
            "dimensions": ["date"],
            "rowLimit": 1,
        }))
        .await
        .map(drop)
    }
}

#[cfg(test)]
#[path = "searchconsole_tests.rs"]
mod tests;
