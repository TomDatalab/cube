//! Platform APIs as tables: the engine every API connector (`ga4`,
//! `youtube`, `searchconsole`, `piwebapi`, `meta`, `metaads`, `googleads`, `linkedin`, `tiktok`, `gbp`, `threads`, `whatsapp`, `pinterest`, `microsoftads`, `criteo`, ...) shares.
//!
//! A platform's reporting API is not an SQL database, so a connector
//! fetches fixed reports into local Parquet files, one per table, and
//! answers SQL with an embedded DuckDB whose views read those files, as the
//! MinIO catalogs do:
//!
//! * an [`ApiSource`] names its schema and tables and fetches a table into
//!   a [`TableStore`] (a directory of `<table>.parquet`);
//! * [`ApiDriver`] is the [`Driver`]: before each query it makes a view
//!   `<schema>.<table>` for every table, and when the newest file is older
//!   than the source's [`ApiSource::refresh_ttl`] it refreshes every table
//!   in the background, one refresh at a time per cache directory in the
//!   process;
//! * a file is replaced only once its new version is written (temp file and
//!   rename), so a refresh that fails keeps the previous data answering, and
//!   a table not fetched yet has an empty view with its columns;
//! * [`http::ApiHttp`] makes the calls: at most [`http::MAX_CONCURRENT`] at
//!   once per connection, and an answer that asks to slow down is retried
//!   with a growing wait.
//!
//! The cache is `CUBEJS_API_CACHE_DIR` (or the older
//! `CUBEJS_GOOGLE_CACHE_DIR`; default `api-cache` in the server's
//! directory). Data is kept per *entity* (a property, site, channel, page,
//! ad account, organization...), each in its own directory named by the
//! connector type, a non-secret scope (the API's URL) and the entity's id
//! ([`gate`]): a new token, or another entity added, finds the same
//! history. A connection's views read only its configured entities, and of
//! those only the ones its credential has been shown to read:
//!
//! * the engine keeps, outside every directory DuckDB may read, the
//!   SHA-256 of each credential a live check ([`ApiSource::verify_entity`])
//!   proved can read an entity;
//! * when the configured credential's hash is not among them (a rotated
//!   token, another account's), that entity's rows are hidden, and its
//!   directory is not among those the connection's DuckDB may read, until
//!   the next refresh's check passes; a failed check keeps them hidden and
//!   is logged;
//! * a cache of the layout of before (one directory per connection, named
//!   by a hash of its settings and credential, [`ApiSource::cache_dir`]) is
//!   taken over once per entity when that credential passes the check, and
//!   is never deleted.


pub mod auth;
pub mod gate;
pub mod http;
pub mod readonly;
#[cfg(feature = "ga4")]
pub mod ga4;
#[cfg(feature = "gbp")]
pub mod gbp;
#[cfg(feature = "googleads")]
pub mod googleads;
#[cfg(feature = "linkedin")]
pub mod linkedin;
#[cfg(any(
    feature = "meta",
    feature = "metaads",
    feature = "threads",
    feature = "whatsapp"
))]
pub mod meta;
#[cfg(feature = "microsoftads")]
pub mod microsoftads;
#[cfg(feature = "pinterest")]
pub mod pinterest;
#[cfg(feature = "piwebapi")]
pub mod piwebapi;
#[cfg(feature = "searchconsole")]
pub mod searchconsole;
pub mod secrets;
#[cfg(feature = "threads")]
pub mod threads;
#[cfg(feature = "tiktok")]
pub mod tiktok;
#[cfg(feature = "criteo")]
pub mod criteo;
#[cfg(feature = "youtube")]
pub mod youtube;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::{DriverConfig, EnvSource};
use crate::driver::{information_columns_to_structure, Driver};
use crate::duckdb::{DuckDbConfig, DuckDbDriver};
use crate::error::{DriverError, Result};
use crate::types::{
    DatabaseStructure, GenericType, QueryOptions, QueryResult, StreamOptions, StreamTableData,
};

#[cfg(feature = "ga4")]
pub use ga4::{Ga4Config, Ga4Source};
#[cfg(feature = "gbp")]
pub use gbp::{GbpConfig, GbpSource};
#[cfg(feature = "googleads")]
pub use googleads::{GoogleAdsConfig, GoogleAdsSource};
#[cfg(feature = "linkedin")]
pub use linkedin::{LinkedInConfig, LinkedInSource};
#[cfg(feature = "metaads")]
pub use meta::ads::{MetaAdsConfig, MetaAdsSource};
#[cfg(feature = "meta")]
pub use meta::pages::{MetaConfig, MetaSource};
#[cfg(feature = "whatsapp")]
pub use meta::whatsapp::{WhatsAppConfig, WhatsAppSource};
#[cfg(feature = "microsoftads")]
pub use microsoftads::{MicrosoftAdsConfig, MicrosoftAdsSource};
#[cfg(feature = "pinterest")]
pub use pinterest::{PinterestConfig, PinterestSource};
#[cfg(feature = "piwebapi")]
pub use piwebapi::{PiConfig, PiSource};
#[cfg(feature = "searchconsole")]
pub use searchconsole::{SearchConsoleConfig, SearchConsoleSource};
#[cfg(feature = "threads")]
pub use threads::{ThreadsConfig, ThreadsSource};
#[cfg(feature = "tiktok")]
pub use tiktok::{TikTokConfig, TikTokSource};
#[cfg(feature = "criteo")]
pub use criteo::{CriteoConfig, CriteoSource};
#[cfg(feature = "youtube")]
pub use youtube::{YoutubeConfig, YoutubeSource};

/// After a refresh that failed, the least time before the next one starts
/// on its own: a refused account is not asked again on every query.
pub const API_RETRY_AFTER: Duration = Duration::from_secs(5 * 60);

