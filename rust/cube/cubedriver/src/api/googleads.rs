//! Google Ads (`CUBEJS_DB_TYPE=googleads`): campaigns and daily
//! performance of one or more customer accounts, from the Google Ads API's
//! `googleAds:searchStream` (GAQL), as tables of the `googleads` schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `campaigns` | customer_id, id, name, status, serving_status, advertising_channel_type, bidding_strategy_type, budget_amount, currency | snapshot |
//! | `campaign_daily` | date, customer_id, campaign_id, campaign_name, impressions, clicks, cost, conversions, conversions_value, currency | per customer and date range |
//! | `ad_group_daily` | date, customer_id, campaign_id, ad_group_id, ad_group_name, + the metrics | per customer and date range |
//! | `keyword_daily` | date, customer_id, campaign_id, ad_group_id, criterion_id, keyword_text, match_type, + the metrics | per customer and date range |
//!
//! Money is in the account's currency (`currency`), in its major unit:
//! `cost` is `metrics.cost_micros` / 10⁶ and `budget_amount` is
//! `campaign_budget.amount_micros` / 10⁶. A metric the API leaves out of a
//! row (proto3 JSON omits zeros) is 0.
//!
//! The daily tables read `days` days the first time; then, per customer,
//! from [`REFETCH_DAYS`] before that customer's newest date stored (Google
//! Ads revises conversions and invalid clicks for days), so a customer that
//! failed for a while, or an idle connection, has no gap. They are read
//! [`CHUNK_DAYS`] days per call, oldest first, each chunk stored before the
//! next is asked for. A chunk replaces that customer's rows of its dates
//! whole (Google leaves all-zero rows out, so a row it no longer returns
//! is removed, and a chunk with no rows empties its range). A customer that fails keeps its rows and does not
//! stop the others; the table's error is the first failure. `campaigns` is
//! replaced whole when every customer answered. Refreshed every 6 hours.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN` | | the API Center's developer token |
//! | `CUBEJS_DB_GOOGLEADS_CLIENT_ID` | | OAuth client (scope [`GOOGLEADS_SCOPE`]) |
//! | `CUBEJS_DB_GOOGLEADS_CLIENT_SECRET` | | |
//! | `CUBEJS_DB_GOOGLEADS_REFRESH_TOKEN` | | of a user with access to the accounts |
//! | `CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS` | | client accounts, comma-separated (`123-456-7890`) |
//! | `CUBEJS_DB_GOOGLEADS_LOGIN_CUSTOMER_ID` | | the manager account they are reached through |
//! | `CUBEJS_DB_GOOGLEADS_DAYS` | `90` | 1 to 1095 |
//! | `CUBEJS_DB_GOOGLEADS_API_URL` | `https://googleads.googleapis.com` | |
//! | `CUBEJS_DB_GOOGLEADS_API_VERSION` | `v26` | a version Google still serves (each lives about a year) |
//! | `CUBEJS_DB_GOOGLE_TOKEN_URL` | `https://oauth2.googleapis.com/token` | |
//!
//! The developer token, the refresh token and the client secret go only in
//! headers and the token request's form; none of them reaches a message,
//! a log line or `Debug`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use serde_json::{json, Value};

use super::auth::{RefreshTokenProvider, DEFAULT_TOKEN_URI};
use super::http::{ApiHttp, Auth, HttpPolicy};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

/// The OAuth scope the refresh token must have been granted.
pub const GOOGLEADS_SCOPE: &str = "https://www.googleapis.com/auth/adwords";
pub const DEFAULT_API_URL: &str = "https://googleads.googleapis.com";
/// Released 2026-10-14; its sunset is projected for November 2027.
pub const DEFAULT_API_VERSION: &str = "v26";
pub const DEFAULT_DAYS: u32 = 90;
pub const MAX_DAYS: u32 = 1095;
/// Days before a customer's newest date stored read again on each later
/// refresh.
pub const REFETCH_DAYS: i64 = 14;
/// Days fetched and stored at a time: a long window is never held in
/// memory whole.
pub const CHUNK_DAYS: i64 = 30;
/// Time between two refreshes.
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);

