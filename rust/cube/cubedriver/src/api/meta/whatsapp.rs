//! WhatsApp Business accounts (`CUBEJS_DB_TYPE=whatsapp`), from the
//! WhatsApp Business Management API (Graph API), as tables of the
//! `whatsapp` schema. Each WhatsApp Business account (WABA) is an entity.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `phone_numbers` | waba_id, id, display_phone_number, verified_name, quality_rating, messaging_limit | snapshot |
//! | `templates` | waba_id, id, name, language, category, status | snapshot |
//! | `message_daily` | date, waba_id, phone_number_id, display_phone_number, sent, delivered | per WABA and date range |
//! | `pricing_daily` | date, waba_id, country, pricing_category, pricing_type, volume, cost | per WABA and date range |
//! | `template_daily` | date, waba_id, template_id, sent, delivered, read, clicked | per WABA and date range |
//!
//! * `phone_numbers`: `/{waba}/phone_numbers`; `messaging_limit` is
//!   `whatsapp_business_manager_messaging_limit` (`TIER_1K`, ...), which
//!   replaced the deprecated `messaging_limit_tier`.
//! * `templates`: `/{waba}/message_templates`.
//! * `message_daily`: the WABA's `analytics` field (`granularity(DAY)`),
//!   asked once per phone number (`phone_numbers([digits])`), since its
//!   data points do not name the number.
//! * `pricing_daily`: the `pricing_analytics` field (per-message pricing,
//!   which replaced `conversation_analytics` in July 2025),
//!   `granularity(DAILY)` by `PRICING_CATEGORY`, `PRICING_TYPE` and
//!   `COUNTRY` (`.dimensions(PRICING_CATEGORY,PRICING_TYPE,COUNTRY)`, as
//!   Meta documents it); `cost` in the WABA's currency.
//! * `template_daily`: `/{waba}/template_analytics`, at most
//!   [`TEMPLATE_IDS_PER_CALL`] template ids per call, at most
//!   [`TEMPLATE_MAX_DAYS`] days back; `clicked` adds up every button's
//!   clicks. Template analytics must be confirmed once for the WABA
//!   (`is_enabled_for_insights`); until then Meta answers code 200007 (or
//!   200005, not available for the account), the table stays empty for
//!   that WABA with one warning per refresh, and the other tables are not
//!   affected.
//!
//! The lists follow `paging.next`. Daily tables read `days` days the first
//! time, then from [`REFETCH_DAYS`] before each WABA's newest date stored,
//! [`super::CHUNK_DAYS`] days per call, oldest first, each chunk replacing
//! that WABA's rows of its dates. Only what Meta returns is stored: a day
//! without a data point has no row. A WABA that fails keeps its rows and
//! does not stop the others. Rate limits (Graph codes 4, 17, 32, 613,
//! 80000 to 80014, among them WhatsApp's 80008) are retried and marked.
//! Refreshed every 6 hours.
//!
//! # Configuration
//!
//! | Variable | Default |
//! |---|---|
//! | `CUBEJS_DB_WHATSAPP_ACCESS_TOKEN` | (required) a system-user token with `whatsapp_business_management` |
//! | `CUBEJS_DB_WHATSAPP_WABA_IDS` | (required) WABA ids, comma-separated |
//! | `CUBEJS_DB_WHATSAPP_DAYS` | `90` (1 to 364) |
//! | `CUBEJS_DB_WHATSAPP_API_URL` | `https://graph.facebook.com` |
//! | `CUBEJS_DB_WHATSAPP_API_VERSION` | `v26.0` |

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use serde_json::{json, Value};

use super::{
    date_chunks, error_code, failed_result, failure, meta_message, meta_rate_limited, number,
    parse_days, parse_list, parse_version, reader, text, token_fingerprint, unix_day, window_start,
    Graph, CHUNK_DAYS, DEFAULT_API_URL, REFRESH_TTL,
};
use crate::api::http::{ApiError, HttpPolicy};
use crate::api::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

const SERVICE: &str = "WhatsApp Business";
/// The words of a WABA the token may not load (a refusal).
const NOT_READABLE: &str = "the token may not read WhatsApp Business account";

