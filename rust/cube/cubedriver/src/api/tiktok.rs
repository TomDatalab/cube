//! TikTok (`CUBEJS_DB_TYPE=tiktok`): ad accounts (advertisers) and,
//! optionally, a TikTok business account, from the TikTok API for Business
//! (`/open_api/v1.3/…`), as tables of the `tiktok` schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `advertisers` | advertiser_id, name, currency, timezone, status | snapshot |
//! | `campaigns` | advertiser_id, campaign_id, campaign_name, objective_type, operation_status, secondary_status, budget_mode, budget, create_time, modify_time | snapshot |
//! | `ad_daily` | date, advertiser_id, campaign_id, adgroup_id, ad_id, spend, impressions, clicks, reach, conversions, video_play_actions, video_watched_2s, video_watched_6s | per advertiser and date range |
//! | `account_daily` | date, business_id, followers_count, profile_views, video_views, likes, comments, shares | per account and date range |
//! | `videos` | business_id, video_id, create_time, caption, share_url, video_views, likes, comments, shares | snapshot |
//!
//! The ad tables are read when `CUBEJS_DB_TIKTOK_ADVERTISER_IDS` is set,
//! the account tables when `CUBEJS_DB_TIKTOK_BUSINESS_ID` is; the tables of
//! a kind that is not configured stay empty.
//!
//! - `ad_daily` comes from `report/integrated/get/` (`report_type=BASIC`,
//!   `data_level=AUCTION_AD`, dimensions `ad_id` and `stat_time_day`), one
//!   advertiser per call, up to today, paged with `page`/`page_size` up to
//!   `page_info.total_page`. `spend` is in the advertiser's currency (see
//!   `advertisers.currency`); days are the advertiser's time zone.
//!   `conversions` is TikTok's `conversion`.
//! - `campaigns` comes from `campaign/get/`, paged the same way;
//!   `advertisers` from `advertiser/info/`.
//! - `account_daily` comes from `business/get/` with a date range (TikTok
//!   serves about [`ORGANIC_MAX_DAYS`] days back), up to yesterday;
//!   `videos` from `business/video/list/`, paged with `cursor`/`has_more`.
//!
//! The daily tables read `days` days the first time (the account at most
//! [`ORGANIC_READ_DAYS`], a day inside TikTok's limit); then, per advertiser or account, from its newest
//! date stored minus [`AD_REFETCH_DAYS`] (ads: TikTok attributes
//! conversions up to 28 days after the click) or
//! [`ORGANIC_REFETCH_DAYS`], so an entity that failed for a while, or an
//! idle connection, has no gap. They are read [`CHUNK_DAYS`] days per call
//! (TikTok's limit for daily reports), oldest first, each chunk stored
//! before the next is asked for; a chunk replaces that entity's rows of its
//! dates whole, so a row TikTok no longer returns is removed. An entity
//! that fails keeps its rows and does not stop the others. Snapshots are
//! replaced whole when every entity answered. Refreshed every 6 hours.
//!
//! TikTok answers most errors with HTTP 200 and a non-zero `code`: that is
//! a failure, and the codes 40100 and 51010 (too many requests) are retried
//! with a growing wait.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_TIKTOK_ACCESS_TOKEN` | | the Marketing API token (with the advertisers) |
//! | `CUBEJS_DB_TIKTOK_ADVERTISER_IDS` | | comma-separated |
//! | `CUBEJS_DB_TIKTOK_BUSINESS_ID` | | the TikTok account's id (open id) |
//! | `CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN` | | its token (Accounts API), or: |
//! | `CUBEJS_DB_TIKTOK_APP_ID` | | with the next two, the refresh-token grant |
//! | `CUBEJS_DB_TIKTOK_APP_SECRET` | | (`tt_user/oauth2/refresh_token/`) gets |
//! | `CUBEJS_DB_TIKTOK_REFRESH_TOKEN` | | the account's access token |
//! | `CUBEJS_DB_TIKTOK_DAYS` | `90` | 1 to 365 (the account: at most 59) |
//! | `CUBEJS_DB_TIKTOK_API_URL` | `https://business-api.tiktok.com` | |
//!
//! The tokens and the app secret go only in the `Access-Token` header and
//! the refresh request's body; none of them reaches a URL, a message, a log
//! line or `Debug`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use serde_json::{json, Value};

use super::http::{ApiHttp, Auth, HttpPolicy};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_API_URL: &str = "https://business-api.tiktok.com";
/// The path of every call, after the base URL.
const API_PATH: &str = "/open_api/v1.3";
pub const DEFAULT_DAYS: u32 = 90;
pub const MAX_DAYS: u32 = 365;
/// The account's daily metrics are read at most this many days back
/// (TikTok serves account insights for about the last 60 days).
pub const ORGANIC_MAX_DAYS: u32 = 60;
/// The account's daily metrics read at most this many days back: a day of
/// margin under [`ORGANIC_MAX_DAYS`], so the day at TikTok's limit (which
/// it may already refuse, or answer partly, as the day turns) is never
/// asked for.
pub const ORGANIC_READ_DAYS: u32 = ORGANIC_MAX_DAYS - 1;
/// Days before the account's newest date stored read again on each later
/// refresh.
pub const ORGANIC_REFETCH_DAYS: i64 = 7;
/// Days before an advertiser's newest date stored read again on each later
/// refresh: TikTok's click attribution window goes up to 28 days.
pub const AD_REFETCH_DAYS: i64 = 28;
/// Days fetched and stored at a time (TikTok's limit for a daily report):
/// a long window is never held in memory whole.
pub const CHUNK_DAYS: i64 = 30;
/// Rows asked per page of a report or the campaigns (TikTok's most).
pub const DEFAULT_PAGE_SIZE: usize = 1000;
/// Videos asked per page (TikTok's most).
pub const DEFAULT_VIDEO_PAGE_SIZE: usize = 20;
/// Pages read at most for one request: a server that keeps answering full
/// pages is an error, not an endless loop.
const MAX_PAGES: usize = 1000;
/// Time between two refreshes.
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);

