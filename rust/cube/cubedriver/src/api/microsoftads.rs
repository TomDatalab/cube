//! Microsoft Advertising (`CUBEJS_DB_TYPE=microsoftads`): the campaigns and
//! the daily campaign and keyword performance of the configured ad accounts,
//! from the Microsoft Advertising API v13 (REST), as tables of the
//! `microsoftads` schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `campaigns` | account_id, campaign_id, name, status, campaign_type, budget_type, daily_budget, time_zone | snapshot |
//! | `campaign_daily` | date, account_id, campaign_id, campaign_name, impressions, clicks, spend, conversions, revenue, currency | per date range |
//! | `keyword_daily` | date, account_id, campaign_id, campaign_name, ad_group_id, ad_group_name, keyword_id, keyword, impressions, clicks, spend, conversions, revenue, currency | per date range |
//!
//! # Entities
//!
//! Each account of `CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS` (its id). Its check
//! is Campaign Management's `GetCampaignsByAccountId`
//! (`POST /CampaignManagement/v13/Campaigns/QueryByAccountId`, the Search
//! campaigns) for that account; an account the user may not read is
//! refused by Microsoft (codes 105, 106, 1102, or HTTP 401/403).
//!
//! # Tables
//!
//! - `campaigns`: `GetCampaignsByAccountId` once per campaign type (Search,
//!   Shopping, Audience, PerformanceMax, Hotel, App: the operation answers
//!   Search campaigns alone unless asked), replaced whole.
//! - `campaign_daily` and `keyword_daily`: Reporting's asynchronous reports
//!   `CampaignPerformanceReportRequest` and `KeywordPerformanceReportRequest`
//!   (Daily aggregation, Csv, FormatVersion 2.0): `GenerateReport/Submit`,
//!   then `GenerateReport/Poll` until `Success`, then the zip of one CSV
//!   downloaded from `ReportDownloadUrl` (no link: the report has no rows).
//!   Columns TimePeriod, AccountId, CampaignId, CampaignName (and AdGroupId,
//!   AdGroupName, KeywordId, Keyword), Impressions, Clicks, Spend,
//!   ConversionsQualified (`Conversions` is deprecated and answers 0),
//!   Revenue and CurrencyCode. Spend and revenue are decimals of the
//!   account's currency. Only the rows Microsoft returns are stored.
//!
//! Polling waits [`MicrosoftAdsConfig::poll_first`] first and doubles up to
//! [`MicrosoftAdsConfig::poll_most`]; a report not ready within
//! `CUBEJS_DB_MICROSOFTADS_REPORT_TIMEOUT_SECONDS` (600) fails its chunk,
//! whose rows stay. The windows start `days` back the first time, then
//! [`REFETCH_DAYS`] before the account's newest date stored; never further
//! back than [`READ_DAYS`] (daily data is kept 36 months), so an idle
//! connection resumes instead of asking forever for days Microsoft no
//! longer has. [`CHUNK_DAYS`] days per report, oldest first, each chunk
//! replacing the account's rows of its dates. An account that fails keeps
//! its rows and does not stop the others. Code 117 (`CallRateExceeded`) and
//! HTTP 429 are retried and marked. Refreshed every 6 hours.
//!
//! # The token
//!
//! The access token comes from the Microsoft identity platform
//! (`CUBEJS_DB_MICROSOFTADS_TOKEN_URL`, `grant_type=refresh_token`, scope
//! `https://ads.microsoft.com/msads.manage offline_access`, the client
//! secret only when configured). Refresh tokens (about 90 days) rotate: an
//! answer with `refresh_token` replaces the one sent. A refresh token seen
//! for the first time is used at once; the next renewal is due five
//! minutes before `expires_in` runs out, and when a call is refused as
//! expired (401, codes 105 and 109). The tokens and when to renew are kept
//! in `<cache root>/.secrets/<this connection>/` ([`super::secrets`], 0600)
//! and read back before every renewal and after a refused one, so two
//! drivers of the same settings (the running one and a `test_connection`
//! one) never strand each other when the refresh token rotates; renewals
//! of one connection are one at a time in the process. A renewal that
//! fails keeps the access token in use while it has not expired, is logged
//! redacted, is exposed as [`MicrosoftAdsSource::last_renewal_error`] and is
//! tried again on the next refresh; past its expiry the token is not sent
//! and the renewal's own error is the answer, so an outage of the token
//! endpoint (5xx, a network error, 429) fails the refresh without reading
//! as a refusal, while a refused refresh token (`invalid_grant`) does. The cache identity and the credential
//! fingerprint stay the configured credential's.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN` | | required |
//! | `CUBEJS_DB_MICROSOFTADS_CLIENT_ID` | | the app (client) id, required |
//! | `CUBEJS_DB_MICROSOFTADS_CLIENT_SECRET` | | web apps only |
//! | `CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN` | | required |
//! | `CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID` | | the manager account, required |
//! | `CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS` | | comma-separated, required |
//! | `CUBEJS_DB_MICROSOFTADS_DAYS` | `90` | 1 to 1095 |
//! | `CUBEJS_DB_MICROSOFTADS_REPORT_TIMEOUT_SECONDS` | `600` | per report |
//! | `CUBEJS_DB_MICROSOFTADS_API_URL` | | both API hosts below |
//! | `CUBEJS_DB_MICROSOFTADS_REPORTING_URL` | `https://reporting.api.bingads.microsoft.com` | |
//! | `CUBEJS_DB_MICROSOFTADS_CAMPAIGN_URL` | `https://campaign.api.bingads.microsoft.com` | |
//! | `CUBEJS_DB_MICROSOFTADS_TOKEN_URL` | `https://login.microsoftonline.com/common/oauth2/v2.0/token` | |
//! | `CUBEJS_DB_MICROSOFTADS_API_VERSION` | `v13` | |
//!
//! The tokens go in headers and the client secret and refresh token in the
//! token request only; none reaches a URL, a message, a log line or
//! `Debug`, nor does the download link (signed) of a report.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use super::http::{ApiError, ApiHttp, Auth, HttpPolicy};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_REPORTING_URL: &str = "https://reporting.api.bingads.microsoft.com";
pub const DEFAULT_CAMPAIGN_URL: &str = "https://campaign.api.bingads.microsoft.com";
pub const DEFAULT_TOKEN_URL: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
pub const DEFAULT_API_VERSION: &str = "v13";
/// The scope asked for: Microsoft Advertising, and a refresh token back.
pub const SCOPE: &str = "https://ads.microsoft.com/msads.manage offline_access";
pub const DEFAULT_DAYS: u32 = 90;
/// Daily report data is kept 36 months.
pub const MAX_DAYS: u32 = 1095;
/// The oldest day asked, back from today: a week of margin under
/// [`MAX_DAYS`].
pub const READ_DAYS: u32 = MAX_DAYS - 7;
/// Days before an account's newest date stored read again on each refresh.
pub const REFETCH_DAYS: i64 = 14;
/// Days per report.
pub const CHUNK_DAYS: i64 = 30;
/// The longest wait for one report by default.
pub const DEFAULT_REPORT_TIMEOUT: Duration = Duration::from_secs(600);
/// The first wait before a poll, and the longest one.
pub const POLL_FIRST: Duration = Duration::from_secs(2);
pub const POLL_MOST: Duration = Duration::from_secs(30);
/// The most a report's CSV may hold once unzipped.
pub const MAX_REPORT_BYTES: u64 = 2 << 30;
/// Time between two refreshes.
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);
/// An access token's lifetime when the answer does not say.
pub const DEFAULT_LIFETIME: u64 = 3600;
/// A token is renewed this long before it expires (at most half its life).
pub const RENEW_MARGIN: u64 = 300;
/// The file in [`MicrosoftAdsConfig::secrets_dir`] holding the tokens:
/// `{"access_token", "refresh_token", "renew_at", "expires_at"}` (Unix
/// seconds; without `expires_at`, [`RENEW_MARGIN`] after `renew_at`).
pub const TOKEN_FILE: &str = "microsoftads_tokens";
/// The campaign types asked for one by one.
pub const CAMPAIGN_TYPES: &[&str] = &["Search", "Shopping", "Audience", "PerformanceMax", "Hotel", "App"];