const SERVICE: &str = "Google Ads";
const POOL: &str = "googleads";

const POLICY: HttpPolicy = HttpPolicy::new(SERVICE, POOL)
    .rate_limited(googleads_rate_limited)
    .body_error(googleads_body_error)
    .with_message(googleads_message);

/// How a GAQL field's value becomes a column's.
#[derive(Debug, Clone, Copy)]
enum Kind {
    /// Text (an id, a name, an enum, a date).
    Text,
    /// A whole number (int64 comes as text); 0 when left out.
    Int,
    /// A number; 0 when left out.
    Double,
    /// Micros of the currency, divided by 10⁶; 0 when left out.
    Micros,
}

/// Where a column's value comes from.
#[derive(Debug, Clone, Copy)]
enum Source {
    /// The customer the call was for.
    Customer,
    /// A GAQL field (`metrics.cost_micros`).
    Field(&'static str, Kind),
}

struct Column {
    name: &'static str,
    ty: &'static str,
    source: Source,
}

const fn col(name: &'static str, ty: &'static str, field: &'static str, kind: Kind) -> Column {
    Column {
        name,
        ty,
        source: Source::Field(field, kind),
    }
}

const CUSTOMER: Column = Column {
    name: "customer_id",
    ty: "VARCHAR",
    source: Source::Customer,
};
const DATE: Column = col("date", "DATE", "segments.date", Kind::Text);
const IMPRESSIONS: Column = col("impressions", "BIGINT", "metrics.impressions", Kind::Int);
const CLICKS: Column = col("clicks", "BIGINT", "metrics.clicks", Kind::Int);
const COST: Column = col("cost", "DOUBLE", "metrics.cost_micros", Kind::Micros);
const CONVERSIONS: Column = col("conversions", "DOUBLE", "metrics.conversions", Kind::Double);
const CONVERSIONS_VALUE: Column = col(
    "conversions_value",
    "DOUBLE",
    "metrics.conversions_value",
    Kind::Double,
);
const CURRENCY: Column = col("currency", "VARCHAR", "customer.currency_code", Kind::Text);
const CAMPAIGN_ID: Column = col("campaign_id", "VARCHAR", "campaign.id", Kind::Text);
const AD_GROUP_ID: Column = col("ad_group_id", "VARCHAR", "ad_group.id", Kind::Text);

/// One table: the GAQL resource it reads, its columns, whether it is daily
/// (a `segments.date` window, stored per customer and date range) and, for
/// a snapshot, the key its rows are merged by when some customer failed.
struct Report {
    table: &'static str,
    from: &'static str,
    daily: bool,
    columns: &'static [Column],
    keys: &'static [&'static str],
}

const REPORTS: &[Report] = &[
    Report {
        table: "campaigns",
        from: "campaign",
        daily: false,
        columns: &[
            CUSTOMER,
            col("id", "VARCHAR", "campaign.id", Kind::Text),
            col("name", "VARCHAR", "campaign.name", Kind::Text),
            col("status", "VARCHAR", "campaign.status", Kind::Text),
            col(
                "serving_status",
                "VARCHAR",
                "campaign.serving_status",
                Kind::Text,
            ),
            col(
                "advertising_channel_type",
                "VARCHAR",
                "campaign.advertising_channel_type",
                Kind::Text,
            ),
            col(
                "bidding_strategy_type",
                "VARCHAR",
                "campaign.bidding_strategy_type",
                Kind::Text,
            ),
            col(
                "budget_amount",
                "DOUBLE",
                "campaign_budget.amount_micros",
                Kind::Micros,
            ),
            CURRENCY,
        ],
        keys: &["customer_id", "id"],
    },
    Report {
        table: "campaign_daily",
        from: "campaign",
        daily: true,
        columns: &[
            DATE,
            CUSTOMER,
            CAMPAIGN_ID,
            col("campaign_name", "VARCHAR", "campaign.name", Kind::Text),
            IMPRESSIONS,
            CLICKS,
            COST,
            CONVERSIONS,
            CONVERSIONS_VALUE,
            CURRENCY,
        ],
        keys: &[],
    },
    Report {
        table: "ad_group_daily",
        from: "ad_group",
        daily: true,
        columns: &[
            DATE,
            CUSTOMER,
            CAMPAIGN_ID,
            AD_GROUP_ID,
            col("ad_group_name", "VARCHAR", "ad_group.name", Kind::Text),
            IMPRESSIONS,
            CLICKS,
            COST,
            CONVERSIONS,
            CONVERSIONS_VALUE,
            CURRENCY,
        ],
        keys: &[],
    },
    Report {
        table: "keyword_daily",
        from: "keyword_view",
        daily: true,
        columns: &[
            DATE,
            CUSTOMER,
            CAMPAIGN_ID,
            AD_GROUP_ID,
            col(
                "criterion_id",
                "VARCHAR",
                "ad_group_criterion.criterion_id",
                Kind::Text,
            ),
            col(
                "keyword_text",
                "VARCHAR",
                "ad_group_criterion.keyword.text",
                Kind::Text,
            ),
            col(
                "match_type",
                "VARCHAR",
                "ad_group_criterion.keyword.match_type",
                Kind::Text,
            ),
            IMPRESSIONS,
            CLICKS,
            COST,
            CONVERSIONS,
            CONVERSIONS_VALUE,
            CURRENCY,
        ],
        keys: &[],
    },
];

