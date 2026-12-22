//! Criteo (`CUBEJS_DB_TYPE=criteo`): advertisers, campaigns and daily ad
//! set performance from the Criteo Marketing Solutions API, as tables of the
//! `criteo` schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `advertisers` | advertiser_id, name | snapshot |
//! | `campaigns` | advertiser_id, campaign_id, name, goal | snapshot |
//! | `ad_set_daily` | date, advertiser_id, campaign_id, campaign, ad_set_id, ad_set, displays, clicks, cost, visits, sales, revenue | per advertiser and date range |
//!
//! - The app signs in with the `client_credentials` grant
//!   (`POST /oauth2/token`); a token lasts 15 minutes and is asked for again
//!   a minute before it ends.
//! - `advertisers` comes from `GET /<version>/advertisers/me`: the
//!   advertisers the app was given. Without `CUBEJS_DB_CRITEO_ADVERTISER_IDS`
//!   every one of them is read, and one given later is found at the next
//!   refresh.
//! - `campaigns` comes from `POST /<version>/marketing-solutions/campaigns/search`.
//! - `ad_set_daily` comes from `POST /<version>/statistics/report` with the
//!   dimensions `AdvertiserId`, `CampaignId`, `AdsetId` and `Day` and the
//!   metrics `Displays`, `Clicks`, `AdvertiserCost`, `Visits`,
//!   `SalesClientAttribution` and `RevenueGeneratedClientAttribution`
//!   (`cost` and `revenue` in `CUBEJS_DB_CRITEO_CURRENCY`), asked for as CSV
//!   and read by its header; [`CHUNK_DAYS`] days per call, oldest first.
//!   It reads `days` days the first time, then from [`REFETCH_DAYS`]
//!   before the advertiser's newest date stored (Criteo attributes sales
//!   to the click up to 30 days later), each chunk replacing that
//!   advertiser's rows of its dates. Refreshed every 6 hours.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_CRITEO_CLIENT_ID` | | the app's client id (Criteo Developer Portal) |
//! | `CUBEJS_DB_CRITEO_CLIENT_SECRET` | | its client secret |
//! | `CUBEJS_DB_CRITEO_ADVERTISER_IDS` | every advertiser of the app | comma-separated |
//! | `CUBEJS_DB_CRITEO_CURRENCY` | `USD` | ISO 4217, for `cost` and `revenue` |
//! | `CUBEJS_DB_CRITEO_DAYS` | `90` | 1 to 730 (Criteo keeps two years) |
//! | `CUBEJS_DB_CRITEO_API_VERSION` | `2026-01` | |
//! | `CUBEJS_DB_CRITEO_API_URL` | `https://api.criteo.com` | |
//!
//! The client secret goes only in the token request's body; it never
//! reaches a URL, a message or a log.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::auth::RefreshTokenProvider;
use super::http::{ApiHttp, Auth, HttpPolicy};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_API_URL: &str = "https://api.criteo.com";
pub const DEFAULT_API_VERSION: &str = "2026-01";
pub const DEFAULT_CURRENCY: &str = "USD";
pub const DEFAULT_DAYS: u32 = 90;
/// Criteo serves two years back.
pub const MAX_DAYS: u32 = 730;
/// Days before the newest date stored read again on each refresh.
pub const REFETCH_DAYS: i64 = 30;
/// Days per report call.
pub const CHUNK_DAYS: i64 = 30;
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);

const SERVICE: &str = "Criteo";
const POOL: &str = "criteo";
const POLICY: HttpPolicy = HttpPolicy::new(SERVICE, POOL).rate_limited(criteo_rate_limited);

const TABLES: &[&str] = &["advertisers", "campaigns", "ad_set_daily"];