/// How long a connection test (the form's **Test**) waits for the platform.
pub const API_PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// The cache root: `CUBEJS_API_CACHE_DIR`, else the older
/// `CUBEJS_GOOGLE_CACHE_DIR` (each from `env`, else from the process); else
/// `api-cache` in the working directory, or `google-cache` there when only
/// that one exists (a server whose cache predates the rename keeps it).
pub fn cache_root(env: &dyn EnvSource) -> PathBuf {
    const VARS: [&str; 2] = ["CUBEJS_API_CACHE_DIR", "CUBEJS_GOOGLE_CACHE_DIR"];
    let set = |v: Option<String>| {
        v.map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    if let Some(dir) = VARS
        .iter()
        .find_map(|var| set(env.get(var)))
        .or_else(|| VARS.iter().find_map(|var| set(std::env::var(var).ok())))
    {
        return PathBuf::from(dir);
    }
    let (new, old) = (Path::new("api-cache"), Path::new("google-cache"));
    if !new.exists() && old.is_dir() {
        old.to_path_buf()
    } else {
        new.to_path_buf()
    }
}

/// `root/<hex SHA-256 of identity>`; `identity` is the connection's
/// non-secret settings (type and account ids).
pub fn connection_cache_dir(root: &Path, identity: &str) -> PathBuf {
    let hex: String = Sha256::digest(identity.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    root.join(hex)
}

/// A platform's API read as tables.
#[async_trait]
pub trait ApiSource: Send + Sync + 'static {
    /// The schema of the views (`ga4`).
    fn schema(&self) -> &'static str;
    /// The platform's name in messages (`Google Analytics`); the schema by
    /// default.
    fn service_name(&self) -> &'static str {
        self.schema()
    }
    /// The least time between two refreshes of the connection's tables
    /// (the age of the newest file that starts the next one).
    fn refresh_ttl(&self) -> Duration;
    /// Every table, in the order they are fetched.
    fn tables(&self) -> &'static [&'static str];
    /// `table`'s columns, (name, DuckDB type), as its file has them: the
    /// view of a table not fetched yet is empty with these columns.
    fn columns(&self, table: &str) -> Vec<(&'static str, &'static str)>;
    /// Fetches `table` into `store` (writing or merging its file): the rows
    /// of the entities [`TableStore::is_for`] says the store holds.
    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()>;
    /// One small request that says whether the settings work.
    async fn probe(&self) -> Result<()>;
    /// The data source's generic settings.
    fn driver_config(&self) -> &DriverConfig;
    /// This connection's own directory: named by a hash of its settings and
    /// credential, as every cache was before data was kept per entity. It
    /// holds no data of the new layout (DuckDB never reads it); a cache
    /// found there is taken over per entity once ([`Self::legacy_rows`]).
    /// Its parent is the cache root, and it keys what is the connection's
    /// alone (its HTTP permits, a refresh token TikTok rotated).
    fn cache_dir(&self) -> &Path;

    /// The entities the settings name (non-secret ids, such as `123` or
    /// `organization:123`): each is stored, checked and shown on its own.
    fn entities(&self) -> Vec<String>;
    /// Whether more entities are found through the API at each refresh
    /// ([`Self::discover_entities`]): the pages of the token when none are
    /// configured.
    fn discovers_entities(&self) -> bool {
        false
    }
    /// The entities found through the API besides [`Self::entities`].
    async fn discover_entities(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    /// One light live read of `entity`'s own data that succeeds only when
    /// the configured credential can read it.
    async fn verify_entity(&self, entity: &str) -> Result<()>;
    /// What identifies the credential that reads `entity` (secret parts only
    /// as SHA-256): the engine keeps only its SHA-256, and a different
    /// value hides the entity's rows until [`Self::verify_entity`] passes.
    fn credential_fingerprint(&self, entity: &str) -> String;
    /// What, besides the schema and the entity id, names `entity`'s
    /// directory: non-secret settings that change what is stored (the API's
    /// URL; Meta Ads' conversion actions).
    fn entity_scope(&self, entity: &str) -> String;
    /// The SQL condition over `o`, a row of `table`'s file in `legacy` (the
    /// connection's directory of before, [`Self::cache_dir`]), that selects
    /// `entity`'s rows; `None`: that table is not taken over for `entity`.
    fn legacy_rows(&self, entity: &str, table: &str, legacy: &Path) -> Option<String> {
        let _ = (entity, table, legacy);
        None
    }
    /// Called before each refresh (a source drops what it remembered of the
    /// last one).
    fn begin_refresh(&self) {}
    /// Whether `error` (of [`Self::verify_entity`]) says the credential may
    /// not read the entity (HTTP 401 or 403 by default), rather than that
    /// the platform could not answer: only then is the entity hidden from it
    /// before the check's [`gate::VERIFIED_GRACE`] runs out.
    fn denies_access(&self, error: &DriverError) -> bool {
        http_denied(&error.to_string())
    }
}

/// Whether a message is of an answer with HTTP status 401 or 403
/// (`Service (403): …`) that is not a rate limit or quota
/// ([`says_limited`]): Google answers those with 403 too.
pub fn http_denied(message: &str) -> bool {
    (message.contains("(401)") || message.contains("(403)")) && !says_limited(message)
}

/// Whether a message is of an answer that asked to slow down or said a
/// quota is spent: marked [`http::LIMITED_MARK`] where the answer was
/// classified (as it was for retrying), else by its words (Google's
/// reasons and statuses, "quota", "rate limit", "too many requests").
pub fn says_limited(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        http::LIMITED_MARK,
        "quota",
        "ratelimitexceeded",
        "dailylimitexceeded",
        "resource_exhausted",
        "rate limit",
        "too many requests",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

fn store_error(e: impl std::fmt::Display) -> DriverError {
    DriverError::Query(format!("API cache: {e}"))
}

/// Text in single quotes for DuckDB.
pub fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `*.tmp` next to `path`, so the rename stays on one file system.
fn tmp_of(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Which rows of a table's old file a write keeps (besides the new rows).
enum Keep<'a> {
    /// None: the file is replaced.
    Nothing,
    /// Those with no new row of the same values in these columns.
    UnlessKeys(&'a [&'a str]),
    /// Those for which this SQL condition over `o` (an old row) holds.
    Where(String),
}

/// A directory of `<table>.parquet` files: one entity's, or (tests, the
/// layout of before) every entity's.
#[derive(Debug, Clone)]
pub struct TableStore {
    dir: PathBuf,
    entity: Option<String>,
}