const TABLES: &[&str] = &[
    "campaigns",
    "campaign_daily",
    "ad_group_daily",
    "keyword_daily",
];

fn report(table: &str) -> Option<&'static Report> {
    REPORTS.iter().find(|r| r.table == table)
}

impl Report {
    fn columns(&self) -> Vec<(&'static str, &'static str)> {
        self.columns.iter().map(|c| (c.name, c.ty)).collect()
    }

    /// The GAQL query of this report; daily ones from `start` to `end`.
    fn gaql(&self, window: Option<(NaiveDate, NaiveDate)>) -> String {
        let fields: Vec<&str> = self
            .columns
            .iter()
            .filter_map(|c| match c.source {
                Source::Field(field, _) => Some(field),
                Source::Customer => None,
            })
            .collect();
        let mut query = format!("SELECT {} FROM {}", fields.join(", "), self.from);
        if let Some((start, end)) = window {
            // Dates are formatted here, never taken from input: always
            // `'YYYY-MM-DD'`.
            query.push_str(&format!(
                " WHERE segments.date BETWEEN '{}' AND '{}'",
                start.format("%Y-%m-%d"),
                end.format("%Y-%m-%d")
            ));
        }
        query
    }

    /// A row of this report's columns from a searchStream result.
    fn row(&self, customer: &str, result: &Value) -> Vec<Value> {
        self.columns
            .iter()
            .map(|c| match c.source {
                Source::Customer => Value::String(customer.to_string()),
                Source::Field(path, kind) => convert(field(result, path), kind),
            })
            .collect()
    }
}

/// `snake_case` as the API's JSON names it (`lowerCamelCase`).
pub fn camel(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper = false;
    for c in name.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The value of a GAQL field (`ad_group_criterion.keyword.text`) in a
/// searchStream result; null when the result does not have it.
pub fn field<'a>(result: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(result, |v, part| &v[camel(part)])
}

fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// Micros (`"1230000"`) in units (`1.23`); 0 when left out.
pub fn micros(v: &Value) -> Value {
    json!(as_f64(v).unwrap_or(0.0) / 1_000_000.0)
}

fn convert(v: &Value, kind: Kind) -> Value {
    match kind {
        Kind::Text => match v {
            Value::String(_) => v.clone(),
            Value::Number(n) => Value::String(n.to_string()),
            _ => Value::Null,
        },
        Kind::Int => match v {
            Value::Number(n) if n.is_i64() => v.clone(),
            Value::String(s) if s.trim().parse::<i64>().is_ok() => {
                json!(s.trim().parse::<i64>().unwrap_or(0))
            }
            _ => json!(as_f64(v).map_or(0, |f| f as i64)),
        },
        Kind::Double => json!(as_f64(v).unwrap_or(0.0)),
        Kind::Micros => micros(v),
    }
}