/// Meta's `error.error_subcode` of a failed call.
fn error_subcode(e: &ApiError) -> Option<i64> {
    e.body.as_ref().and_then(|b| b["error"]["error_subcode"].as_i64())
}
pub const DEFAULT_DAYS: u32 = 90;
/// Messaging and pricing analytics look back one year: today and the 364
/// before (a start a full 365 days back is past it).
pub const MAX_DAYS: u32 = 364;
/// Days before a WABA's newest date read again.
pub const REFETCH_DAYS: i64 = 7;
/// Template analytics look back 90 days: today and the 89 before.
pub const TEMPLATE_MAX_DAYS: u32 = 89;
/// The most template ids `template_analytics` takes per call.
pub const TEMPLATE_IDS_PER_CALL: usize = 10;
/// Items asked for per page of a list.
pub const PAGE_LIMIT: &str = "100";
/// Template analytics codes that say they are off for the WABA: not
/// confirmed yet (200007), not available for it (200005).
const INSIGHTS_OFF: [i64; 2] = [200_007, 200_005];

const POLICY: HttpPolicy = HttpPolicy::new(SERVICE, "whatsapp")
    .rate_limited(meta_rate_limited)
    .with_message(meta_message);

const TABLES: &[&str] = &[
    "phone_numbers",
    "templates",
    "message_daily",
    "pricing_daily",
    "template_daily",
];

const PHONE_NUMBERS: &[(&str, &str)] = &[
    ("waba_id", "VARCHAR"),
    ("id", "VARCHAR"),
    ("display_phone_number", "VARCHAR"),
    ("verified_name", "VARCHAR"),
    ("quality_rating", "VARCHAR"),
    ("messaging_limit", "VARCHAR"),
];

const TEMPLATES: &[(&str, &str)] = &[
    ("waba_id", "VARCHAR"),
    ("id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("language", "VARCHAR"),
    ("category", "VARCHAR"),
    ("status", "VARCHAR"),
];

const MESSAGE_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("waba_id", "VARCHAR"),
    ("phone_number_id", "VARCHAR"),
    ("display_phone_number", "VARCHAR"),
    ("sent", "BIGINT"),
    ("delivered", "BIGINT"),
];

const PRICING_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("waba_id", "VARCHAR"),
    ("country", "VARCHAR"),
    ("pricing_category", "VARCHAR"),
    ("pricing_type", "VARCHAR"),
    ("volume", "BIGINT"),
    ("cost", "DOUBLE"),
];

const TEMPLATE_DAILY: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("waba_id", "VARCHAR"),
    ("template_id", "VARCHAR"),
    ("sent", "BIGINT"),
    ("delivered", "BIGINT"),
    ("read", "BIGINT"),
    ("clicked", "BIGINT"),
];

const PHONE_FIELDS: &str =
    "id,display_phone_number,verified_name,quality_rating,whatsapp_business_manager_messaging_limit";
const TEMPLATE_FIELDS: &str = "id,name,language,category,status";

/// Configuration of the `whatsapp` connector. `Debug` never shows the
/// token.
#[derive(Clone)]
pub struct WhatsAppConfig {
    pub driver: DriverConfig,
    pub access_token: String,
    pub waba_ids: Vec<String>,
    pub days: u32,
    pub api_url: String,
    pub api_version: String,
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for WhatsAppConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WhatsAppConfig")
            .field("waba_ids", &self.waba_ids)
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("api_version", &self.api_version)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

impl WhatsAppConfig {
    /// Reads the settings of `driver`'s data source from `env`.
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader(&driver, env);
        let access_token = read("CUBEJS_DB_WHATSAPP_ACCESS_TOKEN")?.ok_or_else(|| {
            DriverError::Config(
                "WhatsApp Business needs CUBEJS_DB_WHATSAPP_ACCESS_TOKEN (a system-user token \
                 with whatsapp_business_management)"
                    .to_string(),
            )
        })?;
        let waba_ids = parse_list(&read("CUBEJS_DB_WHATSAPP_WABA_IDS")?.unwrap_or_default());
        if waba_ids.is_empty() {
            return Err(DriverError::Config(
                "WhatsApp Business needs CUBEJS_DB_WHATSAPP_WABA_IDS (the WhatsApp Business \
                 account ids, comma-separated)"
                    .to_string(),
            ));
        }
        if let Some(bad) = waba_ids
            .iter()
            .find(|id| !id.chars().all(|c| c.is_ascii_digit()))
        {
            return Err(DriverError::Config(format!(
                "CUBEJS_DB_WHATSAPP_WABA_IDS: {bad} is not a WhatsApp Business account id (digits)"
            )));
        }
        let days = parse_days(
            "CUBEJS_DB_WHATSAPP_DAYS",
            read("CUBEJS_DB_WHATSAPP_DAYS")?.as_deref(),
            DEFAULT_DAYS,
            MAX_DAYS,
        )?;
        let api_url = read("CUBEJS_DB_WHATSAPP_API_URL")?
            .unwrap_or_else(|| DEFAULT_API_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        let api_version = parse_version(
            "CUBEJS_DB_WHATSAPP_API_VERSION",
            read("CUBEJS_DB_WHATSAPP_API_VERSION")?.as_deref(),
        )?;
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "whatsapp\0{api_url}\0{}\0{}",
                waba_ids.join(","),
                token_fingerprint(&access_token)
            ),
        );
        Ok(Self {
            driver,
            access_token,
            waba_ids,
            days,
            api_url,
            api_version,
            cache_dir,
        })
    }
}