const SERVICE: &str = "Microsoft Advertising";
const POOL: &str = "microsoftads";
const POLICY: HttpPolicy = HttpPolicy::new(SERVICE, POOL)
    .rate_limited(microsoftads_rate_limited)
    .with_message(microsoftads_message);

const TABLES: &[&str] = &["campaigns", "campaign_daily", "keyword_daily"];

const CAMPAIGNS: &[(&str, &str)] = &[
    ("account_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("status", "VARCHAR"),
    ("campaign_type", "VARCHAR"),
    ("budget_type", "VARCHAR"),
    ("daily_budget", "DOUBLE"),
    ("time_zone", "VARCHAR"),
];
const CAMPAIGN_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("account_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("campaign_name", "VARCHAR"),
    ("impressions", "BIGINT"),
    ("clicks", "BIGINT"),
    ("spend", "DOUBLE"),
    ("conversions", "DOUBLE"),
    ("revenue", "DOUBLE"),
    ("currency", "VARCHAR"),
];
const KEYWORD_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("account_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("campaign_name", "VARCHAR"),
    ("ad_group_id", "VARCHAR"),
    ("ad_group_name", "VARCHAR"),
    ("keyword_id", "VARCHAR"),
    ("keyword", "VARCHAR"),
    ("impressions", "BIGINT"),
    ("clicks", "BIGINT"),
    ("spend", "DOUBLE"),
    ("conversions", "DOUBLE"),
    ("revenue", "DOUBLE"),
    ("currency", "VARCHAR"),
];

/// A daily report: its table, request type and report columns, one per
/// table column in the same order.
struct ReportKind {
    table: &'static str,
    request: &'static str,
    columns: &'static [(&'static str, &'static str)],
    report_columns: &'static [&'static str],
}

const CAMPAIGN_REPORT: ReportKind = ReportKind {
    table: "campaign_daily",
    request: "CampaignPerformanceReportRequest",
    columns: CAMPAIGN_DAILY,
    report_columns: &[
        "TimePeriod",
        "AccountId",
        "CampaignId",
        "CampaignName",
        "Impressions",
        "Clicks",
        "Spend",
        "ConversionsQualified",
        "Revenue",
        "CurrencyCode",
    ],
};
const KEYWORD_REPORT: ReportKind = ReportKind {
    table: "keyword_daily",
    request: "KeywordPerformanceReportRequest",
    columns: KEYWORD_DAILY,
    report_columns: &[
        "TimePeriod",
        "AccountId",
        "CampaignId",
        "CampaignName",
        "AdGroupId",
        "AdGroupName",
        "KeywordId",
        "Keyword",
        "Impressions",
        "Clicks",
        "Spend",
        "ConversionsQualified",
        "Revenue",
        "CurrencyCode",
    ],
};

