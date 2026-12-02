//! Threads (`CUBEJS_DB_TYPE=threads`): one Threads profile, its daily
//! insights and its posts, from the Threads API (`graph.threads.net`), as
//! tables of the `threads` schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `profile` | user_id, username, name, followers_count | snapshot |
//! | `user_daily` | date, user_id, views, likes, replies, reposts, quotes | per date range |
//! | `posts` | user_id, id, timestamp, media_type, text, permalink, views, likes, replies, reposts, quotes, shares | snapshot |
//!
//! The entity is the Threads user the token belongs to: the configured
//! `CUBEJS_DB_THREADS_USER_ID`, else the one `/me` answers, found again at
//! each refresh. Its check is `/{user-id}?fields=id` with the token, which
//! must answer that id.
//!
//! - `profile` comes from `/{user-id}?fields=id,username,name` and
//!   `threads_insights` `followers_count`.
//! - `user_daily`: `views` is a time series of `threads_insights` (each
//!   value's `end_time` is the end of its day, as in the Graph API); likes,
//!   replies, reposts and quotes are totals over `since`..`until`, so each
//!   day is asked on its own (`since` = the day's midnight UTC, `until` =
//!   the next midnight). A day the API answers nothing for has no row.
//!   Threads serves insights from 2024-04-13 (Unix 1712991600): nothing
//!   earlier is asked. Read `days` days back the first time, up to
//!   yesterday; then from the newest date stored minus [`REFETCH_DAYS`],
//!   [`CHUNK_DAYS`] days per chunk, each chunk replacing the user's rows of
//!   its dates whole.
//! - `posts`: `/{user-id}/threads` created in the last `days` days, paged
//!   by `paging.cursors.after`, each with its `/{media-id}/insights`
//!   (lifetime values), replaced whole.
//!
//! A metric Threads refuses (error code 100) is left out of the rest of the
//! refresh with one warning; its column is null. Rate limits (Graph codes
//! 4, 17, 32, 613, HTTP 429) are retried and marked.
//!
//! # The token
//!
//! A long-lived token lives 60 days and is renewed by
//! `GET /refresh_access_token?grant_type=th_refresh_token` (it must be at
//! least a day old and not expired). Its age is not known when it is
//! pasted, so a token seen for the first time is renewed at once; then
//! again once half of the lifetime the renewal gave (`expires_in`) has
//! passed, and whenever a call refuses it as invalid or expired (code
//! 190), unless a newer token was kept meanwhile (by another driver or
//! process of the connection), which is then taken instead. A renewal that fails (a token less than a day old, an outage)
//! keeps the token in use, is logged, and is tried again on the next
//! refresh. The renewed token and when to renew it next are kept in
//! `<cache root>/.secrets/<this connection>/` ([`super::secrets`], 0600),
//! outside every directory DuckDB may read, and read back after a restart;
//! the cache identity (and so the secrets directory) stays the configured
//! token's.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_THREADS_ACCESS_TOKEN` | | a long-lived Threads user token |
//! | `CUBEJS_DB_THREADS_USER_ID` | the token's user | the Threads user id |
//! | `CUBEJS_DB_THREADS_DAYS` | `90` | 1 to 730 |
//! | `CUBEJS_DB_THREADS_API_URL` | `https://graph.threads.net` | |
//! | `CUBEJS_DB_THREADS_API_VERSION` | `v1.0` | |
//!
//! The token goes in the `Authorization: Bearer` header, except in the
//! renewal, where Threads takes it only in the query; no URL reaches a
//! message or a log line, and a token echoed in an error is redacted.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use serde_json::{json, Value};