/// The error objects of an answer: `error` of the object, or of each
/// element of a streamed array.
fn errors_of(body: &Value) -> Vec<&Value> {
    match body {
        Value::Array(items) => items
            .iter()
            .map(|i| &i["error"])
            .filter(|e| !e.is_null())
            .collect(),
        Value::Object(_) if !body["error"].is_null() => vec![&body["error"]],
        _ => Vec::new(),
    }
}

/// A Google Ads error as text: its status, then each Google Ads failure's
/// error code and message (`PERMISSION_DENIED: USER_PERMISSION_DENIED:
/// User doesn't have permission to access customer.`), else its message.
fn error_text(error: &Value) -> String {
    if let Some(text) = error.as_str() {
        return text.to_string();
    }
    let mut failures = Vec::new();
    for detail in error["details"].as_array().into_iter().flatten() {
        for e in detail["errors"].as_array().into_iter().flatten() {
            let code = e["errorCode"]
                .as_object()
                .and_then(|o| o.values().next())
                .and_then(Value::as_str);
            let message = e["message"].as_str().unwrap_or_default();
            failures.push(match code {
                Some(code) if !message.is_empty() => format!("{code}: {message}"),
                Some(code) => code.to_string(),
                None => message.to_string(),
            });
        }
    }
    failures.retain(|f| !f.is_empty());
    let main = if failures.is_empty() {
        error["message"].as_str().unwrap_or_default().to_string()
    } else {
        failures.join("; ")
    };
    match error["status"].as_str() {
        Some(status) if main.is_empty() => status.to_string(),
        Some(status) => format!("{status}: {main}"),
        None => main,
    }
}

/// The message of a failed answer (an object, or searchStream's array).
pub fn googleads_message(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    parsed
        .as_ref()
        .and_then(|v| errors_of(v).first().map(|e| error_text(e)))
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| super::http::error_message(body))
}

/// Quota errors worth waiting for (`ACCESS_PROHIBITED` and the like are
/// not).
const RETRIED_QUOTA_ERRORS: &[&str] = &[
    "RESOURCE_EXHAUSTED",
    "RESOURCE_TEMPORARILY_EXHAUSTED",
    "EXCESSIVE_SHORT_TERM_QUERY_RESOURCE_CONSUMPTION",
];

/// Google Ads' rate limits: 429, an error with status
/// `RESOURCE_EXHAUSTED`, or a quota error code (in an error answer or one
/// streamed after a 200).
pub fn googleads_rate_limited(status: u16, body: &str) -> bool {
    if status == 429 {
        return true;
    }
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    errors_of(&v).iter().any(|e| {
        e["status"].as_str() == Some("RESOURCE_EXHAUSTED")
            || e["details"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|d| d["errors"].as_array().into_iter().flatten())
                .any(|f| {
                    f["errorCode"]["quotaError"]
                        .as_str()
                        .is_some_and(|q| RETRIED_QUOTA_ERRORS.contains(&q))
                })
    })
}

/// An error streamed in a 200 answer.
fn googleads_body_error(body: &Value) -> Option<String> {
    stream_results(body).err()
}

/// Every result of a searchStream answer: a JSON array of batches, each
/// with its `results` (a batch may have none); an error in any batch fails
/// the whole answer. A single object is read as one batch.
pub fn stream_results(answer: &Value) -> std::result::Result<Vec<&Value>, String> {
    if let Some(error) = errors_of(answer).first() {
        return Err(error_text(error));
    }
    let batches: Vec<&Value> = match answer {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    Ok(batches
        .into_iter()
        .flat_map(|b| b["results"].as_array().into_iter().flatten())
        .collect())
}

/// The hex SHA-256 of `text`: the credential parts of the cache identity.
fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A customer id without dashes or spaces: digits only.
fn customer_id(raw: &str, var: &str) -> Result<String> {
    let id: String = raw
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .collect();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Err(DriverError::Config(format!(
            "{var}: {} is not a Google Ads customer id (123-456-7890)",
            raw.trim()
        )));
    }
    Ok(id)
}

