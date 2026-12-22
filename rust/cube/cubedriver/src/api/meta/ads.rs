//! Meta ad accounts (`CUBEJS_DB_TYPE=metaads`), from the Marketing API, as
//! tables of the `metaads` schema.
//!
//! | Table | Columns | |
//! |---|---|---|
//! | `campaigns` | id, account_id, name, status, effective_status, objective, daily_budget, lifetime_budget, currency, created_time, start_time, stop_time | snapshot |
//! | `adsets` | id, account_id, campaign_id, name, status, effective_status, optimization_goal, billing_event, daily_budget, lifetime_budget, currency, created_time, start_time, end_time | snapshot |
//! | `ads` | id, account_id, campaign_id, adset_id, name, status, effective_status, creative_id, created_time | snapshot |
//! | `insights_daily` | date, account_id, campaign_id, adset_id, ad_id, impressions, reach, clicks, spend, cpc, cpm, ctr, conversions, conversion_value, currency | per account and date range |
//!
//! Budgets are in the account currency's minor unit (cents), as Meta gives
//! them; `spend`, `cpc`, `cpm` and `conversion_value` are in its major unit.
//! `conversions` and `conversion_value` add up the `actions` and
//! `action_values` of the configured action types.
//!
//! The accounts are `CUBEJS_DB_METAADS_ACCOUNT_IDS`, or every account of
//! `/me/adaccounts`. `insights_daily` reads `days` days the first time,
//! then from [`REFETCH_DAYS`] (the attribution window) before each
//! account's newest date stored, [`super::CHUNK_DAYS`] days per call,
//! oldest first, each chunk stored before the next is asked for. An account
//! that fails keeps its rows (and, in a snapshot, its last rows) and does
//! not stop the others; the table's error is the first failure. Snapshots
//! are replaced whole when every account answered. Refreshed every 6 hours.
//!
//! # Configuration
//!
//! | Variable | Default |
//! |---|---|
//! | `CUBEJS_DB_METAADS_ACCESS_TOKEN` | (required) a system-user token with `ads_read` |
//! | `CUBEJS_DB_METAADS_ACCOUNT_IDS` | every account of `/me/adaccounts` |
//! | `CUBEJS_DB_METAADS_CONVERSION_ACTIONS` | [`DEFAULT_CONVERSION_ACTIONS`] |
//! | `CUBEJS_DB_METAADS_DAYS` | `90` (1 to 1095) |
//! | `CUBEJS_DB_METAADS_API_URL` (or `CUBEJS_DB_META_API_URL`) | `https://graph.facebook.com` |
//! | `CUBEJS_DB_METAADS_API_VERSION` (or `CUBEJS_DB_META_API_VERSION`) | `v26.0` |

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::NaiveDate;
use serde_json::{json, Value};

use super::{
    date_chunks, failed_result, failure, meta_message, meta_rate_limited, number, parse_days,
    parse_list, parse_version, reader, text, timestamp, token_fingerprint, window_start, Graph,
    CHUNK_DAYS, DEFAULT_API_URL, REFRESH_TTL,
};
use crate::api::http::HttpPolicy;
use crate::api::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_DAYS: u32 = 90;
/// Meta keeps 37 months of insights.
pub const MAX_DAYS: u32 = 1095;
/// Days before an account's newest date read again: conversions are
/// attributed to a day up to 28 days later.
pub const REFETCH_DAYS: i64 = 28;
pub const DEFAULT_CONVERSION_ACTIONS: &str =
    "offsite_conversion.fb_pixel_purchase,lead,complete_registration";
/// Rows asked for per call.
pub const PAGE_LIMIT: &str = "500";
/// How long the accounts found once are used again.
const ACCOUNTS_TTL: Duration = Duration::from_secs(5 * 60);

const POLICY: HttpPolicy = HttpPolicy::new("Meta Ads", "metaads")
    .rate_limited(meta_rate_limited)
    .with_message(meta_message);

const TABLES: &[&str] = &["campaigns", "adsets", "ads", "insights_daily"];