/// The WhatsApp Business Management API as an [`ApiSource`].
pub struct WhatsAppSource {
    config: WhatsAppConfig,
    graph: Graph,
    today: std::sync::Mutex<Option<NaiveDate>>,
    /// WABAs whose template analytics were refused as off this refresh.
    insights_off: std::sync::Mutex<BTreeSet<String>>,
}

impl std::fmt::Debug for WhatsAppSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WhatsAppSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl WhatsAppSource {
    pub fn new(config: WhatsAppConfig) -> Self {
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
            insights_off: std::sync::Mutex::new(BTreeSet::new()),
        }
    }

    pub fn whatsapp_config(&self) -> &WhatsAppConfig {
        &self.config
    }

    /// The day the windows end at (tests); UTC today when `None`.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *crate::api::lock(&self.today) = day;
    }

    fn today(&self) -> NaiveDate {
        crate::api::lock(&self.today).unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    /// The WABAs whose template analytics Meta answered as not enabled (or
    /// not available) in the last refresh.
    pub fn template_insights_off(&self) -> BTreeSet<String> {
        crate::api::lock(&self.insights_off).clone()
    }
}

/// A daily table, by what it is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Daily {
    /// The `analytics` field, per phone number.
    Messages,
    /// The `pricing_analytics` field.
    Pricing,
    /// `/{waba}/template_analytics`, per batch of template ids.
    Templates,
}

/// What a WABA's daily calls need besides the dates: its phone numbers
/// (id and display number) or its template ids.
enum Context {
    None,
    Phones(Vec<(String, String)>),
    Templates(Vec<String>),
}

impl WhatsAppSource {
    /// The configured WABAs `store` holds.
    fn wabas_for(&self, store: &TableStore) -> Vec<String> {
        self.config
            .waba_ids
            .iter()
            .filter(|w| store.is_for(w))
            .cloned()
            .collect()
    }

    /// Every item of `/{waba}/{edge}`, following `paging.next`, each id
    /// once.
    async fn list(
        &self,
        waba: &str,
        edge: &str,
        fields: &str,
    ) -> std::result::Result<Vec<Value>, ApiError> {
        let mut ids = HashSet::new();
        let mut items = Vec::new();
        self.graph
            .get_all(
                &format!("{waba}/{edge}"),
                &[("fields", fields), ("limit", PAGE_LIMIT)],
                &self.config.access_token,
                |data| {
                    for item in data {
                        let fresh = match text(&item["id"]) {
                            Value::String(id) => ids.insert(id),
                            _ => true,
                        };
                        if fresh {
                            items.push(item);
                        }
                    }
                    true
                },
            )
            .await?;
        Ok(items)
    }