/// Configuration of the `googleads` connector. `Debug` never shows the
/// developer token, the client secret or the refresh token.
#[derive(Clone)]
pub struct GoogleAdsConfig {
    pub driver: DriverConfig,
    pub developer_token: String,
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    /// Digits only, in the order given, without repeats.
    pub customer_ids: Vec<String>,
    /// The manager account (digits), sent as `login-customer-id`.
    pub login_customer_id: Option<String>,
    pub days: u32,
    /// The API's base URL, without a trailing `/`.
    pub api_url: String,
    pub api_version: String,
    pub token_url: String,
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for GoogleAdsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleAdsConfig")
            .field("customer_ids", &self.customer_ids)
            .field("login_customer_id", &self.login_customer_id)
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("api_version", &self.api_version)
            .field("token_url", &self.token_url)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

impl GoogleAdsConfig {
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
            read(var)?
                .ok_or_else(|| DriverError::Config(format!("Google Ads needs {var} ({what})")))
        };
        let developer_token = required(
            "CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN",
            "the developer token of the API Center",
        )?;
        if !developer_token.chars().all(|c| c.is_ascii_graphic()) {
            return Err(DriverError::Config(
                "CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN must be the token alone (no spaces)"
                    .to_string(),
            ));
        }
        let client_id = required("CUBEJS_DB_GOOGLEADS_CLIENT_ID", "the OAuth client id")?;
        let client_secret = required(
            "CUBEJS_DB_GOOGLEADS_CLIENT_SECRET",
            "the OAuth client secret",
        )?;
        let refresh_token = required(
            "CUBEJS_DB_GOOGLEADS_REFRESH_TOKEN",
            "a refresh token with the adwords scope",
        )?;
        let raw_ids = required(
            "CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS",
            "the customer ids, comma-separated",
        )?;
        let mut seen = HashSet::new();
        let mut customer_ids = Vec::new();
        for raw in raw_ids.split(',').filter(|s| !s.trim().is_empty()) {
            let id = customer_id(raw, "CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS")?;
            if seen.insert(id.clone()) {
                customer_ids.push(id);
            }
        }
        if customer_ids.is_empty() {
            return Err(DriverError::Config(
                "Google Ads needs CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS (the customer ids, comma-separated)"
                    .to_string(),
            ));
        }
        let login_customer_id = read("CUBEJS_DB_GOOGLEADS_LOGIN_CUSTOMER_ID")?
            .map(|raw| customer_id(&raw, "CUBEJS_DB_GOOGLEADS_LOGIN_CUSTOMER_ID"))
            .transpose()?;
        let days = match read("CUBEJS_DB_GOOGLEADS_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v
                .parse::<u32>()
                .ok()
                .filter(|d| (1..=MAX_DAYS).contains(d))
                .ok_or_else(|| {
                    DriverError::Config(format!(
                        "CUBEJS_DB_GOOGLEADS_DAYS must be a whole number of days from 1 to {MAX_DAYS}, not {v}"
                    ))
                })?,
        };
        let api_url = read("CUBEJS_DB_GOOGLEADS_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let api_version = read("CUBEJS_DB_GOOGLEADS_API_VERSION")?
            .unwrap_or_else(|| DEFAULT_API_VERSION.to_string());
        let digits = api_version.strip_prefix('v').unwrap_or("");
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(DriverError::Config(format!(
                "CUBEJS_DB_GOOGLEADS_API_VERSION must be a Google Ads API version such as v26, not {api_version}"
            )));
        }
        let token_url =
            read("CUBEJS_DB_GOOGLE_TOKEN_URL")?.unwrap_or_else(|| DEFAULT_TOKEN_URI.to_string());
        let mut sorted = customer_ids.clone();
        sorted.sort();
        // The credentials only as SHA-256: other credentials are never
        // served this connection's files.
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "googleads\0{api_url}\0{}\0{}\0{}\0{}",
                sorted.join(","),
                sha256_hex(&client_id),
                sha256_hex(&developer_token),
                sha256_hex(&refresh_token)
            ),
        );
        Ok(Self {
            driver,
            developer_token,
            client_id,
            client_secret,
            refresh_token,
            customer_ids,
            login_customer_id,
            days,
            api_url,
            api_version,
            token_url,
            cache_dir,
        })
    }
}

