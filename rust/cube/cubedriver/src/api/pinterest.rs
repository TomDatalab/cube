//! Pinterest (`CUBEJS_DB_TYPE=pinterest`): the token's user account (its
//! daily analytics and its Pins) and its ad accounts (campaigns and daily
//! campaign analytics), from the Pinterest API v5 (`/v5/…`), as tables of
//! the `pinterest` schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `user_daily` | date, user_id, impressions, saves, pin_clicks, outbound_clicks, engagements, data_status | per date range |
//! | `pins` | user_id, pin_id, created_at, title, description, link, board_id, creative_type | snapshot |
//! | `ad_accounts` | ad_account_id, name, owner_user_id, owner_username, country, currency, time_zone, created_time | snapshot |
//! | `campaigns` | ad_account_id, campaign_id, name, status, summary_status, objective_type, daily_spend_cap, lifetime_spend_cap, start_time, end_time, created_time, updated_time | snapshot |
//! | `campaign_daily` | date, ad_account_id, campaign_id, spend, impressions, clicks, conversions, conversion_value, currency | per date range |
//!
//! # Entities
//!
//! - `user:<id>`: the user account the token is, found at each refresh by
//!   `GET /v5/user_account`; its check is that same call, which must
//!   answer that id. A token Pinterest refuses that call with 403 (no
//!   `user_accounts:read`) has no user entity: its tables stay empty, with
//!   a warning.
//! - `ad_account:<id>`: `CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS`, else every ad
//!   account `GET /v5/ad_accounts` lists (paged by `bookmark`, found again
//!   at each refresh); its check is `GET /v5/ad_accounts/{id}` (a 404 is a
//!   refusal). Without ad accounts the ad tables stay empty.
//!
//! # Tables
//!
//! - `user_daily`: `GET /v5/user_account/analytics` with `metric_types`
//!   IMPRESSION, SAVE, PIN_CLICK, OUTBOUND_CLICK and ENGAGEMENT, the
//!   `daily_metrics` of the `all` group; a day without metrics has no row.
//!   Up to yesterday.
//! - `pins`: `GET /v5/pins` (the Pins the user owns), every page by
//!   `bookmark`, replaced whole.
//! - `ad_accounts`: `GET /v5/ad_accounts/{id}`; `campaigns`:
//!   `GET /v5/ad_accounts/{id}/campaigns` with `entity_statuses` ACTIVE,
//!   PAUSED and ARCHIVED, every page; spend caps from micro-units to units.
//! - `campaign_daily`: `GET /v5/ad_accounts/{id}/campaigns/analytics`,
//!   `granularity=DAY`, columns SPEND_IN_MICRO_DOLLAR, TOTAL_IMPRESSION,
//!   TOTAL_CLICKTHROUGH, TOTAL_CONVERSIONS and
//!   TOTAL_CHECKOUT_VALUE_IN_MICRO_DOLLAR (`conversion_value`: Pinterest
//!   has no total conversion value, checkout is its purchase event), for
//!   the account's campaigns at most [`CAMPAIGN_BATCH`] ids per call (the
//!   API's most). Money is in micro-units of the account's currency:
//!   divided by 1,000,000, with the account's `currency`. Up to today;
//!   only the rows Pinterest returns are stored.
//!
//! Both analytics reach at most 90 days back ("cannot be more than 90 days
//! back from today") and 90 days per call: the windows start at most
//! [`READ_DAYS`] days back (a day of margin, so the oldest day asked is
//! never one Pinterest refuses), `days` back the first time, then the
//! newest date stored minus [`REFETCH_DAYS`] (clamped to that limit, so an
//! idle connection resumes instead of asking forever for a day out of
//! reach); [`CHUNK_DAYS`] days per call, oldest first, each chunk replacing
//! the entity's rows of its dates. An entity that fails keeps its rows and
//! does not stop the others. HTTP 429 is retried and marked. Refreshed
//! every 6 hours.
//!
//! # The token
//!
//! With a client id, client secret and refresh token, the access token
//! comes from `POST /v5/oauth/token` (`grant_type=refresh_token`, the app
//! in HTTP Basic). Pinterest's continuous refresh tokens (60 days) are
//! rotated: an answer with `refresh_token` replaces the one sent, which may
//! no longer work. A refresh token seen for the first time is used at
//! once; the next renewal is due when half of the shorter of
//! `expires_in` and `refresh_token_expires_in` has passed, and when a call
//! is refused with 401. A renewal that fails keeps the access token in use
//! (if there is one), is logged redacted, is exposed as
//! [`PinterestSource::last_renewal_error`] and is tried again on the next
//! refresh; past its expiry the access token is never sent while its
//! renewal fails, the renewal's error is the answer (an outage or rate
//! limit of the token endpoint is no refusal; a refresh token it refuses
//! with 400/401 is, marked `[refresh token refused]`). The access token, the refresh token,
//! when to renew and when the access token expires are kept in
//! `<cache root>/.secrets/<this connection>/` ([`super::secrets`], 0600),
//! outside every directory DuckDB may read, and read back after a restart.
//! One renewal at a time per connection in the process; the kept tokens
//! are read again before a renewal and after a refused one (another driver
//! of the connection may have spent the refresh token in memory), and a
//! fresher kept token is taken as the renewal. The cache identity and the credential fingerprint stay the
//! configured refresh token's, so a rotated token is never a new
//! credential. An access token alone is used as it is.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_PINTEREST_CLIENT_ID` | | the app id, with the next two |
//! | `CUBEJS_DB_PINTEREST_CLIENT_SECRET` | | the app secret |
//! | `CUBEJS_DB_PINTEREST_REFRESH_TOKEN` | | the user's refresh token |
//! | `CUBEJS_DB_PINTEREST_ACCESS_TOKEN` | | or an access token alone |
//! | `CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS` | every one listed | comma-separated |
//! | `CUBEJS_DB_PINTEREST_DAYS` | `90` | 1 to 90 |
//! | `CUBEJS_DB_PINTEREST_API_URL` | `https://api.pinterest.com` | |
//!
//! The tokens go in the `Authorization` header and the app secret and the
//! refresh token in the token request only; none reaches a URL, a message,
//! a log line or `Debug`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use serde_json::{json, Value};

