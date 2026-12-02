//! YouTube (`CUBEJS_DB_TYPE=youtube`): the configured channels and their
//! videos, from the YouTube Data API v3 (public data, with an API key), and,
//! with the channel owner's OAuth, daily reports of the YouTube Analytics
//! API, as tables of the `youtube` schema.
//!
//! | Table | Source | Rows |
//! |---|---|---|
//! | `channels` | `channels.list` | one per channel, as of the last refresh |
//! | `videos` | uploads playlist + `videos.list` | one per uploaded video |
//! | `video_stats` | `videos.list` statistics | one per video and day of collection |
//! | `channel_daily` | Analytics `reports`, `dimensions=day` | one per day (OAuth only) |
//! | `video_daily` | Analytics `reports`, `day` with `filters=video==…` | one per video and day (OAuth only) |
//!
//! `video_stats` keeps a row per (video, `collected_date`): a second
//! refresh the same day replaces that day's rows. The Analytics tables read
//! from the channel's creation (at most [`ANALYTICS_FIRST_DAYS`] days) the
//! first time, then from [`ANALYTICS_REFRESH_DAYS`] days before the newest
//! day stored, replacing those days (so days with no refresh leave no gap).
//! Analytics reports are of the first configured channel whose Analytics
//! the refresh token reads (`ids=channel==<id>`, found at each refresh):
//! they are stored apart from the public tables (entity `analytics:<id>`),
//! so an API key that reads a channel's public data never sees them.
//! Analytics data changes once a day, so the two Analytics tables are
//! fetched at most once a day. The public tables are fetched at most every [`PUBLIC_REFRESH`] (the Data API's daily quota of
//! 10 000 units is the project's, shared with every other use), and
//! `video_stats` also on the first refresh of a new day, so it keeps one row
//! per video and day. `video_daily` asks only for the videos with views in
//! the window (one "top videos" report, at most [`TOP_VIDEOS`]), plus those
//! that failed last time, one request each, and merges by (video_id, day):
//! a video with no row stored yet is asked from its publication (as on the
//! first fetch); a video refused with 403 (not the token owner's) is
//! skipped, and one that fails otherwise keeps its previous rows while the
//! others are stored, and is asked again on the next day's fetch.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_YOUTUBE_API_KEY` | | a Google Cloud API key with the YouTube Data API v3 enabled |
//! | `CUBEJS_DB_YOUTUBE_CHANNEL_IDS` | | channel ids (`UC…`), comma-separated |
//! | `CUBEJS_DB_YOUTUBE_CLIENT_ID` | | OAuth client of the channel owner (optional, all three or none) |
//! | `CUBEJS_DB_YOUTUBE_CLIENT_SECRET` | | |
//! | `CUBEJS_DB_YOUTUBE_REFRESH_TOKEN` | | granted for [`YOUTUBE_ANALYTICS_SCOPE`] |
//! | `CUBEJS_DB_YOUTUBE_API_URL` | `https://www.googleapis.com` | |
//! | `CUBEJS_DB_YOUTUBE_ANALYTICS_URL` | `https://youtubeanalytics.googleapis.com` | |
//! | `CUBEJS_DB_GOOGLE_TOKEN_URL` | `https://oauth2.googleapis.com/token` | |
//! | `CUBEJS_API_CACHE_DIR` | `api-cache` | (`CUBEJS_GOOGLE_CACHE_DIR` also read) |
//!
//! The API key goes in the `X-Goog-Api-Key` header, never in a URL.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::NaiveDate;
use futures::StreamExt;
use serde_json::Value;

use super::auth::{RefreshTokenProvider, DEFAULT_TOKEN_URI};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

/// The scope the refresh token must be granted for.
pub const YOUTUBE_ANALYTICS_SCOPE: &str = "https://www.googleapis.com/auth/yt-analytics.readonly";
pub const DEFAULT_API_URL: &str = "https://www.googleapis.com";
pub const DEFAULT_ANALYTICS_URL: &str = "https://youtubeanalytics.googleapis.com";
/// The most ids a `channels.list` / `videos.list` call takes, and the page
/// size of `playlistItems.list`.
pub const BATCH: usize = 50;
/// Days of Analytics history read the first time, at most.
pub const ANALYTICS_FIRST_DAYS: i64 = 365;
/// Days before the newest stored day that a later Analytics fetch reads
/// again (YouTube revises recent days).
pub const ANALYTICS_REFRESH_DAYS: i64 = 7;
/// How long a fetched list of channels or videos serves the other tables
/// of the same refresh before it is asked for again.
const REUSE_FOR: Duration = Duration::from_secs(10 * 60);
/// Videos of the "top videos" report, the most it gives: the videos whose
/// `video_daily` rows are asked for.
pub const TOP_VIDEOS: usize = 200;
/// The least time between two fetches of a public table (`channels`,
/// `videos`, `video_stats`): each costs Data API quota.
pub const PUBLIC_REFRESH: Duration = Duration::from_secs(6 * 3600);
/// Analytics requests in flight at once for `video_daily`.
const ANALYTICS_PARALLEL: usize = 4;
const POOL_NAME: &str = "youtube";

const PUBLIC_TABLES: &[&str] = &["channels", "videos", "video_stats"];
const ALL_TABLES: &[&str] = &[
    "channels",
    "videos",
    "video_stats",
    "channel_daily",
    "video_daily",
];

const CHANNEL_COLUMNS: &[(&str, &str)] = &[
    ("channel_id", "VARCHAR"),
    ("title", "VARCHAR"),
    ("custom_url", "VARCHAR"),
    ("country", "VARCHAR"),
    ("published_at", "TIMESTAMP"),
    ("subscriber_count", "BIGINT"),
    ("view_count", "BIGINT"),
    ("video_count", "BIGINT"),
    ("collected_at", "TIMESTAMP"),
];