impl TableStore {
    /// A store of every entity's rows.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            entity: None,
        }
    }

    /// The store of `entity`'s rows alone.
    pub fn for_entity(dir: impl Into<PathBuf>, entity: &str) -> Self {
        Self {
            dir: dir.into(),
            entity: Some(entity.to_string()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The entity whose rows the store holds; `None`: every entity's.
    pub fn entity(&self) -> Option<&str> {
        self.entity.as_deref()
    }

    /// Whether the store holds `entity`'s rows: a fetch skips the entities
    /// it does not.
    pub fn is_for(&self, entity: &str) -> bool {
        self.entity.as_deref().is_none_or(|e| e == entity)
    }

    /// Writes the rows of `legacy` (a file of the layout of before) that
    /// satisfy `condition` over `o` as `table`'s file, with `legacy`'s
    /// modification time.
    pub async fn adopt(&self, table: &str, legacy: &Path, condition: &str) -> Result<()> {
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| store_error(format!("{}: {e}", self.dir.display())))?;
        let parquet = self.parquet(table);
        let parquet_tmp = tmp_of(&parquet, ".adopt.tmp");
        let sql = format!(
            "COPY (SELECT o.* FROM read_parquet({}) o WHERE {condition}) TO {} (FORMAT parquet)",
            literal(&legacy.to_string_lossy()),
            literal(&parquet_tmp.to_string_lossy())
        );
        let duck = DuckDbDriver::new(DuckDbConfig::default())?;
        let copied = duck.query(&sql, &[], &QueryOptions::default()).await;
        let _ = duck.release().await;
        // The rows are as old as the cache they come from: a cache older
        // than the refresh TTL is fetched at the next refresh.
        let aged = || -> std::io::Result<()> {
            let modified = std::fs::metadata(legacy)?.modified()?;
            std::fs::File::options()
                .write(true)
                .open(&parquet_tmp)?
                .set_modified(modified)
        };
        let result = copied
            .map_err(store_error)
            .and_then(|_| aged().map_err(store_error))
            .and_then(|_| std::fs::rename(&parquet_tmp, &parquet).map_err(store_error));
        if result.is_err() {
            let _ = std::fs::remove_file(&parquet_tmp);
        }
        result
    }

    /// Where `table`'s file is.
    pub fn parquet(&self, table: &str) -> PathBuf {
        self.dir.join(format!("{table}.parquet"))
    }

    /// Whether `table` has a file.
    pub fn has(&self, table: &str) -> bool {
        self.parquet(table).is_file()
    }

    /// The latest value of the DATE column `column` in `table`'s file;
    /// `None` without a file or a non-null date.
    pub async fn max_date(&self, table: &str, column: &str) -> Result<Option<chrono::NaiveDate>> {
        if !self.has(table) {
            return Ok(None);
        }
        let duck = DuckDbDriver::new(DuckDbConfig::default())?;
        let result = duck
            .query(
                &format!(
                    "SELECT CAST(max({}) AS VARCHAR) FROM read_parquet({})",
                    ident(column),
                    literal(&self.parquet(table).to_string_lossy())
                ),
                &[],
                &QueryOptions::default(),
            )
            .await;
        let _ = duck.release().await;
        let result = result.map_err(store_error)?;
        Ok(result
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|v| v.as_str())
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()))
    }

    /// The latest value of the DATE column `date_column` for each value of
    /// `key_column` (as text) in `table`'s file; empty without a file. An
    /// incremental fetch per entity (page, account) starts from its own
    /// newest date, so an entity that failed for a while has no gap.
    pub async fn max_date_by(
        &self,
        table: &str,
        date_column: &str,
        key_column: &str,
    ) -> Result<std::collections::HashMap<String, chrono::NaiveDate>> {
        if !self.has(table) {
            return Ok(Default::default());
        }
        let duck = DuckDbDriver::new(DuckDbConfig::default())?;
        let result = duck
            .query(
                &format!(
                    "SELECT CAST({0} AS VARCHAR), CAST(max({1}) AS VARCHAR) FROM read_parquet({2}) \
                     WHERE {0} IS NOT NULL GROUP BY 1",
                    ident(key_column),
                    ident(date_column),
                    literal(&self.parquet(table).to_string_lossy())
                ),
                &[],
                &QueryOptions::default(),
            )
            .await;
        let _ = duck.release().await;
        let result = result.map_err(store_error)?;
        Ok(result
            .rows
            .iter()
            .filter_map(|r| {
                let key = r.first()?.as_str()?.to_string();
                let date =
                    chrono::NaiveDate::parse_from_str(r.get(1)?.as_str()?, "%Y-%m-%d").ok()?;
                Some((key, date))
            })
            .collect())
    }

    /// The latest value of `column` (as text, of any type DuckDB orders)
    /// for each value of `key_column` (as text) in `table`'s file; empty
    /// without a file. A time series fetched incrementally per series
    /// resumes from each one's own newest timestamp.
    pub async fn max_text_by(
        &self,
        table: &str,
        column: &str,
        key_column: &str,
    ) -> Result<std::collections::HashMap<String, String>> {
        if !self.has(table) {
            return Ok(Default::default());
        }
        let duck = DuckDbDriver::new(DuckDbConfig::default())?;
        let result = duck
            .query(
                &format!(
                    "SELECT CAST({0} AS VARCHAR), CAST(max({1}) AS VARCHAR) FROM read_parquet({2}) \
                     WHERE {0} IS NOT NULL AND {1} IS NOT NULL GROUP BY 1",
                    ident(key_column),
                    ident(column),
                    literal(&self.parquet(table).to_string_lossy())
                ),
                &[],
                &QueryOptions::default(),
            )
            .await;
        let _ = duck.release().await;
        let result = result.map_err(store_error)?;
        Ok(result
            .rows
            .iter()
            .filter_map(|r| Some((r.first()?.as_str()?.to_string(), r.get(1)?.as_str()?.to_string())))
            .collect())
    }

    /// The distinct non-null values of `column` in `table`'s file, as text;
    /// empty without a file.
    pub async fn distinct(&self, table: &str, column: &str) -> Result<HashSet<String>> {
        if !self.has(table) {
            return Ok(HashSet::new());
        }
        let duck = DuckDbDriver::new(DuckDbConfig::default())?;
        let result = duck
            .query(
                &format!(
                    "SELECT DISTINCT CAST({0} AS VARCHAR) FROM read_parquet({1}) WHERE {0} IS NOT NULL",
                    ident(column),
                    literal(&self.parquet(table).to_string_lossy())
                ),
                &[],
                &QueryOptions::default(),
            )
            .await;
        let _ = duck.release().await;
        let result = result.map_err(store_error)?;
        Ok(result
            .rows
            .iter()
            .filter_map(|r| r.first().and_then(|v| v.as_str()).map(str::to_string))
            .collect())
    }

    /// Replaces `table`'s file with `rows`. `columns` are each column's name
    /// and DuckDB type; a row has one value per column, in that order.
    pub async fn write(
        &self,
        table: &str,
        columns: &[(&str, &str)],
        rows: Vec<Vec<Value>>,
    ) -> Result<()> {
        self.publish(table, columns, rows, Keep::Nothing).await
    }

    /// Replaces in `table`'s file the rows whose `key_column` value is among
    /// those of `rows` with `rows`, and keeps every other row. With no file
    /// yet it is [`Self::write`].
    pub async fn merge_by(
        &self,
        table: &str,
        key_column: &str,
        columns: &[(&str, &str)],
        rows: Vec<Vec<Value>>,
    ) -> Result<()> {
        self.merge_by_keys(table, &[key_column], columns, rows)
            .await
    }

    /// [`Self::merge_by`] with a key of several columns: an old row is
    /// replaced when a new row has the same values in every `key_columns`.
    pub async fn merge_by_keys(
        &self,
        table: &str,
        key_columns: &[&str],
        columns: &[(&str, &str)],
        rows: Vec<Vec<Value>>,
    ) -> Result<()> {
        if key_columns.is_empty() {
            return Err(store_error(format!("{table}: no merge key")));
        }
        for key_column in key_columns {
            if !columns.iter().any(|(name, _)| name == key_column) {
                return Err(store_error(format!(
                    "{table}: the merge key {key_column} is not a column"
                )));
            }
        }
        let keep = if self.has(table) {
            Keep::UnlessKeys(key_columns)
        } else {
            Keep::Nothing
        };
        self.publish(table, columns, rows, keep).await
    }

    /// Replaces in `table`'s file every row whose `key_column` is
    /// `key_value` (as text) and whose DATE `date_column` is within
    /// `start..=end` with `rows`, and keeps every other row. Unlike a key
    /// merge, a row of that entity and range that `rows` no longer has is
    /// removed, and with no `rows` the range is emptied. With no file yet
    /// it is [`Self::write`].
    #[allow(clippy::too_many_arguments)]
    pub async fn replace_range(
        &self,
        table: &str,
        key_column: &str,
        key_value: &str,
        date_column: &str,
        start: chrono::NaiveDate,
        end: chrono::NaiveDate,
        columns: &[(&str, &str)],
        rows: Vec<Vec<Value>>,
    ) -> Result<()> {
        for column in [key_column, date_column] {
            if !columns.iter().any(|(name, _)| *name == column) {
                return Err(store_error(format!("{table}: {column} is not a column")));
            }
        }
        let keep = if self.has(table) {
            // NULL (a null key or date) is not in the range: kept.
            Keep::Where(format!(
                "NOT coalesce(CAST(o.{} AS VARCHAR) = {} AND TRY_CAST(o.{} AS DATE) \
                 BETWEEN DATE {} AND DATE {}, false)",
                ident(key_column),
                literal(key_value),
                ident(date_column),
                literal(&start.format("%Y-%m-%d").to_string()),
                literal(&end.format("%Y-%m-%d").to_string()),
            ))
        } else {
            Keep::Nothing
        };
        self.publish(table, columns, rows, keep).await
    }

    /// Writes the new file next to the old one and renames it into place.
    async fn publish(
        &self,
        table: &str,
        columns: &[(&str, &str)],
        rows: Vec<Vec<Value>>,
        keep: Keep<'_>,
    ) -> Result<()> {
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| store_error(format!("{}: {e}", self.dir.display())))?;
        let parquet = self.parquet(table);
        let ndjson = tmp_of(&parquet, ".ndjson.tmp");
        let parquet_tmp = tmp_of(&parquet, ".tmp");
        let result = async {
            let names: Vec<String> = columns.iter().map(|(n, _)| n.to_string()).collect();
            let path = ndjson.clone();
            tokio::task::spawn_blocking(move || write_ndjson(&path, &names, &rows))
                .await
                .map_err(store_error)??;
            let new_rows = select_new(columns, &ndjson);
            let duck = DuckDbDriver::new(DuckDbConfig::default())?;
            // The old file's columns: one it lacks (a metric added since)
            // is null in its rows; one it has that the table no longer
            // lists (a metric taken out of the list, or listed only by
            // another connection of the entity) is kept as it is, null in
            // the new rows, so its history is there when listed again (the
            // views read only the listed columns).
            let had: Vec<(String, String)> = match &keep {
                Keep::Nothing => Vec::new(),
                _ => duck
                    .query(
                        &format!(
                            "DESCRIBE SELECT * FROM read_parquet({})",
                            literal(&parquet.to_string_lossy())
                        ),
                        &[],
                        &QueryOptions::default(),
                    )
                    .await
                    .map_err(store_error)?
                    .rows
                    .iter()
                    .filter_map(|r| {
                        let name = r.first()?.as_str()?.to_string();
                        let ty = r.get(1)?.as_str()?.to_string();
                        Some((name, ty))
                    })
                    .collect(),
            };
            let extra: Vec<&(String, String)> = had
                .iter()
                .filter(|(name, _)| !columns.iter().any(|(c, _)| c == name))
                .collect();
            let mut kept: Vec<String> = columns
                .iter()
                .map(|(name, ty)| {
                    if had.iter().any(|(h, _)| h == name) {
                        format!("TRY_CAST(o.{0} AS {ty}) AS {0}", ident(name))
                    } else {
                        format!("CAST(NULL AS {ty}) AS {}", ident(name))
                    }
                })
                .collect();
            kept.extend(extra.iter().map(|(name, _)| format!("o.{0} AS {0}", ident(name))));
            let mut fresh: Vec<String> = columns.iter().map(|(name, _)| format!("n.{}", ident(name))).collect();
            fresh.extend(
                extra
                    .iter()
                    .map(|(name, ty)| format!("CAST(NULL AS {ty}) AS {}", ident(name))),
            );
            let old = |condition: String| {
                format!(
                    "WITH n AS ({new_rows}) \
                     SELECT {} FROM read_parquet({}) o \
                     WHERE {condition} \
                     UNION ALL SELECT {} FROM n",
                    kept.join(", "),
                    literal(&parquet.to_string_lossy()),
                    fresh.join(", "),
                )
            };
            let select = match &keep {
                Keep::Nothing => new_rows.clone(),
                Keep::UnlessKeys(keys) => {
                    let same: Vec<String> = keys
                        .iter()
                        .map(|k| format!("n.{0} IS NOT DISTINCT FROM o.{0}", ident(k)))
                        .collect();
                    old(format!(
                        "NOT EXISTS (SELECT 1 FROM n WHERE {})",
                        same.join(" AND ")
                    ))
                }
                Keep::Where(condition) => old(condition.clone()),
            };
            let sql = format!(
                "COPY ({select}) TO {} (FORMAT parquet)",
                literal(&parquet_tmp.to_string_lossy())
            );
            let copied = duck.query(&sql, &[], &QueryOptions::default()).await;
            let _ = duck.release().await;
            copied.map_err(store_error)?;
            std::fs::rename(&parquet_tmp, &parquet).map_err(store_error)
        }
        .await;
        let _ = std::fs::remove_file(&ndjson);
        if result.is_err() {
            let _ = std::fs::remove_file(&parquet_tmp);
        }
        result
    }
}