use super::http::{ApiError, ApiHttp, Auth, HttpPolicy};
use super::meta::{
    date_chunks, error_code, insight_date, meta_denied, meta_message, meta_rate_limited,
    number, parse_days, parse_version, reader, redact, text, timestamp, token_fingerprint,
    unix_day, Graph,
};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_API_URL: &str = "https://graph.threads.net";
pub const DEFAULT_API_VERSION: &str = "v1.0";
pub const DEFAULT_DAYS: u32 = 90;
pub const MAX_DAYS: u32 = 730;
/// Days before the newest date stored read again on each refresh.
pub const REFETCH_DAYS: i64 = 7;
/// Days of `user_daily` fetched and stored at a time.
pub const CHUNK_DAYS: i64 = 30;
/// Posts asked per page.
pub const DEFAULT_PAGE_SIZE: usize = 100;
/// Pages read at most for one listing.
const MAX_PAGES: usize = 10_000;
/// Time between two refreshes.
pub const REFRESH_TTL: Duration = Duration::from_secs(6 * 3600);
/// A renewed token's lifetime when the renewal does not say (60 days); it
/// is renewed again when half of its lifetime has passed.
pub const DEFAULT_LIFETIME: Duration = Duration::from_secs(60 * 86_400);
/// The first instant Threads serves insights for (2024-04-13).
pub const EARLIEST_INSIGHTS: i64 = 1_712_991_600;
/// The file in [`ThreadsConfig::secrets_dir`] holding the newest token and
/// when to renew it (`{"access_token": …, "renew_at": <Unix seconds>}`).
pub const TOKEN_FILE: &str = "threads_access_token";

const SERVICE: &str = "Threads";
const POOL: &str = "threads";
const POLICY: HttpPolicy = HttpPolicy::new(SERVICE, POOL)
    .rate_limited(meta_rate_limited)
    .with_message(meta_message);

/// `user_daily`'s metrics that are totals of a range: asked one day at a
/// time.
const DAILY_TOTALS: &[&str] = &["likes", "replies", "reposts", "quotes"];
const DAILY_METRICS: &[&str] = &["views", "likes", "replies", "reposts", "quotes"];
const POST_METRICS: &[&str] = &["views", "likes", "replies", "reposts", "quotes", "shares"];
const POST_FIELDS: &str = "id,timestamp,media_type,text,permalink";

const TABLES: &[&str] = &["profile", "user_daily", "posts"];

const PROFILE: &[(&str, &str)] = &[
    ("user_id", "VARCHAR"),
    ("username", "VARCHAR"),
    ("name", "VARCHAR"),
    ("followers_count", "BIGINT"),
];
const USER_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("user_id", "VARCHAR"),
    ("views", "BIGINT"),
    ("likes", "BIGINT"),
    ("replies", "BIGINT"),
    ("reposts", "BIGINT"),
    ("quotes", "BIGINT"),
];
const POSTS: &[(&str, &str)] = &[
    ("user_id", "VARCHAR"),
    ("id", "VARCHAR"),
    ("timestamp", "TIMESTAMP"),
    ("media_type", "VARCHAR"),
    ("text", "VARCHAR"),
    ("permalink", "VARCHAR"),
    ("views", "BIGINT"),
    ("likes", "BIGINT"),
    ("replies", "BIGINT"),
    ("reposts", "BIGINT"),
    ("quotes", "BIGINT"),
    ("shares", "BIGINT"),
];

fn columns_of(table: &str) -> &'static [(&'static str, &'static str)] {
    match table {
        "profile" => PROFILE,
        "user_daily" => USER_DAILY,
        "posts" => POSTS,
        _ => &[],
    }
}

/// The first day of a daily window: `days` back from `today` without
/// stored data, else [`REFETCH_DAYS`] before the newest date stored; never
/// further back than `days`, nor than the first day Threads serves.
pub fn first_day(today: NaiveDate, days: u32, newest: Option<NaiveDate>) -> NaiveDate {
    let earliest = chrono::DateTime::from_timestamp(EARLIEST_INSIGHTS, 0)
        .map(|t| t.date_naive())
        .unwrap_or(today);
    super::meta::window_start(today, days, newest, REFETCH_DAYS).max(earliest)
}

/// A `since` of the insights: `day`'s midnight UTC, not before
/// [`EARLIEST_INSIGHTS`].
fn since_of(day: NaiveDate) -> String {
    let t = unix_day(day).parse::<i64>().unwrap_or(EARLIEST_INSIGHTS);
    t.max(EARLIEST_INSIGHTS).to_string()
}

/// A token as the settings and Threads give it: printable, no spaces.
fn token_like(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c.is_ascii_graphic())
}

/// Configuration of the `threads` connector. `Debug` never shows the
/// token.
#[derive(Clone)]
pub struct ThreadsConfig {
    pub driver: DriverConfig,
    pub access_token: String,
    /// The configured user; `None`: the token's (`/me`).
    pub user_id: Option<String>,
    pub days: u32,
    /// The API's base URL, without a trailing `/`.
    pub api_url: String,
    pub api_version: String,
    /// Posts per page.
    pub page_size: usize,
    pub cache_dir: PathBuf,
    /// Where the renewed token is kept (see [`super::secrets`]).
    pub secrets_dir: PathBuf,
}