fn columns_of(table: &str) -> &'static [(&'static str, &'static str)] {
    match table {
        "campaigns" => CAMPAIGNS,
        "campaign_daily" => CAMPAIGN_DAILY,
        "keyword_daily" => KEYWORD_DAILY,
        _ => &[],
    }
}

/// The errors of a fault body (`AdApiFaultDetail.Errors`,
/// `ApiFaultDetail.OperationErrors` / `BatchErrors`): code, symbolic code,
/// message.
fn fault_errors(v: &Value) -> Vec<(i64, String, String)> {
    ["Errors", "OperationErrors", "BatchErrors"]
        .iter()
        .flat_map(|key| v[*key].as_array().into_iter().flatten())
        .map(|e| {
            (
                e["Code"].as_i64().unwrap_or(-1),
                e["ErrorCode"].as_str().unwrap_or_default().to_string(),
                e["Message"].as_str().unwrap_or_default().trim().to_string(),
            )
        })
        .collect()
}

/// Whether an answer asks to slow down: HTTP 429, or error code 117
/// (`CallRateExceeded`).
pub fn microsoftads_rate_limited(status: u16, body: &str) -> bool {
    if status == 429 {
        return true;
    }
    serde_json::from_str::<Value>(body).is_ok_and(|v| {
        fault_errors(&v)
            .iter()
            .any(|(code, symbol, _)| *code == 117 || symbol == "CallRateExceeded")
    })
}

/// The message of a failed answer: the first fault error as `message
/// (ErrorCode, code n)`, an OAuth error as `error: description` (its first
/// line), else the platform's message.
pub fn microsoftads_message(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    if let Some(v) = &parsed {
        if let Some((code, symbol, message)) = fault_errors(v).into_iter().next() {
            return match (message.is_empty(), symbol.is_empty()) {
                (false, false) => format!("{message} ({symbol}, code {code})"),
                (true, false) => format!("{symbol} (code {code})"),
                (false, true) => format!("{message} (code {code})"),
                (true, true) => format!("(code {code})"),
            };
        }
        if let Some(error) = v["error"].as_str().filter(|e| !e.trim().is_empty()) {
            let description = v["error_description"]
                .as_str()
                .and_then(|d| d.lines().next())
                .map(str::trim)
                .filter(|d| !d.is_empty());
            return match description {
                Some(d) => format!("{error}: {d}"),
                None => error.to_string(),
            };
        }
    }
    super::http::error_message(body)
}

/// The first day of a daily window: `days` back from `today` without
/// stored data, else [`REFETCH_DAYS`] before the newest date stored; never
/// further back than `days` nor than [`READ_DAYS`].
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

/// The records of a CSV text: quoted fields (`""` a quote, separators and
/// line breaks inside quotes kept), `\r\n` or `\n` between records.
fn csv_records(text: &str) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            ',' => record.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    records
}

/// The data rows of a downloaded report, each by its column name. The
/// report header rows (`"Report Name: …"`, `"Rows: n"`), blank lines and the
/// footer (`"©… Microsoft Corporation…"`) are skipped; the column names are
/// the first row naming `TimePeriod`. A report whose `Rows` disagree with
/// its rows (a cut download) or with a row of another width is an error.
pub fn report_rows(text: &str) -> std::result::Result<Vec<HashMap<String, String>>, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut declared: Option<usize> = None;
    let mut header: Option<Vec<String>> = None;
    let mut rows = Vec::new();
    for record in csv_records(text) {
        if record.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        match &header {
            None => {
                if record.len() == 1 {
                    if let Some(n) = record[0].trim().strip_prefix("Rows:") {
                        declared = n.trim().parse().ok();
                    }
                    continue;
                }
                if record.iter().any(|f| f.trim() == "TimePeriod") {
                    header = Some(record.iter().map(|f| f.trim().to_string()).collect());
                    continue;
                }
                return Err(format!(
                    "{SERVICE}: a report row of {} fields before the column names",
                    record.len()
                ));
            }
            Some(names) => {
                if record.len() == names.len() {
                    rows.push(names.iter().cloned().zip(record).collect());
                } else if record.len() == 1 {
                    // The footer.
                    continue;
                } else {
                    return Err(format!(
                        "{SERVICE}: a report row of {} fields under {} column names",
                        record.len(),
                        names.len()
                    ));
                }
            }
        }
    }
    if header.is_none() {
        return Err(format!("{SERVICE}: a report without column names"));
    }
    if let Some(n) = declared.filter(|n| *n != rows.len()) {
        return Err(format!(
            "{SERVICE}: the report says {n} rows and has {} (an incomplete download)",
            rows.len()
        ));
    }
    Ok(rows)
}

/// A report value as a number: `--` or empty is none, thousands separators
/// (FormatVersion 1.0) are dropped.
pub fn report_number(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() || t == "--" {
        return None;
    }
    t.replace(',', "").parse().ok()
}