const SERVICE: &str = "TikTok";
const POOL: &str = "tiktok";
const POLICY: HttpPolicy = HttpPolicy::new(SERVICE, POOL)
    .rate_limited(tiktok_rate_limited)
    .body_error(tiktok_body_error)
    .with_message(tiktok_message);

/// TikTok's codes for "too many requests".
const RATE_LIMIT_CODES: [i64; 2] = [40100, 51010];

/// The report metrics asked for (`campaign_id` and `adgroup_id` are
/// attributes of the ad).
const AD_METRICS: &[&str] = &[
    "campaign_id",
    "adgroup_id",
    "spend",
    "impressions",
    "clicks",
    "reach",
    "conversion",
    "video_play_actions",
    "video_watched_2s",
    "video_watched_6s",
];
/// The account's daily fields asked for.
const ACCOUNT_FIELDS: &[&str] = &[
    "followers_count",
    "profile_views",
    "video_views",
    "likes",
    "comments",
    "shares",
];
const VIDEO_FIELDS: &[&str] = &[
    "item_id",
    "create_time",
    "caption",
    "share_url",
    "video_views",
    "likes",
    "comments",
    "shares",
];

const TABLES: &[&str] = &[
    "advertisers",
    "campaigns",
    "ad_daily",
    "account_daily",
    "videos",
];

const ADVERTISERS: &[(&str, &str)] = &[
    ("advertiser_id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("currency", "VARCHAR"),
    ("timezone", "VARCHAR"),
    ("status", "VARCHAR"),
];
const CAMPAIGNS: &[(&str, &str)] = &[
    ("advertiser_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("campaign_name", "VARCHAR"),
    ("objective_type", "VARCHAR"),
    ("operation_status", "VARCHAR"),
    ("secondary_status", "VARCHAR"),
    ("budget_mode", "VARCHAR"),
    ("budget", "DOUBLE"),
    ("create_time", "TIMESTAMP"),
    ("modify_time", "TIMESTAMP"),
];
const AD_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("advertiser_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("adgroup_id", "VARCHAR"),
    ("ad_id", "VARCHAR"),
    ("spend", "DOUBLE"),
    ("impressions", "BIGINT"),
    ("clicks", "BIGINT"),
    ("reach", "BIGINT"),
    ("conversions", "DOUBLE"),
    ("video_play_actions", "BIGINT"),
    ("video_watched_2s", "BIGINT"),
    ("video_watched_6s", "BIGINT"),
];
const ACCOUNT_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("business_id", "VARCHAR"),
    ("followers_count", "BIGINT"),
    ("profile_views", "BIGINT"),
    ("video_views", "BIGINT"),
    ("likes", "BIGINT"),
    ("comments", "BIGINT"),
    ("shares", "BIGINT"),
];
const VIDEOS: &[(&str, &str)] = &[
    ("business_id", "VARCHAR"),
    ("video_id", "VARCHAR"),
    ("create_time", "TIMESTAMP"),
    ("caption", "VARCHAR"),
    ("share_url", "VARCHAR"),
    ("video_views", "BIGINT"),
    ("likes", "BIGINT"),
    ("comments", "BIGINT"),
    ("shares", "BIGINT"),
];

fn columns_of(table: &str) -> &'static [(&'static str, &'static str)] {
    match table {
        "advertisers" => ADVERTISERS,
        "campaigns" => CAMPAIGNS,
        "ad_daily" => AD_DAILY,
        "account_daily" => ACCOUNT_DAILY,
        "videos" => VIDEOS,
        _ => &[],
    }
}

/// A daily table: what it reads, per which entity.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Daily {
    Ads,
    Account,
}

impl Daily {
    fn table(self) -> &'static str {
        match self {
            Daily::Ads => "ad_daily",
            Daily::Account => "account_daily",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Daily::Ads => "advertiser_id",
            Daily::Account => "business_id",
        }
    }

    fn entity(self) -> &'static str {
        match self {
            Daily::Ads => "advertiser",
            Daily::Account => "account",
        }
    }
}

/// The `code` of a TikTok answer, when it has one.
fn code_of(v: &Value) -> Option<i64> {
    match &v["code"] {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The error a 200 answer carries: a non-zero `code`, as
/// `<code>: <message>`.
pub fn tiktok_body_error(v: &Value) -> Option<String> {
    let code = code_of(v)?;
    if code == 0 {
        return None;
    }
    let message = v["message"]
        .as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("no message");
    Some(format!("{code}: {message}"))
}

/// Whether an answer asks to slow down: HTTP 429, or the codes 40100 and
/// 51010 (in a 200 answer, as TikTok sends them).
pub fn tiktok_rate_limited(status: u16, body: &str) -> bool {
    if status == 429 {
        return true;
    }
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| code_of(&v))
        .is_some_and(|code| RATE_LIMIT_CODES.contains(&code))
}

/// The message of a non-2xx answer: `<code>: <message>` when it is
/// TikTok's JSON, else the platform's message.
pub fn tiktok_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| tiktok_body_error(&v))
        .unwrap_or_else(|| super::http::error_message(body))
}

