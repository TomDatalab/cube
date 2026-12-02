//! Facebook Pages and their Instagram Business accounts
//! (`CUBEJS_DB_TYPE=meta`), from the Graph API, as tables of the `meta`
//! schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `pages` | id, name, category, link, fan_count, followers_count, instagram_business_account_id | snapshot |
//! | `page_daily` | date, page_id, one BIGINT column per page metric | merged by (page_id, date) |
//! | `page_posts` | id, page_id, created_time, message, permalink_url, reactions, comments, shares | posts of the last `days` days, merged by id |
//! | `ig_accounts` | id, page_id, username, name, followers_count, follows_count, media_count | snapshot |
//! | `ig_daily` | date, ig_user_id, one BIGINT column per Instagram metric | merged by (ig_user_id, date) |
//! | `ig_media` | id, ig_user_id, timestamp, media_type, media_product_type, caption, permalink, like_count, comments_count, one BIGINT column per media metric | media of the last `days` days, merged by id |
//!
//! The pages are `CUBEJS_DB_META_PAGE_IDS`, or every page the token
//! manages (`/me/accounts`). Each page's own page token, from that answer,
//! reads its insights, posts and Instagram account. The Instagram accounts
//! are the pages' `instagram_business_account`.
//!
//! Daily tables read `days` days the first time, then from
//! [`REFETCH_DAYS`] before each page's (account's) newest date stored, in
//! chunks of [`INSIGHTS_CHUNK_DAYS`] days, oldest first, each stored before the next
//! is asked for. A page or account that fails keeps its rows and does not
//! stop the others; the table's error is the first failure. A metric Meta
//! refuses (code 100) is left out of that fetch with one warning; its
//! column stays, null. Refreshed every 6 hours.
//!
//! # Configuration
//!
//! | Variable | Default |
//! |---|---|
//! | `CUBEJS_DB_META_ACCESS_TOKEN` | (required) a system-user or long-lived user token |
//! | `CUBEJS_DB_META_PAGE_IDS` | every page of `/me/accounts` |
//! | `CUBEJS_DB_META_PAGE_METRICS` | [`DEFAULT_PAGE_METRICS`] |
//! | `CUBEJS_DB_META_IG_METRICS` | [`DEFAULT_IG_METRICS`] |
//! | `CUBEJS_DB_META_IG_MEDIA_METRICS` | [`DEFAULT_IG_MEDIA_METRICS`] |
//! | `CUBEJS_DB_META_DAYS` | `90` (1 to 730) |
//! | `CUBEJS_DB_META_API_URL` | `https://graph.facebook.com` |
//! | `CUBEJS_DB_META_API_VERSION` | `v21.0` |

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::NaiveDate;
use serde_json::Value;

use super::{
    error_code, failed_result, failure, insight_date, meta_message, meta_rate_limited, number,
    parse_days, parse_list, parse_metrics, parse_version, plain_message, reader, text, timestamp,
    token_fingerprint, unix_day, window_start, Graph, DEFAULT_API_URL, INSIGHTS_CHUNK_DAYS,
    REFRESH_TTL,
};
use crate::api::http::HttpPolicy;
use crate::api::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_DAYS: u32 = 90;
/// Page and Instagram insights keep two years.
pub const MAX_DAYS: u32 = 730;
/// Days before an entity's newest date read again (Meta settles the last
/// days' insights late).
pub const REFETCH_DAYS: i64 = 3;
/// Page metrics with a daily value (`period=day`), as documented for
/// Graph API v21+ after the 2025 move to "views".
pub const DEFAULT_PAGE_METRICS: &str = "page_media_view,page_total_media_view_unique,\
page_post_engagements,page_video_views,page_daily_follows_unique,page_daily_unfollows_unique";
/// Instagram account metrics with a daily time series.
pub const DEFAULT_IG_METRICS: &str = "reach,follower_count";
/// Instagram media metrics (lifetime totals).
pub const DEFAULT_IG_MEDIA_METRICS: &str = "reach,saved,shares,total_interactions,views";
/// How long the pages (and their tokens) found once are used again: the
/// tables of one refresh share one lookup.
const PAGES_TTL: Duration = Duration::from_secs(5 * 60);