/// The text of the one CSV (else the first file) of a zipped report.
pub fn unzip_report(bytes: &[u8]) -> std::result::Result<String, String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("{SERVICE}: the report download is not a zip ({e})"))?;
    if archive.is_empty() {
        return Err(format!("{SERVICE}: the report download holds no file"));
    }
    let index = (0..archive.len())
        .find(|i| {
            archive
                .name_for_index(*i)
                .is_some_and(|n| n.to_ascii_lowercase().ends_with(".csv"))
        })
        .unwrap_or(0);
    let file = archive
        .by_index(index)
        .map_err(|e| format!("{SERVICE}: the report download cannot be read ({e})"))?;
    let mut out = Vec::new();
    file.take(MAX_REPORT_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("{SERVICE}: the report download cannot be unzipped ({e})"))?;
    if out.len() as u64 > MAX_REPORT_BYTES {
        return Err(format!(
            "{SERVICE}: a report of more than {MAX_REPORT_BYTES} bytes"
        ));
    }
    String::from_utf8(out).map_err(|_| format!("{SERVICE}: a report that is not UTF-8"))
}

/// A token as the settings and Microsoft give it: printable, no spaces.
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

/// Text of a string or number; null otherwise.
fn text(v: &Value) -> Value {
    match v {
        Value::String(s) if !s.is_empty() => v.clone(),
        Value::Number(n) => Value::String(n.to_string()),
        _ => Value::Null,
    }
}

fn number(v: &Value) -> Value {
    match v {
        Value::Number(n) => n.as_f64().map(|n| json!(n)).unwrap_or(Value::Null),
        Value::String(s) => report_number(s).map(|n| json!(n)).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// A report value as its column's type; null when empty or unreadable.
fn report_value(text: &str, ty: &str) -> Value {
    match ty {
        "DATE" => NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
            .map(|d| Value::String(d.format("%Y-%m-%d").to_string()))
            .unwrap_or(Value::Null),
        "BIGINT" => report_number(text)
            .map(|n| json!(n.round() as i64))
            .unwrap_or(Value::Null),
        "DOUBLE" => report_number(text).map(|n| json!(n)).unwrap_or(Value::Null),
        _ if text.trim().is_empty() => Value::Null,
        _ => Value::String(text.to_string()),
    }
}

fn date_json(d: NaiveDate) -> Value {
    json!({"Day": d.day(), "Month": d.month(), "Year": d.year()})
}

/// Configuration of the `microsoftads` connector. `Debug` never shows a
/// token or the client secret.
#[derive(Clone)]
pub struct MicrosoftAdsConfig {
    pub driver: DriverConfig,
    pub developer_token: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub refresh_token: String,
    pub customer_id: String,
    /// The accounts, in the order given, without repeats.
    pub account_ids: Vec<String>,
    pub days: u32,
    /// Reporting's and Campaign Management's base URLs and the token
    /// endpoint, without a trailing `/`.
    pub reporting_url: String,
    pub campaign_url: String,
    pub token_url: String,
    pub api_version: String,
    /// The longest wait for one report.
    pub report_timeout: Duration,
    /// The first wait before a poll, and the longest one.
    pub poll_first: Duration,
    pub poll_most: Duration,
    pub cache_dir: PathBuf,
    /// Where the tokens are kept (see [`super::secrets`]).
    pub secrets_dir: PathBuf,
}

impl std::fmt::Debug for MicrosoftAdsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicrosoftAdsConfig")
            .field("client_id", &self.client_id)
            .field("client_secret", &self.client_secret.as_ref().map(|_| "[set]"))
            .field("customer_id", &self.customer_id)
            .field("account_ids", &self.account_ids)
            .field("days", &self.days)
            .field("reporting_url", &self.reporting_url)
            .field("campaign_url", &self.campaign_url)
            .field("token_url", &self.token_url)
            .field("api_version", &self.api_version)
            .field("report_timeout", &self.report_timeout)
            .field("cache_dir", &self.cache_dir)
            .field("secrets_dir", &self.secrets_dir)
            .finish_non_exhaustive()
    }
}