use super::http::{ApiError, ApiHttp, Auth, HttpPolicy};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_API_URL: &str = "https://api.pinterest.com";
const API_PATH: &str = "/v5";
pub const DEFAULT_DAYS: u32 = 90;
/// Pinterest's analytics reach 90 days back.
pub const MAX_DAYS: u32 = 90;
/// The oldest day asked, back from today: a day of margin under
/// [`MAX_DAYS`].
pub const READ_DAYS: u32 = MAX_DAYS - 1;
/// Days before an entity's newest date stored read again on each refresh.
pub const REFETCH_DAYS: i64 = 7;
/// Days asked per analytics call (Pinterest allows 90).
pub const CHUNK_DAYS: i64 = 30;
/// Items per page (Pinterest's most).
pub const DEFAULT_PAGE_SIZE: usize = 250;
/// Campaign ids per analytics call (Pinterest's most).
pub const CAMPAIGN_BATCH: usize = 250;
/// Pages read at most for one listing.
const MAX_PAGES: usize = 10_000;
/// Time between two refreshes.
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);
/// An access token's lifetime when the answer does not say.
pub const DEFAULT_LIFETIME: Duration = Duration::from_secs(86_400);
/// The file in [`PinterestConfig::secrets_dir`] holding the tokens:
/// `{"access_token", "refresh_token", "renew_at": <Unix seconds>}`.
pub const TOKEN_FILE: &str = "pinterest_tokens";

const SERVICE: &str = "Pinterest";
/// The mark of a renewal the token endpoint refused (400/401, not a rate
/// limit): a refusal of the credential.
const REFRESH_REFUSED: &str = "[refresh token refused]";
const POOL: &str = "pinterest";
const POLICY: HttpPolicy = HttpPolicy::new(SERVICE, POOL)
    .rate_limited(pinterest_rate_limited)
    .with_message(pinterest_message);

/// The kinds of entity, as their ids start.
const USER: &str = "user";
const AD_ACCOUNT: &str = "ad_account";

const USER_METRICS: &[&str] = &["IMPRESSION", "SAVE", "PIN_CLICK", "OUTBOUND_CLICK", "ENGAGEMENT"];
const CAMPAIGN_COLUMNS: &str = "SPEND_IN_MICRO_DOLLAR,TOTAL_IMPRESSION,TOTAL_CLICKTHROUGH,\
TOTAL_CONVERSIONS,TOTAL_CHECKOUT_VALUE_IN_MICRO_DOLLAR";

const TABLES: &[&str] = &["user_daily", "pins", "ad_accounts", "campaigns", "campaign_daily"];

const USER_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("user_id", "VARCHAR"),
    ("impressions", "BIGINT"),
    ("saves", "BIGINT"),
    ("pin_clicks", "BIGINT"),
    ("outbound_clicks", "BIGINT"),
    ("engagements", "BIGINT"),
    ("data_status", "VARCHAR"),
];
const PINS: &[(&str, &str)] = &[
    ("user_id", "VARCHAR"),
    ("pin_id", "VARCHAR"),
    ("created_at", "TIMESTAMP"),
    ("title", "VARCHAR"),
    ("description", "VARCHAR"),
    ("link", "VARCHAR"),
    ("board_id", "VARCHAR"),
    ("creative_type", "VARCHAR"),
];
const AD_ACCOUNTS: &[(&str, &str)] = &[
    ("ad_account_id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("owner_user_id", "VARCHAR"),
    ("owner_username", "VARCHAR"),
    ("country", "VARCHAR"),
    ("currency", "VARCHAR"),
    ("time_zone", "VARCHAR"),
    ("created_time", "TIMESTAMP"),
];
const CAMPAIGNS: &[(&str, &str)] = &[
    ("ad_account_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("status", "VARCHAR"),
    ("summary_status", "VARCHAR"),
    ("objective_type", "VARCHAR"),
    ("daily_spend_cap", "DOUBLE"),
    ("lifetime_spend_cap", "DOUBLE"),
    ("start_time", "TIMESTAMP"),
    ("end_time", "TIMESTAMP"),
    ("created_time", "TIMESTAMP"),
    ("updated_time", "TIMESTAMP"),
];
const CAMPAIGN_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("ad_account_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("spend", "DOUBLE"),
    ("impressions", "BIGINT"),
    ("clicks", "BIGINT"),
    ("conversions", "DOUBLE"),
    ("conversion_value", "DOUBLE"),
    ("currency", "VARCHAR"),
];

fn columns_of(table: &str) -> &'static [(&'static str, &'static str)] {
    match table {
        "user_daily" => USER_DAILY,
        "pins" => PINS,
        "ad_accounts" => AD_ACCOUNTS,
        "campaigns" => CAMPAIGNS,
        "campaign_daily" => CAMPAIGN_DAILY,
        _ => &[],
    }
}

/// Whether an answer asks to slow down: HTTP 429.
pub fn pinterest_rate_limited(status: u16, _body: &str) -> bool {
    status == 429
}

/// The message of a failed answer: Pinterest's `message (code n)`, else
/// the platform's message.
pub fn pinterest_message(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let message = parsed.as_ref().and_then(|v| {
        v["message"]
            .as_str()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(|m| match v["code"].as_i64() {
                Some(code) => format!("{m} (code {code})"),
                None => m.to_string(),
            })
    });
    message.unwrap_or_else(|| super::http::error_message(body))
}

/// The first day of a daily window: `days` back from `today` without
/// stored data, else [`REFETCH_DAYS`] before the newest date stored;
/// never further back than `days` nor than [`READ_DAYS`].
pub fn first_day(today: NaiveDate, days: u32, newest: Option<NaiveDate>) -> NaiveDate {
    let floor = today - chrono::Duration::days(i64::from(days.clamp(1, READ_DAYS)));
    match newest {
        None => floor,
        Some(newest) => (newest - chrono::Duration::days(REFETCH_DAYS)).max(floor),
    }
}

fn date_chunks(from: NaiveDate, to: NaiveDate) -> Vec<(NaiveDate, NaiveDate)> {
    let mut chunks = Vec::new();
    let mut start = from;
    while start <= to {
        let end = (start + chrono::Duration::days(CHUNK_DAYS - 1)).min(to);
        chunks.push((start, end));
        start = end + chrono::Duration::days(1);
    }
    chunks
}

/// A token as the settings and Pinterest give it: printable, no spaces.
fn token_like(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c.is_ascii_graphic())
}

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A whole number, or null.
fn int(v: &Value) -> Value {
    number(v).map(|n| json!(n.round() as i64)).unwrap_or(Value::Null)
}