const CAMPAIGNS: &[(&str, &str)] = &[
    ("id", "VARCHAR"),
    ("account_id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("status", "VARCHAR"),
    ("effective_status", "VARCHAR"),
    ("objective", "VARCHAR"),
    ("daily_budget", "BIGINT"),
    ("lifetime_budget", "BIGINT"),
    ("currency", "VARCHAR"),
    ("created_time", "TIMESTAMP"),
    ("start_time", "TIMESTAMP"),
    ("stop_time", "TIMESTAMP"),
];

const ADSETS: &[(&str, &str)] = &[
    ("id", "VARCHAR"),
    ("account_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("status", "VARCHAR"),
    ("effective_status", "VARCHAR"),
    ("optimization_goal", "VARCHAR"),
    ("billing_event", "VARCHAR"),
    ("daily_budget", "BIGINT"),
    ("lifetime_budget", "BIGINT"),
    ("currency", "VARCHAR"),
    ("created_time", "TIMESTAMP"),
    ("start_time", "TIMESTAMP"),
    ("end_time", "TIMESTAMP"),
];

const ADS: &[(&str, &str)] = &[
    ("id", "VARCHAR"),
    ("account_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("adset_id", "VARCHAR"),
    ("name", "VARCHAR"),
    ("status", "VARCHAR"),
    ("effective_status", "VARCHAR"),
    ("creative_id", "VARCHAR"),
    ("created_time", "TIMESTAMP"),
];

const INSIGHTS: &[(&str, &str)] = &[
    ("date", "DATE"),
    ("account_id", "VARCHAR"),
    ("campaign_id", "VARCHAR"),
    ("adset_id", "VARCHAR"),
    ("ad_id", "VARCHAR"),
    ("impressions", "BIGINT"),
    ("reach", "BIGINT"),
    ("clicks", "BIGINT"),
    ("spend", "DOUBLE"),
    ("cpc", "DOUBLE"),
    ("cpm", "DOUBLE"),
    ("ctr", "DOUBLE"),
    ("conversions", "DOUBLE"),
    ("conversion_value", "DOUBLE"),
    ("currency", "VARCHAR"),
];

const INSIGHT_FIELDS: &str = "date_start,account_id,campaign_id,adset_id,ad_id,impressions,reach,\
clicks,spend,cpc,cpm,ctr,actions,action_values,account_currency";

/// Configuration of the `metaads` connector. `Debug` never shows the token.
#[derive(Clone)]
pub struct MetaAdsConfig {
    pub driver: DriverConfig,
    pub access_token: String,
    /// `act_…` ids; empty: every account of `/me/adaccounts`.
    pub account_ids: Vec<String>,
    pub conversion_actions: Vec<String>,
    pub days: u32,
    pub api_url: String,
    pub api_version: String,
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for MetaAdsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaAdsConfig")
            .field("account_ids", &self.account_ids)
            .field("conversion_actions", &self.conversion_actions)
            .field("days", &self.days)
            .field("api_url", &self.api_url)
            .field("api_version", &self.api_version)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

impl MetaAdsConfig {
    /// Reads the settings of `driver`'s data source from `env`.
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader(&driver, env);
        let access_token = read("CUBEJS_DB_METAADS_ACCESS_TOKEN")?.ok_or_else(|| {
            DriverError::Config(
                "Meta Ads needs CUBEJS_DB_METAADS_ACCESS_TOKEN (a system-user token with ads_read)"
                    .to_string(),
            )
        })?;
        let account_ids = parse_list(&read("CUBEJS_DB_METAADS_ACCOUNT_IDS")?.unwrap_or_default())
            .into_iter()
            .map(|id| {
                let digits = id.strip_prefix("act_").unwrap_or(&id);
                if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
                    return Err(DriverError::Config(format!(
                        "CUBEJS_DB_METAADS_ACCOUNT_IDS: {id} is not an ad account id (act_ and digits)"
                    )));
                }
                Ok(format!("act_{digits}"))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut seen = HashSet::new();
        let account_ids: Vec<String> = account_ids
            .into_iter()
            .filter(|id| seen.insert(id.clone()))
            .collect();
        let conversion_actions = parse_list(
            &read("CUBEJS_DB_METAADS_CONVERSION_ACTIONS")?
                .unwrap_or_else(|| DEFAULT_CONVERSION_ACTIONS.to_string()),
        );
        let days = parse_days(
            "CUBEJS_DB_METAADS_DAYS",
            read("CUBEJS_DB_METAADS_DAYS")?.as_deref(),
            DEFAULT_DAYS,
            MAX_DAYS,
        )?;
        let api_url = match read("CUBEJS_DB_METAADS_API_URL")? {
            Some(url) => url,
            None => read("CUBEJS_DB_META_API_URL")?.unwrap_or_else(|| DEFAULT_API_URL.to_string()),
        }
        .trim_end_matches('/')
        .to_string();
        let version = match read("CUBEJS_DB_METAADS_API_VERSION")? {
            Some(v) => Some(("CUBEJS_DB_METAADS_API_VERSION", v)),
            None => read("CUBEJS_DB_META_API_VERSION")?.map(|v| ("CUBEJS_DB_META_API_VERSION", v)),
        };
        let api_version = match &version {
            Some((var, v)) => parse_version(var, Some(v))?,
            None => parse_version("CUBEJS_DB_METAADS_API_VERSION", None)?,
        };
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!(
                "metaads\0{api_url}\0{}\0{}\0{}",
                account_ids.join(","),
                conversion_actions.join(","),
                token_fingerprint(&access_token)
            ),
        );
        Ok(Self {
            driver,
            access_token,
            account_ids,
            conversion_actions,
            days,
            api_url,
            api_version,
            cache_dir,
        })
    }
}

/// An ad account found for the token.
#[derive(Debug, Clone)]
struct Account {
    /// `act_…`.
    id: String,
    /// The number alone, as insights give it.
    account_id: String,
    currency: Value,
}

/// The accounts found, and the configured ones that could not be read.
#[derive(Debug, Clone, Default)]
struct Accounts {
    found: Vec<Account>,
    failed: Vec<(String, String)>,
}

/// The Marketing API as an [`ApiSource`].
pub struct MetaAdsSource {
    config: MetaAdsConfig,
    graph: Graph,
    today: std::sync::Mutex<Option<NaiveDate>>,
    accounts: tokio::sync::Mutex<Option<(Instant, Arc<Accounts>)>>,
}

impl std::fmt::Debug for MetaAdsSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaAdsSource")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl MetaAdsSource {
    pub fn new(config: MetaAdsConfig) -> Self {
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
            accounts: tokio::sync::Mutex::new(None),
        }
    }

    pub fn metaads_config(&self) -> &MetaAdsConfig {
        &self.config
    }

    /// The day the windows end at (tests); UTC today when `None`.
    pub fn set_today(&self, day: Option<NaiveDate>) {
        *crate::api::lock(&self.today) = day;
    }

    fn today(&self) -> NaiveDate {
        crate::api::lock(&self.today).unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    /// The accounts, found once per [`ACCOUNTS_TTL`]: the configured ones
    /// (each read alone, so one that fails does not hide the others), else
    /// every account of `/me/adaccounts`.
    async fn accounts(&self) -> Result<Arc<Accounts>> {
        let mut cached = self.accounts.lock().await;
        if let Some((at, accounts)) = cached.as_ref() {
            if at.elapsed() < ACCOUNTS_TTL {
                return Ok(accounts.clone());
            }
        }
        const FIELDS: &str = "id,account_id,name,currency";
        let token = &self.config.access_token;
        let mut accounts = Accounts::default();
        if self.config.account_ids.is_empty() {
            let mut found = Vec::new();
            self.graph
                .get_all(
                    "me/adaccounts",
                    &[("fields", FIELDS), ("limit", "100")],
                    token,
                    |data| {
                        found.extend(data);
                        true
                    },
                )
                .await?;
            accounts.found = found.iter().filter_map(account_of).collect();
        } else {
            for id in &self.config.account_ids {
                match self.graph.get(id, &[("fields", FIELDS)], token).await {
                    Ok(v) => match account_of(&v) {
                        Some(a) => accounts.found.push(a),
                        None => accounts
                            .failed
                            .push((id.clone(), format!("Meta Ads: account {id} not found"))),
                    },
                    Err(e) => accounts.failed.push((id.clone(), e.message)),
                }
            }
        }
        let accounts = Arc::new(accounts);
        *cached = Some((Instant::now(), accounts.clone()));
        Ok(accounts)
    }

    /// [`Self::accounts`] of the entities `store` holds.
    async fn accounts_for(&self, store: &TableStore) -> Result<Arc<Accounts>> {
        let accounts = self.accounts().await?;
        if store.entity().is_none() {
            return Ok(accounts);
        }
        Ok(Arc::new(Accounts {
            found: accounts
                .found
                .iter()
                .filter(|a| store.is_for(&a.id))
                .cloned()
                .collect(),
            failed: accounts
                .failed
                .iter()
                .filter(|(id, _)| store.is_for(id))
                .cloned()
                .collect(),
        }))
    }

    /// A snapshot of every account's `edge` (`campaigns`, `adsets`, `ads`):
    /// replaced whole when every account answered; else the rows read are
    /// merged by id (an account that failed keeps its last rows) and the
    /// first failure is the error.
    #[allow(clippy::too_many_arguments)]
    async fn fetch_snapshot(
        &self,
        store: &TableStore,
        table: &str,
        columns: &[(&str, &str)],
        edge: &str,
        fields: &str,
        row: impl Fn(&Account, &Value) -> Vec<Value>,
    ) -> Result<()> {
        let accounts = self.accounts_for(store).await?;
        let mut failed = accounts.failed.clone();
        let mut rows = Vec::new();
        for account in &accounts.found {
            let mut mine = Vec::new();
            let listed = self
                .graph
                .get_all(
                    &format!("{}/{edge}", account.id),
                    &[("fields", fields), ("limit", PAGE_LIMIT)],
                    &self.config.access_token,
                    |data| {
                        mine.extend(data.iter().map(|v| row(account, v)));
                        true
                    },
                )
                .await;
            match listed {
                Ok(()) => rows.extend(mine),
                Err(e) => failed.push((account.id.clone(), e.message)),
            }
        }
        if failed.is_empty() {
            return store.write(table, columns, rows).await;
        }
        if !rows.is_empty() {
            store.merge_by(table, "id", columns, rows).await?;
        }
        Err(failure("Meta Ads", "metaads", failed))
    }

    /// Each account's ad-level daily insights from its own window to
    /// today, [`super::CHUNK_DAYS`] days per call, each chunk replacing
    /// that account's rows of its dates before the next is asked for.
    async fn fetch_insights(&self, store: &TableStore, columns: &[(&str, &str)]) -> Result<()> {
        let accounts = self.accounts_for(store).await?;
        let newest = store
            .max_date_by("insights_daily", "date", "account_id")
            .await?;
        let mut failed = accounts.failed.clone();
        let today = self.today();
        'accounts: for account in &accounts.found {
            let from = window_start(
                today,
                self.config.days,
                newest.get(&account.account_id).copied(),
                REFETCH_DAYS,
            );
            for (start, end) in date_chunks(from, today, CHUNK_DAYS) {
                let range = json!({
                    "since": start.format("%Y-%m-%d").to_string(),
                    "until": end.format("%Y-%m-%d").to_string(),
                })
                .to_string();
                let mut rows = Vec::new();
                let listed = self
                    .graph
                    .get_all(
                        &format!("{}/insights", account.id),
                        &[
                            ("level", "ad"),
                            ("time_increment", "1"),
                            ("time_range", &range),
                            ("fields", INSIGHT_FIELDS),
                            ("limit", PAGE_LIMIT),
                        ],
                        &self.config.access_token,
                        |data| {
                            rows.extend(data.iter().map(|r| self.insight_row(account, r)));
                            true
                        },
                    )
                    .await;
                if let Err(e) = listed {
                    failed.push((account.id.clone(), e.message));
                    continue 'accounts;
                }
                // The account's whole range, even with no rows: an ad Meta
                // no longer returns for a day is removed.
                store
                    .replace_range(
                        "insights_daily",
                        "account_id",
                        &account.account_id,
                        "date",
                        start,
                        end,
                        columns,
                        rows,
                    )
                    .await?;
            }
        }
        failed_result("Meta Ads", "metaads", failed)
    }

    fn insight_row(&self, account: &Account, r: &Value) -> Vec<Value> {
        let conversions = |key: &str| -> Value {
            let mut total = 0.0;
            let mut any = false;
            for action in r[key].as_array().into_iter().flatten() {
                let Some(kind) = action["action_type"].as_str() else {
                    continue;
                };
                if !self.config.conversion_actions.iter().any(|c| c == kind) {
                    continue;
                }
                let value = match &action["value"] {
                    Value::String(s) => s.trim().parse::<f64>().ok(),
                    v => v.as_f64(),
                };
                if let Some(v) = value {
                    total += v;
                    any = true;
                }
            }
            if any {
                json!(total)
            } else {
                json!(0.0)
            }
        };
        vec![
            text(&r["date_start"]),
            match text(&r["account_id"]) {
                Value::Null => Value::String(account.account_id.clone()),
                id => id,
            },
            text(&r["campaign_id"]),
            text(&r["adset_id"]),
            text(&r["ad_id"]),
            number(&r["impressions"]),
            number(&r["reach"]),
            number(&r["clicks"]),
            number(&r["spend"]),
            number(&r["cpc"]),
            number(&r["cpm"]),
            number(&r["ctr"]),
            conversions("actions"),
            conversions("action_values"),
            match text(&r["account_currency"]) {
                Value::Null => account.currency.clone(),
                c => c,
            },
        ]
    }
}

/// An account from `/me/adaccounts` or `/act_…`.
fn account_of(v: &Value) -> Option<Account> {
    let id = v["id"].as_str()?.to_string();
    let account_id = v["account_id"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| id.trim_start_matches("act_").to_string());
    Some(Account {
        id,
        account_id,
        currency: text(&v["currency"]),
    })
}

#[async_trait]
impl ApiSource for MetaAdsSource {
    fn schema(&self) -> &'static str {
        "metaads"
    }

    fn service_name(&self) -> &'static str {
        "Meta Ads"
    }

    fn refresh_ttl(&self) -> Duration {
        REFRESH_TTL
    }

    fn tables(&self) -> &'static [&'static str] {
        TABLES
    }

    fn columns(&self, table: &str) -> Vec<(&'static str, &'static str)> {
        match table {
            "campaigns" => CAMPAIGNS.to_vec(),
            "adsets" => ADSETS.to_vec(),
            "ads" => ADS.to_vec(),
            "insights_daily" => INSIGHTS.to_vec(),
            _ => Vec::new(),
        }
    }

    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        let columns = self.columns(table);
        match table {
            "campaigns" => {
                self.fetch_snapshot(
                    store,
                    table,
                    &columns,
                    "campaigns",
                    "id,name,status,effective_status,objective,daily_budget,lifetime_budget,\
                     created_time,start_time,stop_time",
                    |account, c| {
                        vec![
                            text(&c["id"]),
                            Value::String(account.account_id.clone()),
                            text(&c["name"]),
                            text(&c["status"]),
                            text(&c["effective_status"]),
                            text(&c["objective"]),
                            number(&c["daily_budget"]),
                            number(&c["lifetime_budget"]),
                            account.currency.clone(),
                            timestamp(&c["created_time"]),
                            timestamp(&c["start_time"]),
                            timestamp(&c["stop_time"]),
                        ]
                    },
                )
                .await
            }
            "adsets" => {
                self.fetch_snapshot(
                    store,
                    table,
                    &columns,
                    "adsets",
                    "id,campaign_id,name,status,effective_status,optimization_goal,billing_event,\
                     daily_budget,lifetime_budget,created_time,start_time,end_time",
                    |account, a| {
                        vec![
                            text(&a["id"]),
                            Value::String(account.account_id.clone()),
                            text(&a["campaign_id"]),
                            text(&a["name"]),
                            text(&a["status"]),
                            text(&a["effective_status"]),
                            text(&a["optimization_goal"]),
                            text(&a["billing_event"]),
                            number(&a["daily_budget"]),
                            number(&a["lifetime_budget"]),
                            account.currency.clone(),
                            timestamp(&a["created_time"]),
                            timestamp(&a["start_time"]),
                            timestamp(&a["end_time"]),
                        ]
                    },
                )
                .await
            }
            "ads" => {
                self.fetch_snapshot(
                    store,
                    table,
                    &columns,
                    "ads",
                    "id,campaign_id,adset_id,name,status,effective_status,creative{id},created_time",
                    |account, a| {
                        vec![
                            text(&a["id"]),
                            Value::String(account.account_id.clone()),
                            text(&a["campaign_id"]),
                            text(&a["adset_id"]),
                            text(&a["name"]),
                            text(&a["status"]),
                            text(&a["effective_status"]),
                            text(&a["creative"]["id"]),
                            timestamp(&a["created_time"]),
                        ]
                    },
                )
                .await
            }
            "insights_daily" => self.fetch_insights(store, &columns).await,
            _ => Err(DriverError::Config(format!("Meta Ads has no table {table}"))),
        }
    }

    /// The first configured account, else the token's first account.
    async fn probe(&self) -> Result<()> {
        let token = &self.config.access_token;
        match self.config.account_ids.first() {
            Some(id) => self.graph.get(id, &[("fields", "id")], token).await?,
            None => {
                self.graph
                    .get("me/adaccounts", &[("fields", "id"), ("limit", "1")], token)
                    .await?
            }
        };
        Ok(())
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The configured accounts (`act_…`; none: those of `/me/adaccounts`,
    /// found at each refresh).
    fn entities(&self) -> Vec<String> {
        self.config.account_ids.clone()
    }

    fn discovers_entities(&self) -> bool {
        self.config.account_ids.is_empty()
    }

    async fn discover_entities(&self) -> Result<Vec<String>> {
        Ok(self
            .accounts()
            .await?
            .found
            .iter()
            .map(|a| a.id.clone())
            .collect())
    }

    /// The account read with the token (`/{act_id}?fields=id`): only a
    /// token with access to it gets it.
    async fn verify_entity(&self, account: &str) -> Result<()> {
        self.graph
            .get(account, &[("fields", "id")], &self.config.access_token)
            .await?;
        Ok(())
    }

    /// The accounts are looked up again for each refresh (a lookup that
    /// failed is not kept for the next).
    fn begin_refresh(&self) {
        if let Ok(mut cached) = self.accounts.try_lock() {
            *cached = None;
        }
    }

    fn denies_access(&self, error: &DriverError) -> bool {
        super::meta_denied(&error.to_string())
    }

    fn credential_fingerprint(&self, _account: &str) -> String {
        token_fingerprint(&self.config.access_token)
    }

    /// The API's URL and the conversion actions (they make the
    /// `conversions` stored: other actions start another history).
    fn entity_scope(&self, _account: &str) -> String {
        format!(
            "{}\0{}",
            self.config.api_url,
            self.config.conversion_actions.join(",")
        )
    }

    fn legacy_rows(&self, account: &str, table: &str, _legacy: &Path) -> Option<String> {
        if !TABLES.contains(&table) {
            return None;
        }
        let digits = account.strip_prefix("act_").unwrap_or(account);
        Some(format!(
            "CAST(o.account_id AS VARCHAR) IN ({}, {})",
            crate::api::literal(digits),
            crate::api::literal(account)
        ))
    }
}

#[cfg(test)]
#[path = "ads_tests.rs"]
mod tests;