impl MicrosoftAdsConfig {
    /// What identifies the configured credential, its parts as SHA-256: a
    /// rotated refresh token is the same credential.
    pub fn fingerprint(&self) -> String {
        format!(
            "refresh\0{}\0{}\0{}",
            sha256_hex(&self.client_id),
            sha256_hex(&self.refresh_token),
            sha256_hex(&self.developer_token)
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
            if value.as_deref().is_some_and(|t| !token_like(t)) {
                return Err(DriverError::Config(format!(
                    "{var} must be the value alone (no spaces)"
                )));
            }
            Ok(value)
        };
        let required = |var: &str| -> Result<String> {
            token(var)?.ok_or_else(|| DriverError::Config(format!("{SERVICE} needs {var}")))
        };
        let developer_token = required("CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN")?;
        let client_id = required("CUBEJS_DB_MICROSOFTADS_CLIENT_ID")?;
        let client_secret = token("CUBEJS_DB_MICROSOFTADS_CLIENT_SECRET")?;
        let refresh_token = required("CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN")?;
        let id_like = |id: &str| !id.is_empty() && id.len() <= 19 && id.chars().all(|c| c.is_ascii_digit());
        let customer_id = required("CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID")?;
        if !id_like(&customer_id) {
            return Err(DriverError::Config(
                "CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID must be the customer (manager account) id, a number"
                    .to_string(),
            ));
        }
        let mut account_ids = Vec::new();
        let mut seen = HashSet::new();
        for part in read("CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS")?
            .unwrap_or_default()
            .split(',')
        {
            let id = part.trim();
            if id.is_empty() {
                continue;
            }
            if !id_like(id) {
                return Err(DriverError::Config(format!(
                    "CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS: {id} is not an account id (a number)"
                )));
            }
            if seen.insert(id.to_string()) {
                account_ids.push(id.to_string());
            }
        }
        if account_ids.is_empty() {
            return Err(DriverError::Config(format!(
                "{SERVICE} needs CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS (the account ids, comma-separated)"
            )));
        }
        let days = match read("CUBEJS_DB_MICROSOFTADS_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v
                .parse::<u32>()
                .ok()
                .filter(|d| (1..=MAX_DAYS).contains(d))
                .ok_or_else(|| {
                    DriverError::Config(format!(
                        "CUBEJS_DB_MICROSOFTADS_DAYS must be a whole number of days from 1 to \
                         {MAX_DAYS} (daily report data is kept 36 months), not {v}"
                    ))
                })?,
        };
        let report_timeout = match read("CUBEJS_DB_MICROSOFTADS_REPORT_TIMEOUT_SECONDS")? {
            None => DEFAULT_REPORT_TIMEOUT,
            Some(v) => v
                .parse::<u64>()
                .ok()
                .filter(|s| (1..=86_400).contains(s))
                .map(Duration::from_secs)
                .ok_or_else(|| {
                    DriverError::Config(format!(
                        "CUBEJS_DB_MICROSOFTADS_REPORT_TIMEOUT_SECONDS must be a whole number of \
                         seconds from 1 to 86400, not {v}"
                    ))
                })?,
        };
        let url = |v: Option<String>| v.map(|u| u.trim_end_matches('/').to_string());
        let api_url = url(read("CUBEJS_DB_MICROSOFTADS_API_URL")?);
        let reporting_url = url(read("CUBEJS_DB_MICROSOFTADS_REPORTING_URL")?)
            .or_else(|| api_url.clone())
            .unwrap_or_else(|| DEFAULT_REPORTING_URL.to_string());
        let campaign_url = url(read("CUBEJS_DB_MICROSOFTADS_CAMPAIGN_URL")?)
            .or_else(|| api_url.clone())
            .unwrap_or_else(|| DEFAULT_CAMPAIGN_URL.to_string());
        let token_url = url(read("CUBEJS_DB_MICROSOFTADS_TOKEN_URL")?)
            .unwrap_or_else(|| DEFAULT_TOKEN_URL.to_string());
        let api_version = read("CUBEJS_DB_MICROSOFTADS_API_VERSION")?
            .unwrap_or_else(|| DEFAULT_API_VERSION.to_string());
        if !api_version.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(DriverError::Config(format!(
                "CUBEJS_DB_MICROSOFTADS_API_VERSION must be a version such as v13, not {api_version}"
            )));
        }
        let mut config = Self {
            driver,
            developer_token,
            client_id,
            client_secret,
            refresh_token,
            customer_id,
            account_ids,
            days,
            reporting_url,
            campaign_url,
            token_url,
            api_version,
            report_timeout,
            poll_first: POLL_FIRST,
            poll_most: POLL_MOST,
            cache_dir: PathBuf::new(),
            secrets_dir: PathBuf::new(),
        };
        let mut sorted = config.account_ids.clone();
        sorted.sort();
        // The credential only as SHA-256: another credential is never
        // served this connection's files nor its kept tokens.
        config.cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "microsoftads\0{}\0{}\0{}\0{}\0{}\0{}",
                config.reporting_url,
                config.campaign_url,
                config.token_url,
                config.customer_id,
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
    /// sent (a call with it would be refused as expired, which reads as a
    /// refusal of the credential).
    expires_at: u64,
    /// A renewal was tried and failed in this refresh: not tried again
    /// until the next.
    tried: bool,
}

/// One renewal at a time per connection (its secrets directory) in the
/// process: a second driver of the same settings waits, then reads what
/// the first one kept.
static RENEWALS: std::sync::LazyLock<
    std::sync::Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
> = std::sync::LazyLock::new(Default::default);

fn renewal_lock(dir: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let key = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    super::lock(&RENEWALS).entry(key).or_default().clone()
}