/// The hex SHA-256 of `text`: the credential parts of the cache identity.
fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// How the business account authenticates.
#[derive(Clone)]
pub enum BusinessCredential {
    /// A pasted access token.
    Token(String),
    /// The refresh-token grant of the app.
    Refresh {
        app_id: String,
        app_secret: String,
        refresh_token: String,
    },
}

/// Configuration of the `tiktok` connector. `Debug` never shows a token or
/// the app secret.
#[derive(Clone)]
pub struct TikTokConfig {
    pub driver: DriverConfig,
    /// The Marketing API token; set with `advertiser_ids`.
    pub access_token: Option<String>,
    /// In the order given, without repeats.
    pub advertiser_ids: Vec<String>,
    /// The business account; set with `business_credential`.
    pub business_id: Option<String>,
    pub business_credential: Option<BusinessCredential>,
    pub days: u32,
    /// The API's base URL, without a trailing `/`.
    pub api_url: String,
    /// Rows per page of a report or the campaigns.
    pub page_size: usize,
    /// Videos per page.
    pub video_page_size: usize,
    pub cache_dir: PathBuf,
    /// Where the newest refresh token TikTok issued is kept: beside the
    /// cache directories (`<cache root>/.secrets/<this connection>`), never
    /// inside one, so no model SQL of any connection can read it.
    pub secrets_dir: PathBuf,
}

impl std::fmt::Debug for TikTokConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TikTokConfig")
            .field("advertiser_ids", &self.advertiser_ids)
            .field("business_id", &self.business_id)
            .field("refresh_token_grant", &self.uses_refresh_token())
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("page_size", &self.page_size)
            .field("video_page_size", &self.video_page_size)
            .field("cache_dir", &self.cache_dir)
            .field("secrets_dir", &self.secrets_dir)
            .finish_non_exhaustive()
    }
}

impl TikTokConfig {
    pub fn uses_refresh_token(&self) -> bool {
        matches!(
            self.business_credential,
            Some(BusinessCredential::Refresh { .. })
        )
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
            if value
                .as_ref()
                .is_some_and(|t| !t.chars().all(|c| c.is_ascii_graphic()))
            {
                return Err(DriverError::Config(format!(
                    "{var} must be the token alone (no spaces)"
                )));
            }
            Ok(value)
        };

        // The ads: the token and the advertisers, together.
        let access_token = token("CUBEJS_DB_TIKTOK_ACCESS_TOKEN")?;
        let mut advertiser_ids = Vec::new();
        let mut seen = HashSet::new();
        for part in read("CUBEJS_DB_TIKTOK_ADVERTISER_IDS")?
            .unwrap_or_default()
            .split(',')
        {
            let id = part.trim();
            if id.is_empty() {
                continue;
            }
            if !id.chars().all(|c| c.is_ascii_digit()) {
                return Err(DriverError::Config(format!(
                    "CUBEJS_DB_TIKTOK_ADVERTISER_IDS: {id} is not an advertiser id (a number)"
                )));
            }
            if seen.insert(id.to_string()) {
                advertiser_ids.push(id.to_string());
            }
        }
        match (&access_token, advertiser_ids.is_empty()) {
            (None, false) => {
                return Err(DriverError::Config(
                    "TikTok's advertisers need CUBEJS_DB_TIKTOK_ACCESS_TOKEN".to_string(),
                ))
            }
            (Some(_), true) => {
                return Err(DriverError::Config(
                    "TikTok's access token needs CUBEJS_DB_TIKTOK_ADVERTISER_IDS (the advertisers \
                     to read)"
                        .to_string(),
                ))
            }
            _ => {}
        }

        // The business account: its id and a token, or the refresh grant.
        const REFRESH_VARS: [&str; 3] = [
            "CUBEJS_DB_TIKTOK_APP_ID",
            "CUBEJS_DB_TIKTOK_APP_SECRET",
            "CUBEJS_DB_TIKTOK_REFRESH_TOKEN",
        ];
        let mut refresh = Vec::new();
        for var in REFRESH_VARS {
            refresh.push(read(var)?);
        }
        let business_token = token("CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN")?;
        let business_credential = if refresh.iter().all(Option::is_some) {
            let mut it = refresh.into_iter().flatten();
            Some(BusinessCredential::Refresh {
                app_id: it.next().unwrap_or_default(),
                app_secret: it.next().unwrap_or_default(),
                refresh_token: it.next().unwrap_or_default(),
            })
        } else if refresh.iter().any(Option::is_some) {
            let missing: Vec<&str> = REFRESH_VARS
                .iter()
                .zip(&refresh)
                .filter(|(_, v)| v.is_none())
                .map(|(var, _)| *var)
                .collect();
            return Err(DriverError::Config(format!(
                "TikTok's refresh-token grant also needs {} (or leave the app id, app secret and \
                 refresh token empty and set CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN)",
                missing.join(" and ")
            )));
        } else {
            business_token.map(BusinessCredential::Token)
        };
        let business_id = read("CUBEJS_DB_TIKTOK_BUSINESS_ID")?;
        match (&business_id, &business_credential) {
            (Some(_), None) => {
                return Err(DriverError::Config(
                    "TikTok's business account needs CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN (or \
                     CUBEJS_DB_TIKTOK_APP_ID, CUBEJS_DB_TIKTOK_APP_SECRET and \
                     CUBEJS_DB_TIKTOK_REFRESH_TOKEN)"
                        .to_string(),
                ))
            }
            (None, Some(_)) => {
                return Err(DriverError::Config(
                    "TikTok's business account token needs CUBEJS_DB_TIKTOK_BUSINESS_ID (the \
                     account's id)"
                        .to_string(),
                ))
            }
            _ => {}
        }
        if advertiser_ids.is_empty() && business_id.is_none() {
            return Err(DriverError::Config(
                "TikTok needs CUBEJS_DB_TIKTOK_ADVERTISER_IDS with CUBEJS_DB_TIKTOK_ACCESS_TOKEN \
                 (ads), or CUBEJS_DB_TIKTOK_BUSINESS_ID with its token (the account), or both"
                    .to_string(),
            ));
        }