impl std::fmt::Debug for ThreadsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadsConfig")
            .field("user_id", &self.user_id)
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("api_version", &self.api_version)
            .field("page_size", &self.page_size)
            .field("cache_dir", &self.cache_dir)
            .field("secrets_dir", &self.secrets_dir)
            .finish_non_exhaustive()
    }
}

impl ThreadsConfig {
    /// Reads the settings of `driver`'s data source from `env`.
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader(&driver, env);
        let access_token = read("CUBEJS_DB_THREADS_ACCESS_TOKEN")?.ok_or_else(|| {
            DriverError::Config(
                "Threads needs CUBEJS_DB_THREADS_ACCESS_TOKEN (a long-lived Threads user token)"
                    .to_string(),
            )
        })?;
        if !token_like(&access_token) {
            return Err(DriverError::Config(
                "CUBEJS_DB_THREADS_ACCESS_TOKEN must be the token alone (no spaces)".to_string(),
            ));
        }
        let user_id = read("CUBEJS_DB_THREADS_USER_ID")?;
        if let Some(id) = &user_id {
            if !id.chars().all(|c| c.is_ascii_digit()) {
                return Err(DriverError::Config(format!(
                    "CUBEJS_DB_THREADS_USER_ID: {id} is not a Threads user id (a number)"
                )));
            }
        }
        let days = parse_days(
            "CUBEJS_DB_THREADS_DAYS",
            read("CUBEJS_DB_THREADS_DAYS")?.as_deref(),
            DEFAULT_DAYS,
            MAX_DAYS,
        )?;
        let api_url = read("CUBEJS_DB_THREADS_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let api_version = parse_version(
            "CUBEJS_DB_THREADS_API_VERSION",
            Some(
                read("CUBEJS_DB_THREADS_API_VERSION")?
                    .as_deref()
                    .unwrap_or(DEFAULT_API_VERSION),
            ),
        )?;
        // The token only as SHA-256: another token is never served this
        // connection's files nor its renewed token.
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "threads\0{api_url}\0{api_version}\0{}\0{}",
                user_id.as_deref().unwrap_or_default(),
                token_fingerprint(&access_token)
            ),
        );
        let secrets_dir = super::secrets::secrets_dir_of(&cache_dir);
        Ok(Self {
            driver,
            access_token,
            user_id,
            days,
            api_url,
            api_version,
            page_size: DEFAULT_PAGE_SIZE,
            cache_dir,
            secrets_dir,
        })
    }
}

/// The token in use and when to renew it.
#[derive(Default)]
struct TokenState {
    /// `None` until first read (the kept one, else the configured one).
    current: Option<String>,
    /// Unix seconds; 0 (at once) for a token seen for the first time.
    renew_at: u64,
    /// A renewal was tried and failed in this refresh: not tried again
    /// until the next.
    tried: bool,
}

/// The Threads API as an [`ApiSource`].
pub struct ThreadsSource {
    config: ThreadsConfig,
    graph: Graph,
    /// For the renewal, which has no version in its path.
    http: ApiHttp,
    token: tokio::sync::Mutex<TokenState>,
    /// Every token issued to this connection, redacted from messages.
    issued: std::sync::Mutex<Vec<String>>,
    /// The metrics refused in this refresh (each warned once).
    warned: std::sync::Mutex<HashSet<&'static str>>,
    /// Why the last renewal failed (redacted).
    renewal_error: std::sync::Mutex<Option<String>>,
    today: std::sync::Mutex<Option<NaiveDate>>,
    now: std::sync::Mutex<Option<u64>>,
}

impl std::fmt::Debug for ThreadsSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadsSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

fn connection_error(message: String) -> DriverError {
    DriverError::Connection {
        pool_name: POOL.to_string(),
        message,
    }
}

/// The `data` array of a Graph answer.
fn data_of(mut v: Value) -> Vec<Value> {
    match v.get_mut("data").map(Value::take) {
        Some(Value::Array(data)) => data,
        _ => Vec::new(),
    }
}

/// An insight entry's single value: `total_value.value`, else the first
/// of `values`.
fn single_value(entry: &Value) -> Value {
    match number(&entry["total_value"]["value"]) {
        Value::Null => number(&entry["values"][0]["value"]),
        v => v,
    }
}