const VIDEO_COLUMNS: &[(&str, &str)] = &[
    ("video_id", "VARCHAR"),
    ("channel_id", "VARCHAR"),
    ("title", "VARCHAR"),
    ("description", "VARCHAR"),
    ("published_at", "TIMESTAMP"),
    ("duration_seconds", "BIGINT"),
    ("tags", "VARCHAR"),
    ("category_id", "VARCHAR"),
];

const VIDEO_STATS_COLUMNS: &[(&str, &str)] = &[
    ("collected_date", "DATE"),
    ("video_id", "VARCHAR"),
    ("channel_id", "VARCHAR"),
    ("view_count", "BIGINT"),
    ("like_count", "BIGINT"),
    ("comment_count", "BIGINT"),
];

/// The Analytics metrics, (API name, column name).
const METRICS: &[(&str, &str)] = &[
    ("views", "views"),
    ("estimatedMinutesWatched", "estimated_minutes_watched"),
    ("averageViewDuration", "average_view_duration"),
    ("subscribersGained", "subscribers_gained"),
    ("subscribersLost", "subscribers_lost"),
    ("likes", "likes"),
    ("comments", "comments"),
    ("shares", "shares"),
];

fn analytics_columns(video: bool) -> Vec<(&'static str, &'static str)> {
    let mut columns = vec![("day", "DATE")];
    if video {
        columns.push(("video_id", "VARCHAR"));
    }
    columns.extend(METRICS.iter().map(|(_, column)| (*column, "BIGINT")));
    columns
}

/// The channel owner's OAuth client and refresh token. `Debug` shows only
/// the client id.
#[derive(Clone)]
pub struct YoutubeOAuth {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
}

impl std::fmt::Debug for YoutubeOAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("YoutubeOAuth")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

/// Configuration of the `youtube` connector. `Debug` hides the API key and
/// the OAuth secrets.
#[derive(Clone)]
pub struct YoutubeConfig {
    pub driver: DriverConfig,
    pub api_key: String,
    pub channel_ids: Vec<String>,
    /// For the Analytics tables.
    pub oauth: Option<YoutubeOAuth>,
    /// The Data API's base URL, without a trailing `/`.
    pub api_url: String,
    /// The Analytics API's base URL, without a trailing `/`.
    pub analytics_url: String,
    pub token_url: String,
    /// This connection's cache directory.
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for YoutubeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("YoutubeConfig")
            .field("channel_ids", &self.channel_ids)
            .field("oauth", &self.oauth)
            .field("api_url", &self.api_url)
            .field("analytics_url", &self.analytics_url)
            .field("token_url", &self.token_url)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

/// A channel id from a list entry: the id itself, or a channel URL
/// (`…/channel/UC…`).
fn channel_id(entry: &str) -> String {
    let entry = entry.trim();
    match entry.rsplit_once("/channel/") {
        Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or("").to_string(),
        None => entry.to_string(),
    }
}

impl YoutubeConfig {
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
        let api_key = read("CUBEJS_DB_YOUTUBE_API_KEY")?.ok_or_else(|| {
            DriverError::Config(
                "YouTube needs CUBEJS_DB_YOUTUBE_API_KEY (an API key with the YouTube Data API v3 enabled)"
                    .to_string(),
            )
        })?;
        let mut channel_ids: Vec<String> = Vec::new();
        for id in read("CUBEJS_DB_YOUTUBE_CHANNEL_IDS")?
            .unwrap_or_default()
            .split([',', ';', '\n', ' '])
            .map(channel_id)
            .filter(|id| !id.is_empty())
        {
            if !channel_ids.contains(&id) {
                channel_ids.push(id);
            }
        }
        if channel_ids.is_empty() {
            return Err(DriverError::Config(
                "YouTube needs CUBEJS_DB_YOUTUBE_CHANNEL_IDS (channel ids such as UC…, comma-separated)"
                    .to_string(),
            ));
        }
        let client_id = read("CUBEJS_DB_YOUTUBE_CLIENT_ID")?;
        let client_secret = read("CUBEJS_DB_YOUTUBE_CLIENT_SECRET")?;
        let refresh_token = read("CUBEJS_DB_YOUTUBE_REFRESH_TOKEN")?;
        let oauth = match (client_id, client_secret, refresh_token) {
            (None, None, None) => None,
            (Some(client_id), Some(client_secret), Some(refresh_token)) => Some(YoutubeOAuth {
                client_id,
                client_secret,
                refresh_token,
            }),
            (id, secret, token) => {
                let missing: Vec<&str> = [
                    (id.is_none(), "CUBEJS_DB_YOUTUBE_CLIENT_ID"),
                    (secret.is_none(), "CUBEJS_DB_YOUTUBE_CLIENT_SECRET"),
                    (token.is_none(), "CUBEJS_DB_YOUTUBE_REFRESH_TOKEN"),
                ]
                .into_iter()
                .filter_map(|(gone, name)| gone.then_some(name))
                .collect();
                return Err(DriverError::Config(format!(
                    "YouTube Analytics needs the client id, client secret and refresh token together; missing {}",
                    missing.join(", ")
                )));
            }
        };
        let url = |name: &str, default: &str| -> Result<String> {
            Ok(read(name)?
                .unwrap_or_else(|| default.to_string())
                .trim_end_matches('/')
                .to_string())
        };
        let api_url = url("CUBEJS_DB_YOUTUBE_API_URL", DEFAULT_API_URL)?;
        let analytics_url = url("CUBEJS_DB_YOUTUBE_ANALYTICS_URL", DEFAULT_ANALYTICS_URL)?;
        let token_url =
            read("CUBEJS_DB_GOOGLE_TOKEN_URL")?.unwrap_or_else(|| DEFAULT_TOKEN_URI.to_string());
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &cache_identity(&channel_ids, &api_key, oauth.as_ref()),
        );
        Ok(Self {
            driver,
            api_key,
            channel_ids,
            oauth,
            api_url,
            analytics_url,
            token_url,
            cache_dir,
        })
    }
}

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What a YouTube cache belongs to: the channels and the credentials that
/// read them (SHA-256 of the API key; with OAuth the client id and a
/// SHA-256 of the refresh token), so other credentials are never served
/// this connection's files. Only the hash of this text names the directory.
fn cache_identity(channel_ids: &[String], api_key: &str, oauth: Option<&YoutubeOAuth>) -> String {
    let mut channels = channel_ids.to_vec();
    channels.sort();
    let oauth = oauth.map_or_else(String::new, |o| {
        format!("{}\0{}", o.client_id, sha256_hex(&o.refresh_token))
    });
    format!(
        "youtube\0{}\0{}\0{oauth}",
        channels.join(","),
        sha256_hex(api_key)
    )
}