        let days = match read("CUBEJS_DB_TIKTOK_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v
                .parse::<u32>()
                .ok()
                .filter(|d| (1..=MAX_DAYS).contains(d))
                .ok_or_else(|| {
                    DriverError::Config(format!(
                        "CUBEJS_DB_TIKTOK_DAYS must be a whole number of days from 1 to {MAX_DAYS}, not {v}"
                    ))
                })?,
        };
        let api_url = read("CUBEJS_DB_TIKTOK_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();

        let ads_fingerprint = access_token.as_deref().map(sha256_hex).unwrap_or_default();
        let business_fingerprint = business_fingerprint_of(business_credential.as_ref());
        let mut sorted = advertiser_ids.clone();
        sorted.sort();
        // The credentials only as SHA-256: another credential is never
        // served this connection's files.
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "tiktok\0{api_url}\0{}\0{}\0{ads_fingerprint}\0{business_fingerprint}",
                sorted.join(","),
                business_id.as_deref().unwrap_or_default()
            ),
        );
        let secrets_dir = secrets_dir_of(&cache_dir);
        Ok(Self {
            driver,
            access_token,
            advertiser_ids,
            business_id,
            business_credential,
            days,
            api_url,
            page_size: DEFAULT_PAGE_SIZE,
            video_page_size: DEFAULT_VIDEO_PAGE_SIZE,
            cache_dir,
            secrets_dir,
        })
    }
}

/// What identifies the business account's credential: its token, or its
/// app and (configured) refresh token, as SHA-256.
fn business_fingerprint_of(credential: Option<&BusinessCredential>) -> String {
    match credential {
        None => String::new(),
        Some(BusinessCredential::Token(token)) => format!("token\0{}", sha256_hex(token)),
        Some(BusinessCredential::Refresh {
            app_id,
            refresh_token,
            ..
        }) => format!(
            "refresh\0{}\0{}",
            sha256_hex(app_id),
            sha256_hex(refresh_token)
        ),
    }
}

impl TikTokConfig {
    /// [`business_fingerprint_of`] of the configured credential.
    pub fn business_fingerprint(&self) -> String {
        business_fingerprint_of(self.business_credential.as_ref())
    }
}

/// `<cache root>/.secrets/<the connection's directory name>`: outside every
/// directory a connection's DuckDB may read.
fn secrets_dir_of(cache_dir: &Path) -> PathBuf {
    let root = cache_dir.parent().unwrap_or_else(|| Path::new("."));
    let name = cache_dir
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    root.join(".secrets").join(name)
}

/// The file in [`TikTokConfig::secrets_dir`] holding the newest refresh
/// token.
pub const REFRESH_TOKEN_FILE: &str = "tiktok_refresh_token";

/// Writes `token` to `dir`/[`REFRESH_TOKEN_FILE`] atomically (a temp file
/// renamed into place), the directory 0700 and the file 0600.
fn persist_refresh_token(dir: &Path, token: &str) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let private = || std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(dir, private())?;
        if let Some(secrets) = dir.parent() {
            std::fs::set_permissions(secrets, private())?;
        }
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)?;
    let path = dir.join(REFRESH_TOKEN_FILE);
    let tmp = dir.join(format!(".{REFRESH_TOKEN_FILE}.{}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = (|| {
        let mut file = options.open(&tmp)?;
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, &path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// The refresh token kept in `dir`, when there is a valid-looking one.
fn stored_refresh_token(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join(REFRESH_TOKEN_FILE))
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_graphic()))
}

/// The business account's access token from the refresh grant, kept until a
/// minute before it expires.
struct CachedToken {
    token: String,
    renew_at: u64,
}

/// The TikTok API for Business as an [`ApiSource`].
pub struct TikTokSource {
    config: TikTokConfig,
    http: ApiHttp,
    business_token: tokio::sync::Mutex<Option<CachedToken>>,
    /// The refresh token to send next (`None` until first read: the stored
    /// one, else the configured one) and the access token last issued, both
    /// redacted from every message.
    issued: std::sync::Mutex<Issued>,
    today: std::sync::Mutex<Option<NaiveDate>>,
}