/// A number, or null.
fn double(v: &Value) -> Value {
    number(v).map(|n| json!(n)).unwrap_or(Value::Null)
}

/// Micro-units as units, or null.
fn micro(v: &Value) -> Value {
    number(v).map(|n| json!(n / 1_000_000.0)).unwrap_or(Value::Null)
}

/// Text of a string or number; null otherwise.
fn text(v: &Value) -> Value {
    match v {
        Value::String(s) if !s.is_empty() => v.clone(),
        Value::Number(n) => Value::String(n.to_string()),
        _ => Value::Null,
    }
}

/// Unix seconds, or an ISO 8601 text, as `YYYY-MM-DD HH:MM:SS` (UTC);
/// null otherwise.
fn timestamp(v: &Value) -> Value {
    match v {
        Value::Number(n) => n
            .as_i64()
            .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
            .map(|t| Value::String(t.format("%Y-%m-%d %H:%M:%S").to_string()))
            .unwrap_or(Value::Null),
        Value::String(s) if !s.trim().is_empty() => {
            let s = s.trim();
            if let Ok(t) = chrono::DateTime::parse_from_rfc3339(s) {
                return Value::String(
                    t.with_timezone(&chrono::Utc)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string(),
                );
            }
            Value::String(s.trim_end_matches('Z').replacen('T', " ", 1))
        }
        _ => Value::Null,
    }
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// How the connection authenticates.
#[derive(Clone)]
pub enum Credential {
    /// An access token, used as it is.
    Token(String),
    /// The refresh-token grant of the app.
    Refresh {
        client_id: String,
        client_secret: String,
        refresh_token: String,
    },
}

/// Configuration of the `pinterest` connector. `Debug` never shows a token
/// or the app secret.
#[derive(Clone)]
pub struct PinterestConfig {
    pub driver: DriverConfig,
    pub credential: Credential,
    /// The configured ad accounts, in the order given, without repeats;
    /// empty: every one the token lists.
    pub ad_account_ids: Vec<String>,
    pub days: u32,
    /// The API's base URL, without a trailing `/`.
    pub api_url: String,
    /// Items per page.
    pub page_size: usize,
    /// Campaign ids per analytics call.
    pub campaign_batch: usize,
    pub cache_dir: PathBuf,
    /// Where the tokens are kept (see [`super::secrets`]).
    pub secrets_dir: PathBuf,
}

impl std::fmt::Debug for PinterestConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinterestConfig")
            .field("refresh_token_grant", &self.uses_refresh_token())
            .field("ad_account_ids", &self.ad_account_ids)
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("page_size", &self.page_size)
            .field("campaign_batch", &self.campaign_batch)
            .field("cache_dir", &self.cache_dir)
            .field("secrets_dir", &self.secrets_dir)
            .finish_non_exhaustive()
    }
}

impl PinterestConfig {
    pub fn uses_refresh_token(&self) -> bool {
        matches!(self.credential, Credential::Refresh { .. })
    }

    /// What identifies the configured credential, its secret parts as
    /// SHA-256: a rotated token is the same credential.
    pub fn fingerprint(&self) -> String {
        match &self.credential {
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
        let token = |var: &str| -> Result<Option<String>> {
            let value = read(var)?;
            if value.as_deref().is_some_and(|t| !token_like(t)) {
                return Err(DriverError::Config(format!(
                    "{var} must be the value alone (no spaces)"
                )));
            }
            Ok(value)
        };

        const REFRESH_VARS: [&str; 3] = [
            "CUBEJS_DB_PINTEREST_CLIENT_ID",
            "CUBEJS_DB_PINTEREST_CLIENT_SECRET",
            "CUBEJS_DB_PINTEREST_REFRESH_TOKEN",
        ];
        let mut refresh = Vec::new();
        for var in REFRESH_VARS {
            refresh.push(token(var)?);
        }
        let access_token = token("CUBEJS_DB_PINTEREST_ACCESS_TOKEN")?;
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
                "Pinterest's refresh-token grant also needs {} (or leave the client id, client \
                 secret and refresh token empty and set CUBEJS_DB_PINTEREST_ACCESS_TOKEN)",
                missing.join(" and ")
            )));
        } else {
            match access_token {
                Some(token) => Credential::Token(token),
                None => {
                    return Err(DriverError::Config(
                        "Pinterest needs CUBEJS_DB_PINTEREST_CLIENT_ID, \
                         CUBEJS_DB_PINTEREST_CLIENT_SECRET and CUBEJS_DB_PINTEREST_REFRESH_TOKEN \
                         (or CUBEJS_DB_PINTEREST_ACCESS_TOKEN alone)"
                            .to_string(),
                    ))
                }
            }
        };

        let mut ad_account_ids = Vec::new();
        let mut seen = HashSet::new();
        for part in read("CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS")?
            .unwrap_or_default()
            .split(',')
        {
            let id = part.trim();
            if id.is_empty() {
                continue;
            }
            if id.len() > 18 || !id.chars().all(|c| c.is_ascii_digit()) {
                return Err(DriverError::Config(format!(
                    "CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS: {id} is not an ad account id (a number)"
                )));
            }
            if seen.insert(id.to_string()) {
                ad_account_ids.push(id.to_string());
            }
        }
        let days = match read("CUBEJS_DB_PINTEREST_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v
                .parse::<u32>()
                .ok()
                .filter(|d| (1..=MAX_DAYS).contains(d))
                .ok_or_else(|| {
                    DriverError::Config(format!(
                        "CUBEJS_DB_PINTEREST_DAYS must be a whole number of days from 1 to \
                         {MAX_DAYS} (Pinterest's analytics reach 90 days back), not {v}"
                    ))
                })?,
        };
        let api_url = read("CUBEJS_DB_PINTEREST_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let mut config = Self {
            driver,
            credential,
            ad_account_ids,
            days,
            api_url,
            page_size: DEFAULT_PAGE_SIZE,
            campaign_batch: CAMPAIGN_BATCH,
            cache_dir: PathBuf::new(),
            secrets_dir: PathBuf::new(),
        };
        let mut sorted = config.ad_account_ids.clone();
        sorted.sort();
        // The credential only as SHA-256: another credential is never
        // served this connection's files nor its kept tokens.
        config.cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "pinterest\0{}\0{}\0{}",
                config.api_url,
                sorted.join(","),
                config.fingerprint()
            ),
        );
        config.secrets_dir = super::secrets::secrets_dir_of(&config.cache_dir);
        Ok(config)
    }
}