/// An ISO-8601 duration (`PT1H2M3S`, `P1DT2H`, `P1W`) in seconds.
pub fn duration_seconds(iso: &str) -> Option<i64> {
    let rest = iso.trim().strip_prefix('P')?;
    let mut total: i64 = 0;
    let mut number = String::new();
    let mut in_time = false;
    let mut any = false;
    for c in rest.chars() {
        match c {
            'T' if number.is_empty() => in_time = true,
            '0'..='9' | '.' => number.push(c),
            unit => {
                let n: f64 = number.parse().ok()?;
                number.clear();
                let factor = match (unit, in_time) {
                    ('W', false) => 7 * 86_400,
                    ('D', false) => 86_400,
                    ('H', true) => 3_600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
                total += (n * factor as f64).round() as i64;
                any = true;
            }
        }
    }
    (number.is_empty() && any).then_some(total)
}

/// An RFC 3339 instant as `YYYY-MM-DD HH:MM:SS` UTC, for a TIMESTAMP column;
/// null when it is none.
fn timestamp(value: &Value) -> Value {
    value
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map_or(Value::Null, |t| {
            Value::String(
                t.with_timezone(&chrono::Utc)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string(),
            )
        })
}

fn text(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(s.clone()),
        Value::Number(n) => Value::String(n.to_string()),
        _ => Value::Null,
    }
}

fn published_day(item: &Value) -> Option<NaiveDate> {
    item["snippet"]["publishedAt"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&chrono::Utc).date_naive())
}