const POLICY: HttpPolicy = HttpPolicy::new("Meta", "meta")
    .rate_limited(meta_rate_limited)
    .with_message(meta_message);

const TABLES: &[&str] = &[
    "pages",
    "page_daily",
    "page_posts",
    "ig_accounts",
    "ig_daily",
    "ig_media",
];

const PAGES_COLUMNS: &[(&str, &str)] = &[
    ("id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("category", "VARCHAR"),
    ("link", "VARCHAR"),
    ("fan_count", "BIGINT"),
    ("followers_count", "BIGINT"),
    ("instagram_business_account_id", "VARCHAR"),
];

const POSTS_COLUMNS: &[(&str, &str)] = &[
    ("id", "VARCHAR"),
    ("page_id", "VARCHAR"),
    ("created_time", "TIMESTAMP"),
    ("message", "VARCHAR"),
    ("permalink_url", "VARCHAR"),
    ("reactions", "BIGINT"),
    ("comments", "BIGINT"),
    ("shares", "BIGINT"),
];

const IG_ACCOUNTS_COLUMNS: &[(&str, &str)] = &[
    ("id", "VARCHAR"),
    ("page_id", "VARCHAR"),
    ("username", "VARCHAR"),
    ("name", "VARCHAR"),
    ("followers_count", "BIGINT"),
    ("follows_count", "BIGINT"),
    ("media_count", "BIGINT"),
];

const IG_MEDIA_FIXED: &[(&str, &str)] = &[
    ("id", "VARCHAR"),
    ("ig_user_id", "VARCHAR"),
    ("timestamp", "TIMESTAMP"),
    ("media_type", "VARCHAR"),
    ("media_product_type", "VARCHAR"),
    ("caption", "VARCHAR"),
    ("permalink", "VARCHAR"),
    ("like_count", "BIGINT"),
    ("comments_count", "BIGINT"),
];

const PAGE_FIELDS: &str =
    "id,name,category,link,fan_count,followers_count,instagram_business_account,access_token";

/// Configuration of the `meta` connector. `Debug` never shows the token.
#[derive(Clone)]
pub struct MetaConfig {
    pub driver: DriverConfig,
    pub access_token: String,
    /// The pages; empty: every page of `/me/accounts`.
    pub page_ids: Vec<String>,
    pub page_metrics: Vec<&'static str>,
    pub ig_metrics: Vec<&'static str>,
    pub ig_media_metrics: Vec<&'static str>,
    pub days: u32,
    pub api_url: String,
    pub api_version: String,
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for MetaConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaConfig")
            .field("page_ids", &self.page_ids)
            .field("page_metrics", &self.page_metrics)
            .field("ig_metrics", &self.ig_metrics)
            .field("ig_media_metrics", &self.ig_media_metrics)
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("api_version", &self.api_version)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

impl MetaConfig {
    /// Reads the settings of `driver`'s data source from `env`.
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader(&driver, env);
        let access_token = read("CUBEJS_DB_META_ACCESS_TOKEN")?.ok_or_else(|| {
            DriverError::Config(
                "Meta needs CUBEJS_DB_META_ACCESS_TOKEN (a system-user or long-lived token)"
                    .to_string(),
            )
        })?;
        let page_ids = parse_list(&read("CUBEJS_DB_META_PAGE_IDS")?.unwrap_or_default());
        if let Some(bad) = page_ids
            .iter()
            .find(|id| !id.chars().all(|c| c.is_ascii_digit()))
        {
            return Err(DriverError::Config(format!(
                "CUBEJS_DB_META_PAGE_IDS: {bad} is not a page id (digits)"
            )));
        }
        let page_metrics = parse_metrics(
            "CUBEJS_DB_META_PAGE_METRICS",
            read("CUBEJS_DB_META_PAGE_METRICS")?.as_deref(),
            DEFAULT_PAGE_METRICS,
            &["date", "page_id"],
        )?;
        let ig_metrics = parse_metrics(
            "CUBEJS_DB_META_IG_METRICS",
            read("CUBEJS_DB_META_IG_METRICS")?.as_deref(),
            DEFAULT_IG_METRICS,
            &["date", "ig_user_id"],
        )?;
        let fixed: Vec<&str> = IG_MEDIA_FIXED.iter().map(|(n, _)| *n).collect();
        let ig_media_metrics = parse_metrics(
            "CUBEJS_DB_META_IG_MEDIA_METRICS",
            read("CUBEJS_DB_META_IG_MEDIA_METRICS")?.as_deref(),
            DEFAULT_IG_MEDIA_METRICS,
            &fixed,
        )?;
        let days = parse_days(
            "CUBEJS_DB_META_DAYS",
            read("CUBEJS_DB_META_DAYS")?.as_deref(),
            DEFAULT_DAYS,
            MAX_DAYS,
        )?;
        let api_url = read("CUBEJS_DB_META_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let api_version = parse_version(
            "CUBEJS_DB_META_API_VERSION",
            read("CUBEJS_DB_META_API_VERSION")?.as_deref(),
        )?;
        // The connection's own directory (the cache of before was named
        // by all of this); the data is kept per page, whatever the metric
        // lists (a metric added is a column null in older rows).
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "meta\0{api_url}\0{}\0{}\0{}\0{}\0{}",
                page_ids.join(","),
                page_metrics.join(","),
                ig_metrics.join(","),
                ig_media_metrics.join(","),
                token_fingerprint(&access_token)
            ),
        );
        Ok(Self {
            driver,
            access_token,
            page_ids,
            page_metrics,
            ig_metrics,
            ig_media_metrics,
            days,
            api_url,
            api_version,
            cache_dir,
        })
    }
}