    /// A snapshot of every WABA's `edge`: a WABA's rows replaced whole when
    /// every WABA answered; else the rows read are merged by id (a WABA that
    /// failed keeps its last rows) and the first failure is the error.
    async fn fetch_snapshot(
        &self,
        store: &TableStore,
        table: &str,
        columns: &[(&str, &str)],
        edge: &str,
        fields: &str,
        row: impl Fn(&str, &Value) -> Vec<Value>,
    ) -> Result<()> {
        let mut failed = Vec::new();
        let mut rows = Vec::new();
        for waba in self.wabas_for(store) {
            match self.list(&waba, edge, fields).await {
                Ok(items) => rows.extend(items.iter().map(|item| row(&waba, item))),
                Err(e) => failed.push((waba.clone(), e.message)),
            }
        }
        if failed.is_empty() {
            return store.write(table, columns, rows).await;
        }
        if !rows.is_empty() {
            store.merge_by(table, "id", columns, rows).await?;
        }
        Err(failure(SERVICE, "whatsapp", failed))
    }

    /// What `waba`'s calls of `kind` need.
    async fn context(&self, kind: Daily, waba: &str) -> std::result::Result<Context, ApiError> {
        Ok(match kind {
            Daily::Pricing => Context::None,
            Daily::Messages => Context::Phones(
                self.list(waba, "phone_numbers", PHONE_FIELDS)
                    .await?
                    .iter()
                    .filter_map(|p| {
                        let id = text(&p["id"]).as_str()?.to_string();
                        let display = text(&p["display_phone_number"]).as_str()?.to_string();
                        Some((id, display))
                    })
                    .collect(),
            ),
            Daily::Templates => Context::Templates(
                self.list(waba, "message_templates", TEMPLATE_FIELDS)
                    .await?
                    .iter()
                    .filter_map(|t| text(&t["id"]).as_str().map(str::to_string))
                    .collect(),
            ),
        })
    }