/// One JSON object per row, every value as text (or null): DuckDB reads
/// them as `VARCHAR` and casts them to the column's type.
fn write_ndjson(path: &Path, names: &[String], rows: &[Vec<Value>]) -> Result<()> {
    use std::io::Write;
    let written = (|| {
        let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
        for row in rows {
            let mut object = serde_json::Map::with_capacity(names.len());
            for (i, name) in names.iter().enumerate() {
                let text = match row.get(i) {
                    None | Some(Value::Null) => Value::Null,
                    Some(Value::String(s)) => Value::String(s.clone()),
                    Some(other) => Value::String(other.to_string()),
                };
                object.insert(name.clone(), text);
            }
            serde_json::to_writer(&mut out, &Value::Object(object))?;
            out.write_all(b"\n")?;
        }
        out.flush()
    })();
    written.map_err(|e: std::io::Error| store_error(format!("{}: {e}", path.display())))
}

/// `SELECT` of the rows in `ndjson`, each column cast to its type (a value
/// the cast refuses is a null). An integer column also takes `12.0`.
fn select_new(columns: &[(&str, &str)], ndjson: &Path) -> String {
    let casts: Vec<String> = columns
        .iter()
        .map(|(name, ty)| {
            let col = ident(name);
            let upper = ty.to_ascii_uppercase();
            let cast = if ["BIGINT", "INTEGER", "INT", "SMALLINT", "HUGEINT"].contains(&upper.as_str()) {
                format!("COALESCE(TRY_CAST({col} AS {ty}), TRY_CAST(TRY_CAST({col} AS DOUBLE) AS {ty}))")
            } else {
                format!("TRY_CAST({col} AS {ty})")
            };
            format!("{cast} AS {col}")
        })
        .collect();
    let types: Vec<String> = columns
        .iter()
        .map(|(name, _)| format!("{}: 'VARCHAR'", literal(name)))
        .collect();
    format!(
        "SELECT {} FROM read_json({}, format = 'newline_delimited', columns = {{{}}})",
        casts.join(", "),
        literal(&ndjson.to_string_lossy()),
        types.join(", "),
    )
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The directories (a connection's, or an entity's) being refreshed in
/// this process.
static REFRESHING: std::sync::LazyLock<std::sync::Mutex<HashSet<PathBuf>>> =
    std::sync::LazyLock::new(Default::default);

/// When each connection's last refresh that failed ended, and its first
/// error (secret-free, as every error here is).
static FAILED_AT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, (Instant, String)>>,
> = std::sync::LazyLock::new(Default::default);

/// A directory's place in [`REFRESHING`], given back when dropped, so a
/// refresh that panics does not block the next ones.
struct RefreshClaim(PathBuf);

impl Drop for RefreshClaim {
    fn drop(&mut self) {
        lock(&REFRESHING).remove(&self.0);
    }
}

fn claim_refresh(dir: &Path) -> Option<RefreshClaim> {
    lock(&REFRESHING)
        .insert(dir.to_path_buf())
        .then(|| RefreshClaim(dir.to_path_buf()))
}

/// Waits for `dir`'s claim.
async fn claim_refresh_waiting(dir: &Path) -> RefreshClaim {
    loop {
        if let Some(claim) = claim_refresh(dir) {
            return claim;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// What a refresh does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// Checks the credential of each entity not yet shown to read it (and
    /// takes over its rows of before); fetches nothing.
    Verify,
    /// That, then fetches the entities whose newest file is older than the
    /// refresh TTL; one another connection is refreshing is left to it.
    Due,
    /// That, then fetches every entity (waiting for one being refreshed).
    All,
}

/// Where a connection's entities live and what is noted about them.
struct Layout<'a, S: ApiSource> {
    source: &'a S,
    /// The connection's own directory ([`ApiSource::cache_dir`], absolute).
    connection: PathBuf,
    root: PathBuf,
}

impl<'a, S: ApiSource> Layout<'a, S> {
    fn new(source: &'a S, connection: &Path) -> Self {
        Self {
            source,
            connection: connection.to_path_buf(),
            root: gate::root_of(connection),
        }
    }

    fn entity_dir(&self, entity: &str) -> PathBuf {
        gate::entity_dir(
            &self.root,
            self.source.schema(),
            &self.source.entity_scope(entity),
            entity,
        )
    }

    /// The SHA-256 of the credential that reads `entity`.
    /// Empty when the connection has no credential for `entity` (an empty
    /// fingerprint is never a credential: its hash would be every such
    /// connection's).
    fn credential_hash(&self, entity: &str) -> String {
        let fingerprint = self.source.credential_fingerprint(entity);
        if fingerprint.is_empty() {
            String::new()
        } else {
            gate::hex_sha256(&fingerprint)
        }
    }

    /// Whether `entity`'s rows are shown to this connection's credential
    /// (a check passed within [`gate::VERIFIED_GRACE`], none refused since).
    fn is_verified(&self, entity: &str) -> bool {
        gate::is_verified(
            &self.root,
            &self.entity_dir(entity),
            &self.credential_hash(entity),
        )
    }

    /// Whether the credential of `entity` is to be checked (again): never
    /// checked, or last more than [`gate::VERIFIED_TTL`] ago.
    fn needs_check(&self, entity: &str) -> bool {
        !gate::is_fresh(
            &self.root,
            &self.entity_dir(entity),
            &self.credential_hash(entity),
        )
    }

    /// The configured entities, and those found through the API last time.
    fn entities(&self) -> Vec<String> {
        let mut list = self.source.entities();
        if self.source.discovers_entities() {
            for e in gate::discovered(&self.root, &self.connection) {
                if !list.contains(&e) {
                    list.push(e);
                }
            }
        }
        list
    }

    /// The directories of the entities the connection shows: configured
    /// (or found) and read by a credential shown to read them.
    fn visible_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = self
            .entities()
            .iter()
            .filter(|e| self.is_verified(e))
            .map(|e| self.entity_dir(e))
            .collect();
        dirs.sort();
        dirs.dedup();
        dirs
    }

    /// Whether `dir`'s newest table file is older than the refresh TTL (or
    /// there is none).
    fn stale(&self, dir: &Path) -> bool {
        let ttl = self.source.refresh_ttl();
        self.source
            .tables()
            .iter()
            .filter_map(|t| std::fs::metadata(dir.join(format!("{t}.parquet"))).ok())
            .filter_map(|m| m.modified().ok())
            .max()
            .is_none_or(|t| t.elapsed().map_or(true, |age| age >= ttl))
    }

    /// Whether a refresh has something to do: an entity to check or to
    /// fetch, or the entities to find again.
    fn due(&self) -> bool {
        let ttl = self.source.refresh_ttl();
        let find = self.source.discovers_entities()
            && gate::discovered_at(&self.root, &self.connection)
                .is_none_or(|t| t.elapsed().map_or(true, |age| age >= ttl));
        find || self
            .entities()
            .iter()
            .any(|e| self.needs_check(e) || self.stale(&self.entity_dir(e)))
    }

    /// Takes over `entity`'s rows of the connection's directory of before,
    /// once: per table its store does not have yet.
    async fn adopt(&self, entity: &str, dir: &Path) -> Result<()> {
        let legacy = &self.connection;
        if !legacy.is_dir() || gate::adopted(&self.root, legacy).contains(entity) {
            return Ok(());
        }
        let store = TableStore::for_entity(dir, entity);
        let mut tables = Vec::new();
        for table in self.source.tables() {
            let old = legacy.join(format!("{table}.parquet"));
            if !old.is_file() || store.has(table) {
                continue;
            }
            let Some(condition) = self.source.legacy_rows(entity, table, legacy) else {
                continue;
            };
            store.adopt(table, &old, &condition).await?;
            tables.push(*table);
        }
        gate::record_adopted(&self.root, legacy, entity).map_err(store_error)?;
        if !tables.is_empty() {
            log::info!(
                "{}: {entity}: {} taken over from the cache of before ({}, kept: delete it once every entity is taken over)",
                self.source.service_name(),
                tables.join(", "),
                legacy.display()
            );
        }
        Ok(())
    }

    /// Checks, takes over and fetches as `pass` says. A table or entity
    /// that fails keeps its previous files and is logged; the others go
    /// on. The error is the first failure.
    async fn refresh(&self, pass: Pass) -> Result<()> {
        let source = self.source;
        let service = source.service_name();
        source.begin_refresh();
        let mut first: Option<DriverError> = None;
        let mut entities = source.entities();
        if source.discovers_entities() {
            match source.discover_entities().await {
                Ok(found) => {
                    if let Err(e) = gate::record_discovered(&self.root, &self.connection, &found) {
                        log::warn!("{service}: the entities found are not noted: {e}");
                    }
                    for e in found {
                        if !entities.contains(&e) {
                            entities.push(e);
                        }
                    }
                }
                Err(e) => {
                    log::warn!("{service}: the entities could not be listed, the last ones found stay: {e}");
                    for e in gate::discovered(&self.root, &self.connection) {
                        if !entities.contains(&e) {
                            entities.push(e);
                        }
                    }
                    first.get_or_insert(e);
                }
            }
        }
        for entity in &entities {
            let dir = self.entity_dir(entity);
            let hash = self.credential_hash(entity);
            if hash.is_empty() {
                log::warn!("{service}: {entity}: its data stays hidden, this connection has no credential for it");
                first.get_or_insert(DriverError::Config(format!(
                    "{service}: no credential for {entity}"
                )));
                continue;
            }
            if self.needs_check(entity) {
                match source.verify_entity(entity).await {
                    Ok(()) => {
                        if let Err(e) = gate::record_verified(&self.root, &dir, &hash) {
                            log::warn!("{service}: {entity}: the check is not noted: {e}");
                            first.get_or_insert(store_error(e));
                            continue;
                        }
                    }
                    Err(e) => {
                        if source.denies_access(&e) && self.is_verified(entity) {
                            // Checked before, refused now: hidden at once.
                            log::warn!(
                                "{service}: {entity}: its data is hidden now, this connection's \
                                 credential was refused: {e}"
                            );
                            if let Err(e) = gate::forget_verified(&self.root, &dir, &hash) {
                                log::warn!("{service}: {entity}: the refusal is not noted: {e}");
                            }
                        } else if self.is_verified(entity) {
                            // Not answered (a limit, an outage): the last
                            // check holds until its grace period ends.
                            log::warn!(
                                "{service}: {entity}: its credential could not be checked again, \
                                 its data stays visible for now: {e}"
                            );
                        } else {
                            log::warn!(
                                "{service}: {entity}: its data stays hidden, this connection's \
                                 credential was not shown to read it: {e}"
                            );
                        }
                        first.get_or_insert(e);
                        continue;
                    }
                }
            }
            // The entity's directory is shared with every connection that
            // reads it: taking over and fetching hold its claim.
            let claim = match pass {
                Pass::Due => match claim_refresh(&dir) {
                    Some(claim) => claim,
                    None => continue,
                },
                Pass::Verify | Pass::All => claim_refresh_waiting(&dir).await,
            };
            if let Err(e) = self.adopt(entity, &dir).await {
                log::warn!("{service}: {entity}: the cache of before is not taken over: {e}");
            }
            if pass == Pass::Verify || (pass == Pass::Due && !self.stale(&dir)) {
                continue;
            }
            let store = TableStore::for_entity(&dir, entity);
            let mut failed = false;
            for table in source.tables() {
                if let Err(e) = source.fetch(table, &store).await {
                    log::warn!(
                        "{service}: {}.{table} of {entity} not refreshed, the previous data stays: {e}",
                        source.schema()
                    );
                    first.get_or_insert(e);
                    failed = true;
                }
            }
            drop(claim);
            // A fetch that failed: checked again; refused (access taken
            // away), the entity is hidden from this credential at once.
            if failed {
                if let Err(e) = source.verify_entity(entity).await {
                    if source.denies_access(&e) {
                        log::warn!(
                            "{service}: {entity}: its data is hidden now, this connection's credential \
                             was refused: {e}"
                        );
                        if let Err(e) = gate::forget_verified(&self.root, &dir, &hash) {
                            log::warn!("{service}: {entity}: the refusal is not noted: {e}");
                        }
                    }
                }
            }
        }
        match first {
            None => {
                lock(&FAILED_AT).remove(&self.connection);
                Ok(())
            }
            Some(e) => {
                lock(&FAILED_AT).insert(self.connection.clone(), (Instant::now(), e.to_string()));
                Err(e)
            }
        }
    }
}

/// The DuckDB of a driver: confined to `allowed` (the visible entities'
/// directories), with a view per table over the files in `views`.
struct Duck {
    db: Arc<DuckDbDriver>,
    /// What a model's SQL may run there.
    checker: Arc<readonly::SelectChecker>,
    allowed: Vec<PathBuf>,
    views: std::collections::HashMap<&'static str, Vec<PathBuf>>,
}

/// `CREATE OR REPLACE VIEW` of `table` over `files`: each column as the
/// table has it (null in a file without it, so a file written before a
/// metric was added still reads); with no file, empty.
fn view_sql(schema: &str, table: &str, columns: &[(&str, &str)], files: &[PathBuf]) -> String {
    let typed: Vec<String> = columns
        .iter()
        .map(|(name, ty)| format!("CAST(NULL AS {ty}) AS {}", ident(name)))
        .collect();
    let empty = format!("SELECT {} WHERE false", typed.join(", "));
    let body = if files.is_empty() {
        empty
    } else {
        let cast: Vec<String> = columns
            .iter()
            .map(|(name, ty)| format!("TRY_CAST({0} AS {ty}) AS {0}", ident(name)))
            .collect();
        let list: Vec<String> = files
            .iter()
            .map(|f| literal(&f.to_string_lossy()))
            .collect();
        format!(
            "SELECT {} FROM ({empty} UNION ALL BY NAME \
             SELECT * FROM read_parquet([{}], union_by_name = true))",
            cast.join(", "),
            list.join(", ")
        )
    };
    format!(
        "CREATE OR REPLACE VIEW {}.{} AS {body}",
        ident(schema),
        ident(table)
    )
}

/// An [`ApiSource`] served by DuckDB views over its entities' Parquet files.
pub struct ApiDriver<S: ApiSource> {
    source: Arc<S>,
    /// [`ApiSource::cache_dir`], absolute.
    connection: PathBuf,
    /// Made at the first query, and made again when the visible entities
    /// change (its file access is locked once set).
    duck: tokio::sync::Mutex<Option<Duck>>,
    /// For [`Driver::to_generic_type`] (never opened).
    types: DuckDbDriver,
    /// How long [`Driver::test_connection`] waits for the platform.
    probe_timeout: Duration,
}

impl<S: ApiSource> std::fmt::Debug for ApiDriver<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiDriver")
            .field("schema", &self.source.schema())
            .field("connection", &self.connection)
            .finish_non_exhaustive()
    }
}