const ADVERTISERS: &[(&str, &str)] = &[("advertiser_id", "VARCHAR"), ("name", "VARCHAR")];
const CAMPAIGNS: &[(&str, &str)] = &[
    ("advertiser_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("goal", "VARCHAR"),
];
const DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("advertiser_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("campaign", "VARCHAR"),
    ("ad_set_id", "VARCHAR"),
    ("ad_set", "VARCHAR"),
    ("displays", "BIGINT"),
    ("clicks", "BIGINT"),
    ("cost", "DOUBLE"),
    ("visits", "BIGINT"),
    ("sales", "DOUBLE"),
    ("revenue", "DOUBLE"),
];

/// The report's dimensions, as the request names them.
const DIMENSIONS: &[&str] = &["AdvertiserId", "CampaignId", "AdsetId", "Day"];
/// `ad_set_daily`'s columns and the report header each is read from (an ID
/// dimension brings its name: `Campaign`, `Adset`).
const FROM_HEADER: &[(&str, &str)] = &[
    ("date", "Day"),
    ("advertiser_id", "AdvertiserId"),
    ("campaign_id", "CampaignId"),
    ("campaign", "Campaign"),
    ("ad_set_id", "AdsetId"),
    ("ad_set", "Adset"),
    ("displays", "Displays"),
    ("clicks", "Clicks"),
    ("cost", "AdvertiserCost"),
    ("visits", "Visits"),
    ("sales", "SalesClientAttribution"),
    ("revenue", "RevenueGeneratedClientAttribution"),
];
const METRICS: &[&str] = &[
    "Displays",
    "Clicks",
    "AdvertiserCost",
    "Visits",
    "SalesClientAttribution",
    "RevenueGeneratedClientAttribution",
];

/// HTTP 429, or Criteo's `rate-limit` error.
fn criteo_rate_limited(status: u16, body: &str) -> bool {
    status == 429 || body.contains("rate-limit") || body.contains("RateLimit")
}

fn columns_of(table: &str) -> &'static [(&'static str, &'static str)] {
    match table {
        "advertisers" => ADVERTISERS,
        "campaigns" => CAMPAIGNS,
        _ => DAILY,
    }
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Configuration of the `criteo` connector. `Debug` leaves the secret out.
#[derive(Clone)]
pub struct CriteoConfig {
    pub driver: DriverConfig,
    pub client_id: String,
    pub client_secret: String,
    /// Empty: every advertiser of the app.
    pub advertiser_ids: Vec<String>,
    pub currency: String,
    pub days: u32,
    pub api_version: String,
    pub api_url: String,
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for CriteoConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CriteoConfig")
            .field("client_id", &self.client_id)
            .field("advertiser_ids", &self.advertiser_ids)
            .field("currency", &self.currency)
            .field("days", &self.days)
            .field("api_version", &self.api_version)
            .field("api_url", &self.api_url)
            .finish_non_exhaustive()
    }
}

impl CriteoConfig {
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let declared = data_sources(env);
        let ds = driver.data_source.data_source.clone();
        let pre_aggs = driver.data_source.pre_aggregations;
        let read = |origin: &str| -> Result<Option<String>> {
            let key = env_key(origin, &declared, Some(&ds), pre_aggs)?;
            Ok(env.get(&key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
        };
        let needed = |var: &str, what: &str| -> Result<String> {
            read(var)?.ok_or_else(|| DriverError::Config(format!("Criteo needs {var} ({what})")))
        };
        let client_id = needed("CUBEJS_DB_CRITEO_CLIENT_ID", "the app's client id")?;
        let client_secret = needed("CUBEJS_DB_CRITEO_CLIENT_SECRET", "the app's client secret")?;
        let advertiser_ids: Vec<String> = read("CUBEJS_DB_CRITEO_ADVERTISER_IDS")?
            .map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        if let Some(bad) = advertiser_ids.iter().find(|id| !id.chars().all(|c| c.is_ascii_digit())) {
            return Err(DriverError::Config(format!(
                "CUBEJS_DB_CRITEO_ADVERTISER_IDS takes Criteo's numeric advertiser ids, not {bad}"
            )));
        }
        let currency = read("CUBEJS_DB_CRITEO_CURRENCY")?
            .unwrap_or_else(|| DEFAULT_CURRENCY.to_string())
            .to_ascii_uppercase();
        if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err(DriverError::Config(format!(
                "CUBEJS_DB_CRITEO_CURRENCY must be an ISO 4217 code such as USD or BRL, not {currency}"
            )));
        }
        let days = match read("CUBEJS_DB_CRITEO_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v.parse::<u32>().ok().filter(|d| (1..=MAX_DAYS).contains(d)).ok_or_else(|| {
                DriverError::Config(format!(
                    "CUBEJS_DB_CRITEO_DAYS must be a whole number of days from 1 to {MAX_DAYS}, not {v}"
                ))
            })?,
        };
        let api_version = read("CUBEJS_DB_CRITEO_API_VERSION")?.unwrap_or_else(|| DEFAULT_API_VERSION.to_string());
        let api_url = read("CUBEJS_DB_CRITEO_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!("criteo\0{api_url}\0{client_id}\0{}", sha256_hex(&client_secret)),
        );
        Ok(Self { driver, client_id, client_secret, advertiser_ids, currency, days, api_version, api_url, cache_dir })
    }
}