    /// Each WABA's daily rows of `kind` from its own window to today,
    /// [`super::CHUNK_DAYS`] days per call, each chunk replacing that
    /// WABA's rows of its dates before the next is asked for.
    async fn fetch_daily(
        &self,
        store: &TableStore,
        table: &str,
        columns: &[(&str, &str)],
        kind: Daily,
    ) -> Result<()> {
        let newest = store.max_date_by(table, "date", "waba_id").await?;
        let today = self.today();
        let days = match kind {
            Daily::Templates => self.config.days.min(TEMPLATE_MAX_DAYS),
            _ => self.config.days,
        };
        let mut failed = Vec::new();
        'wabas: for waba in self.wabas_for(store) {
            let context = match self.context(kind, &waba).await {
                Ok(c) => c,
                Err(e) => {
                    failed.push((waba.clone(), e.message));
                    continue;
                }
            };
            let from = window_start(today, days, newest.get(&waba).copied(), REFETCH_DAYS);
            for (start, end) in date_chunks(from, today, CHUNK_DAYS) {
                let rows = match &context {
                    Context::None => self.pricing_rows(&waba, start, end).await,
                    Context::Phones(phones) => self.message_rows(&waba, phones, start, end).await,
                    Context::Templates(ids) => self.template_rows(&waba, ids, start, end).await,
                };
                let rows = match rows {
                    Ok(rows) => rows,
                    Err(e)
                        if kind == Daily::Templates
                            && error_code(&e).is_some_and(|c| INSIGHTS_OFF.contains(&c)) =>
                    {
                        if crate::api::lock(&self.insights_off).insert(waba.clone()) {
                            log::warn!(
                                "{SERVICE}: template analytics are not enabled for WhatsApp \
                                 Business account {waba} (confirm them in WhatsApp Manager or \
                                 with is_enabled_for_insights); template_daily stays empty for \
                                 it: {}",
                                e.message
                            );
                        }
                        continue 'wabas;
                    }
                    Err(e) => {
                        failed.push((waba.clone(), e.message));
                        continue 'wabas;
                    }
                };
                // The WABA's whole range, even with no rows: a row Meta no
                // longer returns is removed.
                store
                    .replace_range(table, "waba_id", &waba, "date", start, end, columns, rows)
                    .await?;
            }
        }
        failed_result(SERVICE, "whatsapp", failed)
    }

    /// `GET /{waba}?fields={field}` (a field expansion).
    async fn field(&self, waba: &str, field: &str) -> std::result::Result<Value, ApiError> {
        self.graph
            .get(waba, &[("fields", field)], &self.config.access_token)
            .await
    }

    /// `analytics` by day of each phone number, `start..=end`.
    async fn message_rows(
        &self,
        waba: &str,
        phones: &[(String, String)],
        start: NaiveDate,
        end: NaiveDate,
    ) -> std::result::Result<Vec<Vec<Value>>, ApiError> {
        let mut rows = Vec::new();
        for (id, display) in phones {
            let digits: String = display.chars().filter(char::is_ascii_digit).collect();
            if digits.is_empty() {
                continue;
            }
            let field = format!(
                "analytics.start({}).end({}).granularity(DAY).phone_numbers({})",
                unix_day(start),
                unix_day(end + chrono::Duration::days(1)),
                json!([digits])
            );
            let answer = self.field(waba, &field).await?;
            for point in answer["analytics"]["data_points"]
                .as_array()
                .into_iter()
                .flatten()
            {
                let Some(date) = point_date(point, start, end) else {
                    continue;
                };
                rows.push(vec![
                    date,
                    Value::String(waba.to_string()),
                    Value::String(id.clone()),
                    Value::String(display.clone()),
                    number(&point["sent"]),
                    number(&point["delivered"]),
                ]);
            }
        }
        Ok(rows)
    }

    /// `pricing_analytics` by day, country, pricing category and type,
    /// `start..=end`.
    async fn pricing_rows(
        &self,
        waba: &str,
        start: NaiveDate,
        end: NaiveDate,
    ) -> std::result::Result<Vec<Vec<Value>>, ApiError> {
        let field = format!(
            "pricing_analytics.start({}).end({}).granularity(DAILY)\
             .dimensions(PRICING_CATEGORY,PRICING_TYPE,COUNTRY)",
            unix_day(start),
            unix_day(end + chrono::Duration::days(1)),
        );
        let answer = self.field(waba, &field).await?;
        let mut rows = Vec::new();
        for entry in answer["pricing_analytics"]["data"]
            .as_array()
            .into_iter()
            .flatten()
        {
            for point in entry["data_points"].as_array().into_iter().flatten() {
                let Some(date) = point_date(point, start, end) else {
                    continue;
                };
                rows.push(vec![
                    date,
                    Value::String(waba.to_string()),
                    text(&point["country"]),
                    text(&point["pricing_category"]),
                    text(&point["pricing_type"]),
                    number(&point["volume"]),
                    number(&point["cost"]),
                ]);
            }
        }
        Ok(rows)
    }

    /// `template_analytics` by day of `ids`, [`TEMPLATE_IDS_PER_CALL`] at
    /// a time, `start..=end`.
    async fn template_rows(
        &self,
        waba: &str,
        ids: &[String],
        start: NaiveDate,
        end: NaiveDate,
    ) -> std::result::Result<Vec<Vec<Value>>, ApiError> {
        let since = unix_day(start);
        let until = unix_day(end + chrono::Duration::days(1));
        let path = format!("{waba}/template_analytics");
        let mut rows = Vec::new();
        for batch in ids.chunks(TEMPLATE_IDS_PER_CALL) {
            let list = format!("[{}]", batch.join(","));
            self.graph
                .get_all(
                    &path,
                    &[
                        ("start", since.as_str()),
                        ("end", until.as_str()),
                        ("granularity", "daily"),
                        ("metric_types", "sent,delivered,read,clicked"),
                        ("template_ids", list.as_str()),
                    ],
                    &self.config.access_token,
                    |data| {
                        for entry in data {
                            for point in entry["data_points"].as_array().into_iter().flatten() {
                                let Some(date) = point_date(point, start, end) else {
                                    continue;
                                };
                                rows.push(vec![
                                    date,
                                    Value::String(waba.to_string()),
                                    text(&point["template_id"]),
                                    number(&point["sent"]),
                                    number(&point["delivered"]),
                                    number(&point["read"]),
                                    clicks(&point["clicked"]),
                                ]);
                            }
                        }
                        true
                    },
                )
                .await?;
        }
        Ok(rows)
    }
}