/// The tokens in use and when to renew them.
#[derive(Default)]
struct TokenState {
    loaded: bool,
    /// The access token to send; `None` until one is issued.
    access: Option<String>,
    /// The refresh token to send next.
    refresh: Option<String>,
    /// Unix seconds; 0 (at once) for a refresh token seen for the first
    /// time.
    renew_at: u64,
    /// Unix seconds when the access token expires: past it, it is never
    /// sent while its renewal fails (Pinterest would refuse it with 401,
    /// which reads as a refusal of the credential).
    expires_at: u64,
    /// A renewal was tried and failed in this refresh: not tried again
    /// until the next.
    tried: bool,
}

/// A renewal's answer: the access token and its lifetime, the refresh
/// token and its lifetime when given.
type Renewed = (String, u64, Option<String>, Option<u64>);

/// A failed call: its HTTP status, when there was an answer, and a message
/// safe to show.
#[derive(Debug)]
struct Fail {
    status: Option<u16>,
    message: String,
}

impl From<Fail> for DriverError {
    fn from(f: Fail) -> Self {
        connection_error(f.message)
    }
}

fn connection_error(message: String) -> DriverError {
    DriverError::Connection {
        pool_name: POOL.to_string(),
        message,
    }
}

/// The Pinterest API v5 as an [`ApiSource`].
pub struct PinterestSource {
    config: PinterestConfig,
    http: ApiHttp,
    token: tokio::sync::Mutex<TokenState>,
    /// Every token issued to or kept by this connection, redacted from
    /// messages.
    issued: std::sync::Mutex<Vec<String>>,
    /// Why the last renewal failed (redacted).
    renewal_error: std::sync::Mutex<Option<String>>,
    /// Each ad account's currency and campaigns, as read in this refresh.
    currencies: std::sync::Mutex<HashMap<String, Value>>,
    campaign_ids: std::sync::Mutex<HashMap<String, Vec<String>>>,
    today: std::sync::Mutex<Option<NaiveDate>>,
    now: std::sync::Mutex<Option<u64>>,
}

impl std::fmt::Debug for PinterestSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinterestSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl PinterestSource {
    pub fn new(config: PinterestConfig) -> Self {
        let http = ApiHttp::new(POLICY, &config.cache_dir);
        Self {
            config,
            http,
            token: tokio::sync::Mutex::new(TokenState::default()),
            issued: std::sync::Mutex::new(Vec::new()),
            renewal_error: std::sync::Mutex::new(None),
            currencies: std::sync::Mutex::new(HashMap::new()),
            campaign_ids: std::sync::Mutex::new(HashMap::new()),
            today: std::sync::Mutex::new(None),
            now: std::sync::Mutex::new(None),
        }
    }

    pub fn pinterest_config(&self) -> &PinterestConfig {
        &self.config
    }