impl<S: ApiSource> ApiDriver<S> {
    /// The driver; the first refresh starts at once when one is due (no
    /// files yet, or old ones), in the background.
    pub fn new(source: S) -> Result<Self> {
        let driver = Self::idle(source)?;
        if tokio::runtime::Handle::try_current().is_ok() {
            driver.maybe_refresh();
        }
        Ok(driver)
    }

    /// The driver, with no refresh started until it is queried.
    pub fn idle(source: S) -> Result<Self> {
        let types = DuckDbDriver::new(DuckDbConfig::from_driver_config(
            source.driver_config().clone(),
        ))?;
        let dir = source.cache_dir();
        let connection = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        Ok(Self {
            connection,
            source: Arc::new(source),
            duck: tokio::sync::Mutex::new(None),
            types,
            probe_timeout: API_PROBE_TIMEOUT,
        })
    }

    /// The driver with `timeout` for [`Driver::test_connection`] (tests).
    pub fn with_probe_timeout(mut self, timeout: Duration) -> Self {
        self.probe_timeout = timeout;
        self
    }

    fn layout(&self) -> Layout<'_, S> {
        Layout::new(&*self.source, &self.connection)
    }

    /// The first error of the last refresh, when it failed (in this
    /// process, since the last refresh that succeeded).
    pub fn last_refresh_error(&self) -> Option<String> {
        lock(&FAILED_AT)
            .get(&self.connection)
            .map(|(_, error)| error.clone())
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    /// The connection's own directory ([`ApiSource::cache_dir`]): the
    /// cache of before, if any.
    pub fn connection_dir(&self) -> &Path {
        &self.connection
    }

    /// `entity`'s directory.
    pub fn entity_dir(&self, entity: &str) -> PathBuf {
        self.layout().entity_dir(entity)
    }

    /// The store of `entity`'s rows.
    pub fn entity_store(&self, entity: &str) -> TableStore {
        TableStore::for_entity(self.entity_dir(entity), entity)
    }

    /// The entities whose rows the connection shows now.
    pub fn visible_entities(&self) -> Vec<String> {
        let layout = self.layout();
        layout
            .entities()
            .into_iter()
            .filter(|e| layout.is_verified(e))
            .collect()
    }

    /// Whether a refresh is due: there is an entity to check, or one whose
    /// newest file is older than the source's [`ApiSource::refresh_ttl`]
    /// (or that has none), and no refresh failed in the last
    /// [`API_RETRY_AFTER`].
    fn refresh_due(&self) -> bool {
        let failed_recently = lock(&FAILED_AT)
            .get(&self.connection)
            .is_some_and(|(at, _)| at.elapsed() < API_RETRY_AFTER);
        !failed_recently && self.layout().due()
    }

    /// Starts a background refresh when one is due and none is running.
    fn maybe_refresh(&self) {
        if !self.refresh_due() {
            return;
        }
        let Some(claim) = claim_refresh(&self.connection) else {
            return;
        };
        let source = self.source.clone();
        let connection = self.connection.clone();
        tokio::spawn(async move {
            let _claim = claim;
            // A task of its own, so a panic is logged like a failure.
            let run = tokio::spawn(async move {
                Layout::new(&*source, &connection).refresh(Pass::Due).await
            });
            if let Err(e) = run.await {
                log::warn!("API refresh failed: {e}");
            }
        });
    }

    /// Refreshes every entity's tables now (checking each credential not
    /// yet shown to read its entity), waiting for a refresh already running
    /// to end first. The error is the first failure; what did not fail is
    /// refreshed all the same.
    pub async fn refresh_now(&self) -> Result<()> {
        let claim = claim_refresh_waiting(&self.connection).await;
        let result = self.layout().refresh(Pass::All).await;
        drop(claim);
        result
    }

    /// Checks now the credential of each entity it was not yet shown to
    /// read (and takes over its rows of before), fetching nothing.
    pub async fn verify_now(&self) -> Result<()> {
        let claim = claim_refresh_waiting(&self.connection).await;
        let result = self.layout().refresh(Pass::Verify).await;
        drop(claim);
        result
    }

    /// Confines `db` to `dirs` before any SQL of a model runs:
    /// `read_parquet`, `read_csv`, `ATTACH`, `COPY` and the like of any
    /// other path fail (another entity's, another connection's, any file),
    /// and the settings are locked so no SQL can lift that.
    async fn confine(&self, db: &DuckDbDriver, dirs: &[PathBuf]) -> Result<()> {
        let run = |sql: &'static str| async move { db.query(sql, &[], &QueryOptions::default()).await };
        // Extensions load from DuckDB's own directory, which the
        // confinement closes: `parquet` (the views) is loaded first, and
        // `json` when it can be (a model's SQL may use it).
        if run("LOAD parquet").await.is_err() {
            run("INSTALL parquet")
                .await
                .and(run("LOAD parquet").await)
                .map_err(|e| store_error(format!("cannot load DuckDB's parquet extension: {e}")))?;
        }
        if let Err(e) = run("LOAD json").await {
            log::debug!("{}: DuckDB's json extension not loaded: {e}", self.source.service_name());
        }
        let allowed: Vec<String> = dirs
            .iter()
            .map(|d| {
                let mut dir = d.to_string_lossy().into_owned();
                if !dir.ends_with(std::path::MAIN_SEPARATOR) {
                    dir.push(std::path::MAIN_SEPARATOR);
                }
                literal(&dir)
            })
            .collect();
        let list = if allowed.is_empty() {
            "[]::VARCHAR[]".to_string()
        } else {
            format!("[{}]", allowed.join(", "))
        };
        for sql in [
            format!("SET allowed_directories = {list}"),
            "SET enable_external_access = false".to_string(),
            "SET lock_configuration = true".to_string(),
        ] {
            db.query(&sql, &[], &QueryOptions::default())
                .await
                .map_err(|e| store_error(format!("cannot confine DuckDB to its directories: {e}")))?;
        }
        Ok(())
    }

    /// [`Self::ensure_views`], and `Ok` when `sql` is one statement DuckDB
    /// takes for a `SELECT` ([`readonly`]): the entities' directories are
    /// open to the DuckDB for reading and writing alike, and shared with
    /// every connection that reads them, so a model's SQL may only read.
    async fn checked_views(&self, sql: &str) -> Result<Arc<DuckDbDriver>> {
        let (db, checker) = self.ensure_duck(true).await?;
        let sql = sql.to_string();
        tokio::task::spawn_blocking(move || checker.check(&sql))
            .await
            .map_err(store_error)??;
        Ok(db)
    }

    /// The statement check of a DuckDB confined to `dirs`: the
    /// connection's schema as typed, empty views, and of the files only
    /// the tables' files in `dirs` readable (by exact path: no directory
    /// is open to it, so binding a statement creates nothing).
    async fn checker(&self, dirs: &[PathBuf]) -> Result<Arc<readonly::SelectChecker>> {
        let schema = self.source.schema();
        let mut setup = vec![format!("CREATE SCHEMA IF NOT EXISTS {}", ident(schema))];
        for table in self.source.tables() {
            let columns = self.source.columns(table);
            if !columns.is_empty() {
                setup.push(view_sql(schema, table, &columns, &[]));
            }
        }
        let files: Vec<String> = dirs
            .iter()
            .flat_map(|d| {
                self.source
                    .tables()
                    .iter()
                    .map(move |t| literal(&d.join(format!("{t}.parquet")).to_string_lossy()))
            })
            .collect();
        if !files.is_empty() {
            setup.push(format!("SET allowed_paths = [{}]", files.join(", ")));
        }
        tokio::task::spawn_blocking(move || readonly::SelectChecker::new(&setup).map(Arc::new))
            .await
            .map_err(store_error)?
    }

    /// [`Self::ensure_duck`]'s DuckDB.
    async fn ensure_views(&self, refresh: bool) -> Result<Arc<DuckDbDriver>> {
        Ok(self.ensure_duck(refresh).await?.0)
    }

    /// The DuckDB to answer with: confined to the directories of the
    /// entities the connection shows now (made again when they change),
    /// with a view per table over their files (an empty one, with the
    /// table's columns, while none has a file). A view reads its files at
    /// each query, so a file replaced by a refresh needs no new view.
    /// With `refresh`, first starts a refresh when one is due. With it,
    /// the statement check of the same confinement.
    async fn ensure_duck(
        &self,
        refresh: bool,
    ) -> Result<(Arc<DuckDbDriver>, Arc<readonly::SelectChecker>)> {
        if refresh {
            self.maybe_refresh();
        }
        let visible = self.layout().visible_dirs();
        let schema = self.source.schema();
        let mut guard = self.duck.lock().await;
        if guard.as_ref().is_none_or(|d| d.allowed != visible) {
            let db = DuckDbDriver::new(DuckDbConfig::from_driver_config(
                self.source.driver_config().clone(),
            ))?;
            self.confine(&db, &visible).await?;
            db.query(
                &format!("CREATE SCHEMA IF NOT EXISTS {}", ident(schema)),
                &[],
                &QueryOptions::default(),
            )
            .await?;
            let checker = self.checker(&visible).await?;
            *guard = Some(Duck {
                db: Arc::new(db),
                checker,
                allowed: visible.clone(),
                views: Default::default(),
            });
        }
        let Some(duck) = guard.as_mut() else {
            return Err(store_error("no DuckDB"));
        };
        for table in self.source.tables() {
            let columns = self.source.columns(table);
            if columns.is_empty() {
                continue;
            }
            let files: Vec<PathBuf> = visible
                .iter()
                .map(|d| d.join(format!("{table}.parquet")))
                .filter(|f| f.is_file())
                .collect();
            if duck.views.get(table) == Some(&files) {
                continue;
            }
            let made = duck
                .db
                .query(
                    &view_sql(schema, table, &columns, &files),
                    &[],
                    &QueryOptions::default(),
                )
                .await;
            match made {
                Ok(_) => {
                    duck.views.insert(table, files);
                }
                Err(e) => {
                    log::warn!(
                        "{}: {schema}.{table} cannot be read: {e}",
                        self.source.service_name()
                    );
                    if duck.views.contains_key(table) {
                        continue;
                    }
                    // The table is listed all the same, empty.
                    if duck
                        .db
                        .query(&view_sql(schema, table, &columns, &[]), &[], &QueryOptions::default())
                        .await
                        .is_ok()
                    {
                        duck.views.insert(table, Vec::new());
                    }
                }
            }
        }
        Ok((duck.db.clone(), duck.checker.clone()))
    }
}