/// A page found for the token. `Debug` never shows its token.
#[derive(Clone)]
struct Page {
    id: String,
    /// The page's own token, when Meta gave one.
    token: Option<String>,
    ig_id: Option<String>,
    /// The `pages` row.
    row: Vec<Value>,
}

impl std::fmt::Debug for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Page")
            .field("id", &self.id)
            .field("ig_id", &self.ig_id)
            .finish_non_exhaustive()
    }
}

/// The pages found, and the configured ones that could not be read.
#[derive(Debug, Clone, Default)]
struct Pages {
    found: Vec<Page>,
    failed: Vec<(String, String)>,
}

/// Pages and Instagram as an [`ApiSource`].
pub struct MetaSource {
    config: MetaConfig,
    graph: Graph,
    today: std::sync::Mutex<Option<NaiveDate>>,
    pages: tokio::sync::Mutex<Option<(Instant, Arc<Pages>)>>,
}

impl std::fmt::Debug for MetaSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

fn metric_columns(
    fixed: &[(&'static str, &'static str)],
    metrics: &[&'static str],
) -> Vec<(&'static str, &'static str)> {
    fixed
        .iter()
        .copied()
        .chain(metrics.iter().map(|m| (*m, "BIGINT")))
        .collect()
}

impl MetaSource {
    pub fn new(config: MetaConfig) -> Self {
        let graph = Graph::new(
            POLICY,
            &config.cache_dir,
            &config.api_url,
            &config.api_version,
        );
        Self {
            config,
            graph,
            today: std::sync::Mutex::new(None),
            pages: tokio::sync::Mutex::new(None),
        }
    }

    pub fn meta_config(&self) -> &MetaConfig {
        &self.config
    }

    /// The day the windows end at (tests); UTC today when `None`.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *crate::api::lock(&self.today) = day;
    }

    fn today(&self) -> NaiveDate {
        crate::api::lock(&self.today).unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    /// The first day a fetch reads (posts and media: their creation).
    fn floor(&self) -> NaiveDate {
        window_start(self.today(), self.config.days, None, 0)
    }

    /// The pages, found once per [`PAGES_TTL`]: the configured ones (each
    /// read alone, so one that fails does not hide the others), else every
    /// page of `/me/accounts`.
    async fn pages(&self) -> Result<Arc<Pages>> {
        let mut cached = self.pages.lock().await;
        if let Some((at, pages)) = cached.as_ref() {
            if at.elapsed() < PAGES_TTL {
                return Ok(pages.clone());
            }
        }
        let token = &self.config.access_token;
        let mut pages = Pages::default();
        if self.config.page_ids.is_empty() {
            let mut found = Vec::new();
            self.graph
                .get_all(
                    "me/accounts",
                    &[("fields", PAGE_FIELDS), ("limit", "100")],
                    token,
                    |data| {
                        found.extend(data);
                        true
                    },
                )
                .await?;
            pages.found = found.iter().filter_map(page_of).collect();
        } else {
            for id in &self.config.page_ids {
                match self.graph.get(id, &[("fields", PAGE_FIELDS)], token).await {
                    Ok(v) => match page_of(&v) {
                        Some(page) => pages.found.push(page),
                        None => pages
                            .failed
                            .push((id.clone(), format!("Meta: page {id} not found"))),
                    },
                    Err(e) => pages.failed.push((id.clone(), e.message)),
                }
            }
        }
        let pages = Arc::new(pages);
        *cached = Some((Instant::now(), pages.clone()));
        Ok(pages)
    }

    /// [`Self::pages`] of the entities `store` holds.
    async fn pages_for(&self, store: &TableStore) -> Result<Arc<Pages>> {
        let pages = self.pages().await?;
        if store.entity().is_none() {
            return Ok(pages);
        }
        Ok(Arc::new(Pages {
            found: pages
                .found
                .iter()
                .filter(|p| store.is_for(&p.id))
                .cloned()
                .collect(),
            failed: pages
                .failed
                .iter()
                .filter(|(id, _)| store.is_for(id))
                .cloned()
                .collect(),
        }))
    }

    fn token_of<'a>(&'a self, page: &'a Page) -> &'a str {
        page.token.as_deref().unwrap_or(&self.config.access_token)
    }

    /// A snapshot: replaced whole when every page answered; else the rows
    /// read are merged by id (a page that failed keeps its last row) and
    /// the first failure is the error.
    async fn store_snapshot(
        &self,
        store: &TableStore,
        table: &str,
        columns: &[(&str, &str)],
        rows: Vec<Vec<Value>>,
        failed: Vec<(String, String)>,
    ) -> Result<()> {
        if failed.is_empty() {
            return store.write(table, columns, rows).await;
        }
        if !rows.is_empty() {
            store.merge_by(table, "id", columns, rows).await?;
        }
        Err(failure("Meta", "meta", failed))
    }

    async fn fetch_pages(&self, store: &TableStore, columns: &[(&str, &str)]) -> Result<()> {
        let pages = self.pages_for(store).await?;
        let rows = pages.found.iter().map(|p| p.row.clone()).collect();
        self.store_snapshot(store, "pages", columns, rows, pages.failed.clone())
            .await
    }

    async fn fetch_ig_accounts(&self, store: &TableStore, columns: &[(&str, &str)]) -> Result<()> {
        let pages = self.pages_for(store).await?;
        let mut failed = pages.failed.clone();
        let mut rows = Vec::new();
        for page in &pages.found {
            let Some(ig) = &page.ig_id else { continue };
            match self
                .graph
                .get(
                    ig,
                    &[(
                        "fields",
                        "id,username,name,followers_count,follows_count,media_count",
                    )],
                    self.token_of(page),
                )
                .await
            {
                Ok(v) => rows.push(vec![
                    Value::String(ig.clone()),
                    Value::String(page.id.clone()),
                    text(&v["username"]),
                    text(&v["name"]),
                    number(&v["followers_count"]),
                    number(&v["follows_count"]),
                    number(&v["media_count"]),
                ]),
                Err(e) => failed.push((ig.clone(), e.message)),
            }
        }
        self.store_snapshot(store, "ig_accounts", columns, rows, failed)
            .await
    }

    /// One entity's daily insights (`{id}/insights`, `period=day`) from
    /// its own window to today, [`INSIGHTS_CHUNK_DAYS`] at a time, each chunk merged
    /// by (`key`, date) before the next is asked for.
    #[allow(clippy::too_many_arguments)]
    async fn daily_of(
        &self,
        store: &TableStore,
        table: &str,
        key: &str,
        columns: &[(&str, &str)],
        id: &str,
        token: &str,
        metrics: &[&'static str],
        newest: Option<NaiveDate>,
        warned: &mut HashSet<&'static str>,
    ) -> std::result::Result<(), DriverError> {
        let today = self.today();
        let from = window_start(today, self.config.days, newest, REFETCH_DAYS);
        let chunks = chunks_ending_today(from, today);
        let last = chunks.len().saturating_sub(1);
        let mut skipped = None;
        for (i, (start, end)) in chunks.into_iter().enumerate() {
            // A day's value ends at 07:00 UTC the next day (see
            // [`insight_date`]): asked from a day before to two days after.
            let since = unix_day(start - chrono::Duration::days(1));
            let until = unix_day(end + chrono::Duration::days(2));
            let path = format!("{id}/insights");
            let answer = self
                .graph
                .insights_dropping_invalid(metrics, warned, |metric| {
                    let (path, since, until) = (&path, &since, &until);
                    async move {
                        self.graph
                            .get(
                                path,
                                &[
                                    ("metric", metric.as_str()),
                                    ("period", "day"),
                                    ("since", since),
                                    ("until", until),
                                ],
                                token,
                            )
                            .await
                    }
                })
                .await;
            let data = match answer {
                Ok((data, _)) => data,
                // Every metric refused for an older chunk: a range the
                // metrics do not cover (Instagram's follower_count keeps 30
                // days). It is skipped so the later chunks are read and
                // stored (the next window starts from them, so it is not
                // asked again). Refused for the newest chunk too, the
                // request itself is wrong (a page that does not exist is
                // code 100 as well): the entity fails.
                Err(e) if error_code(&e) == Some(100) && i < last => {
                    match &mut skipped {
                        Some((_, to, _)) => *to = end,
                        None => skipped = Some((start, end, e.message)),
                    }
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if let Some((from, to, message)) = skipped.take() {
                log::warn!(
                    "{}: {id}: every metric was refused from {from} to {to}, those days are left out: {message}",
                    self.graph.service()
                );
            }
            let mut by_day: BTreeMap<NaiveDate, HashMap<&str, Value>> = BTreeMap::new();
            for entry in &data {
                let Some(name) = entry["name"].as_str() else {
                    continue;
                };
                if entry["period"].as_str().is_some_and(|p| p != "day") {
                    continue;
                }
                let Some(metric) = metrics.iter().find(|m| **m == name) else {
                    continue;
                };
                for value in entry["values"].as_array().into_iter().flatten() {
                    let Some(date) = value["end_time"].as_str().and_then(insight_date) else {
                        continue;
                    };
                    if date < start || date > end {
                        continue;
                    }
                    by_day
                        .entry(date)
                        .or_default()
                        .insert(*metric, number(&value["value"]));
                }
            }
            if by_day.is_empty() {
                continue;
            }
            let rows: Vec<Vec<Value>> = by_day
                .into_iter()
                .map(|(date, mut values)| {
                    let mut row = vec![
                        Value::String(date.format("%Y-%m-%d").to_string()),
                        Value::String(id.to_string()),
                    ];
                    row.extend(
                        metrics
                            .iter()
                            .map(|m| values.remove(m).unwrap_or(Value::Null)),
                    );
                    row
                })
                .collect();
            store
                .merge_by_keys(table, &[key, "date"], columns, rows)
                .await?;
        }
        Ok(())
    }

    async fn fetch_page_daily(&self, store: &TableStore, columns: &[(&str, &str)]) -> Result<()> {
        let pages = self.pages_for(store).await?;
        let newest = store.max_date_by("page_daily", "date", "page_id").await?;
        let mut failed = pages.failed.clone();
        let mut warned = HashSet::new();
        for page in &pages.found {
            if let Err(e) = self
                .daily_of(
                    store,
                    "page_daily",
                    "page_id",
                    columns,
                    &page.id,
                    self.token_of(page),
                    &self.config.page_metrics,
                    newest.get(&page.id).copied(),
                    &mut warned,
                )
                .await
            {
                failed.push((page.id.clone(), plain_message(&e)));
            }
        }
        failed_result("Meta", "meta", failed)
    }

    async fn fetch_ig_daily(&self, store: &TableStore, columns: &[(&str, &str)]) -> Result<()> {
        let pages = self.pages_for(store).await?;
        let newest = store.max_date_by("ig_daily", "date", "ig_user_id").await?;
        let mut failed = pages.failed.clone();
        let mut warned = HashSet::new();
        for page in &pages.found {
            let Some(ig) = &page.ig_id else { continue };
            if let Err(e) = self
                .daily_of(
                    store,
                    "ig_daily",
                    "ig_user_id",
                    columns,
                    ig,
                    self.token_of(page),
                    &self.config.ig_metrics,
                    newest.get(ig).copied(),
                    &mut warned,
                )
                .await
            {
                failed.push((ig.clone(), plain_message(&e)));
            }
        }
        failed_result("Meta", "meta", failed)
    }

    /// Each page's posts created in the last `days` days, with their
    /// reaction, comment and share counts; merged by id page by page.
    async fn fetch_posts(&self, store: &TableStore, columns: &[(&str, &str)]) -> Result<()> {
        let pages = self.pages_for(store).await?;
        let mut failed = pages.failed.clone();
        let since = unix_day(self.floor());
        for page in &pages.found {
            let mut rows = Vec::new();
            let listed = self
                .graph
                .get_all(
                    &format!("{}/posts", page.id),
                    &[
                        (
                            "fields",
                            "id,created_time,message,permalink_url,shares,\
                             reactions.summary(total_count).limit(0),\
                             comments.summary(total_count).limit(0)",
                        ),
                        ("since", &since),
                        ("limit", "100"),
                    ],
                    self.token_of(page),
                    |data| {
                        rows.extend(data.iter().map(|p| {
                            vec![
                                text(&p["id"]),
                                Value::String(page.id.clone()),
                                timestamp(&p["created_time"]),
                                text(&p["message"]),
                                text(&p["permalink_url"]),
                                number(&p["reactions"]["summary"]["total_count"]),
                                number(&p["comments"]["summary"]["total_count"]),
                                // A post never shared has no `shares`.
                                match number(&p["shares"]["count"]) {
                                    Value::Null => Value::from(0),
                                    n => n,
                                },
                            ]
                        }));
                        true
                    },
                )
                .await;
            match listed {
                Ok(()) if !rows.is_empty() => {
                    store.merge_by("page_posts", "id", columns, rows).await?
                }
                Ok(()) => {}
                Err(e) => failed.push((page.id.clone(), e.message)),
            }
        }
        failed_result("Meta", "meta", failed)
    }

    /// Each Instagram account's media of the last `days` days (newest
    /// first: the listing stops at the first older one), with their
    /// insights; merged by id account by account.
    async fn fetch_ig_media(&self, store: &TableStore, columns: &[(&str, &str)]) -> Result<()> {
        let pages = self.pages_for(store).await?;
        let mut failed = pages.failed.clone();
        let floor = self.floor();
        let metrics = &self.config.ig_media_metrics;
        let mut warned = HashSet::new();
        // The metrics refused for a kind of media (type, product type) in
        // this fetch are not asked for again for that kind.
        let mut refused_for: HashMap<(String, String), Vec<&'static str>> = HashMap::new();
        for page in &pages.found {
            let Some(ig) = &page.ig_id else { continue };
            let token = self.token_of(page);
            let mut media = Vec::new();
            let listed = self
                .graph
                .get_all(
                    &format!("{ig}/media"),
                    &[
                        (
                            "fields",
                            "id,timestamp,media_type,media_product_type,caption,permalink,\
                             like_count,comments_count",
                        ),
                        ("limit", "100"),
                    ],
                    token,
                    |data| {
                        let mut more = true;
                        for m in data {
                            let created = m["timestamp"].as_str().and_then(|t| {
                                chrono::DateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%z").ok()
                            });
                            match created {
                                Some(t) if t.date_naive() < floor => more = false,
                                _ => media.push(m),
                            }
                        }
                        more
                    },
                )
                .await;
            if let Err(e) = listed {
                failed.push((ig.clone(), e.message));
                continue;
            }
            let mut rows = Vec::with_capacity(media.len());
            let mut account_error = None;
            for m in &media {
                let Some(id) = m["id"].as_str() else { continue };
                let kind = (
                    m["media_type"].as_str().unwrap_or("").to_string(),
                    m["media_product_type"].as_str().unwrap_or("").to_string(),
                );
                let refused = refused_for.entry(kind).or_default();
                let asked: Vec<&'static str> = metrics
                    .iter()
                    .copied()
                    .filter(|metric| !refused.contains(metric))
                    .collect();
                let mut values: HashMap<&str, Value> = HashMap::new();
                if !asked.is_empty() {
                    let path = format!("{id}/insights");
                    let answer = self
                        .graph
                        .insights_dropping_invalid(&asked, &mut warned, |metric| {
                            let path = &path;
                            async move {
                                self.graph
                                    .get(path, &[("metric", metric.as_str())], token)
                                    .await
                            }
                        })
                        .await;
                    match answer {
                        Ok((data, newly_refused)) => {
                            refused.extend(newly_refused);
                            for entry in &data {
                                let Some(name) = entry["name"].as_str() else {
                                    continue;
                                };
                                let value = match entry["values"][0]["value"] {
                                    Value::Null => &entry["total_value"]["value"],
                                    ref v => v,
                                };
                                if let Some(metric) = asked.iter().find(|m| **m == name) {
                                    values.insert(*metric, number(value));
                                }
                            }
                        }
                        // No insights for this media (too few viewers,
                        // posted before the account was a business one):
                        // its metrics stay null.
                        Err(e) if matches!(error_code(&e), Some(10 | 100)) => {
                            log::debug!("Meta: no insights for an Instagram media: {}", e.message);
                        }
                        Err(e) => {
                            account_error = Some(e.message);
                            break;
                        }
                    }
                }
                let mut row = vec![
                    Value::String(id.to_string()),
                    Value::String(ig.clone()),
                    timestamp(&m["timestamp"]),
                    text(&m["media_type"]),
                    text(&m["media_product_type"]),
                    text(&m["caption"]),
                    text(&m["permalink"]),
                    number(&m["like_count"]),
                    number(&m["comments_count"]),
                ];
                row.extend(
                    metrics
                        .iter()
                        .map(|metric| values.remove(metric).unwrap_or(Value::Null)),
                );
                rows.push(row);
            }
            if let Some(e) = account_error {
                failed.push((ig.clone(), e));
                continue;
            }
            if !rows.is_empty() {
                store.merge_by("ig_media", "id", columns, rows).await?;
            }
        }
        failed_result("Meta", "meta", failed)
    }
}

/// `from..=today` in chunks of at most [`INSIGHTS_CHUNK_DAYS`] days, oldest
/// first, the newest one ending today and full: the last days (all a
/// range-limited metric such as Instagram's follower_count has) are in
/// one call.
fn chunks_ending_today(from: NaiveDate, today: NaiveDate) -> Vec<(NaiveDate, NaiveDate)> {
    let mut chunks = Vec::new();
    let mut end = today;
    while end >= from {
        let start = (end - chrono::Duration::days(INSIGHTS_CHUNK_DAYS - 1)).max(from);
        chunks.push((start, end));
        end = start - chrono::Duration::days(1);
    }
    chunks.reverse();
    chunks
}

/// A page from `/me/accounts` or `/{page-id}`.
fn page_of(v: &Value) -> Option<Page> {
    let id = v["id"].as_str()?.to_string();
    let ig_id = v["instagram_business_account"]["id"]
        .as_str()
        .map(str::to_string);
    Some(Page {
        token: v["access_token"].as_str().map(str::to_string),
        row: vec![
            Value::String(id.clone()),
            text(&v["name"]),
            text(&v["category"]),
            text(&v["link"]),
            number(&v["fan_count"]),
            number(&v["followers_count"]),
            ig_id.clone().map(Value::String).unwrap_or(Value::Null),
        ],
        id,
        ig_id,
    })
}

#[async_trait]
impl ApiSource for MetaSource {
    fn schema(&self) -> &'static str {
        "meta"
    }

    fn service_name(&self) -> &'static str {
        "Meta"
    }

    fn refresh_ttl(&self) -> Duration {
        REFRESH_TTL
    }

    fn tables(&self) -> &'static [&'static str] {
        TABLES
    }

    fn columns(&self, table: &str) -> Vec<(&'static str, &'static str)> {
        match table {
            "pages" => PAGES_COLUMNS.to_vec(),
            "page_daily" => metric_columns(
                &[("date", "DATE"), ("page_id", "VARCHAR")],
                &self.config.page_metrics,
            ),
            "page_posts" => POSTS_COLUMNS.to_vec(),
            "ig_accounts" => IG_ACCOUNTS_COLUMNS.to_vec(),
            "ig_daily" => metric_columns(
                &[("date", "DATE"), ("ig_user_id", "VARCHAR")],
                &self.config.ig_metrics,
            ),
            "ig_media" => metric_columns(IG_MEDIA_FIXED, &self.config.ig_media_metrics),
            _ => Vec::new(),
        }
    }

    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let columns = self.columns(table);
        match table {
            "pages" => self.fetch_pages(store, &columns).await,
            "page_daily" => self.fetch_page_daily(store, &columns).await,
            "page_posts" => self.fetch_posts(store, &columns).await,
            "ig_accounts" => self.fetch_ig_accounts(store, &columns).await,
            "ig_daily" => self.fetch_ig_daily(store, &columns).await,
            "ig_media" => self.fetch_ig_media(store, &columns).await,
            _ => Err(DriverError::Config(format!("Meta has no table {table}"))),
        }
    }

    /// Who the token is (`/me`).
    async fn probe(&self) -> Result<()> {
        self.graph
            .get("me", &[("fields", "id")], &self.config.access_token)
            .await?;
        Ok(())
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The configured pages (none: those of `/me/accounts`, found at each
    /// refresh).
    fn entities(&self) -> Vec<String> {
        self.config.page_ids.clone()
    }

    fn discovers_entities(&self) -> bool {
        self.config.page_ids.is_empty()
    }

    async fn discover_entities(&self) -> Result<Vec<String>> {
        Ok(self.pages().await?.found.iter().map(|p| p.id.clone()).collect())
    }

    /// The page read with its own page token (`/{page-id}?fields=id`): only
    /// a token that manages the page gets one. A page looked up without
    /// one is refused (any token reads a public page's `id`, which proves
    /// nothing about its insights). Its Instagram account is stored with it.
    async fn verify_entity(&self, page_id: &str) -> Result<()> {
        let pages = self.pages().await?;
        let Some(page) = pages.found.iter().find(|p| p.id == page_id) else {
            let why = pages
                .failed
                .iter()
                .find(|(id, _)| id == page_id)
                .map(|(_, e)| e.clone())
                .unwrap_or_else(|| format!("Meta: page {page_id} is not among the token's pages"));
            return Err(DriverError::Connection {
                pool_name: "meta".to_string(),
                message: why,
            });
        };
        let Some(token) = page.token.as_deref() else {
            // Worded as an HTTP refusal: a check made before is forgotten.
            return Err(DriverError::Connection {
                pool_name: "meta".to_string(),
                message: format!(
                    "Meta (403): page {page_id} gave this token no page access token \
                     (the token does not manage the page)"
                ),
            });
        };
        self.graph.get(page_id, &[("fields", "id")], token).await?;
        Ok(())
    }

    /// The pages are looked up again for each refresh (a lookup that
    /// failed is not kept for the next).
    fn begin_refresh(&self) {
        if let Ok(mut cached) = self.pages.try_lock() {
            *cached = None;
        }
    }

    fn denies_access(&self, error: &DriverError) -> bool {
        super::meta_denied(&error.to_string())
    }

    fn credential_fingerprint(&self, _page_id: &str) -> String {
        token_fingerprint(&self.config.access_token)
    }

    /// The API's URL: the metric lists are not part of it (a metric added
    /// is a new column, null in the rows stored before; one taken out keeps
    /// its column in the files, for when it is listed again).
    fn entity_scope(&self, _page_id: &str) -> String {
        self.config.api_url.clone()
    }

    fn legacy_rows(&self, page_id: &str, table: &str, legacy: &Path) -> Option<String> {
        let id = crate::api::literal(page_id);
        Some(match table {
            "pages" => format!("CAST(o.id AS VARCHAR) = {id}"),
            "page_daily" | "page_posts" | "ig_accounts" => {
                format!("CAST(o.page_id AS VARCHAR) = {id}")
            }
            // Instagram rows by the account of the page, from the old
            // `ig_accounts`.
            "ig_daily" | "ig_media" => {
                let accounts = legacy.join("ig_accounts.parquet");
                if !accounts.is_file() {
                    return None;
                }
                format!(
                    "CAST(o.ig_user_id AS VARCHAR) IN (SELECT CAST(a.id AS VARCHAR) FROM read_parquet({}) a \
                     WHERE CAST(a.page_id AS VARCHAR) = {id})",
                    crate::api::literal(&accounts.to_string_lossy())
                )
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