    /// The day the windows end at (tests); UTC today when `None`.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *super::lock(&self.today) = day;
    }

    /// The clock of the token's renewal (tests); the system's when `None`.
    pub fn set_now(&self, now: Option<u64>) {
        *super::lock(&self.now) = now;
    }

    /// Why the last renewal failed, redacted (`None` after one that
    /// passed).
    pub fn last_renewal_error(&self) -> Option<String> {
        super::lock(&self.renewal_error).clone()
    }

    fn today(&self) -> NaiveDate {
        super::lock(&self.today).unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    fn now(&self) -> u64 {
        super::lock(&self.now).unwrap_or_else(super::auth::unix_time)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{API_PATH}{path}", self.config.api_url)
    }

    /// `text` without any of this connection's secrets.
    fn redact(&self, text: &str) -> String {
        let issued = super::lock(&self.issued);
        let mut secrets: Vec<&str> = issued.iter().map(String::as_str).collect();
        match &self.config.credential {
            Credential::Token(token) => secrets.push(token),
            Credential::Refresh {
                client_secret,
                refresh_token,
                ..
            } => {
                secrets.push(client_secret);
                secrets.push(refresh_token);
            }
        }
        let mut out = text.to_string();
        for secret in secrets.iter().filter(|s| s.len() >= 4) {
            out = out.replace(secret, "[redacted]");
        }
        out
    }

    fn fail(&self, e: ApiError) -> Fail {
        Fail {
            status: e.status,
            message: self.redact(&e.message),
        }
    }

    fn remember(&self, token: &str) {
        let mut issued = super::lock(&self.issued);
        if !issued.iter().any(|t| t == token) {
            issued.push(token.to_string());
        }
    }

    /// The kept tokens, when the file holds a sound record: access token,
    /// refresh token, when to renew and when the access token expires
    /// (without `expires_at`, an older record: when to renew).
    fn read_kept(&self) -> Option<(String, String, u64, u64)> {
        if !self.config.uses_refresh_token() {
            return None;
        }
        let kept = super::secrets::read(&self.config.secrets_dir, TOKEN_FILE)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())?;
        let field = |name: &str| {
            kept[name]
                .as_str()
                .filter(|t| token_like(t))
                .map(str::to_string)
        };
        let renew_at = kept["renew_at"].as_u64()?;
        let expires_at = kept["expires_at"].as_u64().unwrap_or(renew_at);
        Some((field("access_token")?, field("refresh_token")?, renew_at, expires_at))
    }

    /// Takes the kept tokens when they are newer than `state`'s (another
    /// driver or process of this connection renewed): whether it did.
    fn adopt_kept(&self, state: &mut TokenState) -> bool {
        let Some((access, refresh, renew_at, expires_at)) = self.read_kept() else {
            return false;
        };
        let newer = !state.loaded
            || renew_at > state.renew_at
            || state.refresh.as_deref() != Some(refresh.as_str()) && renew_at >= state.renew_at;
        if !newer {
            return false;
        }
        self.remember(&access);
        self.remember(&refresh);
        state.access = Some(access);
        state.refresh = Some(refresh);
        state.renew_at = renew_at;
        state.expires_at = expires_at;
        true
    }

    /// Reads the kept tokens once; without them, the configured refresh
    /// token, due at once.
    fn load(&self, state: &mut TokenState) {
        if state.loaded {
            return;
        }
        match &self.config.credential {
            Credential::Token(token) => {
                state.access = Some(token.clone());
                state.renew_at = u64::MAX;
                state.expires_at = u64::MAX;
            }
            Credential::Refresh { refresh_token, .. } => {
                if !self.adopt_kept(state) {
                    state.access = None;
                    state.refresh = Some(refresh_token.clone());
                    state.renew_at = 0;
                    state.expires_at = 0;
                }
            }
        }
        state.loaded = true;
    }

    fn keep(&self, state: &TokenState) {
        let record = json!({
            "access_token": state.access,
            "refresh_token": state.refresh,
            "renew_at": state.renew_at,
            "expires_at": state.expires_at,
        });
        if let Err(e) =
            super::secrets::persist(&self.config.secrets_dir, TOKEN_FILE, &record.to_string())
        {
            log::warn!(
                "{SERVICE}: the tokens could not be saved ({}); they hold until the server restarts",
                e.kind()
            );
        }
    }

    /// `POST /v5/oauth/token` with `sent`: the access token, its lifetime,
    /// and the new refresh token with its lifetime, when given.
    async fn renew(&self, sent: &str) -> std::result::Result<Renewed, String> {
        let Credential::Refresh {
            client_id,
            client_secret,
            ..
        } = &self.config.credential
        else {
            return Err(format!("{SERVICE}: no refresh token"));
        };
        let request = self
            .http
            .client()
            .post(self.url("/oauth/token"))
            .basic_auth(client_id, Some(client_secret))
            .form(&[("grant_type", "refresh_token"), ("refresh_token", sent)]);
        let answer = self
            .http
            .send_json(request, Auth::None)
            .await
            .map_err(|e| {
                let message = self.redact(&e.message);
                // Refused (400/401, not a rate limit): the credential is,
                // unlike an outage of the endpoint.
                if !e.rate_limited && matches!(e.status, Some(400 | 401)) {
                    format!("{message} {REFRESH_REFUSED}")
                } else {
                    message
                }
            })?;
        let seconds = |v: &Value| {
            match v {
                Value::Number(n) => n.as_u64(),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            }
            .filter(|s| *s > 0)
        };
        let access = answer["access_token"]
            .as_str()
            .map(str::trim)
            .filter(|t| token_like(t))
            .map(str::to_string)
            .ok_or_else(|| format!("{SERVICE}: an unexpected answer to the token request"))?;
        let lifetime = seconds(&answer["expires_in"]).unwrap_or(DEFAULT_LIFETIME.as_secs());
        let refresh = answer["refresh_token"]
            .as_str()
            .map(str::trim)
            .filter(|t| token_like(t))
            .map(str::to_string);
        let refresh_lifetime = seconds(&answer["refresh_token_expires_in"]);
        Ok((access, lifetime, refresh, refresh_lifetime))
    }

    /// Uses and keeps a renewal's tokens.
    fn apply(&self, state: &mut TokenState, now: u64, sent: &str, renewed: Renewed) {
        let (access, lifetime, refresh, refresh_lifetime) = renewed;
        self.remember(&access);
        if let Some(refresh) = &refresh {
            self.remember(refresh);
            if refresh != sent {
                log::info!(
                    "{SERVICE}: the refresh token was rotated; the new one is kept for the next \
                     renewals"
                );
            }
        }
        let shortest = refresh_lifetime.map_or(lifetime, |r| r.min(lifetime));
        state.access = Some(access);
        state.refresh = Some(refresh.unwrap_or_else(|| sent.to_string()));
        state.renew_at = now.saturating_add(shortest / 2);
        state.expires_at = now.saturating_add(lifetime);
        *super::lock(&self.renewal_error) = None;
        self.keep(state);
    }

    /// Renews `state`'s tokens (tried once per refresh when it fails),
    /// under the connection's renewal lock: the kept tokens are read first
    /// (another driver may have renewed, and Pinterest has then spent the
    /// refresh token it sent) and again after a refusal. `force`: the
    /// access token in use was refused, only another one will do. Whether
    /// `state` has a usable access token renewed or read.
    async fn renew_state(&self, state: &mut TokenState, now: u64, force: bool) -> bool {
        if state.tried {
            return false;
        }
        let lock = super::secrets::renewal_lock(&self.config.secrets_dir);
        let _one_at_a_time = lock.lock().await;
        let before = state.access.clone();
        if self.adopt_kept(state)
            && state.access.is_some()
            && (now < state.renew_at && (!force || state.access != before))
        {
            *super::lock(&self.renewal_error) = None;
            return true;
        }
        let Some(sent) = state.refresh.clone() else {
            return false;
        };
        let error = match self.renew(&sent).await {
            Ok(renewed) => {
                self.apply(state, now, &sent, renewed);
                return true;
            }
            Err(e) => e,
        };
        // Another process may have renewed meanwhile: its tokens are read
        // again. A fresher access token is used; a rotated refresh token is
        // renewed from when due.
        let adopted = self.adopt_kept(state);
        if adopted
            && state.access.is_some()
            && now < state.renew_at
            && (!force || state.access != before)
        {
            *super::lock(&self.renewal_error) = None;
            return true;
        }
        let error = if adopted && state.refresh.as_deref() != Some(sent.as_str()) {
            let again = state.refresh.clone().unwrap_or_default();
            match self.renew(&again).await {
                Ok(renewed) => {
                    self.apply(state, now, &again, renewed);
                    return true;
                }
                Err(e) => e,
            }
        } else {
            error
        };
        state.tried = true;
        log::warn!(
            "{SERVICE}: the access token could not be renewed{}: {error}",
            if state.access.is_some() {
                ", the one in use is kept and the renewal is tried again on the next refresh"
            } else {
                ""
            }
        );
        *super::lock(&self.renewal_error) = Some(error);
        false
    }

    /// The access token to send: renewed first when it is due.
    async fn access_token(&self) -> std::result::Result<String, Fail> {
        let now = self.now();
        let mut state = self.token.lock().await;
        self.load(&mut state);
        if now >= state.renew_at || state.access.is_none() {
            self.renew_state(&mut state, now, false).await;
        }
        // An access token past its expiry is never sent while its renewal
        // fails: the renewal's error is the answer (an outage of the token
        // endpoint is no refusal of the credential; a refused refresh token
        // is).
        if now >= state.expires_at {
            if let Some(error) = self.last_renewal_error() {
                return Err(Fail {
                    status: None,
                    message: error,
                });
            }
        }
        state.access.clone().ok_or_else(|| Fail {
            status: None,
            message: self
                .last_renewal_error()
                .unwrap_or_else(|| format!("{SERVICE}: no access token")),
        })
    }

    /// An access token refused with 401: renewed, unless another call did
    /// already; `None` when there is no other.
    async fn renew_refused(&self, sent: &str) -> Option<String> {
        if !self.config.uses_refresh_token() {
            return None;
        }
        let now = self.now();
        let mut state = self.token.lock().await;
        self.load(&mut state);
        if state.access.as_deref() != Some(sent) {
            return state.access.clone();
        }
        if self.renew_state(&mut state, now, true).await {
            state.access.clone()
        } else {
            None
        }
    }

    /// `GET /v5{path}?query` with the access token; one refused with 401 is
    /// renewed and the call made again.
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> std::result::Result<Value, Fail> {
        let token = self.access_token().await?;
        let url = self.url(path);
        match self.http.get_json(&url, query, Auth::Bearer(&token)).await {
            Err(e) if e.status == Some(401) => match self.renew_refused(&token).await {
                Some(new) if new != token => self
                    .http
                    .get_json(&url, query, Auth::Bearer(&new))
                    .await
                    .map_err(|e| self.fail(e)),
                // Refused and not renewed: why the renewal failed is the
                // answer (an outage of the token endpoint is no refusal).
                _ => Err(match self.last_renewal_error() {
                    Some(error) if self.config.uses_refresh_token() => Fail {
                        status: None,
                        message: error,
                    },
                    _ => self.fail(e),
                }),
            },
            answer => answer.map_err(|e| self.fail(e)),
        }
    }

    /// Every item of a listing paged by `bookmark`.
    async fn pages(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> std::result::Result<Vec<Value>, Fail> {
        let size = self.config.page_size.clamp(1, 250).to_string();
        let mut bookmark: Option<String> = None;
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for _ in 0..MAX_PAGES {
            let mut answer = {
                let mut q = query.to_vec();
                q.push(("page_size", size.as_str()));
                if let Some(b) = &bookmark {
                    q.push(("bookmark", b.as_str()));
                }
                self.get(path, &q).await?
            };
            if let Some(Value::Array(list)) = answer.get_mut("items").map(Value::take) {
                items.extend(list);
            }
            match answer["bookmark"].as_str().filter(|b| !b.is_empty()) {
                Some(next) => {
                    if !seen.insert(next.to_string()) {
                        return Err(Fail {
                            status: None,
                            message: format!("{SERVICE}: the same bookmark came back twice"),
                        });
                    }
                    bookmark = Some(next.to_string());
                }
                None => return Ok(items),
            }
        }
        Err(Fail {
            status: None,
            message: format!("{SERVICE}: more than {MAX_PAGES} pages"),
        })
    }

    /// `GET /v5/user_account`: the token's user account.
    async fn user_account(&self) -> std::result::Result<Value, Fail> {
        self.get("/user_account", &[]).await
    }

    /// `GET /v5/ad_accounts/{id}`; a 404 (an account the token cannot
    /// see) is worded as a refusal.
    async fn ad_account(&self, id: &str) -> std::result::Result<Value, Fail> {
        let answer = self
            .get(&format!("/ad_accounts/{id}"), &[])
            .await
            .map_err(|f| match f.status {
                Some(404) => Fail {
                    status: f.status,
                    message: format!(
                        "{SERVICE}: the token may not read ad account {id} ({})",
                        f.message
                    ),
                },
                _ => f,
            })?;
        if text(&answer["id"]).as_str() != Some(id) {
            return Err(Fail {
                status: None,
                message: format!("{SERVICE}: the token may not read ad account {id}"),
            });
        }
        super::lock(&self.currencies).insert(id.to_string(), text(&answer["currency"]));
        Ok(answer)
    }

    /// `user_daily` rows for `start..=end`.
    async fn user_daily_rows(
        &self,
        user: &str,
        start: NaiveDate,
        end: NaiveDate,
    ) -> std::result::Result<Vec<Vec<Value>>, Fail> {
        let (from, to) = (ymd(start), ymd(end));
        let metrics = USER_METRICS.join(",");
        let answer = self
            .get(
                "/user_account/analytics",
                &[
                    ("start_date", &from),
                    ("end_date", &to),
                    ("metric_types", &metrics),
                ],
            )
            .await?;
        let group = if answer["all"].is_object() {
            &answer["all"]
        } else {
            answer
                .as_object()
                .and_then(|o| o.values().find(|v| v["daily_metrics"].is_array()))
                .unwrap_or(&Value::Null)
        };
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        for entry in group["daily_metrics"].as_array().into_iter().flatten() {
            let Some(date) = entry["date"]
                .as_str()
                .and_then(|d| NaiveDate::parse_from_str(d.get(..10)?, "%Y-%m-%d").ok())
                .filter(|d| *d >= start && *d <= end)
            else {
                continue;
            };
            let m = &entry["metrics"];
            // A day without metrics has no row.
            if USER_METRICS.iter().all(|k| number(&m[*k]).is_none()) || !seen.insert(date) {
                continue;
            }
            let mut row = vec![Value::String(ymd(date)), Value::String(user.to_string())];
            row.extend(USER_METRICS.iter().map(|k| int(&m[*k])));
            row.push(text(&entry["data_status"]));
            rows.push(row);
        }
        Ok(rows)
    }

    /// `user_daily` of `user` from its window to yesterday, chunk by chunk.
    async fn fetch_user_daily(&self, user: &str, store: &TableStore) -> Result<()> {
        let newest = store.max_date_by("user_daily", "date", "user_id").await?;
        let today = self.today();
        let from = first_day(today, self.config.days, newest.get(user).copied());
        let last = today - chrono::Duration::days(1);
        for (start, end) in date_chunks(from, last) {
            let rows = self.user_daily_rows(user, start, end).await?;
            store
                .replace_range("user_daily", "user_id", user, "date", start, end, USER_DAILY, rows)
                .await?;
        }
        Ok(())
    }

    async fn pin_rows(&self, user: &str) -> std::result::Result<Vec<Vec<Value>>, Fail> {
        let mut ids = HashSet::new();
        let mut rows = Vec::new();
        for pin in self.pages("/pins", &[]).await? {
            let id = text(&pin["id"]);
            let Some(key) = id.as_str().map(str::to_string) else {
                continue;
            };
            if !ids.insert(key) {
                continue;
            }
            rows.push(vec![
                Value::String(user.to_string()),
                id,
                timestamp(&pin["created_at"]),
                text(&pin["title"]),
                text(&pin["description"]),
                text(&pin["link"]),
                text(&pin["board_id"]),
                text(&pin["creative_type"]),
            ]);
        }
        Ok(rows)
    }

    async fn ad_account_row(&self, id: &str) -> std::result::Result<Vec<Value>, Fail> {
        let a = self.ad_account(id).await?;
        Ok(vec![
            Value::String(id.to_string()),
            text(&a["name"]),
            text(&a["owner"]["id"]),
            text(&a["owner"]["username"]),
            text(&a["country"]),
            text(&a["currency"]),
            text(&a["time_zone"]),
            timestamp(&a["created_time"]),
        ])
    }

    /// Every campaign of `account` (archived ones too: they may have spent
    /// in the window).
    async fn list_campaigns(&self, account: &str) -> std::result::Result<Vec<Value>, Fail> {
        let mut ids = HashSet::new();
        let campaigns: Vec<Value> = self
            .pages(
                &format!("/ad_accounts/{account}/campaigns"),
                &[("entity_statuses", "ACTIVE,PAUSED,ARCHIVED")],
            )
            .await?
            .into_iter()
            .filter(|c| {
                text(&c["id"])
                    .as_str()
                    .is_some_and(|id| ids.insert(id.to_string()))
            })
            .collect();
        super::lock(&self.campaign_ids).insert(
            account.to_string(),
            campaigns
                .iter()
                .filter_map(|c| text(&c["id"]).as_str().map(str::to_string))
                .collect(),
        );
        Ok(campaigns)
    }

    async fn campaign_rows(&self, account: &str) -> std::result::Result<Vec<Vec<Value>>, Fail> {
        Ok(self
            .list_campaigns(account)
            .await?
            .iter()
            .map(|c| {
                vec![
                    Value::String(account.to_string()),
                    text(&c["id"]),
                    text(&c["name"]),
                    text(&c["status"]),
                    text(&c["summary_status"]),
                    text(&c["objective_type"]),
                    micro(&c["daily_spend_cap"]),
                    micro(&c["lifetime_spend_cap"]),
                    timestamp(&c["start_time"]),
                    timestamp(&c["end_time"]),
                    timestamp(&c["created_time"]),
                    timestamp(&c["updated_time"]),
                ]
            })
            .collect())
    }

    /// `campaign_daily` rows of `campaigns` of `account` for
    /// `start..=end`, [`PinterestConfig::campaign_batch`] campaigns per
    /// call.
    async fn campaign_daily_rows(
        &self,
        account: &str,
        campaigns: &[String],
        currency: &Value,
        start: NaiveDate,
        end: NaiveDate,
    ) -> std::result::Result<Vec<Vec<Value>>, Fail> {
        let (from, to) = (ymd(start), ymd(end));
        let path = format!("/ad_accounts/{account}/campaigns/analytics");
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        for batch in campaigns.chunks(self.config.campaign_batch.clamp(1, CAMPAIGN_BATCH)) {
            let ids = batch.join(",");
            let answer = self
                .get(
                    &path,
                    &[
                        ("start_date", &from),
                        ("end_date", &to),
                        ("campaign_ids", &ids),
                        ("columns", CAMPAIGN_COLUMNS),
                        ("granularity", "DAY"),
                    ],
                )
                .await?;
            for r in answer.as_array().into_iter().flatten() {
                let campaign = text(&r["CAMPAIGN_ID"]);
                let Some(date) = r["DATE"]
                    .as_str()
                    .and_then(|d| NaiveDate::parse_from_str(d.get(..10)?, "%Y-%m-%d").ok())
                    .filter(|d| *d >= start && *d <= end)
                else {
                    continue;
                };
                let Some(id) = campaign.as_str() else {
                    continue;
                };
                if !seen.insert(format!("{id}\0{date}")) {
                    continue;
                }
                rows.push(vec![
                    Value::String(ymd(date)),
                    Value::String(account.to_string()),
                    campaign.clone(),
                    micro(&r["SPEND_IN_MICRO_DOLLAR"]),
                    int(&r["TOTAL_IMPRESSION"]),
                    int(&r["TOTAL_CLICKTHROUGH"]),
                    double(&r["TOTAL_CONVERSIONS"]),
                    micro(&r["TOTAL_CHECKOUT_VALUE_IN_MICRO_DOLLAR"]),
                    currency.clone(),
                ]);
            }
        }
        Ok(rows)
    }

    /// `campaign_daily` of `account` from its window to today, chunk by
    /// chunk.
    async fn fetch_campaign_daily(&self, account: &str, store: &TableStore) -> Result<()> {
        let cached = super::lock(&self.campaign_ids).get(account).cloned();
        let campaigns = match cached {
            Some(ids) => ids,
            None => {
                self.list_campaigns(account).await?;
                super::lock(&self.campaign_ids)
                    .get(account)
                    .cloned()
                    .unwrap_or_default()
            }
        };
        // No campaign, no analytics to ask.
        if campaigns.is_empty() {
            return Ok(());
        }
        let cached = super::lock(&self.currencies).get(account).cloned();
        let currency = match cached {
            Some(c) => c,
            None => text(&self.ad_account(account).await?["currency"]),
        };
        let newest = store
            .max_date_by("campaign_daily", "date", "ad_account_id")
            .await?;
        let today = self.today();
        let from = first_day(today, self.config.days, newest.get(account).copied());
        for (start, end) in date_chunks(from, today) {
            let rows = self
                .campaign_daily_rows(account, &campaigns, &currency, start, end)
                .await?;
            store
                .replace_range(
                    "campaign_daily",
                    "ad_account_id",
                    account,
                    "date",
                    start,
                    end,
                    CAMPAIGN_DAILY,
                    rows,
                )
                .await?;
        }
        Ok(())
    }

    /// The error of a token that is not `user`'s, worded as a refusal.
    fn not_the_user(user: &str) -> DriverError {
        connection_error(format!(
            "{SERVICE} (403): the token is not of user account {user}"
        ))
    }
}