/// A failed call: a message safe to show.
#[derive(Debug)]
struct Fail {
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

/// Whether a refused call says the access token is no longer good: 401,
/// or codes 105 (`InvalidCredentials`) and 109
/// (`AuthenticationTokenExpired`).
fn token_refused(e: &ApiError) -> bool {
    e.status == Some(401)
        || e.body
            .as_ref()
            .is_some_and(|b| fault_errors(b).iter().any(|(code, _, _)| matches!(code, 105 | 109)))
}

/// The Microsoft Advertising API v13 as an [`ApiSource`].
pub struct MicrosoftAdsSource {
    config: MicrosoftAdsConfig,
    http: ApiHttp,
    token: tokio::sync::Mutex<TokenState>,
    /// Every token issued to or kept by this connection, redacted from
    /// messages.
    issued: std::sync::Mutex<Vec<String>>,
    /// Why the last renewal failed (redacted).
    renewal_error: std::sync::Mutex<Option<String>>,
    today: std::sync::Mutex<Option<NaiveDate>>,
    now: std::sync::Mutex<Option<u64>>,
}

impl std::fmt::Debug for MicrosoftAdsSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicrosoftAdsSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl MicrosoftAdsSource {
    pub fn new(config: MicrosoftAdsConfig) -> Self {
        let http = ApiHttp::new(POLICY, &config.cache_dir);
        Self {
            config,
            http,
            token: tokio::sync::Mutex::new(TokenState::default()),
            issued: std::sync::Mutex::new(Vec::new()),
            renewal_error: std::sync::Mutex::new(None),
            today: std::sync::Mutex::new(None),
            now: std::sync::Mutex::new(None),
        }
    }