impl ThreadsSource {
    pub fn new(config: ThreadsConfig) -> Self {
        let graph = Graph::new(POLICY, &config.cache_dir, &config.api_url, &config.api_version);
        let http = ApiHttp::new(POLICY, &config.cache_dir);
        Self {
            config,
            graph,
            http,
            token: tokio::sync::Mutex::new(TokenState::default()),
            issued: std::sync::Mutex::new(Vec::new()),
            warned: std::sync::Mutex::new(HashSet::new()),
            renewal_error: std::sync::Mutex::new(None),
            today: std::sync::Mutex::new(None),
            now: std::sync::Mutex::new(None),
        }
    }

    pub fn threads_config(&self) -> &ThreadsConfig {
        &self.config
    }

    /// The day the windows end at (tests); UTC today when `None`.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *super::lock(&self.today) = day;
    }

    /// The clock of the token's age (tests); the system's when `None`.
    pub fn set_now(&self, now: Option<u64>) {
        *super::lock(&self.now) = now;
    }

    /// The metrics refused in this refresh, sorted.
    pub fn warned_metrics(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = super::lock(&self.warned).iter().copied().collect();
        out.sort();
        out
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

    /// `text` without this connection's tokens.
    fn redact(&self, text: &str) -> String {
        let issued = super::lock(&self.issued);
        let mut secrets: Vec<&str> = vec![&self.config.access_token];
        secrets.extend(issued.iter().map(String::as_str));
        redact(text, &secrets)
    }

    fn redacted(&self, mut e: ApiError) -> ApiError {
        e.message = self.redact(&e.message);
        e
    }

    /// Reads the kept token and when to renew it, once; without one, the
    /// configured token, due at once (its age is not known).
    fn load(&self, state: &mut TokenState) {
        if state.current.is_some() {
            return;
        }
        match self.read_kept() {
            Some((token, renew_at)) => {
                super::lock(&self.issued).push(token.clone());
                state.current = Some(token);
                state.renew_at = renew_at;
            }
            None => {
                state.current = Some(self.config.access_token.clone());
                state.renew_at = 0;
            }
        }
    }

    /// The kept token and when to renew it, when the file holds a sound
    /// record.
    fn read_kept(&self) -> Option<(String, u64)> {
        let kept = super::secrets::read(&self.config.secrets_dir, TOKEN_FILE)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())?;
        let token = kept["access_token"]
            .as_str()
            .filter(|t| token_like(t))
            .map(str::to_string)?;
        Some((token, kept["renew_at"].as_u64()?))
    }

    fn keep(&self, record: &Value) {
        if let Err(e) =
            super::secrets::persist(&self.config.secrets_dir, TOKEN_FILE, &record.to_string())
        {
            log::warn!(
                "{SERVICE}: the token's state could not be saved ({}); it holds until the \
                 server restarts",
                e.kind()
            );
        }
    }

    /// `GET /refresh_access_token` of `sent`: the new token and its
    /// lifetime in seconds, when given.
    async fn renew(&self, sent: &str) -> std::result::Result<(String, Option<u64>), String> {
        let answer = self
            .http
            .get_json(
                &format!("{}/refresh_access_token", self.config.api_url),
                &[("grant_type", "th_refresh_token"), ("access_token", sent)],
                Auth::None,
            )
            .await
            .map_err(|e| self.redact(&e.message))?;
        let token = answer["access_token"]
            .as_str()
            .map(str::trim)
            .filter(|t| token_like(t))
            .map(str::to_string)
            .ok_or_else(|| format!("{SERVICE}: an unexpected answer to the token renewal"))?;
        let lifetime = match &answer["expires_in"] {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
        .filter(|l| *l > 0);
        Ok((token, lifetime))
    }

    /// Renews `state`'s token (tried once per refresh when it fails); the
    /// new one is used from now on and kept.
    async fn renew_state(&self, state: &mut TokenState, now: u64) -> bool {
        if state.tried {
            return false;
        }
        let Some(sent) = state.current.clone() else {
            return false;
        };
        match self.renew(&sent).await {
            Ok((token, lifetime)) => {
                super::lock(&self.issued).push(token.clone());
                let lifetime = lifetime.unwrap_or(DEFAULT_LIFETIME.as_secs());
                state.current = Some(token.clone());
                state.renew_at = now.saturating_add(lifetime / 2);
                *super::lock(&self.renewal_error) = None;
                self.keep(&json!({ "access_token": token, "renew_at": state.renew_at }));
                log::info!("{SERVICE}: the access token was renewed; the new one is kept");
                true
            }
            Err(e) => {
                state.tried = true;
                log::warn!(
                    "{SERVICE}: the access token could not be renewed, it is used as it is and \
                     the renewal is tried again on the next refresh: {e}"
                );
                *super::lock(&self.renewal_error) = Some(e);
                false
            }
        }
    }

    /// The token to send: renewed first when it is due.
    async fn token(&self) -> String {
        let now = self.now();
        let mut state = self.token.lock().await;
        self.load(&mut state);
        if now >= state.renew_at {
            self.renew_state(&mut state, now).await;
        }
        state.current.clone().unwrap_or_default()
    }

    /// A token refused as invalid or expired (code 190): another one kept
    /// meanwhile (by another driver or process of this connection) is
    /// taken, else it is renewed, unless another call did already; `None`
    /// when there is no other.
    async fn renew_refused(&self, sent: &str) -> Option<String> {
        let now = self.now();
        let mut state = self.token.lock().await;
        self.load(&mut state);
        if state.current.as_deref() != Some(sent) {
            return state.current.clone();
        }
        if let Some((kept, renew_at)) = self.read_kept().filter(|(t, _)| t != sent) {
            log::info!("{SERVICE}: the access token was refused; a newer kept one is used");
            super::lock(&self.issued).push(kept.clone());
            state.current = Some(kept);
            state.renew_at = renew_at;
            return state.current.clone();
        }
        if self.renew_state(&mut state, now).await {
            state.current.clone()
        } else {
            None
        }
    }

    /// `GET {api}/{version}/{path}?query` with the token; one refused as
    /// expired (code 190) is renewed and the call made again.
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> std::result::Result<Value, ApiError> {
        let token = self.token().await;
        match self.graph.get(path, query, &token).await {
            Err(e) if error_code(&e) == Some(190) => match self.renew_refused(&token).await {
                Some(new) => self
                    .graph
                    .get(path, query, &new)
                    .await
                    .map_err(|e| self.redacted(e)),
                None => Err(self.redacted(e)),
            },
            answer => answer.map_err(|e| self.redacted(e)),
        }
    }

    /// The `data` of `path` (an insights edge) for `metrics` and `extra`
    /// parameters. A metric refused (code 100) is left out with one
    /// warning, and not asked again in this refresh.
    async fn insights(
        &self,
        path: &str,
        metrics: &[&'static str],
        extra: &[(&str, &str)],
        warned: &mut HashSet<&'static str>,
    ) -> std::result::Result<Vec<Value>, ApiError> {
        let asked: Vec<&'static str> = metrics
            .iter()
            .copied()
            .filter(|m| !warned.contains(m))
            .collect();
        let call = |metric: String| async move {
            let mut query: Vec<(&str, &str)> = vec![("metric", metric.as_str())];
            query.extend_from_slice(extra);
            self.get(path, &query).await
        };
        match asked.as_slice() {
            [] => Ok(Vec::new()),
            [metric] => match call(metric.to_string()).await {
                Ok(v) => Ok(data_of(v)),
                Err(e) if error_code(&e) == Some(100) => {
                    if warned.insert(*metric) {
                        log::warn!(
                            "{SERVICE}: the metric {metric} was refused and is left out of this \
                             fetch: {}",
                            e.message
                        );
                    }
                    Ok(Vec::new())
                }
                Err(e) => Err(e),
            },
            _ => self
                .graph
                .insights_dropping_invalid(&asked, warned, call)
                .await
                .map(|(data, _)| data),
        }
    }

    /// The user the token is (`/me`).
    async fn me(&self) -> Result<String> {
        let v = self.get("me", &[("fields", "id")]).await?;
        text(&v["id"])
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .ok_or_else(|| connection_error(format!("{SERVICE}: /me answered no user id")))
    }

    /// The error of a token that is not `user`'s, worded as a refusal.
    fn not_the_user(user: &str) -> DriverError {
        connection_error(format!(
            "{SERVICE} (403): the access token is not of Threads user {user}"
        ))
    }

    /// The `profile` row of `user`.
    async fn profile_row(
        &self,
        user: &str,
        warned: &mut HashSet<&'static str>,
    ) -> std::result::Result<Vec<Value>, ApiError> {
        let me = self.get(user, &[("fields", "id,username,name")]).await?;
        let path = format!("{user}/threads_insights");
        let followers = self
            .insights(&path, &["followers_count"], &[], warned)
            .await?
            .iter()
            .find(|e| e["name"] == "followers_count")
            .map(single_value)
            .unwrap_or(Value::Null);
        Ok(vec![
            Value::String(user.to_string()),
            text(&me["username"]),
            text(&me["name"]),
            followers,
        ])
    }

    /// `user_daily` rows of `user` for `start..=end`.
    async fn daily_rows(
        &self,
        user: &str,
        start: NaiveDate,
        end: NaiveDate,
        warned: &mut HashSet<&'static str>,
    ) -> std::result::Result<Vec<Vec<Value>>, ApiError> {
        let path = format!("{user}/threads_insights");
        let mut by_day: BTreeMap<NaiveDate, HashMap<&str, Value>> = BTreeMap::new();
        // Views, a time series: asked from a day before to two days after
        // (a value's end_time is the end of its day), the days outside left
        // out.
        let since = since_of(start - chrono::Duration::days(1));
        let until = unix_day(end + chrono::Duration::days(2));
        let views = self
            .insights(&path, &["views"], &[("since", &since), ("until", &until)], warned)
            .await?;
        for entry in views.iter().filter(|e| e["name"] == "views") {
            for value in entry["values"].as_array().into_iter().flatten() {
                let Some(date) = value["end_time"].as_str().and_then(insight_date) else {
                    continue;
                };
                let value = number(&value["value"]);
                if date >= start && date <= end && !value.is_null() {
                    by_day.entry(date).or_default().insert("views", value);
                }
            }
        }
        // The totals, one day per call.
        let mut day = start;
        while day <= end {
            let since = since_of(day);
            let until = unix_day(day + chrono::Duration::days(1));
            let totals = self
                .insights(&path, DAILY_TOTALS, &[("since", &since), ("until", &until)], warned)
                .await?;
            for entry in &totals {
                let Some(metric) = DAILY_TOTALS.iter().find(|m| entry["name"] == **m) else {
                    continue;
                };
                let value = single_value(entry);
                if !value.is_null() {
                    by_day.entry(day).or_default().insert(*metric, value);
                }
            }
            day += chrono::Duration::days(1);
        }
        Ok(by_day
            .into_iter()
            .map(|(date, mut values)| {
                let mut row = vec![
                    Value::String(date.format("%Y-%m-%d").to_string()),
                    Value::String(user.to_string()),
                ];
                row.extend(
                    DAILY_METRICS
                        .iter()
                        .map(|m| values.remove(m).unwrap_or(Value::Null)),
                );
                row
            })
            .collect())
    }

    /// `user_daily` of `user` from its window to yesterday, chunk by chunk,
    /// each replacing the user's rows of its dates.
    async fn fetch_daily(
        &self,
        user: &str,
        store: &TableStore,
        warned: &mut HashSet<&'static str>,
    ) -> Result<()> {
        let newest = store.max_date_by("user_daily", "date", "user_id").await?;
        let today = self.today();
        let from = first_day(today, self.config.days, newest.get(user).copied());
        let last = today - chrono::Duration::days(1);
        for (start, end) in date_chunks(from, last, CHUNK_DAYS) {
            let rows = self.daily_rows(user, start, end, warned).await?;
            store
                .replace_range("user_daily", "user_id", user, "date", start, end, USER_DAILY, rows)
                .await?;
        }
        Ok(())
    }

    /// Every post of `user` of the last `days` days, following
    /// `paging.cursors.after`, each once.
    async fn list_posts(&self, user: &str) -> Result<Vec<Value>> {
        let path = format!("{user}/threads");
        let since = first_day(self.today(), self.config.days, None)
            .format("%Y-%m-%d")
            .to_string();
        let limit = self.config.page_size.max(1).to_string();
        let mut after: Option<String> = None;
        let mut cursors = HashSet::new();
        let mut ids = HashSet::new();
        let mut posts = Vec::new();
        for _ in 0..MAX_PAGES {
            let mut query = vec![
                ("fields", POST_FIELDS),
                ("since", since.as_str()),
                ("limit", limit.as_str()),
            ];
            if let Some(after) = &after {
                query.push(("after", after.as_str()));
            }
            let answer = self.get(&path, &query).await?;
            let next = answer["paging"]["cursors"]["after"]
                .as_str()
                .filter(|c| !c.is_empty())
                .map(str::to_string);
            let data = data_of(answer);
            if data.is_empty() {
                return Ok(posts);
            }
            for post in data {
                if let Some(id) = text(&post["id"]).as_str() {
                    if ids.insert(id.to_string()) {
                        posts.push(post);
                    }
                }
            }
            match next {
                Some(next) if cursors.insert(next.clone()) => after = Some(next),
                _ => return Ok(posts),
            }
        }
        Err(connection_error(format!(
            "{SERVICE}: more than {MAX_PAGES} pages of posts"
        )))
    }

    /// The `posts` rows of `user`, each with its insights.
    async fn post_rows(
        &self,
        user: &str,
        warned: &mut HashSet<&'static str>,
    ) -> Result<Vec<Vec<Value>>> {
        let mut rows = Vec::new();
        for post in self.list_posts(user).await? {
            let id = text(&post["id"]);
            let path = format!("{}/insights", id.as_str().unwrap_or_default());
            let insights = self.insights(&path, POST_METRICS, &[], warned).await?;
            let mut row = vec![
                Value::String(user.to_string()),
                id,
                timestamp(&post["timestamp"]),
                text(&post["media_type"]),
                text(&post["text"]),
                text(&post["permalink"]),
            ];
            row.extend(POST_METRICS.iter().map(|m| {
                insights
                    .iter()
                    .find(|e| e["name"] == *m)
                    .map(single_value)
                    .unwrap_or(Value::Null)
            }));
            rows.push(row);
        }
        Ok(rows)
    }
}

#[async_trait]
impl ApiSource for ThreadsSource {
    fn schema(&self) -> &'static str {
        "threads"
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

    /// The store's user: its profile, daily insights or posts. A failure
    /// keeps the table's previous rows.
    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let Some(user) = store.entity().map(str::to_string) else {
            return Ok(());
        };
        let mut warned = super::lock(&self.warned).clone();
        let result = match table {
            "profile" => match self.profile_row(&user, &mut warned).await {
                Ok(row) => store.write("profile", PROFILE, vec![row]).await,
                Err(e) => Err(e.into()),
            },
            "user_daily" => self.fetch_daily(&user, store, &mut warned).await,
            "posts" => match self.post_rows(&user, &mut warned).await {
                Ok(rows) => store.write("posts", POSTS, rows).await,
                Err(e) => Err(e),
            },
            _ => Err(DriverError::Config(format!("Threads has no table {table}"))),
        };
        super::lock(&self.warned).extend(warned);
        result
    }

    /// Who the token is (`/me`): the configured user, when there is one.
    async fn probe(&self) -> Result<()> {
        let me = self.me().await?;
        match &self.config.user_id {
            Some(user) if *user != me => Err(Self::not_the_user(user)),
            _ => Ok(()),
        }
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The configured user (none: the token's, found at each refresh).
    fn entities(&self) -> Vec<String> {
        self.config.user_id.iter().cloned().collect()
    }

    fn discovers_entities(&self) -> bool {
        self.config.user_id.is_none()
    }

    async fn discover_entities(&self) -> Result<Vec<String>> {
        Ok(vec![self.me().await?])
    }

    /// `/{user-id}?fields=id` with the token (the configured or the renewed
    /// one): it must answer that user.
    async fn verify_entity(&self, user: &str) -> Result<()> {
        let v = self.get(user, &[("fields", "id")]).await?;
        if text(&v["id"]).as_str() == Some(user) {
            Ok(())
        } else {
            Err(Self::not_the_user(user))
        }
    }

    /// The refused metrics are warned about again, and a renewal that
    /// failed is tried again, in the next refresh.
    fn begin_refresh(&self) {
        super::lock(&self.warned).clear();
        if let Ok(mut state) = self.token.try_lock() {
            state.tried = false;
        }
    }

    /// HTTP 401/403, or Graph codes 10, 190, 200 to 299; never a rate
    /// limit.
    fn denies_access(&self, error: &DriverError) -> bool {
        meta_denied(&error.to_string())
    }

    /// The configured token, as SHA-256: a renewed one is the same
    /// credential (its secrets directory is the configured token's).
    fn credential_fingerprint(&self, _user: &str) -> String {
        token_fingerprint(&self.config.access_token)
    }

    fn entity_scope(&self, _user: &str) -> String {
        self.config.api_url.clone()
    }
}

#[cfg(test)]
#[path = "threads_tests.rs"]
mod tests;