/// The day (UTC) a data point's `start` (Unix time) is, as `YYYY-MM-DD`,
/// when within `start..=end`.
fn point_date(point: &Value, start: NaiveDate, end: NaiveDate) -> Option<Value> {
    let ts = match &point["start"] {
        Value::Number(n) => n.as_i64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    let date = chrono::DateTime::from_timestamp(ts, 0)?.date_naive();
    (date >= start && date <= end).then(|| Value::String(date.format("%Y-%m-%d").to_string()))
}

/// Every button's clicks added up; null when Meta gives none.
fn clicks(clicked: &Value) -> Value {
    match clicked {
        Value::Array(buttons) => json!(buttons
            .iter()
            .filter_map(|b| match &b["count"] {
                Value::Number(n) => n.as_i64(),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            })
            .sum::<i64>()),
        other => number(other),
    }
}

#[async_trait]
impl ApiSource for WhatsAppSource {
    fn schema(&self) -> &'static str {
        "whatsapp"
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
        match table {
            "phone_numbers" => PHONE_NUMBERS.to_vec(),
            "templates" => TEMPLATES.to_vec(),
            "message_daily" => MESSAGE_DAILY.to_vec(),
            "pricing_daily" => PRICING_DAILY.to_vec(),
            "template_daily" => TEMPLATE_DAILY.to_vec(),
            _ => Vec::new(),
        }
    }

    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        match table {
            "phone_numbers" => {
                self.fetch_snapshot(
                    store,
                    table,
                    PHONE_NUMBERS,
                    "phone_numbers",
                    PHONE_FIELDS,
                    |waba, p| {
                        vec![
                            Value::String(waba.to_string()),
                            text(&p["id"]),
                            text(&p["display_phone_number"]),
                            text(&p["verified_name"]),
                            text(&p["quality_rating"]),
                            text(&p["whatsapp_business_manager_messaging_limit"]),
                        ]
                    },
                )
                .await
            }
            "templates" => {
                self.fetch_snapshot(
                    store,
                    table,
                    TEMPLATES,
                    "message_templates",
                    TEMPLATE_FIELDS,
                    |waba, t| {
                        vec![
                            Value::String(waba.to_string()),
                            text(&t["id"]),
                            text(&t["name"]),
                            text(&t["language"]),
                            text(&t["category"]),
                            text(&t["status"]),
                        ]
                    },
                )
                .await
            }
            "message_daily" => {
                self.fetch_daily(store, table, MESSAGE_DAILY, Daily::Messages)
                    .await
            }
            "pricing_daily" => {
                self.fetch_daily(store, table, PRICING_DAILY, Daily::Pricing)
                    .await
            }
            "template_daily" => {
                self.fetch_daily(store, table, TEMPLATE_DAILY, Daily::Templates)
                    .await
            }
            _ => Err(DriverError::Config(format!(
                "{SERVICE} has no table {table}"
            ))),
        }
    }

    /// The first WABA read with the token.
    async fn probe(&self) -> Result<()> {
        let waba = self.config.waba_ids.first().cloned().unwrap_or_default();
        self.verify_entity(&waba).await
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    fn entities(&self) -> Vec<String> {
        self.config.waba_ids.clone()
    }

    /// The WABA read with the token (`/{waba-id}?fields=id`): only a token
    /// with access to it gets it. Code 100 with subcode 33 (the object
    /// "cannot be loaded due to missing permissions") is a refusal.
    async fn verify_entity(&self, waba: &str) -> Result<()> {
        match self
            .graph
            .get(waba, &[("fields", "id")], &self.config.access_token)
            .await
        {
            Ok(_) => Ok(()),
            Err(mut e) if error_code(&e) == Some(100) && error_subcode(&e) == Some(33) => {
                e.message = format!("{} ({NOT_READABLE} {waba})", e.message);
                Err(e.into())
            }
            Err(e) => Err(e.into()),
        }
    }

    fn begin_refresh(&self) {
        crate::api::lock(&self.insights_off).clear();
    }

    fn denies_access(&self, error: &DriverError) -> bool {
        let message = error.to_string();
        super::meta_denied(&message)
            || message.contains(NOT_READABLE) && !crate::api::says_limited(&message)
    }

    fn credential_fingerprint(&self, _waba: &str) -> String {
        token_fingerprint(&self.config.access_token)
    }

    fn entity_scope(&self, _waba: &str) -> String {
        self.config.api_url.clone()
    }
}

#[cfg(test)]
#[path = "whatsapp_tests.rs"]
mod tests;