#[derive(Default)]
struct Issued {
    refresh: Option<String>,
    access: Option<String>,
}

impl std::fmt::Debug for TikTokSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TikTokSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// `value` as a whole number (0 when absent).
fn int(v: &Value) -> Value {
    json!(number(v).map(|f| f as i64).unwrap_or(0))
}

/// `value` as a number (0 when absent).
fn double(v: &Value) -> Value {
    json!(number(v).unwrap_or(0.0))
}

/// A number, or null when absent.
fn double_or_null(v: &Value) -> Value {
    number(v).map(|n| json!(n)).unwrap_or(Value::Null)
}

/// Text of a string or number; null otherwise.
fn text(v: &Value) -> Value {
    match v {
        Value::String(s) if !s.is_empty() => v.clone(),
        Value::Number(n) => Value::String(n.to_string()),
        _ => Value::Null,
    }
}

/// Seconds since the epoch as `YYYY-MM-DD HH:MM:SS` (UTC); a text time as
/// it is; null otherwise.
fn time(v: &Value) -> Value {
    match v {
        Value::Number(n) => n
            .as_i64()
            .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
            .map(|t| Value::String(t.format("%Y-%m-%d %H:%M:%S").to_string()))
            .unwrap_or(Value::Null),
        Value::String(s) if !s.trim().is_empty() => match s.trim().parse::<i64>() {
            Ok(secs) => time(&json!(secs)),
            Err(_) => v.clone(),
        },
        _ => Value::Null,
    }
}

/// A JSON list of strings, as TikTok's list parameters are sent.
fn json_list(items: &[&str]) -> String {
    serde_json::to_string(items).unwrap_or_default()
}

impl TikTokSource {
    pub fn new(config: TikTokConfig) -> Self {
        let http = ApiHttp::new(POLICY, &config.cache_dir);
        Self {
            config,
            http,
            business_token: tokio::sync::Mutex::new(None),
            issued: std::sync::Mutex::new(Issued::default()),
            today: std::sync::Mutex::new(None),
        }
    }

    pub fn tiktok_config(&self) -> &TikTokConfig {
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
        let mut secrets: Vec<&str> = Vec::new();
        if let Some(token) = &self.config.access_token {
            secrets.push(token);
        }
        match &self.config.business_credential {
            Some(BusinessCredential::Token(token)) => secrets.push(token),
            Some(BusinessCredential::Refresh {
                app_secret,
                refresh_token,
                ..
            }) => {
                secrets.push(app_secret);
                secrets.push(refresh_token);
            }
            None => {}
        }
        let issued = super::lock(&self.issued);
        secrets.extend(issued.refresh.as_deref());
        secrets.extend(issued.access.as_deref());
        let mut out = text.to_string();
        for secret in secrets {
            if secret.len() >= 4 {
                out = out.replace(secret, "[redacted]");
            }
        }
        out
    }

    fn url(&self, path: &str) -> String {
        format!("{}{API_PATH}{path}", self.config.api_url)
    }

