//! LinkedIn (`CUBEJS_DB_TYPE=linkedin`): organization pages and ad
//! accounts, from the LinkedIn Marketing API (`/rest/…`, Rest.li 2.0), as
//! tables of the `linkedin` schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `organizations` | organization_id, name, vanity_name, followers | snapshot |
//! | `page_daily` | date, organization_id, impressions, unique_impressions, clicks, likes, comments, shares, engagement | per organization and date range |
//! | `follower_daily` | date, organization_id, organic_follower_gain, paid_follower_gain | per organization and date range |
//! | `ad_campaigns` | account_id, id, name, status, type, objective_type, cost_type, campaign_group_id, daily_budget, total_budget, unit_cost, currency | snapshot |
//! | `ad_daily` | date, account_id, campaign_id, impressions, clicks, cost, cost_usd, conversions, conversion_value, leads | per account and date range |
//!
//! Organization tables are read when `CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS`
//! is set, ad tables when `CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS` is; the
//! tables of a kind that is not configured stay empty.
//!
//! - `page_daily` and `follower_daily` come from
//!   `organizationalEntityShareStatistics` and
//!   `organizationalEntityFollowerStatistics` with `timeIntervals` of
//!   granularity DAY, paged with `start`/`count`, up to yesterday (LinkedIn
//!   keeps them for about 12 months).
//! - `ad_daily` comes from `adAnalytics` (`q=analytics`, `pivot=CAMPAIGN`,
//!   `timeGranularity=DAILY`), one account per call, up to today. `cost` is
//!   `costInLocalCurrency` (the account's currency, see `ad_campaigns`'
//!   `currency`), `cost_usd` is `costInUsd`, `conversions` is
//!   `externalWebsiteConversions` and `leads` is `oneClickLeads`.
//! - `ad_campaigns` comes from `adAccounts/{id}/adCampaigns?q=search`,
//!   paged with `pageSize`/`pageToken`.
//!
//! The daily tables read `days` days the first time (organic ones at most
//! [`ORGANIC_MAX_DAYS`], inside LinkedIn's 12 months); then, per
//! organization or account, from its newest date stored minus
//! [`ORGANIC_REFETCH_DAYS`] (organic) or [`AD_REFETCH_DAYS`] (ads:
//! conversions arrive up to 30 days after the click), so an entity that
//! failed for a while, or an idle connection, has no gap. They are read [`CHUNK_DAYS`]
//! days per call, oldest first, each chunk stored before the next is asked
//! for; a chunk replaces that entity's rows of its dates whole, so a row
//! LinkedIn no longer returns is removed. An entity that fails keeps its
//! rows and does not stop the others. Snapshots are replaced whole when
//! every entity answered. Refreshed every 6 hours.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_LINKEDIN_ACCESS_TOKEN` | | a member token (`r_organization_admin`/`rw_organization_admin`, `r_ads`, `r_ads_reporting`) |
//! | `CUBEJS_DB_LINKEDIN_CLIENT_ID` | | with the next two, used instead of the access token: |
//! | `CUBEJS_DB_LINKEDIN_CLIENT_SECRET` | | the refresh-token grant gets a new access token |
//! | `CUBEJS_DB_LINKEDIN_REFRESH_TOKEN` | | when it expires |
//! | `CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS` | | `12345` or `urn:li:organization:12345`, comma-separated |
//! | `CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS` | | `501` or `urn:li:sponsoredAccount:501`, comma-separated |
//! | `CUBEJS_DB_LINKEDIN_DAYS` | `90` | 1 to 365 (organic tables: at most 360) |
//! | `CUBEJS_DB_LINKEDIN_API_URL` | `https://api.linkedin.com` | |
//! | `CUBEJS_DB_LINKEDIN_API_VERSION` | [`DEFAULT_API_VERSION`] | `YYYYMM`, sent as `LinkedIn-Version` (each lives about a year) |
//! | `CUBEJS_DB_LINKEDIN_TOKEN_URL` | [`DEFAULT_TOKEN_URL`] | |
//!
//! The tokens and the client secret go only in the `Authorization` header
//! and the token request's form; none of them reaches a URL, a message, a
//! log line or `Debug`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use super::auth::RefreshTokenProvider;
use super::http::{ApiHttp, Auth, HttpPolicy};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_API_URL: &str = "https://api.linkedin.com";
/// The `LinkedIn-Version` sent by default (LinkedIn serves each monthly
/// version for about a year).
pub const DEFAULT_API_VERSION: &str = "202610";
pub const DEFAULT_TOKEN_URL: &str = "https://www.linkedin.com/oauth/v2/accessToken";
pub const DEFAULT_DAYS: u32 = 90;
/// Organic statistics go back about 12 months.
pub const MAX_DAYS: u32 = 365;
/// Organic statistics are read at most this many days back, a margin
/// inside LinkedIn's 12 months: a start at the boundary would be refused
/// and fail that organization on every refresh.
pub const ORGANIC_MAX_DAYS: u32 = 360;
/// Days before an organization's newest date stored read again on each
/// later refresh.
pub const ORGANIC_REFETCH_DAYS: i64 = 7;
/// Days before an ad account's newest date stored read again on each later
/// refresh: LinkedIn attributes conversions up to 30 days after the click.
pub const AD_REFETCH_DAYS: i64 = 30;
/// Days fetched and stored at a time: a long window is never held in
/// memory whole.
pub const CHUNK_DAYS: i64 = 30;
/// Elements asked per page (`count`, `pageSize`).
pub const DEFAULT_PAGE_SIZE: usize = 100;
/// Pages read at most for one request: a server that keeps answering full
/// pages is an error, not an endless loop.
const MAX_PAGES: usize = 1000;
/// Time between two refreshes.
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);