fn youtube_error(message: String) -> DriverError {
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

/// An error of a Google call, with the HTTP status when Google refused it.
struct ApiError {
    status: Option<u16>,
    error: DriverError,
}

impl From<DriverError> for ApiError {
    fn from(error: DriverError) -> Self {
        Self {
            status: None,
            error,
        }
    }
}

/// One video's daily rows, or why it has none.
type VideoAnswer = std::result::Result<Vec<Vec<Value>>, ApiError>;

/// A list fetched for one table and reused by the next ones for a while.
/// A list read, when, and in which refresh ([`YoutubeSource::generation`]).
type Memo = tokio::sync::Mutex<Option<(Instant, u64, Arc<Vec<Value>>)>>;

/// The YouTube APIs as an [`ApiSource`].
pub struct YoutubeSource {
    config: YoutubeConfig,
    client: reqwest::Client,
    token: Option<RefreshTokenProvider>,
    /// `channels.list` items of the configured channels.
    channels: Memo,
    /// `videos.list` items of their uploads.
    videos: Memo,
    /// The refresh being run (one per [`ApiSource::begin_refresh`]): a
    /// `fresh` list is read once per refresh, shared by its channels.
    generation: std::sync::atomic::AtomicU64,
    /// The day of collection, when set (tests); else [`Self::now`]'s day.
    today: std::sync::Mutex<Option<NaiveDate>>,
    /// The time, when set (tests); else the clock's.
    now: std::sync::Mutex<Option<chrono::DateTime<chrono::Utc>>>,
}

impl std::fmt::Debug for YoutubeSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("YoutubeSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl YoutubeSource {
    pub fn new(config: YoutubeConfig) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_default();
        let token = config.oauth.as_ref().map(|o| {
            RefreshTokenProvider::new(
                config.token_url.clone(),
                o.client_id.clone(),
                o.client_secret.clone(),
                o.refresh_token.clone(),
                client.clone(),
            )
        });
        Self {
            config,
            client,
            token,
            channels: Memo::default(),
            videos: Memo::default(),
            generation: std::sync::atomic::AtomicU64::new(0),
            today: std::sync::Mutex::new(None),
            now: std::sync::Mutex::new(None),
        }
    }

    pub fn youtube_config(&self) -> &YoutubeConfig {
        &self.config
    }

    /// Sets the day of collection (`None`: today in UTC), for tests.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *super::lock(&self.today) = day;
    }

    /// Sets the time (`None`: the clock's), for tests.
    pub fn set_now(&self, now: Option<chrono::DateTime<chrono::Utc>>) {
        *super::lock(&self.now) = now;
    }

    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        super::lock(&self.now).unwrap_or_else(chrono::Utc::now)
    }

    fn today(&self) -> NaiveDate {
        super::lock(&self.today).unwrap_or_else(|| self.now().date_naive())
    }

    /// One Data API GET of `{api}/youtube/v3/{resource}`.
    async fn data_api(&self, resource: &str, query: &[(&str, &str)]) -> Result<Value> {
        let url = format!("{}/youtube/v3/{resource}", self.config.api_url);
        let request = self
            .client
            .get(&url)
            .header("X-Goog-Api-Key", &self.config.api_key)
            .query(query);
        self.send(request, "YouTube").await
    }

    async fn send(&self, request: reqwest::RequestBuilder, service: &str) -> Result<Value> {
        self.send_checked(request, service)
            .await
            .map_err(|e| e.error)
    }

    /// [`Self::send`], keeping the HTTP status of a refused request.
    async fn send_checked(
        &self,
        request: reqwest::RequestBuilder,
        service: &str,
    ) -> std::result::Result<Value, ApiError> {
        let response = request
            .send()
            .await
            .map_err(|e| youtube_error(format!("{service}: {}", e.without_url())))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| youtube_error(format!("{service}: {}", e.without_url())))?;
        if !status.is_success() {
            let mut message = format!("{service} ({}): {}", status.as_u16(), google_message(&body));
            if super::http::google_limited_or_quota(status.as_u16(), &body) {
                message.push(' ');
                message.push_str(super::http::LIMITED_MARK);
            }
            return Err(ApiError {
                status: Some(status.as_u16()),
                error: youtube_error(message),
            });
        }
        serde_json::from_str(&body)
            .map_err(|e| youtube_error(format!("{service}: unexpected answer: {e}")).into())
    }

    /// The configured channels' `channels.list` items, fetched again when
    /// older than [`REUSE_FOR`] or, `fresh`, read in an earlier refresh.
    async fn channel_items(&self, fresh: bool) -> Result<Arc<Vec<Value>>> {
        let mut memo = self.channels.lock().await;
        if let Some((at, generation, items)) = memo.as_ref() {
            if self.reusable(*at, *generation, fresh) {
                return Ok(items.clone());
            }
        }
        let mut items = Vec::new();
        for ids in self.config.channel_ids.chunks(BATCH) {
            let ids = ids.join(",");
            let answer = self
                .data_api(
                    "channels",
                    &[
                        ("part", "snippet,contentDetails,statistics"),
                        ("id", &ids),
                        ("maxResults", "50"),
                    ],
                )
                .await?;
            items.extend(answer["items"].as_array().cloned().unwrap_or_default());
        }
        let items = Arc::new(items);
        *memo = Some((Instant::now(), self.generation(), items.clone()));
        Ok(items)
    }

    /// Every uploaded video's `videos.list` item, fetched again when older
    /// than [`REUSE_FOR`] or, `fresh`, read in an earlier refresh.
    async fn video_items(&self, fresh: bool) -> Result<Arc<Vec<Value>>> {
        let mut memo = self.videos.lock().await;
        if let Some((at, generation, items)) = memo.as_ref() {
            if self.reusable(*at, *generation, fresh) {
                return Ok(items.clone());
            }
        }
        let channels = self.channel_items(false).await?;
        let mut ids: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for channel in channels.iter() {
            let Some(playlist) = channel["contentDetails"]["relatedPlaylists"]["uploads"].as_str()
            else {
                continue;
            };
            let mut page_token = String::new();
            loop {
                let mut query = vec![
                    ("part", "contentDetails"),
                    ("playlistId", playlist),
                    ("maxResults", "50"),
                ];
                if !page_token.is_empty() {
                    query.push(("pageToken", page_token.as_str()));
                }
                let answer = self.data_api("playlistItems", &query).await?;
                for item in answer["items"].as_array().into_iter().flatten() {
                    if let Some(id) = item["contentDetails"]["videoId"].as_str() {
                        if seen.insert(id.to_string()) {
                            ids.push(id.to_string());
                        }
                    }
                }
                match answer["nextPageToken"].as_str() {
                    Some(next) if !next.is_empty() && next != page_token => {
                        page_token = next.to_string()
                    }
                    _ => break,
                }
            }
        }
        let mut items = Vec::new();
        for batch in ids.chunks(BATCH) {
            let ids = batch.join(",");
            let answer = self
                .data_api(
                    "videos",
                    &[
                        ("part", "snippet,contentDetails,statistics"),
                        ("id", &ids),
                        ("maxResults", "50"),
                    ],
                )
                .await?;
            items.extend(answer["items"].as_array().cloned().unwrap_or_default());
        }
        let items = Arc::new(items);
        *memo = Some((Instant::now(), self.generation(), items.clone()));
        Ok(items)
    }

    /// One Analytics `reports` call of `channel` (`None`: the token
    /// owner's, `ids=channel==MINE`) with `query` besides.
    async fn analytics(
        &self,
        channel: Option<&str>,
        query: &[(&str, &str)],
    ) -> std::result::Result<Value, ApiError> {
        let token = self
            .token
            .as_ref()
            .ok_or_else(|| {
                DriverError::Config(
                    "YouTube Analytics needs CUBEJS_DB_YOUTUBE_CLIENT_ID, CUBEJS_DB_YOUTUBE_CLIENT_SECRET and CUBEJS_DB_YOUTUBE_REFRESH_TOKEN"
                        .to_string(),
                )
            })?
            .access_token()
            .await?;
        let url = format!("{}/v2/reports", self.config.analytics_url);
        let ids = format!("channel=={}", channel.unwrap_or("MINE"));
        let request = self
            .client
            .get(&url)
            .bearer_auth(token)
            .query(&[("ids", ids.as_str())])
            .query(query);
        self.send_checked(request, "YouTube Analytics").await
    }

    /// The videos of the token owner's channel with views from `start` to
    /// `end`: one "top videos" report, the [`TOP_VIDEOS`] most viewed.
    async fn active_videos(
        &self,
        channel: Option<&str>,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Result<Vec<String>> {
        let start = start.format("%Y-%m-%d").to_string();
        let end = end.format("%Y-%m-%d").to_string();
        let max = TOP_VIDEOS.to_string();
        let answer = self
            .analytics(channel, &[
                ("startDate", start.as_str()),
                ("endDate", end.as_str()),
                ("metrics", "views"),
                ("dimensions", "video"),
                ("sort", "-views"),
                ("maxResults", max.as_str()),
            ])
            .await
            .map_err(|e| e.error)?;
        let at = answer["columnHeaders"]
            .as_array()
            .and_then(|h| h.iter().position(|c| c["name"] == "video"))
            .unwrap_or(0);
        let mut ids: Vec<String> = Vec::new();
        for row in answer["rows"].as_array().into_iter().flatten() {
            if let Some(id) = row[at].as_str() {
                if !ids.iter().any(|known| known == id) {
                    ids.push(id.to_string());
                }
            }
        }
        Ok(ids)
    }

    /// One Analytics report by day, from `start` to `end`, optionally of
    /// one video; rows as `analytics_columns`.
    async fn daily_report(
        &self,
        channel: Option<&str>,
        start: NaiveDate,
        end: NaiveDate,
        video: Option<&str>,
    ) -> std::result::Result<Vec<Vec<Value>>, ApiError> {
        let metrics: Vec<&str> = METRICS.iter().map(|(m, _)| *m).collect();
        let metrics = metrics.join(",");
        let start = start.format("%Y-%m-%d").to_string();
        let end = end.format("%Y-%m-%d").to_string();
        let filter = video.map(|v| format!("video=={v}"));
        let mut query = vec![
            ("startDate", start.as_str()),
            ("endDate", end.as_str()),
            ("metrics", metrics.as_str()),
            ("dimensions", "day"),
            ("sort", "day"),
        ];
        if let Some(filter) = &filter {
            query.push(("filters", filter.as_str()));
        }
        let answer = self.analytics(channel, &query).await?;
        // Each column's place in a row, by its header (else in the order asked).
        let headers: Vec<String> = answer["columnHeaders"]
            .as_array()
            .map(|h| {
                h.iter()
                    .map(|c| c["name"].as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default();
        let place = |name: &str, default: usize| {
            headers
                .iter()
                .position(|h| h == name)
                .unwrap_or(if headers.is_empty() {
                    default
                } else {
                    usize::MAX
                })
        };
        let day_at = place("day", 0);
        let metric_at: Vec<usize> = METRICS
            .iter()
            .enumerate()
            .map(|(i, (m, _))| place(m, i + 1))
            .collect();
        let mut rows = Vec::new();
        for row in answer["rows"].as_array().into_iter().flatten() {
            let mut out = vec![text(&row[day_at])];
            if let Some(video) = video {
                out.push(Value::String(video.to_string()));
            }
            out.extend(metric_at.iter().map(|i| text(&row[*i])));
            rows.push(out);
        }
        Ok(rows)
    }

    /// Where an Analytics fetch starts: [`ANALYTICS_REFRESH_DAYS`] before
    /// the newest day stored, else `first`; never before
    /// [`ANALYTICS_FIRST_DAYS`] ago.
    fn analytics_start(&self, newest: Option<NaiveDate>, first: NaiveDate) -> NaiveDate {
        let floor = self.today() - chrono::Duration::days(ANALYTICS_FIRST_DAYS);
        newest
            .map_or(first, |d| {
                d - chrono::Duration::days(ANALYTICS_REFRESH_DAYS)
            })
            .max(floor)
    }

    /// Where a public `table` notes when it was last fetched: the time
    /// (RFC 3339) and the day of collection, one per line.
    fn public_marker(store: &TableStore, table: &str) -> PathBuf {
        store.dir().join(format!("{table}.fetched_at"))
    }

    /// Whether the public `table` is due: never fetched, or last fetched
    /// [`PUBLIC_REFRESH`] ago or more (or that far in the future: a clock
    /// set back); `video_stats` also when the day of collection changed.
    fn public_due(&self, store: &TableStore, table: &str) -> bool {
        if !store.has(table) {
            return true;
        }
        let Ok(marker) = std::fs::read_to_string(Self::public_marker(store, table)) else {
            return true;
        };
        let mut lines = marker.lines();
        let at = lines
            .next()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t.trim()).ok());
        let day = lines.next().map(str::trim).unwrap_or("");
        let Some(at) = at else {
            return true;
        };
        let since = (self.now() - at.with_timezone(&chrono::Utc)).abs();
        let limit = chrono::Duration::seconds(PUBLIC_REFRESH.as_secs() as i64);
        since >= limit
            || (table == "video_stats" && day != self.today().format("%Y-%m-%d").to_string())
    }

    fn mark_public(&self, store: &TableStore, table: &str) {
        let marker = format!(
            "{}\n{}\n",
            self.now().to_rfc3339(),
            self.today().format("%Y-%m-%d")
        );
        if let Err(e) = std::fs::write(Self::public_marker(store, table), marker) {
            log::warn!("YouTube: youtube.{table}: the time of the fetch is not noted: {e}");
        }
    }

    /// A public table, when due ([`Self::public_due`]).
    async fn fetch_public(&self, table: &str, store: &TableStore) -> Result<()> {
        if !self.public_due(store, table) {
            return Ok(());
        }
        match table {
            "channels" => self.fetch_channels(store).await?,
            "videos" => self.fetch_videos(store).await?,
            _ => self.fetch_video_stats(store).await?,
        }
        self.mark_public(store, table);
        Ok(())
    }

    async fn fetch_channels(&self, store: &TableStore) -> Result<()> {
        let items = self.channel_items(true).await?;
        let now = Value::String(self.now().format("%Y-%m-%d %H:%M:%S").to_string());
        let rows = items
            .iter()
            .filter(|c| store.is_for(&channel_entity(c["id"].as_str().unwrap_or(""))))
            .map(|c| {
                vec![
                    text(&c["id"]),
                    text(&c["snippet"]["title"]),
                    text(&c["snippet"]["customUrl"]),
                    text(&c["snippet"]["country"]),
                    timestamp(&c["snippet"]["publishedAt"]),
                    text(&c["statistics"]["subscriberCount"]),
                    text(&c["statistics"]["viewCount"]),
                    text(&c["statistics"]["videoCount"]),
                    now.clone(),
                ]
            })
            .collect();
        store.write("channels", CHANNEL_COLUMNS, rows).await
    }

    async fn fetch_videos(&self, store: &TableStore) -> Result<()> {
        let items = self.video_items(true).await?;
        let rows = items
            .iter()
            .filter(|v| is_of(store, v))
            .map(|v| {
                let tags: Vec<&str> = v["snippet"]["tags"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                vec![
                    text(&v["id"]),
                    text(&v["snippet"]["channelId"]),
                    text(&v["snippet"]["title"]),
                    text(&v["snippet"]["description"]),
                    timestamp(&v["snippet"]["publishedAt"]),
                    v["contentDetails"]["duration"]
                        .as_str()
                        .and_then(duration_seconds)
                        .map_or(Value::Null, |s| Value::String(s.to_string())),
                    if tags.is_empty() {
                        Value::Null
                    } else {
                        Value::String(tags.join(","))
                    },
                    text(&v["snippet"]["categoryId"]),
                ]
            })
            .collect();
        store.write("videos", VIDEO_COLUMNS, rows).await
    }

    /// Today's statistics of every video, replacing those of today.
    async fn fetch_video_stats(&self, store: &TableStore) -> Result<()> {
        let items = self.video_items(false).await?;
        let today = Value::String(self.today().format("%Y-%m-%d").to_string());
        let rows = items
            .iter()
            .filter(|v| is_of(store, v))
            .map(|v| {
                vec![
                    today.clone(),
                    text(&v["id"]),
                    text(&v["snippet"]["channelId"]),
                    text(&v["statistics"]["viewCount"]),
                    text(&v["statistics"]["likeCount"]),
                    text(&v["statistics"]["commentCount"]),
                ]
            })
            .collect();
        store
            .merge_by("video_stats", "collected_date", VIDEO_STATS_COLUMNS, rows)
            .await
    }

    /// Where `table` notes the last day it was fetched on.
    fn fetched_marker(store: &TableStore, table: &str) -> PathBuf {
        store.dir().join(format!("{table}.fetched"))
    }

    /// Whether the Analytics `table` was already fetched today: its data
    /// changes once a day, so it is fetched once a day, not every refresh.
    fn fetched_today(&self, store: &TableStore, table: &str) -> bool {
        store.has(table)
            && std::fs::read_to_string(Self::fetched_marker(store, table))
                .is_ok_and(|day| day.trim() == self.today().format("%Y-%m-%d").to_string())
    }

    fn mark_fetched(&self, store: &TableStore, table: &str) {
        let day = self.today().format("%Y-%m-%d").to_string();
        if let Err(e) = std::fs::write(Self::fetched_marker(store, table), day) {
            log::warn!("YouTube: youtube.{table}: the day of the fetch is not noted: {e}");
        }
    }

    /// The creation day of `channel` (`None`: of the oldest configured
    /// channel; today without one).
    async fn oldest_channel(&self, channel: Option<&str>) -> Result<NaiveDate> {
        let channels = self.channel_items(false).await?;
        Ok(channels
            .iter()
            .filter(|c| channel.is_none_or(|id| c["id"].as_str() == Some(id)))
            .filter_map(published_day)
            .min()
            .unwrap_or_else(|| self.today()))
    }

    async fn fetch_channel_daily(&self, store: &TableStore, channel: Option<&str>) -> Result<()> {
        if self.fetched_today(store, "channel_daily") {
            return Ok(());
        }
        let today = self.today();
        let columns = analytics_columns(false);
        let newest = store.max_date("channel_daily", "day").await?;
        let start = self
            .analytics_start(newest, self.oldest_channel(channel).await?)
            .min(today);
        let rows = self
            .daily_report(channel, start, today, None)
            .await
            .map_err(|e| e.error)?;
        store
            .merge_by("channel_daily", "day", &columns, rows)
            .await?;
        self.mark_fetched(store, "channel_daily");
        Ok(())
    }

    /// Where `video_daily` notes the videos whose last fetch failed (not
    /// with 403), one id per line: they are asked again next time.
    fn retry_marker(store: &TableStore) -> PathBuf {
        store.dir().join("video_daily.retry")
    }

    fn videos_to_retry(store: &TableStore) -> Vec<String> {
        std::fs::read_to_string(Self::retry_marker(store))
            .map(|text| {
                text.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn note_retry(store: &TableStore, ids: &[String]) {
        let marker = Self::retry_marker(store);
        let written = if ids.is_empty() {
            match std::fs::remove_file(&marker) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        } else {
            std::fs::write(&marker, ids.join("\n") + "\n")
        };
        if let Err(e) = written {
            log::warn!("YouTube: youtube.video_daily: the videos to ask again are not noted: {e}");
        }
    }

    /// The days of each video with views in the window (one "top videos"
    /// report) and of those that failed last time, merged by (video_id,
    /// day): from the window's start for a video with rows stored, else
    /// from its publication (at most [`ANALYTICS_FIRST_DAYS`] ago), as the
    /// first fetch asks, so a video whose first fetch failed is backfilled.
    /// A video refused with 403 is not the token owner's and is skipped;
    /// one that fails otherwise keeps its previous rows, is noted to be
    /// asked again, and the others are stored all the same.
    async fn fetch_video_daily(&self, store: &TableStore, channel: Option<&str>) -> Result<()> {
        if self.fetched_today(store, "video_daily") {
            return Ok(());
        }
        let today = self.today();
        let columns = analytics_columns(true);
        let newest = store.max_date("video_daily", "day").await?;
        let oldest = self.oldest_channel(channel).await?;
        let start = self.analytics_start(newest, oldest).min(today);
        let first_start = self.analytics_start(None, oldest).min(today);
        let stored = store.distinct("video_daily", "video_id").await?;
        let mut active = self.active_videos(channel, start, today).await?;
        for id in Self::videos_to_retry(store) {
            if !active.contains(&id) {
                active.push(id);
            }
        }
        // Publication days, to ask no days before a video existed.
        let published: std::collections::HashMap<String, NaiveDate> = self
            .video_items(false)
            .await
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| Some((v["id"].as_str()?.to_string(), published_day(v)?)))
                    .collect()
            })
            .unwrap_or_default();
        let wanted: Vec<(String, NaiveDate)> = active
            .into_iter()
            .map(|id| {
                let base = if stored.contains(&id) {
                    start
                } else {
                    first_start
                };
                let from = published
                    .get(&id)
                    .map_or(base, |p| (*p).max(base))
                    .min(today);
                (id, from)
            })
            .collect();
        let asked = wanted.len();
        let answers: Vec<(String, VideoAnswer)> = futures::stream::iter(wanted)
            .map(|(id, from)| async move {
                let answer = self.daily_report(channel, from, today, Some(&id)).await;
                (id, answer)
            })
            .buffered(ANALYTICS_PARALLEL)
            .collect()
            .await;
        let mut rows = Vec::new();
        let mut not_owned = 0usize;
        let mut failed: Vec<DriverError> = Vec::new();
        let mut failed_ids: Vec<String> = Vec::new();
        for (id, answer) in answers {
            match answer {
                Ok(video_rows) => rows.extend(video_rows),
                Err(ApiError {
                    status: Some(403), ..
                }) => not_owned += 1,
                Err(e) => {
                    failed.push(e.error);
                    failed_ids.push(id);
                }
            }
        }
        if not_owned > 0 {
            log::debug!(
                "YouTube: youtube.video_daily: {not_owned} videos refused (403), not of the token's channel"
            );
        }
        if !failed.is_empty() && failed.len() + not_owned == asked {
            // Nothing new: the previous file stays, and the next refresh retries.
            return Err(failed.swap_remove(0));
        }
        store
            .merge_by_keys("video_daily", &["video_id", "day"], &columns, rows)
            .await?;
        Self::note_retry(store, &failed_ids);
        if let Some(first) = failed.first() {
            log::warn!(
                "YouTube: youtube.video_daily: {} of {asked} videos not refreshed, their previous rows stay: {first}",
                failed.len()
            );
        }
        self.mark_fetched(store, "video_daily");
        Ok(())
    }
}

#[async_trait]
impl ApiSource for YoutubeSource {
    fn schema(&self) -> &'static str {
        "youtube"
    }

    fn service_name(&self) -> &'static str {
        "YouTube"
    }

    /// An hour: the Data API tables have their own 6-hour gate and the
    /// Analytics ones a daily one ([`PUBLIC_REFRESH`]).
    fn refresh_ttl(&self) -> Duration {
        Duration::from_secs(3600)
    }

    /// The public tables, and the Analytics ones with OAuth.
    fn tables(&self) -> &'static [&'static str] {
        if self.config.oauth.is_some() {
            ALL_TABLES
        } else {
            PUBLIC_TABLES
        }
    }

    fn columns(&self, table: &str) -> Vec<(&'static str, &'static str)> {
        match table {
            "channels" => CHANNEL_COLUMNS.to_vec(),
            "videos" => VIDEO_COLUMNS.to_vec(),
            "video_stats" => VIDEO_STATS_COLUMNS.to_vec(),
            "channel_daily" => analytics_columns(false),
            "video_daily" => analytics_columns(true),
            _ => Vec::new(),
        }
    }

    /// A channel's store gets the public tables; the Analytics one of a
    /// channel (`analytics:<id>`) the Analytics tables, of that channel.
    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let (public, analytics) = match store.entity() {
            None => (true, None),
            Some(e) => match e.strip_prefix(ANALYTICS) {
                Some(channel) => (false, Some(channel)),
                None => (true, None),
            },
        };
        let all = store.entity().is_none();
        match table {
            "channels" | "videos" | "video_stats" if public => {
                self.fetch_public(table, store).await
            }
            "channel_daily" if all || analytics.is_some() => {
                self.fetch_channel_daily(store, analytics).await
            }
            "video_daily" if all || analytics.is_some() => {
                self.fetch_video_daily(store, analytics).await
            }
            "channels" | "videos" | "video_stats" | "channel_daily" | "video_daily" => Ok(()),
            other => Err(DriverError::Config(format!("YouTube has no table {other}"))),
        }
    }

    /// The configured channels exist; with OAuth, a one-day Analytics
    /// report answers.
    async fn probe(&self) -> Result<()> {
        let mut found = std::collections::HashSet::new();
        for ids in self.config.channel_ids.chunks(BATCH) {
            let ids = ids.join(",");
            let answer = self
                .data_api(
                    "channels",
                    &[("part", "id"), ("id", &ids), ("maxResults", "50")],
                )
                .await?;
            for item in answer["items"].as_array().into_iter().flatten() {
                if let Some(id) = item["id"].as_str() {
                    found.insert(id.to_string());
                }
            }
        }
        let missing: Vec<&str> = self
            .config
            .channel_ids
            .iter()
            .filter(|id| !found.contains(*id))
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            return Err(youtube_error(format!(
                "YouTube has no channel {} (CUBEJS_DB_YOUTUBE_CHANNEL_IDS)",
                missing.join(", ")
            )));
        }
        if self.token.is_some() {
            let today = self.today();
            self.daily_report(None, today - chrono::Duration::days(1), today, None)
                .await
                .map_err(|e| e.error)?;
        }
        Ok(())
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// `channel:<id>` of each configured channel (its public tables).
    fn entities(&self) -> Vec<String> {
        self.config
            .channel_ids
            .iter()
            .map(|id| channel_entity(id))
            .collect()
    }

    /// With OAuth: the Analytics tables are those of a channel the token
    /// reads, found at each refresh.
    fn discovers_entities(&self) -> bool {
        self.token.is_some()
    }

    /// `analytics:<id>` of the first configured channel whose Analytics the
    /// token reads (one: the tables have no channel column).
    async fn discover_entities(&self) -> Result<Vec<String>> {
        if self.token.is_none() {
            return Ok(Vec::new());
        }
        let mut first = None;
        for id in &self.config.channel_ids {
            match self.analytics_probe(id).await {
                Ok(()) => return Ok(vec![format!("{ANALYTICS}{id}")]),
                Err(e) => {
                    first.get_or_insert(e);
                }
            }
        }
        match first {
            Some(e) => Err(e),
            None => Ok(Vec::new()),
        }
    }

    /// A channel: `channels.list` of its id lists it (public data: any key
    /// of a project with the Data API reads it). Its Analytics: a one-day
    /// report of that channel, which only its owner's token gets.
    async fn verify_entity(&self, entity: &str) -> Result<()> {
        if let Some(channel) = entity.strip_prefix(ANALYTICS) {
            return self.analytics_probe(channel).await;
        }
        let channel = entity.strip_prefix(CHANNEL).unwrap_or(entity);
        let answer = self
            .data_api(
                "channels",
                &[("part", "id"), ("id", channel), ("maxResults", "1")],
            )
            .await?;
        let listed = answer["items"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|item| item["id"].as_str() == Some(channel));
        if listed {
            Ok(())
        } else {
            Err(youtube_error(format!("YouTube has no channel {channel}")))
        }
    }

    /// The API key of a channel; the OAuth client and refresh token of its
    /// Analytics (secrets as SHA-256).
    fn credential_fingerprint(&self, entity: &str) -> String {
        if entity.starts_with(ANALYTICS) {
            self.config.oauth.as_ref().map_or_else(String::new, |o| {
                format!("{}\0{}", o.client_id, sha256_hex(&o.refresh_token))
            })
        } else {
            sha256_hex(&self.config.api_key)
        }
    }

    /// A new refresh: the `fresh` lists are read again, once.
    fn begin_refresh(&self) {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn entity_scope(&self, entity: &str) -> String {
        if entity.starts_with(ANALYTICS) {
            self.config.analytics_url.clone()
        } else {
            self.config.api_url.clone()
        }
    }

    /// A channel's rows by `channel_id`. The Analytics rows of before were
    /// the token owner's: taken over only when that was the one channel
    /// configured.
    fn legacy_rows(&self, entity: &str, table: &str, _legacy: &Path) -> Option<String> {
        if let Some(channel) = entity.strip_prefix(ANALYTICS) {
            let only = self.config.channel_ids.len() == 1 && self.config.channel_ids[0] == channel;
            return (only && matches!(table, "channel_daily" | "video_daily"))
                .then(|| "true".to_string());
        }
        let channel = entity.strip_prefix(CHANNEL)?;
        PUBLIC_TABLES.contains(&table).then(|| {
            format!(
                "CAST(o.channel_id AS VARCHAR) = {}",
                super::literal(channel)
            )
        })
    }

}

/// How the ids of entities start.
const CHANNEL: &str = "channel:";
const ANALYTICS: &str = "analytics:";

fn channel_entity(id: &str) -> String {
    format!("{CHANNEL}{id}")
}

/// Whether video item `v` is of a channel `store` holds.
fn is_of(store: &TableStore, v: &Value) -> bool {
    store.is_for(&channel_entity(v["snippet"]["channelId"].as_str().unwrap_or("")))
}

impl YoutubeSource {
    fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether a list read at `at` in refresh `generation` serves again:
    /// a `fresh` one only in the same refresh, another for [`REUSE_FOR`].
    fn reusable(&self, at: Instant, generation: u64, fresh: bool) -> bool {
        at.elapsed() < REUSE_FOR && (!fresh || generation == self.generation())
    }

    /// A one-day Analytics report of `channel`.
    async fn analytics_probe(&self, channel: &str) -> Result<()> {
        let today = self.today();
        self.daily_report(Some(channel), today - chrono::Duration::days(1), today, None)
            .await
            .map(drop)
            .map_err(|e| e.error)
    }
}