#[async_trait]
impl<S: ApiSource> Driver for ApiDriver<S> {
    fn config(&self) -> &DriverConfig {
        self.source.driver_config()
    }

    /// One live request to the platform (the form's **Test**), waiting at most
    /// [`API_PROBE_TIMEOUT`]; then starts the first refresh when one is
    /// due. A failed refresh's backoff is left as it is.
    async fn test_connection(&self) -> Result<()> {
        match tokio::time::timeout(self.probe_timeout, self.source.probe()).await {
            Ok(result) => result?,
            Err(_) => {
                return Err(DriverError::Connection {
                    pool_name: self.source.schema().to_string(),
                    message: format!(
                        "{} did not answer in {} s",
                        self.source.service_name(),
                        self.probe_timeout.as_secs_f64()
                    ),
                })
            }
        }
        self.maybe_refresh();
        Ok(())
    }

    /// Never asks the platform (probes are frequent and anyone may call them, and
    /// each request spends the API's quota): the local DuckDB answers. A
    /// failed last refresh is a note, not a failure: the previous data
    /// still answers queries.
    async fn health_check(&self) -> Result<Option<String>> {
        let db = self.ensure_views(false).await?;
        db.query("SELECT 1", &[], &QueryOptions::default()).await?;
        Ok(self
            .last_refresh_error()
            .map(|e| format!("the last refresh of {} failed, the previous data stays: {e}", self.source.schema())))
    }