const SERVICE: &str = "LinkedIn";
const POOL: &str = "linkedin";
const POLICY: HttpPolicy = HttpPolicy::new(SERVICE, POOL).with_message(linkedin_message);

/// The most elements adAnalytics answers: past it, LinkedIn cuts the
/// answer without a word (and does not page it).
pub const AD_ANALYTICS_MAX_ELEMENTS: usize = 15_000;

/// The adAnalytics metrics asked for (besides the date and the campaign).
const AD_FIELDS: &str = "dateRange,pivotValues,impressions,clicks,costInLocalCurrency,costInUsd,\
externalWebsiteConversions,conversionValueInLocalCurrency,oneClickLeads";

const TABLES: &[&str] = &[
    "organizations",
    "page_daily",
    "follower_daily",
    "ad_campaigns",
    "ad_daily",
];

const ORGANIZATIONS: &[(&str, &str)] = &[
    ("organization_id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("vanity_name", "VARCHAR"),
    ("followers", "BIGINT"),
];
const PAGE_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("organization_id", "VARCHAR"),
    ("impressions", "BIGINT"),
    ("unique_impressions", "BIGINT"),
    ("clicks", "BIGINT"),
    ("likes", "BIGINT"),
    ("comments", "BIGINT"),
    ("shares", "BIGINT"),
    ("engagement", "DOUBLE"),
];
const FOLLOWER_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("organization_id", "VARCHAR"),
    ("organic_follower_gain", "BIGINT"),
    ("paid_follower_gain", "BIGINT"),
];
const AD_CAMPAIGNS: &[(&str, &str)] = &[
    ("account_id", "VARCHAR"),
    ("id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("status", "VARCHAR"),
    ("type", "VARCHAR"),
    ("objective_type", "VARCHAR"),
    ("cost_type", "VARCHAR"),
    ("campaign_group_id", "VARCHAR"),
    ("daily_budget", "DOUBLE"),
    ("total_budget", "DOUBLE"),
    ("unit_cost", "DOUBLE"),
    ("currency", "VARCHAR"),
];
const AD_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("account_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("impressions", "BIGINT"),
    ("clicks", "BIGINT"),
    ("cost", "DOUBLE"),
    ("cost_usd", "DOUBLE"),
    ("conversions", "DOUBLE"),
    ("conversion_value", "DOUBLE"),
    ("leads", "BIGINT"),
];

fn columns_of(table: &str) -> &'static [(&'static str, &'static str)] {
    match table {
        "organizations" => ORGANIZATIONS,
        "page_daily" => PAGE_DAILY,
        "follower_daily" => FOLLOWER_DAILY,
        "ad_campaigns" => AD_CAMPAIGNS,
        "ad_daily" => AD_DAILY,
        _ => &[],
    }
}

/// A daily table: what it reads, per which entity.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Daily {
    Shares,
    Followers,
    Ads,
}

impl Daily {
    fn table(self) -> &'static str {
        match self {
            Daily::Shares => "page_daily",
            Daily::Followers => "follower_daily",
            Daily::Ads => "ad_daily",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Daily::Ads => "account_id",
            _ => "organization_id",
        }
    }

    fn entity(self) -> &'static str {
        match self {
            Daily::Ads => "ad account",
            _ => "organization",
        }
    }
}