    pub fn microsoftads_config(&self) -> &MicrosoftAdsConfig {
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

    fn reporting(&self, operation: &str) -> String {
        format!(
            "{}/Reporting/{}/GenerateReport/{operation}",
            self.config.reporting_url, self.config.api_version
        )
    }

    fn campaigns_url(&self) -> String {
        format!(
            "{}/CampaignManagement/{}/Campaigns/QueryByAccountId",
            self.config.campaign_url, self.config.api_version
        )
    }

    /// `text` without any of this connection's secrets.
    fn redact(&self, text: &str) -> String {
        let issued = super::lock(&self.issued);
        let mut secrets: Vec<&str> = issued.iter().map(String::as_str).collect();
        secrets.push(&self.config.refresh_token);
        secrets.push(&self.config.developer_token);
        if let Some(secret) = &self.config.client_secret {
            secrets.push(secret);
        }
        // The longest first, so a secret inside another goes with it.
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let mut out = text.to_string();
        for secret in secrets.iter().filter(|s| s.len() >= 4) {
            out = out.replace(secret, "[redacted]");
        }
        out
    }

    fn fail(&self, e: ApiError) -> Fail {
        Fail {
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
    /// refresh token, when to renew and when the access token expires.
    fn read_kept(&self) -> Option<(String, String, u64, u64)> {
        let kept = super::secrets::read(&self.config.secrets_dir, TOKEN_FILE)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())?;
        let field = |name: &str| {
            kept[name]
                .as_str()
                .filter(|t| token_like(t))
                .map(str::to_string)
        };
        let renew_at = kept["renew_at"].as_u64()?;
        let expires_at = kept["expires_at"]
            .as_u64()
            .unwrap_or_else(|| renew_at.saturating_add(RENEW_MARGIN));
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
        if !self.adopt_kept(state) {
            state.access = None;
            state.refresh = Some(self.config.refresh_token.clone());
            state.renew_at = 0;
            state.expires_at = 0;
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

    /// The token request with `sent`: the access token, its lifetime and
    /// the new refresh token, when given.
    async fn renew(&self, sent: &str) -> std::result::Result<(String, u64, Option<String>), String> {
        let mut form = vec![
            ("client_id", self.config.client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", sent),
            ("scope", SCOPE),
        ];
        if let Some(secret) = &self.config.client_secret {
            form.push(("client_secret", secret));
        }
        let request = self.http.client().post(&self.config.token_url).form(&form);
        let answer = self
            .http
            .send_json(request, Auth::None)
            .await
            .map_err(|e| self.redact(&e.message))?;
        let access = answer["access_token"]
            .as_str()
            .map(str::trim)
            .filter(|t| token_like(t))
            .map(str::to_string)
            .ok_or_else(|| format!("{SERVICE}: an unexpected answer to the token request"))?;
        let lifetime = match &answer["expires_in"] {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
        .filter(|s| *s > 0)
        .unwrap_or(DEFAULT_LIFETIME);
        let refresh = answer["refresh_token"]
            .as_str()
            .map(str::trim)
            .filter(|t| token_like(t))
            .map(str::to_string);
        Ok((access, lifetime, refresh))
    }

    /// Uses and keeps a renewal's tokens.
    fn apply(&self, state: &mut TokenState, now: u64, sent: &str, renewed: (String, u64, Option<String>)) {
        let (access, lifetime, refresh) = renewed;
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
        state.access = Some(access);
        state.refresh = Some(refresh.unwrap_or_else(|| sent.to_string()));
        state.renew_at = now.saturating_add(lifetime.saturating_sub(RENEW_MARGIN).max(lifetime / 2));
        state.expires_at = now.saturating_add(lifetime);
        *super::lock(&self.renewal_error) = None;
        self.keep(state);
    }

    /// Renews `state`'s tokens (tried once per refresh when it fails),
    /// under the connection's renewal lock: the kept tokens are read first
    /// (another driver may have renewed, and the refresh token it sent is
    /// then spent) and again after a refusal. Whether `state` has a usable
    /// access token renewed or read.
    async fn renew_state(&self, state: &mut TokenState, now: u64, force: bool) -> bool {
        if state.tried {
            return false;
        }
        let lock = renewal_lock(&self.config.secrets_dir);
        let _one_at_a_time = lock.lock().await;
        let before = state.access.clone();
        if self.adopt_kept(state)
            && state.access.is_some()
            && (now < state.renew_at && (!force || state.access != before))
        {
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
        // again. A fresher access token is used (whether or not the refresh
        // token rotated); a rotated refresh token is renewed from when due.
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
                return Err(Fail { message: error });
            }
        }
        state.access.clone().ok_or_else(|| Fail {
            message: self
                .last_renewal_error()
                .unwrap_or_else(|| format!("{SERVICE}: no access token")),
        })
    }

    /// An access token refused as expired: renewed, unless another call
    /// did already; `None` when there is no other.
    async fn renew_refused(&self, sent: &str) -> Option<String> {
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

    /// `POST url` with `body` about `account`: the access token, developer
    /// token, customer and account in headers. One refused as expired is
    /// renewed and the call made again.
    async fn call(&self, url: &str, account: &str, body: &Value) -> std::result::Result<Value, Fail> {
        let token = self.access_token().await?;
        match self.post(url, account, body, &token).await {
            Err(e) if token_refused(&e) => match self.renew_refused(&token).await {
                Some(new) if new != token => self
                    .post(url, account, body, &new)
                    .await
                    .map_err(|e| self.fail(e)),
                // The token was refused as expired and could not be
                // renewed: why it could not is the answer, not the refusal
                // of a token known to be spent.
                _ => Err(match self.last_renewal_error() {
                    Some(error) => Fail { message: error },
                    None => self.fail(e),
                }),
            },
            answer => answer.map_err(|e| self.fail(e)),
        }
    }

    async fn post(
        &self,
        url: &str,
        account: &str,
        body: &Value,
        token: &str,
    ) -> std::result::Result<Value, ApiError> {
        let request = self
            .http
            .client()
            .post(url)
            .json(body)
            .header("DeveloperToken", &self.config.developer_token)
            .header("CustomerId", &self.config.customer_id)
            .header("CustomerAccountId", account);
        self.http.send_json(request, Auth::Bearer(token)).await
    }

    /// `GetCampaignsByAccountId` of `account`, of `kind` (Search when
    /// `None`).
    async fn campaigns(
        &self,
        account: &str,
        kind: Option<&str>,
    ) -> std::result::Result<Vec<Value>, Fail> {
        let mut body = json!({"AccountId": account});
        if let Some(kind) = kind {
            body["CampaignType"] = json!(kind);
        }
        let answer = self.call(&self.campaigns_url(), account, &body).await?;
        match &answer["Campaigns"] {
            Value::Array(list) => Ok(list.clone()),
            Value::Null if answer.get("Campaigns").is_some() => Ok(Vec::new()),
            _ => Err(Fail {
                message: format!("{SERVICE}: an unexpected answer to GetCampaignsByAccountId"),
            }),
        }
    }

    async fn campaign_rows(&self, account: &str) -> std::result::Result<Vec<Vec<Value>>, Fail> {
        let mut ids = HashSet::new();
        let mut rows = Vec::new();
        for kind in CAMPAIGN_TYPES {
            for c in self.campaigns(account, Some(kind)).await? {
                let id = text(&c["Id"]);
                let Some(key) = id.as_str().map(str::to_string) else {
                    continue;
                };
                if !ids.insert(key) {
                    continue;
                }
                let campaign_type = match text(&c["CampaignType"]) {
                    Value::Null => json!(kind),
                    t => t,
                };
                rows.push(vec![
                    Value::String(account.to_string()),
                    id,
                    text(&c["Name"]),
                    text(&c["Status"]),
                    campaign_type,
                    text(&c["BudgetType"]),
                    number(&c["DailyBudget"]),
                    text(&c["TimeZone"]),
                ]);
            }
        }
        Ok(rows)
    }

    /// Submits `kind`'s report of `account` for `start..=end`, polls until
    /// it is ready (at most [`MicrosoftAdsConfig::report_timeout`]) and
    /// reads its rows.
    async fn report(
        &self,
        kind: &ReportKind,
        account: &str,
        start: NaiveDate,
        end: NaiveDate,
    ) -> std::result::Result<Vec<Vec<Value>>, Fail> {
        let request = json!({"ReportRequest": {
            "Type": kind.request,
            "ExcludeColumnHeaders": false,
            "ExcludeReportFooter": true,
            "ExcludeReportHeader": true,
            "Format": "Csv",
            "FormatVersion": "2.0",
            "ReportName": format!("cube {}", kind.table),
            "ReturnOnlyCompleteData": false,
            "Aggregation": "Daily",
            "Columns": kind.report_columns,
            "Scope": {"AccountIds": [account]},
            "Time": {
                "CustomDateRangeStart": date_json(start),
                "CustomDateRangeEnd": date_json(end),
            },
        }});
        let submitted = self.call(&self.reporting("Submit"), account, &request).await?;
        let Some(id) = submitted["ReportRequestId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_string)
        else {
            return Err(Fail {
                message: format!("{SERVICE}: an unexpected answer to SubmitGenerateReport"),
            });
        };
        let started = tokio::time::Instant::now();
        let limit = self.config.report_timeout;
        let mut wait = self.config.poll_first;
        let url = loop {
            tokio::time::sleep(wait.min(limit.saturating_sub(started.elapsed()))).await;
            let polled = self
                .call(&self.reporting("Poll"), account, &json!({"ReportRequestId": id}))
                .await?;
            let status = &polled["ReportRequestStatus"];
            match status["Status"].as_str() {
                Some("Success") => break status["ReportDownloadUrl"].as_str().map(str::to_string),
                Some("Pending") => {}
                other => {
                    return Err(Fail {
                        message: format!(
                            "{SERVICE}: the {} report of account {account} ended in {}",
                            kind.table,
                            other.unwrap_or("an unknown status")
                        ),
                    })
                }
            }
            if started.elapsed() >= limit {
                return Err(Fail {
                    message: format!(
                        "{SERVICE}: the {} report of account {account} was not ready within {} s",
                        kind.table,
                        limit.as_secs_f64().ceil()
                    ),
                });
            }
            wait = (wait * 2).min(self.config.poll_most);
        };
        // No link: no data for the request.
        let Some(url) = url.filter(|u| !u.trim().is_empty()) else {
            return Ok(Vec::new());
        };
        let bytes = self.http.get_bytes(&url).await.map_err(|e| self.fail(e))?;
        let bad = |message: String| Fail {
            message,
        };
        let csv = unzip_report(&bytes).map_err(bad)?;
        let mut rows = Vec::new();
        for record in report_rows(&csv).map_err(bad)? {
            let row: Vec<Value> = kind
                .columns
                .iter()
                .zip(kind.report_columns)
                .map(|((_, ty), column)| {
                    report_value(record.get(*column).map(String::as_str).unwrap_or(""), ty)
                })
                .collect();
            // Another account's or day's row, or one without a date, is no
            // row of this chunk.
            let in_range = row[0]
                .as_str()
                .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
                .is_some_and(|d| d >= start && d <= end);
            let ours = row[1].as_str().is_none_or(|a| a == account);
            if in_range && ours {
                let mut row = row;
                row[1] = Value::String(account.to_string());
                rows.push(row);
            }
        }
        Ok(rows)
    }

    /// `kind`'s table of `account` from its window to today, chunk by
    /// chunk.
    async fn fetch_report(&self, kind: &ReportKind, account: &str, store: &TableStore) -> Result<()> {
        let newest = store.max_date_by(kind.table, "date", "account_id").await?;
        let today = self.today();
        let from = first_day(today, self.config.days, newest.get(account).copied());
        for (start, end) in date_chunks(from, today) {
            let rows = self.report(kind, account, start, end).await?;
            store
                .replace_range(
                    kind.table,
                    "account_id",
                    account,
                    "date",
                    start,
                    end,
                    kind.columns,
                    rows,
                )
                .await?;
        }
        Ok(())
    }
}

#[async_trait]
impl ApiSource for MicrosoftAdsSource {
    fn schema(&self) -> &'static str {
        "microsoftads"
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

    /// The store's account. A failure keeps the table's previous rows (a
    /// daily table: those of the chunks not stored).
    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let Some(account) = store.entity().map(str::to_string) else {
            return Ok(());
        };
        match table {
            "campaigns" => {
                let rows = self.campaign_rows(&account).await?;
                store.write("campaigns", CAMPAIGNS, rows).await
            }
            "campaign_daily" => self.fetch_report(&CAMPAIGN_REPORT, &account, store).await,
            "keyword_daily" => self.fetch_report(&KEYWORD_REPORT, &account, store).await,
            _ => Err(DriverError::Config(format!("{SERVICE} has no table {table}"))),
        }
    }

    /// The first account's check.
    async fn probe(&self) -> Result<()> {
        match self.config.account_ids.first() {
            Some(account) => self.verify_entity(account).await,
            None => Err(DriverError::Config(format!(
                "{SERVICE} needs CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS"
            ))),
        }
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The configured accounts.
    fn entities(&self) -> Vec<String> {
        self.config.account_ids.clone()
    }

    /// `GetCampaignsByAccountId` of the account (its Search campaigns).
    async fn verify_entity(&self, entity: &str) -> Result<()> {
        self.campaigns(entity, None).await.map(drop).map_err(Into::into)
    }

    /// A renewal that failed is tried again in the next refresh.
    fn begin_refresh(&self) {
        if let Ok(mut state) = self.token.try_lock() {
            state.tried = false;
        }
    }

    /// HTTP 401/403, codes 105 (`InvalidCredentials`), 106
    /// (`UserIsNotAuthorized`), 109 (`AuthenticationTokenExpired`) and 1102
    /// (`CampaignServiceInvalidAccountId`), and a refresh token or app the
    /// identity platform refuses; never a rate limit.
    fn denies_access(&self, error: &DriverError) -> bool {
        let message = error.to_string();
        if super::says_limited(&message) {
            return false;
        }
        super::http_denied(&message)
            || ["code 105)", "code 106)", "code 109)", "code 1102)"]
                .iter()
                .any(|code| message.contains(code))
            || ["invalid_grant", "invalid_client", "unauthorized_client"]
                .iter()
                .any(|e| message.contains(&format!("): {e}")))
    }

    /// The configured credential (as SHA-256): a rotated refresh token is
    /// the same credential.
    fn credential_fingerprint(&self, _entity: &str) -> String {
        self.config.fingerprint()
    }

    fn entity_scope(&self, _entity: &str) -> String {
        format!("{}\0{}", self.config.reporting_url, self.config.campaign_url)
    }
}

#[cfg(test)]
#[path = "microsoftads_tests.rs"]
mod tests;