/// The Marketing Solutions API as an [`ApiSource`].
pub struct CriteoSource {
    config: CriteoConfig,
    http: ApiHttp,
    token: RefreshTokenProvider,
    today: std::sync::Mutex<Option<NaiveDate>>,
}

impl std::fmt::Debug for CriteoSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CriteoSource").field("config", &self.config).finish_non_exhaustive()
    }
}

impl CriteoSource {
    pub fn new(config: CriteoConfig) -> Self {
        let http = ApiHttp::new(POLICY, &config.cache_dir);
        let token = RefreshTokenProvider::client_credentials(
            format!("{}/oauth2/token", config.api_url),
            config.client_id.clone(),
            config.client_secret.clone(),
            http.client().clone(),
        )
        .with_service(SERVICE);
        Self { config, http, token, today: std::sync::Mutex::new(None) }
    }

    pub fn criteo_config(&self) -> &CriteoConfig {
        &self.config
    }

    /// The day the windows end at (tests); UTC today when `None`.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *super::lock(&self.today) = day;
    }

    fn today(&self) -> NaiveDate {
        super::lock(&self.today).unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}/{path}", self.config.api_url, self.config.api_version)
    }

    fn api_error(e: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: POOL.to_string(), message: e.to_string() }
    }

    /// The advertisers the app was given: `(id, name)`.
    async fn advertisers(&self) -> Result<Vec<(String, String)>> {
        let token = self.token.access_token().await?;
        let answer = self
            .http
            .get_json(&self.url("advertisers/me"), &[], Auth::Bearer(&token))
            .await
            .map_err(Self::api_error)?;
        Ok(answer["data"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|a| {
                        let id = id_of(&a["id"])?;
                        let name = a["attributes"]["advertiserName"].as_str().unwrap_or_default().to_string();
                        Some((id, name))
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn campaign_rows(&self, advertiser: &str) -> Result<Vec<Vec<Value>>> {
        let token = self.token.access_token().await?;
        let answer = self
            .http
            .post_json(
                &self.url("marketing-solutions/campaigns/search"),
                &json!({ "filters": { "advertiserIds": [advertiser] } }),
                Auth::Bearer(&token),
            )
            .await
            .map_err(Self::api_error)?;
        Ok(answer["data"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|c| {
                        let a = &c["attributes"];
                        Some(vec![
                            json!(id_of(&a["advertiserId"]).unwrap_or_else(|| advertiser.to_string())),
                            json!(id_of(&c["id"])?),
                            a["name"].clone(),
                            a["goal"].clone(),
                        ])
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// The report of `advertiser` from `start` to `end`, in [`DAILY`]'s order.
    async fn report_rows(&self, advertiser: &str, start: NaiveDate, end: NaiveDate) -> Result<Vec<Vec<Value>>> {
        let token = self.token.access_token().await?;
        let body = json!({
            "advertiserIds": advertiser,
            "startDate": format!("{}T00:00:00.0000000+00:00", start.format("%Y-%m-%d")),
            "endDate": format!("{}T00:00:00.0000000+00:00", end.format("%Y-%m-%d")),
            "dimensions": DIMENSIONS,
            "metrics": METRICS,
            "currency": self.config.currency,
            "format": "csv",
            "timezone": "UTC",
        });
        let text = self
            .http
            .post_text(&self.url("statistics/report"), &body, Auth::Bearer(&token))
            .await
            .map_err(Self::api_error)?;
        report_rows(&text, advertiser)
    }

    async fn fetch_daily(&self, advertisers: &[String], store: &TableStore) -> Result<()> {
        let newest = store.max_date_by("ad_set_daily", "date", "advertiser_id").await?;
        let today = self.today();
        let floor = today - chrono::Duration::days(i64::from(self.config.days.max(1)));
        let mut failed = Vec::new();
        'advertisers: for adv in advertisers {
            let mut start = match newest.get(adv) {
                None => floor,
                Some(n) => (*n - chrono::Duration::days(REFETCH_DAYS)).max(floor),
            };
            while start <= today {
                let end = (start + chrono::Duration::days(CHUNK_DAYS - 1)).min(today);
                match self.report_rows(adv, start, end).await {
                    Ok(rows) => {
                        store
                            .replace_range("ad_set_daily", "advertiser_id", adv, "date", start, end, DAILY, rows)
                            .await?
                    }
                    Err(e) => {
                        failed.push((adv.clone(), e.to_string()));
                        continue 'advertisers;
                    }
                }
                start = end + chrono::Duration::days(1);
            }
        }
        if failed.is_empty() {
            Ok(())
        } else {
            Err(failure(failed))
        }
    }

    async fn fetch_snapshot(&self, table: &str, advertisers: &[String], store: &TableStore) -> Result<()> {
        let columns = columns_of(table);
        let mut rows = Vec::new();
        let mut failed = Vec::new();
        let keys: &[&str] = if table == "advertisers" {
            match self.advertisers().await {
                Ok(all) => {
                    for (id, name) in all.into_iter().filter(|(id, _)| advertisers.contains(id)) {
                        rows.push(vec![json!(id), json!(name)]);
                    }
                }
                Err(e) => failed.push(("advertisers".to_string(), e.to_string())),
            }
            &["advertiser_id"]
        } else {
            for adv in advertisers {
                match self.campaign_rows(adv).await {
                    Ok(mine) => rows.extend(mine),
                    Err(e) => failed.push((adv.clone(), e.to_string())),
                }
            }
            &["advertiser_id", "campaign_id"]
        };
        if failed.is_empty() {
            return store.write(table, columns, rows).await;
        }
        if !rows.is_empty() {
            store.merge_by_keys(table, keys, columns, rows).await?;
        }
        Err(failure(failed))
    }
}

/// An id as text, whether the API sends it as a string or a number.
fn id_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The error of a table some advertisers of which failed: each is logged
/// (its previous rows stay), and the error is the first one's.
fn failure(failed: Vec<(String, String)>) -> DriverError {
    for (adv, e) in &failed {
        log::warn!("{SERVICE}: advertiser {adv} not refreshed, its previous rows stay: {e}");
    }
    let n = failed.len();
    let (adv, first) = failed.into_iter().next().unwrap_or_default();
    let first = format!("advertiser {adv}: {first}");
    DriverError::Connection {
        pool_name: POOL.to_string(),
        message: if n > 1 { format!("{first} (and {} more)", n - 1) } else { first },
    }
}

// ---- The CSV report ----

/// The records of a CSV text: quoted fields (with `""` inside), `,` or `;`
/// (the header tells), `\n` or `\r\n`.
fn csv_records(text: &str) -> Vec<Vec<String>> {
    let header_line = text.lines().next().unwrap_or_default();
    let sep = if header_line.contains(';') && !header_line.contains(',') { ';' } else { ',' };
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
        } else if c == '"' {
            quoted = true;
        } else if c == sep {
            record.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            record.push(std::mem::take(&mut field));
            if record.iter().any(|f| !f.is_empty()) {
                records.push(std::mem::take(&mut record));
            } else {
                record.clear();
            }
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        if record.iter().any(|f| !f.is_empty()) {
            records.push(record);
        }
    }
    records
}

/// `ad_set_daily` rows from a report, its columns found by header name
/// (any case); `advertiser` when the report has no `AdvertiserId`.
fn report_rows(text: &str, advertiser: &str) -> Result<Vec<Vec<Value>>> {
    let mut records = csv_records(text).into_iter();
    let Some(header) = records.next() else { return Ok(Vec::new()) };
    let index = |name: &str| header.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let day = index("Day").ok_or_else(|| {
        DriverError::Query(format!("{SERVICE}: the report has no Day column (it has: {})", header.join(", ")))
    })?;
    let at: Vec<Option<usize>> = FROM_HEADER.iter().map(|(_, h)| index(h)).collect();
    let mut rows = Vec::new();
    for record in records {
        let cell = |i: Option<usize>| i.and_then(|i| record.get(i)).map(|v| v.trim()).filter(|v| !v.is_empty());
        // `2026-12-01`, or with a time after it.
        let Some(date) = cell(Some(day))
            .and_then(|d| NaiveDate::parse_from_str(d.get(..10).unwrap_or(d), "%Y-%m-%d").ok())
        else {
            continue;
        };
        let row = FROM_HEADER
            .iter()
            .zip(&at)
            .map(|((column, _), i)| {
                let v = cell(*i);
                match (*column, columns_of("ad_set_daily").iter().find(|(c, _)| c == column).map(|(_, t)| *t)) {
                    ("date", _) => json!(date.format("%Y-%m-%d").to_string()),
                    ("advertiser_id", _) => json!(v.unwrap_or(advertiser)),
                    (_, Some("BIGINT")) => v.and_then(|v| v.replace(',', "").parse::<f64>().ok()).map_or(Value::Null, |n| json!(n.round() as i64)),
                    (_, Some("DOUBLE")) => v.and_then(|v| v.replace(',', "").parse::<f64>().ok()).map_or(Value::Null, |n| json!(n)),
                    _ => v.map_or(Value::Null, |v| json!(v)),
                }
            })
            .collect();
        rows.push(row);
    }
    Ok(rows)
}

#[async_trait]
impl ApiSource for CriteoSource {
    fn schema(&self) -> &'static str {
        "criteo"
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
        columns_of(table).to_vec()
    }

    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        if !TABLES.contains(&table) {
            return Err(DriverError::Config(format!("Criteo has no table {table}")));
        }
        // The store's advertiser, or every configured one.
        let advertisers: Vec<String> = match store.entity() {
            Some(e) => vec![e.to_string()],
            None => self.config.advertiser_ids.clone(),
        };
        if advertisers.is_empty() {
            return Ok(());
        }
        match table {
            "ad_set_daily" => self.fetch_daily(&advertisers, store).await,
            _ => self.fetch_snapshot(table, &advertisers, store).await,
        }
    }

    /// The token and the list of advertisers; each configured one must be
    /// in it.
    async fn probe(&self) -> Result<()> {
        let found = self.advertisers().await?;
        if let Some(missing) = self.config.advertiser_ids.iter().find(|id| !found.iter().any(|(f, _)| f == *id)) {
            return Err(Self::api_error(format!(
                "{SERVICE}: the app may not read advertiser {missing} (it was not given to the app in the Developer Portal)"
            )));
        }
        Ok(())
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    fn entities(&self) -> Vec<String> {
        self.config.advertiser_ids.clone()
    }

    /// Every advertiser of the app, when none is configured.
    fn discovers_entities(&self) -> bool {
        self.config.advertiser_ids.is_empty()
    }

    async fn discover_entities(&self) -> Result<Vec<String>> {
        Ok(self.advertisers().await?.into_iter().map(|(id, _)| id).collect())
    }

    /// The advertiser is among those the app may read.
    async fn verify_entity(&self, advertiser: &str) -> Result<()> {
        if self.advertisers().await?.iter().any(|(id, _)| id == advertiser) {
            Ok(())
        } else {
            Err(Self::api_error(format!("{SERVICE}: the app may not read advertiser {advertiser}")))
        }
    }

    fn denies_access(&self, error: &DriverError) -> bool {
        let message = error.to_string();
        super::http_denied(&message) || message.contains("may not read") || message.contains("refused the client credentials")
    }

    fn credential_fingerprint(&self, _advertiser: &str) -> String {
        sha256_hex(&format!("{}\0{}", self.config.client_id, self.config.client_secret))
    }

    fn entity_scope(&self, _advertiser: &str) -> String {
        self.config.api_url.clone()
    }
}

#[cfg(test)]
#[path = "criteo_tests.rs"]
mod tests;