/// `text` percent-encoded but for RFC 3986's unreserved characters: a
/// value inside a Rest.li 2.0 structure (`urn:li:organization:1` →
/// `urn%3Ali%3Aorganization%3A1`).
pub fn encode_urn(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A Rest.li 2.0 list in a query: `List(urn%3Ali%3A…,urn%3Ali%3A…)`.
pub fn rest_list(items: &[&str]) -> String {
    let items: Vec<String> = items.iter().map(|i| encode_urn(i)).collect();
    format!("List({})", items.join(","))
}

/// Midnight UTC of `day`, in epoch milliseconds.
fn epoch_ms(day: NaiveDate) -> i64 {
    day.and_hms_opt(0, 0, 0)
        .map(|t| t.and_utc().timestamp_millis())
        .unwrap_or_default()
}

/// The `timeIntervals` of `start..=end`, day by day:
/// `(timeRange:(start:<ms>,end:<ms>),timeGranularityType:DAY)`, the end
/// being midnight UTC after `end` (exclusive).
pub fn time_intervals(start: NaiveDate, end: NaiveDate) -> String {
    format!(
        "(timeRange:(start:{},end:{}),timeGranularityType:DAY)",
        epoch_ms(start),
        epoch_ms(end + chrono::Duration::days(1))
    )
}

/// adAnalytics' `dateRange` of `start..=end` (both inclusive).
pub fn date_range(start: NaiveDate, end: NaiveDate) -> String {
    let date = |d: NaiveDate| format!("(year:{},month:{},day:{})", d.year(), d.month(), d.day());
    format!("(start:{},end:{})", date(start), date(end))
}

/// The message of a failed answer: `CODE: message`
/// (`INVALID_ACCESS_TOKEN: Invalid access token`), else the message.
pub fn linkedin_message(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let text = |v: &Value| {
        v.as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    match parsed {
        Some(v) => match (text(&v["code"]), text(&v["message"])) {
            (Some(code), Some(message)) => format!("{code}: {message}"),
            (None, Some(message)) => message,
            _ => super::http::error_message(body),
        },
        None => super::http::error_message(body),
    }
}

/// Whether an answer refuses the `LinkedIn-Version` sent (426, or a
/// version error code or message).
pub fn version_refused(status: u16, body: &str) -> bool {
    if status == 426 {
        return true;
    }
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let code = v["code"].as_str().unwrap_or_default();
    if code.contains("VERSION") {
        return true;
    }
    let message = v["message"].as_str().unwrap_or_default().to_lowercase();
    message.contains("version")
        && [
            "not active",
            "not supported",
            "deprecated",
            "sunset",
            "invalid",
        ]
        .iter()
        .any(|m| message.contains(m))
}

/// The hex SHA-256 of `text`: the credential parts of the cache identity.
fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The number of `raw` (`123` or `<prefix>123`).
fn entity_id(raw: &str, prefix: &str, var: &str) -> Result<String> {
    let raw = raw.trim();
    let id = raw.strip_prefix(prefix).unwrap_or(raw);
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Err(DriverError::Config(format!(
            "{var}: {raw} is not an id (123 or {prefix}123)"
        )));
    }
    Ok(id.to_string())
}

fn id_list(raw: Option<String>, prefix: &str, var: &str) -> Result<Vec<String>> {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for part in raw.unwrap_or_default().split(',') {
        if part.trim().is_empty() {
            continue;
        }
        let id = entity_id(part, prefix, var)?;
        if seen.insert(id.clone()) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// How the connection authenticates.
#[derive(Clone)]
pub enum Credential {
    /// A pasted access token.
    Token(String),
    /// The refresh-token grant.
    Refresh {
        client_id: String,
        client_secret: String,
        refresh_token: String,
    },
}

/// Configuration of the `linkedin` connector. `Debug` never shows a token
/// or the client secret.
#[derive(Clone)]
pub struct LinkedInConfig {
    pub driver: DriverConfig,
    pub credential: Credential,
    /// Numbers, in the order given, without repeats.
    pub organization_ids: Vec<String>,
    pub ad_account_ids: Vec<String>,
    pub days: u32,
    /// The API's base URL, without a trailing `/`.
    pub api_url: String,
    pub api_version: String,
    pub token_url: String,
    /// Elements per page (`count`, `pageSize`).
    pub page_size: usize,
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for LinkedInConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkedInConfig")
            .field("organization_ids", &self.organization_ids)
            .field("ad_account_ids", &self.ad_account_ids)
            .field("refresh_token_grant", &self.uses_refresh_token())
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("api_version", &self.api_version)
            .field("token_url", &self.token_url)
            .field("page_size", &self.page_size)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

/// What identifies a credential: its secrets only as SHA-256.
fn fingerprint_of(credential: &Credential) -> String {
    match credential {
        Credential::Token(token) => format!("token\0{}", sha256_hex(token)),
        Credential::Refresh {
            client_id,
            refresh_token,
            ..
        } => format!(
            "refresh\0{}\0{}",
            sha256_hex(client_id),
            sha256_hex(refresh_token)
        ),
    }
}

impl LinkedInConfig {
    /// What identifies the credential (secrets only as SHA-256).
    pub fn credential_fingerprint(&self) -> String {
        fingerprint_of(&self.credential)
    }

    pub fn uses_refresh_token(&self) -> bool {
        matches!(self.credential, Credential::Refresh { .. })
    }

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
        const REFRESH_VARS: [&str; 3] = [
            "CUBEJS_DB_LINKEDIN_CLIENT_ID",
            "CUBEJS_DB_LINKEDIN_CLIENT_SECRET",
            "CUBEJS_DB_LINKEDIN_REFRESH_TOKEN",
        ];
        let mut refresh = Vec::new();
        for var in REFRESH_VARS {
            refresh.push(read(var)?);
        }
        let credential = if refresh.iter().all(Option::is_some) {
            let mut it = refresh.into_iter().flatten();
            Credential::Refresh {
                client_id: it.next().unwrap_or_default(),
                client_secret: it.next().unwrap_or_default(),
                refresh_token: it.next().unwrap_or_default(),
            }
        } else if refresh.iter().any(Option::is_some) {
            let missing: Vec<&str> = REFRESH_VARS
                .iter()
                .zip(&refresh)
                .filter(|(_, v)| v.is_none())
                .map(|(var, _)| *var)
                .collect();
            return Err(DriverError::Config(format!(
                "LinkedIn's refresh-token grant also needs {} (or leave the client id, client \
                 secret and refresh token empty and set CUBEJS_DB_LINKEDIN_ACCESS_TOKEN)",
                missing.join(" and ")
            )));
        } else {
            let token = read("CUBEJS_DB_LINKEDIN_ACCESS_TOKEN")?.ok_or_else(|| {
                DriverError::Config(
                    "LinkedIn needs CUBEJS_DB_LINKEDIN_ACCESS_TOKEN (or CUBEJS_DB_LINKEDIN_CLIENT_ID, \
                     CUBEJS_DB_LINKEDIN_CLIENT_SECRET and CUBEJS_DB_LINKEDIN_REFRESH_TOKEN)"
                        .to_string(),
                )
            })?;
            if !token.chars().all(|c| c.is_ascii_graphic()) {
                return Err(DriverError::Config(
                    "CUBEJS_DB_LINKEDIN_ACCESS_TOKEN must be the token alone (no spaces)"
                        .to_string(),
                ));
            }
            Credential::Token(token)
        };
        let organization_ids = id_list(
            read("CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS")?,
            "urn:li:organization:",
            "CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS",
        )?;
        let ad_account_ids = id_list(
            read("CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS")?,
            "urn:li:sponsoredAccount:",
            "CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS",
        )?;
        if organization_ids.is_empty() && ad_account_ids.is_empty() {
            return Err(DriverError::Config(
                "LinkedIn needs CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS (organization pages) or \
                 CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS (ad accounts), or both"
                    .to_string(),
            ));
        }
        let days = match read("CUBEJS_DB_LINKEDIN_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v
                .parse::<u32>()
                .ok()
                .filter(|d| (1..=MAX_DAYS).contains(d))
                .ok_or_else(|| {
                    DriverError::Config(format!(
                        "CUBEJS_DB_LINKEDIN_DAYS must be a whole number of days from 1 to {MAX_DAYS}, not {v}"
                    ))
                })?,
        };
        let api_url = read("CUBEJS_DB_LINKEDIN_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let api_version = read("CUBEJS_DB_LINKEDIN_API_VERSION")?
            .unwrap_or_else(|| DEFAULT_API_VERSION.to_string());
        let (month, patch) = match api_version.split_once('.') {
            Some((m, p)) => (m, Some(p)),
            None => (api_version.as_str(), None),
        };
        let digits = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_digit());
        if !digits(month, 6) || !patch.is_none_or(|p| digits(p, 2)) {
            return Err(DriverError::Config(format!(
                "CUBEJS_DB_LINKEDIN_API_VERSION must be a LinkedIn API version such as {DEFAULT_API_VERSION} \
                 (YYYYMM), not {api_version}"
            )));
        }
        let token_url =
            read("CUBEJS_DB_LINKEDIN_TOKEN_URL")?.unwrap_or_else(|| DEFAULT_TOKEN_URL.to_string());
        let fingerprint = fingerprint_of(&credential);
        let sorted = |ids: &[String]| {
            let mut ids = ids.to_vec();
            ids.sort();
            ids.join(",")
        };
        // The credential only as SHA-256: another credential is never
        // served this connection's files.
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "linkedin\0{api_url}\0{}\0{}\0{fingerprint}",
                sorted(&organization_ids),
                sorted(&ad_account_ids)
            ),
        );
        Ok(Self {
            driver,
            credential,
            organization_ids,
            ad_account_ids,
            days,
            api_url,
            api_version,
            token_url,
            page_size: DEFAULT_PAGE_SIZE,
            cache_dir,
        })
    }
}

/// The LinkedIn Marketing API as an [`ApiSource`].
pub struct LinkedInSource {
    config: LinkedInConfig,
    http: ApiHttp,
    refresh: Option<RefreshTokenProvider>,
    today: std::sync::Mutex<Option<NaiveDate>>,
}

impl std::fmt::Debug for LinkedInSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkedInSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// `value` as a whole number (0 when absent).
fn int(v: &Value) -> Value {
    match v {
        Value::Number(n) if n.is_i64() => v.clone(),
        Value::Number(n) => json!(n.as_f64().unwrap_or(0.0) as i64),
        Value::String(s) => json!(s.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0)),
        _ => json!(0),
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// `value` as a number (0 when absent).
fn double(v: &Value) -> Value {
    json!(number(v).unwrap_or(0.0))
}

/// Text of a string or number; null otherwise.
fn text(v: &Value) -> Value {
    match v {
        Value::String(_) => v.clone(),
        Value::Number(n) => Value::String(n.to_string()),
        _ => Value::Null,
    }
}

/// The last part of a URN (`urn:li:sponsoredCampaign:42` → `42`).
fn urn_id(v: &Value) -> Value {
    match v.as_str() {
        Some(urn) => Value::String(urn.rsplit(':').next().unwrap_or(urn).to_string()),
        None => text(v),
    }
}

impl LinkedInSource {
    pub fn new(config: LinkedInConfig) -> Self {
        let http = ApiHttp::new(POLICY, &config.cache_dir);
        let refresh = match &config.credential {
            Credential::Token(_) => None,
            Credential::Refresh {
                client_id,
                client_secret,
                refresh_token,
            } => Some(
                RefreshTokenProvider::new(
                    config.token_url.clone(),
                    client_id.clone(),
                    client_secret.clone(),
                    refresh_token.clone(),
                    http.client().clone(),
                )
                .with_service(SERVICE),
            ),
        };
        Self {
            config,
            http,
            refresh,
            today: std::sync::Mutex::new(None),
        }
    }

    pub fn linkedin_config(&self) -> &LinkedInConfig {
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
        let secrets: Vec<&str> = match &self.config.credential {
            Credential::Token(token) => vec![token],
            Credential::Refresh {
                client_secret,
                refresh_token,
                ..
            } => vec![client_secret, refresh_token],
        };
        let mut out = text.to_string();
        for secret in secrets {
            if secret.len() >= 4 {
                out = out.replace(secret, "[redacted]");
            }
        }
        out
    }

    /// The access token: the configured one, or one from the refresh grant.
    async fn access_token(&self) -> std::result::Result<String, String> {
        match (&self.refresh, &self.config.credential) {
            (Some(provider), _) => provider.access_token().await.map_err(|e| {
                self.redact(&match e {
                    DriverError::Connection { message, .. } => message,
                    other => other.to_string(),
                })
            }),
            (None, Credential::Token(token)) => Ok(token.clone()),
            (None, _) => Err(format!("{SERVICE}: no access token")),
        }
    }

    /// One GET of `url` (a Rest.li 2.0 query, already encoded): its JSON,
    /// or a message safe to show.
    async fn get(&self, url: String) -> std::result::Result<Value, String> {
        let token = self.access_token().await?;
        let request = self
            .http
            .client()
            .get(url)
            .header("LinkedIn-Version", self.config.api_version.as_str())
            .header("X-Restli-Protocol-Version", "2.0.0");
        self.http
            .send_json(request, Auth::Bearer(&token))
            .await
            .map_err(|e| {
                let mut message = self.redact(&e.message);
                let body = e.body.as_ref().map(Value::to_string).unwrap_or_default();
                if e.status
                    .is_some_and(|status| version_refused(status, &body))
                {
                    message.push_str(&format!(
                        " (LinkedIn may no longer serve API version {}: set \
                         CUBEJS_DB_LINKEDIN_API_VERSION to a current one, YYYYMM)",
                        self.config.api_version
                    ));
                }
                message
            })
    }

    /// The adAnalytics elements of account `entity` for `start..=end`. An
    /// answer of [`AD_ANALYTICS_MAX_ELEMENTS`] may be cut: the range is
    /// asked again in two halves, down to one day; a single day still that
    /// full is an error (its chunk keeps the rows stored before, rather
    /// than being replaced by a cut answer).
    fn ad_elements<'a>(
        &'a self,
        entity: &'a str,
        start: NaiveDate,
        end: NaiveDate,
    ) -> futures::future::BoxFuture<'a, std::result::Result<Vec<Value>, String>> {
        Box::pin(async move {
            let url = format!(
                "{}/rest/adAnalytics?q=analytics&pivot=CAMPAIGN&timeGranularity=DAILY\
                 &dateRange={}&accounts={}&fields={AD_FIELDS}",
                self.config.api_url,
                date_range(start, end),
                rest_list(&[&format!("urn:li:sponsoredAccount:{entity}")])
            );
            let answer = self.get(url).await?;
            let elements = answer["elements"].as_array().cloned().unwrap_or_default();
            if elements.len() < AD_ANALYTICS_MAX_ELEMENTS {
                return Ok(elements);
            }
            if start >= end {
                return Err(format!(
                    "{SERVICE}: ad account {entity}: adAnalytics answered {} elements, its most, \
                     for {start}: the answer may be cut, so the day is not stored (its rows of \
                     before stay)",
                    elements.len()
                ));
            }
            let middle = start + chrono::Duration::days((end - start).num_days() / 2);
            let mut first = self.ad_elements(entity, start, middle).await?;
            first.extend(self.ad_elements(entity, middle + chrono::Duration::days(1), end).await?);
            Ok(first)
        })
    }

    /// Every element of a finder paged with `start`/`count`: pages are
    /// asked until one is short, or `paging.total` is reached.
    async fn offset_pages(&self, base: &str) -> std::result::Result<Vec<Value>, String> {
        let count = self.config.page_size.max(1);
        let mut elements = Vec::new();
        let mut start = 0;
        for _ in 0..MAX_PAGES {
            let answer = self
                .get(format!("{base}&start={start}&count={count}"))
                .await?;
            let mine = answer["elements"].as_array().cloned().unwrap_or_default();
            let n = mine.len();
            elements.extend(mine);
            let total = answer["paging"]["total"].as_u64().map(|t| t as usize);
            let done = match total {
                // `total` known: until it is reached (a page shorter than
                // asked may only mean LinkedIn's own cap).
                Some(total) => n == 0 || n > count || start + n >= total,
                // Else a short page is the last; so is one longer than
                // asked (the finder does not page: it answered everything).
                None => n != count,
            };
            if done {
                return Ok(elements);
            }
            start += n;
        }
        Err(format!("{SERVICE}: more than {MAX_PAGES} pages"))
    }

    /// Every element of a finder paged with `pageSize`/`pageToken`
    /// (`metadata.nextPageToken`).
    async fn cursor_pages(&self, base: &str) -> std::result::Result<Vec<Value>, String> {
        let size = self.config.page_size.max(1);
        let mut elements = Vec::new();
        let mut token: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..MAX_PAGES {
            let mut url = format!("{base}&pageSize={size}");
            if let Some(token) = &token {
                url.push_str("&pageToken=");
                url.extend(url::form_urlencoded::byte_serialize(token.as_bytes()));
            }
            let answer = self.get(url).await?;
            elements.extend(answer["elements"].as_array().cloned().unwrap_or_default());
            match answer["metadata"]["nextPageToken"].as_str() {
                Some(next) if !next.is_empty() => {
                    if !seen.insert(next.to_string()) {
                        return Err(format!("{SERVICE}: the same page token came back twice"));
                    }
                    token = Some(next.to_string());
                }
                _ => return Ok(elements),
            }
        }
        Err(format!("{SERVICE}: more than {MAX_PAGES} pages"))
    }

    /// `kind`'s rows of `entity` for `start..=end`.
    async fn chunk_rows(
        &self,
        kind: Daily,
        entity: &str,
        start: NaiveDate,
        end: NaiveDate,
    ) -> std::result::Result<Vec<Vec<Value>>, String> {
        let api = &self.config.api_url;
        let elements = match kind {
            Daily::Shares | Daily::Followers => {
                let finder = if kind == Daily::Shares {
                    "organizationalEntityShareStatistics"
                } else {
                    "organizationalEntityFollowerStatistics"
                };
                let base = format!(
                    "{api}/rest/{finder}?q=organizationalEntity&organizationalEntity={}&timeIntervals={}",
                    encode_urn(&format!("urn:li:organization:{entity}")),
                    time_intervals(start, end)
                );
                self.offset_pages(&base).await?
            }
            Daily::Ads => self.ad_elements(entity, start, end).await?,
        };
        let mut rows = Vec::with_capacity(elements.len());
        let mut seen = HashSet::new();
        for e in &elements {
            let date = match kind {
                Daily::Ads => {
                    let d = &e["dateRange"]["start"];
                    NaiveDate::from_ymd_opt(
                        d["year"].as_i64().unwrap_or_default() as i32,
                        d["month"].as_u64().unwrap_or_default() as u32,
                        d["day"].as_u64().unwrap_or_default() as u32,
                    )
                }
                _ => e["timeRange"]["start"]
                    .as_i64()
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|t| t.date_naive()),
            };
            // Only days of this chunk, each (entity, date[, campaign]) once.
            let Some(date) = date.filter(|d| *d >= start && *d <= end) else {
                continue;
            };
            let day = Value::String(date.format("%Y-%m-%d").to_string());
            let id = Value::String(entity.to_string());
            let row = match kind {
                Daily::Shares => {
                    let s = &e["totalShareStatistics"];
                    vec![
                        day,
                        id,
                        int(&s["impressionCount"]),
                        int(&s["uniqueImpressionsCount"]),
                        int(&s["clickCount"]),
                        int(&s["likeCount"]),
                        int(&s["commentCount"]),
                        int(&s["shareCount"]),
                        double(&s["engagement"]),
                    ]
                }
                Daily::Followers => {
                    let g = &e["followerGains"];
                    vec![
                        day,
                        id,
                        int(&g["organicFollowerGain"]),
                        int(&g["paidFollowerGain"]),
                    ]
                }
                Daily::Ads => {
                    let campaign = urn_id(&e["pivotValues"][0]);
                    if campaign.is_null() {
                        continue;
                    }
                    vec![
                        day,
                        id,
                        campaign,
                        int(&e["impressions"]),
                        int(&e["clicks"]),
                        double(&e["costInLocalCurrency"]),
                        double(&e["costInUsd"]),
                        double(&e["externalWebsiteConversions"]),
                        double(&e["conversionValueInLocalCurrency"]),
                        int(&e["oneClickLeads"]),
                    ]
                }
            };
            let key = format!(
                "{}\0{}",
                row[0],
                if kind == Daily::Ads { &row[2] } else { &row[1] }
            );
            if seen.insert(key) {
                rows.push(row);
            }
        }
        Ok(rows)
    }

    /// Each entity's rows from its own window to the last day, [`CHUNK_DAYS`]
    /// days per call, oldest first, each chunk replacing that entity's rows
    /// of its dates before the next is asked for. An entity that fails
    /// stops there (its chunks stored so far stay; the next refresh resumes
    /// from them) and the others go on.
    async fn fetch_daily(
        &self,
        kind: Daily,
        entities: &[String],
        store: &TableStore,
    ) -> Result<()> {
        let table = kind.table();
        let columns = columns_of(table);
        let newest = store.max_date_by(table, "date", kind.key()).await?;
        let today = self.today();
        // Organic statistics of a day are complete the next day.
        let last = if kind == Daily::Ads {
            today
        } else {
            today - chrono::Duration::days(1)
        };
        let (days, refetch) = if kind == Daily::Ads {
            (self.config.days, AD_REFETCH_DAYS)
        } else {
            (self.config.days.min(ORGANIC_MAX_DAYS), ORGANIC_REFETCH_DAYS)
        };
        let floor = today - chrono::Duration::days(i64::from(days.max(1)));
        let mut failed = Vec::new();
        'entities: for entity in entities {
            let mut start = match newest.get(entity) {
                None => floor,
                Some(newest) => (*newest - chrono::Duration::days(refetch)).max(floor),
            };
            while start <= last {
                let end = (start + chrono::Duration::days(CHUNK_DAYS - 1)).min(last);
                match self.chunk_rows(kind, entity, start, end).await {
                    // The whole range of this entity, even with no rows: a
                    // row LinkedIn no longer returns is removed.
                    Ok(rows) => {
                        store
                            .replace_range(
                                table,
                                kind.key(),
                                entity,
                                "date",
                                start,
                                end,
                                columns,
                                rows,
                            )
                            .await?
                    }
                    Err(e) => {
                        failed.push((format!("{} {entity}", kind.entity()), e));
                        continue 'entities;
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

    /// The `organizations` row of `org`: its name and follower count.
    async fn organization_row(&self, org: &str) -> std::result::Result<Vec<Value>, String> {
        let api = &self.config.api_url;
        let organization = self.get(format!("{api}/rest/organizations/{org}")).await?;
        let network = self
            .get(format!(
                "{api}/rest/networkSizes/{}?edgeType=COMPANY_FOLLOWED_BY_MEMBER",
                encode_urn(&format!("urn:li:organization:{org}"))
            ))
            .await?;
        Ok(vec![
            Value::String(org.to_string()),
            text(&organization["localizedName"]),
            text(&organization["vanityName"]),
            int(&network["firstDegreeSize"]),
        ])
    }

    /// The `ad_campaigns` rows of `account`.
    async fn campaign_rows(&self, account: &str) -> std::result::Result<Vec<Vec<Value>>, String> {
        let base = format!(
            "{}/rest/adAccounts/{account}/adCampaigns?q=search",
            self.config.api_url
        );
        let elements = self.cursor_pages(&base).await?;
        let mut ids = HashSet::new();
        let mut rows = Vec::new();
        for c in &elements {
            let id = text(&c["id"]);
            if id.is_null() || !ids.insert(id.to_string()) {
                continue;
            }
            let amount = |field: &str| match number(&c[field]["amount"]) {
                Some(n) => json!(n),
                None => Value::Null,
            };
            let currency = ["dailyBudget", "totalBudget", "unitCost"]
                .iter()
                .map(|f| &c[*f]["currencyCode"])
                .find(|v| v.is_string())
                .cloned()
                .unwrap_or(Value::Null);
            rows.push(vec![
                Value::String(account.to_string()),
                id,
                text(&c["name"]),
                text(&c["status"]),
                text(&c["type"]),
                text(&c["objectiveType"]),
                text(&c["costType"]),
                urn_id(&c["campaignGroup"]),
                amount("dailyBudget"),
                amount("totalBudget"),
                amount("unitCost"),
                currency,
            ]);
        }
        Ok(rows)
    }

    /// A snapshot of every entity: replaced whole when every entity
    /// answered; else the rows read are merged by `keys` (an entity that
    /// failed keeps its last rows) and the first failure is the error.
    async fn fetch_snapshot(
        &self,
        table: &str,
        entities: &[String],
        store: &TableStore,
    ) -> Result<()> {
        let columns = columns_of(table);
        let mut rows = Vec::new();
        let mut failed = Vec::new();
        let keys: &[&str] = if table == "organizations" {
            for org in entities {
                match self.organization_row(org).await {
                    Ok(row) => rows.push(row),
                    Err(e) => failed.push((format!("organization {org}"), e)),
                }
            }
            &["organization_id"]
        } else {
            for account in entities {
                match self.campaign_rows(account).await {
                    Ok(mine) => rows.extend(mine),
                    Err(e) => failed.push((format!("ad account {account}"), e)),
                }
            }
            &["account_id", "id"]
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

/// The error of a table some entities of which failed: each is logged
/// (its previous rows stay), and the error is the first one's, saying how
/// many more failed.
fn failure(failed: Vec<(String, String)>) -> DriverError {
    for (entity, e) in &failed {
        log::warn!("{SERVICE}: {entity} not refreshed, its previous rows stay: {e}");
    }
    let n = failed.len();
    let (entity, first) = failed.into_iter().next().unwrap_or_default();
    let first = format!("{entity}: {first}");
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
impl ApiSource for LinkedInSource {
    fn schema(&self) -> &'static str {
        "linkedin"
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
        let (kind, ids) = match table {
            "organizations" | "page_daily" | "follower_daily" => {
                (ORGANIZATION, &self.config.organization_ids)
            }
            "ad_campaigns" | "ad_daily" => (AD_ACCOUNT, &self.config.ad_account_ids),
            _ => {
                return Err(DriverError::Config(format!(
                    "LinkedIn has no table {table}"
                )))
            }
        };
        // The entities of the store.
        let entities: Vec<String> = ids
            .iter()
            .filter(|id| store.is_for(&format!("{kind}:{id}")))
            .cloned()
            .collect();
        let entities = &entities;
        // A kind that is not configured: its tables stay empty.
        if entities.is_empty() {
            return Ok(());
        }
        // A refused refresh token fails every entity alike: said once.
        self.access_token()
            .await
            .map_err(|message| DriverError::Connection {
                pool_name: POOL.to_string(),
                message,
            })?;
        match table {
            "page_daily" => self.fetch_daily(Daily::Shares, entities, store).await,
            "follower_daily" => self.fetch_daily(Daily::Followers, entities, store).await,
            "ad_daily" => self.fetch_daily(Daily::Ads, entities, store).await,
            _ => self.fetch_snapshot(table, entities, store).await,
        }
    }

    /// One small lookup per organization and ad account: the first that
    /// fails is the error.
    async fn probe(&self) -> Result<()> {
        let api = &self.config.api_url;
        let lookups = self
            .config
            .organization_ids
            .iter()
            .map(|id| {
                (
                    format!("organization {id}"),
                    format!("{api}/rest/organizations/{id}"),
                )
            })
            .chain(self.config.ad_account_ids.iter().map(|id| {
                (
                    format!("ad account {id}"),
                    format!("{api}/rest/adAccounts/{id}"),
                )
            }));
        for (entity, url) in lookups {
            self.get(url)
                .await
                .map_err(|message| failure(vec![(entity, message)]))?;
        }
        Ok(())
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// `organization:<id>` and `account:<id>`.
    fn entities(&self) -> Vec<String> {
        self.config
            .organization_ids
            .iter()
            .map(|id| format!("{ORGANIZATION}:{id}"))
            .chain(
                self.config
                    .ad_account_ids
                    .iter()
                    .map(|id| format!("{AD_ACCOUNT}:{id}")),
            )
            .collect()
    }

    /// A one-day statistics read of the entity's own data: the share
    /// statistics of an organization (only its administrators get them; a
    /// lookup of `organizations/{id}` may answer anyone) or the analytics of
    /// an ad account.
    async fn verify_entity(&self, entity: &str) -> Result<()> {
        let (kind, label, id) = match entity.split_once(':') {
            Some((ORGANIZATION, id)) => (Daily::Shares, "organization", id),
            Some((AD_ACCOUNT, id)) => (Daily::Ads, "ad account", id),
            _ => {
                return Err(DriverError::Config(format!(
                    "LinkedIn has no entity {entity}"
                )))
            }
        };
        let day = self.today() - chrono::Duration::days(2);
        self.chunk_rows(kind, id, day, day)
            .await
            .map(drop)
            .map_err(|message| DriverError::Connection {
                pool_name: POOL.to_string(),
                message: format!("{label} {id}: {message}"),
            })
    }

    fn credential_fingerprint(&self, _entity: &str) -> String {
        self.config.credential_fingerprint()
    }

    fn entity_scope(&self, _entity: &str) -> String {
        self.config.api_url.clone()
    }

    fn legacy_rows(&self, entity: &str, table: &str, _legacy: &Path) -> Option<String> {
        let (kind, id) = entity.split_once(':')?;
        let column = match (kind, table) {
            (ORGANIZATION, "organizations" | "page_daily" | "follower_daily") => "organization_id",
            (AD_ACCOUNT, "ad_campaigns" | "ad_daily") => "account_id",
            _ => return None,
        };
        Some(format!(
            "CAST(o.{column} AS VARCHAR) = {}",
            super::literal(id)
        ))
    }
}

/// The kinds of entity, as their ids start.
const ORGANIZATION: &str = "organization";
const AD_ACCOUNT: &str = "account";

#[cfg(test)]
#[path = "linkedin_tests.rs"]
mod tests;