/// The Google Ads API as an [`ApiSource`].
pub struct GoogleAdsSource {
    config: GoogleAdsConfig,
    http: ApiHttp,
    token: RefreshTokenProvider,
    today: std::sync::Mutex<Option<NaiveDate>>,
}

impl std::fmt::Debug for GoogleAdsSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleAdsSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl GoogleAdsSource {
    pub fn new(config: GoogleAdsConfig) -> Self {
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
            today: std::sync::Mutex::new(None),
        }
    }

    pub fn googleads_config(&self) -> &GoogleAdsConfig {
        &self.config
    }

    /// The day the windows end at (tests); UTC today when `None`.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *super::lock(&self.today) = day;
    }

    fn today(&self) -> NaiveDate {
        super::lock(&self.today).unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    /// `text` without any of this connection's secrets.
    fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        for secret in [
            &self.config.developer_token,
            &self.config.client_secret,
            &self.config.refresh_token,
        ] {
            if secret.len() >= 4 {
                out = out.replace(secret.as_str(), "[redacted]");
            }
        }
        out
    }

    /// One `googleAds:searchStream` call for `customer`: its whole answer
    /// (every batch), or a message safe to show.
    async fn search(&self, customer: &str, query: &str) -> std::result::Result<Value, String> {
        let token = self.token.access_token().await.map_err(|e| {
            self.redact(&match e {
                DriverError::Connection { message, .. } => message,
                other => other.to_string(),
            })
        })?;
        let url = format!(
            "{}/{}/customers/{customer}/googleAds:searchStream",
            self.config.api_url, self.config.api_version
        );
        let mut developer_token =
            reqwest::header::HeaderValue::from_str(&self.config.developer_token).map_err(|_| {
                "CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN is not a valid header value".to_string()
            })?;
        developer_token.set_sensitive(true);
        let mut request = self
            .http
            .client()
            .post(url)
            .header("developer-token", developer_token)
            .json(&json!({ "query": query }));
        if let Some(login) = &self.config.login_customer_id {
            request = request.header("login-customer-id", login.as_str());
        }
        self.http
            .send_json(request, Auth::Bearer(&token))
            .await
            .map_err(|e| {
                let mut message = self.redact(&e.message);
                if e.status == Some(404) {
                    message.push_str(&format!(
                        " (Google Ads may no longer serve API version {}: set \
                         CUBEJS_DB_GOOGLEADS_API_VERSION to a current one)",
                        self.config.api_version
                    ));
                }
                message
            })
    }

    /// `report`'s rows of `customer`, for `window` when it is daily.
    async fn rows(
        &self,
        report: &Report,
        customer: &str,
        window: Option<(NaiveDate, NaiveDate)>,
    ) -> std::result::Result<Vec<Vec<Value>>, String> {
        let answer = self.search(customer, &report.gaql(window)).await?;
        let results = stream_results(&answer).map_err(|e| self.redact(&e))?;
        Ok(results.iter().map(|r| report.row(customer, r)).collect())
    }

    /// A snapshot of every customer: replaced whole when every customer
    /// answered; else the rows read are merged by (customer_id, id) (a
    /// customer that failed keeps its last rows) and the first failure is
    /// the error.
    async fn fetch_snapshot(&self, report: &Report, store: &TableStore) -> Result<()> {
        let columns = report.columns();
        let mut rows = Vec::new();
        let mut failed = Vec::new();
        for customer in self.config.customer_ids.iter().filter(|c| store.is_for(c)) {
            match self.rows(report, customer, None).await {
                Ok(mine) => rows.extend(mine),
                Err(e) => failed.push((customer.clone(), e)),
            }
        }
        if failed.is_empty() {
            return store.write(report.table, &columns, rows).await;
        }
        if !rows.is_empty() {
            store
                .merge_by_keys(report.table, report.keys, &columns, rows)
                .await?;
        }
        Err(failure(failed))
    }

    /// Each customer's rows from its own window to today, [`CHUNK_DAYS`]
    /// days per call, oldest first, each chunk merged by the report's key
    /// before the next is asked for. A customer that fails stops there
    /// (its chunks stored so far stay; the next refresh resumes from them)
    /// and the others go on.
    async fn fetch_daily(&self, report: &Report, store: &TableStore) -> Result<()> {
        let columns = report.columns();
        let newest = store
            .max_date_by(report.table, "date", "customer_id")
            .await?;
        let today = self.today();
        let floor = today - chrono::Duration::days(i64::from(self.config.days.max(1)));
        let mut failed = Vec::new();
        'customers: for customer in self.config.customer_ids.iter().filter(|c| store.is_for(c)) {
            let mut start = match newest.get(customer) {
                None => floor,
                Some(newest) => (*newest - chrono::Duration::days(REFETCH_DAYS)).max(floor),
            };
            while start <= today {
                let end = (start + chrono::Duration::days(CHUNK_DAYS - 1)).min(today);
                match self.rows(report, customer, Some((start, end))).await {
                    // The whole range of this customer, even with no rows:
                    // a row Google no longer returns is removed.
                    Ok(rows) => {
                        store
                            .replace_range(
                                report.table,
                                "customer_id",
                                customer,
                                "date",
                                start,
                                end,
                                &columns,
                                rows,
                            )
                            .await?
                    }
                    Err(e) => {
                        failed.push((customer.clone(), e));
                        continue 'customers;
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
}

/// The error of a table some customers of which failed: each is logged
/// (its previous rows stay), and the error is the first one's, saying how
/// many more failed.
fn failure(failed: Vec<(String, String)>) -> DriverError {
    for (customer, e) in &failed {
        log::warn!("{SERVICE}: customer {customer} not refreshed, its previous rows stay: {e}");
    }
    let n = failed.len();
    let (customer, first) = failed.into_iter().next().unwrap_or_default();
    let first = format!("customer {customer}: {first}");
    DriverError::Connection {
        pool_name: POOL.to_string(),
        message: if n > 1 {
            format!("{first} (and {} more)", n - 1)
        } else {
            first
        },
    }
}

#[async_trait]
impl ApiSource for GoogleAdsSource {
    fn schema(&self) -> &'static str {
        "googleads"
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
        report(table).map(Report::columns).unwrap_or_default()
    }

    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let report = report(table)
            .ok_or_else(|| DriverError::Config(format!("Google Ads has no table {table}")))?;
        // A refused refresh token fails every customer alike: said once.
        self.token.access_token().await?;
        if report.daily {
            self.fetch_daily(report, store).await
        } else {
            self.fetch_snapshot(report, store).await
        }
    }

    /// One small query per customer: the first that fails is the error.
    async fn probe(&self) -> Result<()> {
        for customer in &self.config.customer_ids {
            self.verify_entity(customer).await?;
        }
        Ok(())
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The customers.
    fn entities(&self) -> Vec<String> {
        self.config.customer_ids.clone()
    }

    /// `customer`'s own row (`SELECT customer.id FROM customer`): only a
    /// user with access to the account gets it.
    async fn verify_entity(&self, customer: &str) -> Result<()> {
        self.search(customer, "SELECT customer.id FROM customer LIMIT 1")
            .await
            .map(drop)
            .map_err(|message| failure_quiet(customer, message))
    }

    /// The OAuth client, developer token and refresh token (as SHA-256),
    /// and the manager account the customers are reached through.
    fn credential_fingerprint(&self, _customer: &str) -> String {
        format!(
            "{}\0{}\0{}\0{}",
            sha256_hex(&self.config.client_id),
            sha256_hex(&self.config.developer_token),
            sha256_hex(&self.config.refresh_token),
            self.config.login_customer_id.as_deref().unwrap_or("")
        )
    }

    fn entity_scope(&self, _customer: &str) -> String {
        self.config.api_url.clone()
    }

    fn legacy_rows(&self, customer: &str, table: &str, _legacy: &Path) -> Option<String> {
        report(table)?;
        Some(format!(
            "CAST(o.customer_id AS VARCHAR) = {}",
            super::literal(customer)
        ))
    }
}

/// The error of `customer`, not logged (the caller says what it means).
fn failure_quiet(customer: &str, message: String) -> DriverError {
    DriverError::Connection {
        pool_name: POOL.to_string(),
        message: format!("customer {customer}: {message}"),
    }
}

#[cfg(test)]
#[path = "googleads_tests.rs"]
mod tests;