    /// The business account's access token: the configured one, or one
    /// from the refresh grant (asked again a minute before it expires).
    async fn business_access_token(&self) -> std::result::Result<String, String> {
        let (app_id, app_secret, refresh_token) = match &self.config.business_credential {
            Some(BusinessCredential::Token(token)) => return Ok(token.clone()),
            Some(BusinessCredential::Refresh {
                app_id,
                app_secret,
                refresh_token,
            }) => (app_id, app_secret, refresh_token),
            None => return Err(format!("{SERVICE}: no business account token")),
        };
        let now = super::auth::unix_time();
        let mut cached = self.business_token.lock().await;
        if let Some(token) = cached.as_ref() {
            if token.renew_at > now {
                return Ok(token.token.clone());
            }
        }
        // The newest token TikTok issued (kept across restarts), else the
        // configured one; when the kept one is refused, the configured one
        // is tried once (the cache directory, and so the kept file, belongs
        // to the configured token: a newly pasted one never meets it).
        let current = {
            let mut issued = super::lock(&self.issued);
            issued
                .refresh
                .get_or_insert_with(|| {
                    stored_refresh_token(&self.config.secrets_dir)
                        .unwrap_or_else(|| refresh_token.clone())
                })
                .clone()
        };
        let mut attempts = vec![current.clone()];
        if current != *refresh_token {
            attempts.push(refresh_token.clone());
        }
        let mut refused = String::new();
        for sent in attempts {
            let body = json!({
                "client_id": app_id,
                "client_secret": app_secret,
                "grant_type": "refresh_token",
                "refresh_token": sent,
            });
            let answer = match self
                .http
                .post_json(
                    &self.url("/tt_user/oauth2/refresh_token/"),
                    &body,
                    Auth::None,
                )
                .await
            {
                Ok(answer) => answer,
                Err(e) => {
                    refused = e.message;
                    continue;
                }
            };
            let data = &answer["data"];
            let token = data["access_token"]
                .as_str()
                .filter(|t| !t.is_empty())
                .ok_or_else(|| format!("{SERVICE}: an unexpected refresh token answer"))?
                .to_string();
            let lifetime = data["expires_in"]
                .as_u64()
                .unwrap_or(3600)
                .saturating_sub(60);
            // TikTok may issue a new refresh token on each renewal: the
            // next renewal (here or after a restart) sends that one.
            let newest = data["refresh_token"]
                .as_str()
                .map(str::trim)
                .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_graphic()))
                .unwrap_or(&sent)
                .to_string();
            {
                let mut issued = super::lock(&self.issued);
                issued.access = Some(token.clone());
                issued.refresh = Some(newest.clone());
            }
            if newest != current {
                if newest != sent {
                    log::info!(
                        "{SERVICE}: the business account's refresh token was renewed; the new \
                         one is kept for the next renewals"
                    );
                }
                if let Err(e) = persist_refresh_token(&self.config.secrets_dir, &newest) {
                    log::warn!(
                        "{SERVICE}: the business account's new refresh token could not be \
                         saved ({}); it is used until the server restarts",
                        e.kind()
                    );
                }
            }
            *cached = Some(CachedToken {
                token: token.clone(),
                renew_at: now + lifetime,
            });
            return Ok(token);
        }
        Err(self.redact(&format!(
            "{SERVICE} refused the refresh token of the business account ({refused})"
        )))
    }

    /// The token of `kind`'s calls.
    async fn token_for(&self, kind: Daily) -> std::result::Result<String, String> {
        match kind {
            Daily::Ads => self
                .config
                .access_token
                .clone()
                .ok_or_else(|| format!("{SERVICE}: no access token")),
            Daily::Account => self.business_access_token().await,
        }
    }

    /// One GET of `path` with `query`: the answer's `data`, or a message
    /// safe to show.
    async fn get(
        &self,
        kind: Daily,
        path: &str,
        query: &[(&str, &str)],
    ) -> std::result::Result<Value, String> {
        let token = self.token_for(kind).await?;
        self.http
            .get_json(&self.url(path), query, Auth::Header("Access-Token", &token))
            .await
            .map(|mut answer| answer["data"].take())
            .map_err(|e| self.redact(&e.message))
    }

    /// Every item of `data.list` of a call paged with `page`/`page_size`,
    /// up to `page_info.total_page`.
    async fn pages(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> std::result::Result<Vec<Value>, String> {
        let size = self.config.page_size.max(1).to_string();
        let mut items = Vec::new();
        for page in 1..=MAX_PAGES {
            let page_text = page.to_string();
            let mut q = query.to_vec();
            q.push(("page", &page_text));
            q.push(("page_size", &size));
            let data = self.get(Daily::Ads, path, &q).await?;
            let mine = data["list"].as_array().cloned().unwrap_or_default();
            let n = mine.len();
            items.extend(mine);
            let total = data["page_info"]["total_page"].as_u64().unwrap_or(1) as usize;
            if n == 0 || page >= total {
                return Ok(items);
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
        let (start_text, end_text) = (
            start.format("%Y-%m-%d").to_string(),
            end.format("%Y-%m-%d").to_string(),
        );
        let id = Value::String(entity.to_string());
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let in_chunk = |raw: &Value| {
            raw.as_str()
                .and_then(|s| s.get(..10))
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                .filter(|d| *d >= start && *d <= end)
        };
        match kind {
            Daily::Ads => {
                let dimensions = json_list(&["ad_id", "stat_time_day"]);
                let metrics = json_list(AD_METRICS);
                let list = self
                    .pages(
                        "/report/integrated/get/",
                        &[
                            ("advertiser_id", entity),
                            ("report_type", "BASIC"),
                            ("data_level", "AUCTION_AD"),
                            ("dimensions", &dimensions),
                            ("metrics", &metrics),
                            ("start_date", &start_text),
                            ("end_date", &end_text),
                        ],
                    )
                    .await?;
                for item in &list {
                    let d = &item["dimensions"];
                    let m = &item["metrics"];
                    let Some(date) = in_chunk(&d["stat_time_day"]) else {
                        continue;
                    };
                    let ad = text(&d["ad_id"]);
                    // Each (ad, date) once.
                    if ad.is_null() || !seen.insert(format!("{ad}\0{date}")) {
                        continue;
                    }
                    rows.push(vec![
                        Value::String(date.format("%Y-%m-%d").to_string()),
                        id.clone(),
                        text(&m["campaign_id"]),
                        text(&m["adgroup_id"]),
                        ad,
                        double(&m["spend"]),
                        int(&m["impressions"]),
                        int(&m["clicks"]),
                        int(&m["reach"]),
                        double(&m["conversion"]),
                        int(&m["video_play_actions"]),
                        int(&m["video_watched_2s"]),
                        int(&m["video_watched_6s"]),
                    ]);
                }
            }
            Daily::Account => {
                let fields = json_list(ACCOUNT_FIELDS);
                let data = self
                    .get(
                        Daily::Account,
                        "/business/get/",
                        &[
                            ("business_id", entity),
                            ("start_date", &start_text),
                            ("end_date", &end_text),
                            ("fields", &fields),
                        ],
                    )
                    .await?;
                for m in data["metrics"].as_array().into_iter().flatten() {
                    let Some(date) = in_chunk(&m["date"]) else {
                        continue;
                    };
                    if !seen.insert(date.to_string()) {
                        continue;
                    }
                    let mut row = vec![
                        Value::String(date.format("%Y-%m-%d").to_string()),
                        id.clone(),
                    ];
                    row.extend(ACCOUNT_FIELDS.iter().map(|f| int(&m[*f])));
                    rows.push(row);
                }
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
        let (last, days, refetch) = match kind {
            Daily::Ads => (today, self.config.days, AD_REFETCH_DAYS),
            // The account's metrics of a day are complete the next day.
            Daily::Account => (
                today - chrono::Duration::days(1),
                self.config.days.min(ORGANIC_READ_DAYS),
                ORGANIC_REFETCH_DAYS,
            ),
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
                    // row TikTok no longer returns is removed.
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

    /// The `advertisers` row of `advertiser`.
    async fn advertiser_row(&self, advertiser: &str) -> std::result::Result<Vec<Value>, String> {
        let ids = json_list(&[advertiser]);
        let data = self
            .get(Daily::Ads, "/advertiser/info/", &[("advertiser_ids", &ids)])
            .await?;
        let info = data["list"]
            .as_array()
            .and_then(|list| {
                list.iter()
                    .find(|a| text(&a["advertiser_id"]).as_str() == Some(advertiser))
                    .or(list.first())
            })
            .cloned()
            .unwrap_or(Value::Null);
        Ok(vec![
            Value::String(advertiser.to_string()),
            text(&info["name"]),
            text(&info["currency"]),
            text(&info["timezone"]),
            text(&info["status"]),
        ])
    }

    /// The `campaigns` rows of `advertiser`.
    async fn campaign_rows(
        &self,
        advertiser: &str,
    ) -> std::result::Result<Vec<Vec<Value>>, String> {
        let list = self
            .pages("/campaign/get/", &[("advertiser_id", advertiser)])
            .await?;
        let mut ids = HashSet::new();
        let mut rows = Vec::new();
        for c in &list {
            let id = text(&c["campaign_id"]);
            if id.is_null() || !ids.insert(id.to_string()) {
                continue;
            }
            rows.push(vec![
                Value::String(advertiser.to_string()),
                id,
                text(&c["campaign_name"]),
                text(&c["objective_type"]),
                text(&c["operation_status"]),
                text(&c["secondary_status"]),
                text(&c["budget_mode"]),
                double_or_null(&c["budget"]),
                time(&c["create_time"]),
                time(&c["modify_time"]),
            ]);
        }
        Ok(rows)
    }

    /// The `videos` rows of the account, following `cursor` while
    /// `has_more`.
    async fn video_rows(&self, business: &str) -> std::result::Result<Vec<Vec<Value>>, String> {
        let fields = json_list(VIDEO_FIELDS);
        let max = self.config.video_page_size.max(1).to_string();
        let mut cursor: Option<String> = None;
        let mut seen_cursors = HashSet::new();
        let mut ids = HashSet::new();
        let mut rows = Vec::new();
        for _ in 0..MAX_PAGES {
            let mut query = vec![
                ("business_id", business),
                ("fields", fields.as_str()),
                ("max_count", max.as_str()),
            ];
            if let Some(cursor) = &cursor {
                query.push(("cursor", cursor.as_str()));
            }
            let data = self
                .get(Daily::Account, "/business/video/list/", &query)
                .await?;
            for v in data["videos"].as_array().into_iter().flatten() {
                let id = text(&v["item_id"]);
                if id.is_null() || !ids.insert(id.to_string()) {
                    continue;
                }
                rows.push(vec![
                    Value::String(business.to_string()),
                    id,
                    time(&v["create_time"]),
                    text(&v["caption"]),
                    text(&v["share_url"]),
                    int(&v["video_views"]),
                    int(&v["likes"]),
                    int(&v["comments"]),
                    int(&v["shares"]),
                ]);
            }
            let next = text(&data["cursor"]);
            match (data["has_more"].as_bool(), next.as_str()) {
                (Some(true), Some(next)) => {
                    if !seen_cursors.insert(next.to_string()) {
                        return Err(format!("{SERVICE}: the same cursor came back twice"));
                    }
                    cursor = Some(next.to_string());
                }
                _ => return Ok(rows),
            }
        }
        Err(format!("{SERVICE}: more than {MAX_PAGES} pages"))
    }

    /// A snapshot of every entity: replaced whole when every entity
    /// answered; else the rows read are merged by key (an entity that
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
        let keys: &[&str] = match table {
            "advertisers" => {
                for adv in entities {
                    match self.advertiser_row(adv).await {
                        Ok(row) => rows.push(row),
                        Err(e) => failed.push((format!("advertiser {adv}"), e)),
                    }
                }
                &["advertiser_id"]
            }
            "campaigns" => {
                for adv in entities {
                    match self.campaign_rows(adv).await {
                        Ok(mine) => rows.extend(mine),
                        Err(e) => failed.push((format!("advertiser {adv}"), e)),
                    }
                }
                &["advertiser_id", "campaign_id"]
            }
            _ => {
                for business in entities {
                    match self.video_rows(business).await {
                        Ok(mine) => rows.extend(mine),
                        Err(e) => failed.push((format!("account {business}"), e)),
                    }
                }
                &["business_id", "video_id"]
            }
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
impl ApiSource for TikTokSource {
    fn schema(&self) -> &'static str {
        "tiktok"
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
        let business: Vec<String> = self.config.business_id.iter().cloned().collect();
        let (kind, entities) = match table {
            "advertisers" | "campaigns" | "ad_daily" => {
                (ADVERTISER, self.config.advertiser_ids.clone())
            }
            "account_daily" | "videos" => (BUSINESS, business),
            _ => return Err(DriverError::Config(format!("TikTok has no table {table}"))),
        };
        // The entities of the store.
        let entities: Vec<String> = entities
            .into_iter()
            .filter(|id| store.is_for(&format!("{kind}:{id}")))
            .collect();
        // A kind that is not configured: its tables stay empty.
        if entities.is_empty() {
            return Ok(());
        }
        if matches!(table, "account_daily" | "videos") {
            // A refused refresh token fails the account's tables alike:
            // said once, naming the account.
            self.business_access_token()
                .await
                .map_err(|message| failure(vec![(format!("account {}", entities[0]), message)]))?;
        }
        match table {
            "ad_daily" => self.fetch_daily(Daily::Ads, &entities, store).await,
            "account_daily" => self.fetch_daily(Daily::Account, &entities, store).await,
            _ => self.fetch_snapshot(table, &entities, store).await,
        }
    }

    /// One small lookup per advertiser and for the account: the first that
    /// fails is the error.
    async fn probe(&self) -> Result<()> {
        for adv in &self.config.advertiser_ids {
            self.lookup_advertiser(adv)
                .await
                .map_err(|message| failure(vec![(format!("advertiser {adv}"), message)]))?;
        }
        if let Some(business) = &self.config.business_id {
            self.lookup_business(business)
                .await
                .map_err(|message| failure(vec![(format!("account {business}"), message)]))?;
        }
        Ok(())
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// `advertiser:<id>` and `business:<id>`.
    fn entities(&self) -> Vec<String> {
        self.config
            .advertiser_ids
            .iter()
            .map(|id| format!("{ADVERTISER}:{id}"))
            .chain(
                self.config
                    .business_id
                    .iter()
                    .map(|id| format!("{BUSINESS}:{id}")),
            )
            .collect()
    }

    /// The advertiser's `advertiser/info/` (it must list the advertiser:
    /// TikTok leaves out the ones the token may not read), or the account's
    /// `business/get/`.
    async fn verify_entity(&self, entity: &str) -> Result<()> {
        let quiet = |label: &str, id: &str, message: String| DriverError::Connection {
            pool_name: POOL.to_string(),
            message: format!("{label} {id}: {message}"),
        };
        match entity.split_once(':') {
            Some((ADVERTISER, id)) => self
                .lookup_advertiser(id)
                .await
                .map_err(|m| quiet("advertiser", id, m)),
            Some((BUSINESS, id)) => self
                .lookup_business(id)
                .await
                .map_err(|m| quiet("account", id, m)),
            _ => Err(DriverError::Config(format!("TikTok has no entity {entity}"))),
        }
    }

    /// HTTP 401/403, TikTok's codes of a refused or invalid token
    /// (40001, 40002, 40102, 40104, 40105), or an advertiser left out of
    /// `advertiser/info/`.
    fn denies_access(&self, error: &DriverError) -> bool {
        let message = error.to_string();
        if super::says_limited(&message) || message.contains("51010:") || message.contains("40100:") {
            return false;
        }
        super::http_denied(&message)
            || message.contains("may not read")
            || ["40001:", "40002:", "40102:", "40104:", "40105:"]
                .iter()
                .any(|code| message.contains(code))
    }

    /// The Marketing API token of an advertiser; the account's token, or
    /// its app and first refresh token, of the account (all as SHA-256).
    fn credential_fingerprint(&self, entity: &str) -> String {
        if entity.starts_with(BUSINESS) {
            self.config.business_fingerprint()
        } else {
            self.config
                .access_token
                .as_deref()
                .map(sha256_hex)
                .unwrap_or_default()
        }
    }

    fn entity_scope(&self, _entity: &str) -> String {
        self.config.api_url.clone()
    }

    fn legacy_rows(&self, entity: &str, table: &str, _legacy: &Path) -> Option<String> {
        let (kind, id) = entity.split_once(':')?;
        let column = match (kind, table) {
            (ADVERTISER, "advertisers" | "campaigns" | "ad_daily") => "advertiser_id",
            (BUSINESS, "account_daily" | "videos") => "business_id",
            _ => return None,
        };
        Some(format!(
            "CAST(o.{column} AS VARCHAR) = {}",
            super::literal(id)
        ))
    }
}

/// The kinds of entity, as their ids start.
const ADVERTISER: &str = "advertiser";
const BUSINESS: &str = "business";

impl TikTokSource {
    /// `advertiser/info/` of `advertiser`, which must list it.
    async fn lookup_advertiser(&self, advertiser: &str) -> std::result::Result<(), String> {
        let ids = json_list(&[advertiser]);
        let data = self
            .get(Daily::Ads, "/advertiser/info/", &[("advertiser_ids", &ids)])
            .await?;
        let listed = data["list"].as_array().into_iter().flatten().any(|a| {
            text(&a["advertiser_id"]).as_str() == Some(advertiser)
        });
        if listed {
            Ok(())
        } else {
            Err(format!(
                "{SERVICE}: the token may not read advertiser {advertiser}"
            ))
        }
    }

    /// `business/get/` of the account.
    async fn lookup_business(&self, business: &str) -> std::result::Result<(), String> {
        let fields = json_list(&["username", "display_name"]);
        self.get(
            Daily::Account,
            "/business/get/",
            &[("business_id", business), ("fields", &fields)],
        )
        .await
        .map(drop)
    }
}

#[cfg(test)]
#[path = "tiktok_tests.rs"]
mod tests;