    fn test_connection_timeout(&self) -> Duration {
        self.probe_timeout
    }

    async fn query(
        &self,
        sql: &str,
        params: &[Value],
        options: &QueryOptions,
    ) -> Result<QueryResult> {
        let db = self.checked_views(sql).await?;
        db.query(sql, params, options).await
    }

    async fn stream(
        &self,
        sql: &str,
        params: &[Value],
        options: &StreamOptions,
    ) -> Result<StreamTableData> {
        let db = self.checked_views(sql).await?;
        db.stream(sql, params, options).await
    }

    fn to_generic_type(
        &self,
        db_type: &str,
        precision: Option<i64>,
        scale: Option<i64>,
    ) -> GenericType {
        self.types.to_generic_type(db_type, precision, scale)
    }

    fn read_only(&self) -> bool {
        true
    }

    fn information_schema_query(&self) -> String {
        format!(
            "{} AND columns.table_schema NOT IN ('main', 'pg_catalog')",
            crate::sql::information_schema_query(&|i| self.quote_identifier(i))
        )
    }

    async fn tables_schema(&self) -> Result<DatabaseStructure> {
        let db = self.ensure_views(true).await?;
        let data = db
            .query(
                &self.information_schema_query(),
                &[],
                &QueryOptions::default(),
            )
            .await?;
        Ok(information_columns_to_structure(&data))
    }

    async fn release(&self) -> Result<()> {
        if let Some(duck) = self.duck.lock().await.take() {
            duck.db.release().await?;
        }
        Ok(())
    }
}

#[cfg(all(test, any(feature = "ga4", feature = "youtube")))]
mod tests;

#[cfg(test)]
mod gate_tests;