#[async_trait]
impl ApiSource for PinterestSource {
    fn schema(&self) -> &'static str {
        "pinterest"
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

    /// The store's entity: the user's tables for the user, the ad tables
    /// for an ad account (the other kind's tables are left alone). A
    /// failure keeps the table's previous rows.
    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let Some((kind, id)) = store.entity().and_then(|e| e.split_once(':')) else {
            return Ok(());
        };
        let (kind, id) = (kind.to_string(), id.to_string());
        match (kind.as_str(), table) {
            (USER, "user_daily") => self.fetch_user_daily(&id, store).await,
            (USER, "pins") => {
                let rows = self.pin_rows(&id).await?;
                store.write("pins", PINS, rows).await
            }
            (AD_ACCOUNT, "ad_accounts") => {
                let row = self.ad_account_row(&id).await?;
                store.write("ad_accounts", AD_ACCOUNTS, vec![row]).await
            }
            (AD_ACCOUNT, "campaigns") => {
                let rows = self.campaign_rows(&id).await?;
                store.write("campaigns", CAMPAIGNS, rows).await
            }
            (AD_ACCOUNT, "campaign_daily") => self.fetch_campaign_daily(&id, store).await,
            (_, t) if TABLES.contains(&t) => Ok(()),
            _ => Err(DriverError::Config(format!("Pinterest has no table {table}"))),
        }
    }

    /// The token's user account; a token refused it (403, an ads-only
    /// token): each configured ad account, else one page of one listed ad
    /// account.
    async fn probe(&self) -> Result<()> {
        match self.user_account().await {
            Ok(_) => Ok(()),
            Err(f) if f.status == Some(403) && !self.config.ad_account_ids.is_empty() => {
                for id in &self.config.ad_account_ids {
                    self.ad_account(id).await?;
                }
                Ok(())
            }
            Err(f) if f.status == Some(403) => self
                .get(
                    "/ad_accounts",
                    &[("include_shared_accounts", "true"), ("page_size", "1")],
                )
                .await
                .map(drop)
                .map_err(Into::into),
            Err(f) => Err(f.into()),
        }
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The configured ad accounts (`ad_account:<id>`).
    fn entities(&self) -> Vec<String> {
        self.config
            .ad_account_ids
            .iter()
            .map(|id| format!("{AD_ACCOUNT}:{id}"))
            .collect()
    }

    /// The user account is always found through the API, and the ad
    /// accounts when none are configured.
    fn discovers_entities(&self) -> bool {
        true
    }

    /// `user:<id>` of the token's user account, and `ad_account:<id>` of
    /// each listed ad account when none are configured. A kind the token
    /// is refused with 403 (a scope it lacks) is left out with a warning;
    /// when nothing is left, that refusal is the error.
    async fn discover_entities(&self) -> Result<Vec<String>> {
        let mut found = Vec::new();
        let mut refused: Option<Fail> = None;
        match self.user_account().await {
            Ok(me) => match text(&me["id"]).as_str() {
                Some(id) => found.push(format!("{USER}:{id}")),
                None => {
                    return Err(connection_error(format!(
                        "{SERVICE}: /v5/user_account answered no id"
                    )))
                }
            },
            Err(f) if f.status == Some(403) => {
                log::warn!(
                    "{SERVICE}: the token may not read its user account (user_accounts:read), \
                     user_daily and pins stay empty: {}",
                    f.message
                );
                refused = Some(f);
            }
            Err(f) => return Err(f.into()),
        }
        if self.config.ad_account_ids.is_empty() {
            match self
                .pages("/ad_accounts", &[("include_shared_accounts", "true")])
                .await
            {
                Ok(items) => {
                    for a in items {
                        if let Some(id) = text(&a["id"]).as_str() {
                            let entity = format!("{AD_ACCOUNT}:{id}");
                            if !found.contains(&entity) {
                                found.push(entity);
                            }
                        }
                    }
                }
                Err(f) if f.status == Some(403) => {
                    log::warn!(
                        "{SERVICE}: the token may not list ad accounts (ads:read), the ad tables \
                         stay empty: {}",
                        f.message
                    );
                    if found.is_empty() {
                        return Err(refused.unwrap_or(f).into());
                    }
                }
                Err(f) => return Err(f.into()),
            }
        }
        Ok(found)
    }

    /// The user: `GET /v5/user_account`, which must answer that id; an ad
    /// account: `GET /v5/ad_accounts/{id}`, which must answer it.
    async fn verify_entity(&self, entity: &str) -> Result<()> {
        match entity.split_once(':') {
            Some((USER, id)) => {
                let me = self.user_account().await?;
                if text(&me["id"]).as_str() == Some(id) {
                    Ok(())
                } else {
                    Err(Self::not_the_user(id))
                }
            }
            Some((AD_ACCOUNT, id)) => self.ad_account(id).await.map(drop).map_err(Into::into),
            _ => Err(DriverError::Config(format!(
                "Pinterest has no entity {entity}"
            ))),
        }
    }

    /// A renewal that failed is tried again, and the ad accounts'
    /// campaigns and currencies read again, in the next refresh.
    fn begin_refresh(&self) {
        super::lock(&self.campaign_ids).clear();
        super::lock(&self.currencies).clear();
        if let Ok(mut state) = self.token.try_lock() {
            state.tried = false;
        }
    }

    /// HTTP 401/403, a refresh token the token endpoint refused, an ad
    /// account the token cannot see, a token of another user; never a rate
    /// limit nor an outage of the token endpoint.
    fn denies_access(&self, error: &DriverError) -> bool {
        let message = error.to_string();
        if super::says_limited(&message) {
            return false;
        }
        super::http_denied(&message)
            || message.contains(REFRESH_REFUSED)
            || message.contains("may not read ad account")
            || message.contains("is not of user account")
    }

    /// The configured credential (as SHA-256): a rotated token is the same
    /// credential.
    fn credential_fingerprint(&self, _entity: &str) -> String {
        self.config.fingerprint()
    }

    fn entity_scope(&self, _entity: &str) -> String {
        self.config.api_url.clone()
    }
}

#[cfg(test)]
#[path = "pinterest_tests.rs"]
mod tests;
