//! Platform APIs as tables: the engine every API connector (`ga4`,
//! `youtube`, `searchconsole`, `meta`, `metaads`, `googleads`, `linkedin`, `tiktok`, ...) shares.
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
//! directory), one subdirectory per connection, named by a hash of the
//! connection's settings and credential.

pub mod auth;
pub mod http;
#[cfg(feature = "ga4")]
pub mod ga4;
#[cfg(feature = "googleads")]
pub mod googleads;
#[cfg(feature = "linkedin")]
pub mod linkedin;
#[cfg(any(feature = "meta", feature = "metaads"))]
pub mod meta;
#[cfg(feature = "searchconsole")]
pub mod searchconsole;
#[cfg(feature = "tiktok")]
pub mod tiktok;
#[cfg(feature = "youtube")]
pub mod youtube;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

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
#[cfg(feature = "googleads")]
pub use googleads::{GoogleAdsConfig, GoogleAdsSource};
#[cfg(feature = "linkedin")]
pub use linkedin::{LinkedInConfig, LinkedInSource};
#[cfg(feature = "metaads")]
pub use meta::ads::{MetaAdsConfig, MetaAdsSource};
#[cfg(feature = "meta")]
pub use meta::pages::{MetaConfig, MetaSource};
#[cfg(feature = "searchconsole")]
pub use searchconsole::{SearchConsoleConfig, SearchConsoleSource};
#[cfg(feature = "tiktok")]
pub use tiktok::{TikTokConfig, TikTokSource};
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
    /// Fetches `table` into `store` (writing or merging its file).
    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()>;
    /// One small request that says whether the settings work.
    async fn probe(&self) -> Result<()>;
    /// The data source's generic settings.
    fn driver_config(&self) -> &DriverConfig;
    /// This connection's cache directory.
    fn cache_dir(&self) -> &Path;
}

fn store_error(e: impl std::fmt::Display) -> DriverError {
    DriverError::Query(format!("API cache: {e}"))
}

/// Text in single quotes for DuckDB.
fn literal(text: &str) -> String {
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

/// A directory of `<table>.parquet` files.
#[derive(Debug, Clone)]
pub struct TableStore {
    dir: PathBuf,
}

impl TableStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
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
            let kept: Vec<String> = columns
                .iter()
                .map(|(name, ty)| format!("TRY_CAST(o.{0} AS {ty}) AS {0}", ident(name)))
                .collect();
            let old = |condition: String| {
                format!(
                    "WITH n AS ({new_rows}) \
                     SELECT {} FROM read_parquet({}) o \
                     WHERE {condition} \
                     UNION ALL SELECT * FROM n",
                    kept.join(", "),
                    literal(&parquet.to_string_lossy()),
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
            let duck = DuckDbDriver::new(DuckDbConfig::default())?;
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

/// The cache directories being refreshed in this process.
static REFRESHING: std::sync::LazyLock<std::sync::Mutex<HashSet<PathBuf>>> =
    std::sync::LazyLock::new(Default::default);

/// When each cache directory's last refresh that failed ended, and its
/// first error (secret-free, as every error here is).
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

/// Fetches every table of `source`. A table that fails keeps its previous
/// file and is logged; the others go on. The error is the first failure.
async fn refresh_tables<S: ApiSource>(source: &S, store: &TableStore) -> Result<()> {
    let mut first: Option<DriverError> = None;
    for table in source.tables() {
        if let Err(e) = source.fetch(table, store).await {
            log::warn!(
                "{}: {}.{table} not refreshed, the previous data stays: {e}",
                source.service_name(),
                source.schema()
            );
            first.get_or_insert(e);
        }
    }
    match first {
        None => {
            lock(&FAILED_AT).remove(store.dir());
            Ok(())
        }
        Some(e) => {
            lock(&FAILED_AT).insert(store.dir().to_path_buf(), (Instant::now(), e.to_string()));
            Err(e)
        }
    }
}

/// An [`ApiSource`] served by DuckDB views over its Parquet files.
pub struct ApiDriver<S: ApiSource> {
    source: Arc<S>,
    store: TableStore,
    duck: DuckDbDriver,
    /// The tables whose view reads their file; the others' views, once
    /// made (`empty_views`), are empty.
    views: tokio::sync::Mutex<HashSet<String>>,
    empty_views: std::sync::atomic::AtomicBool,
    /// Whether the DuckDB reads only this connection's cache directory
    /// ([`Self::confine`]).
    confined: std::sync::atomic::AtomicBool,
    /// How long [`Driver::test_connection`] waits for the platform.
    probe_timeout: Duration,
}

impl<S: ApiSource> std::fmt::Debug for ApiDriver<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiDriver")
            .field("schema", &self.source.schema())
            .field("cache_dir", &self.store.dir())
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
        let duck = DuckDbDriver::new(DuckDbConfig::from_driver_config(
            source.driver_config().clone(),
        ))?;
        let dir = source.cache_dir();
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        Ok(Self {
            store: TableStore::new(dir),
            source: Arc::new(source),
            duck,
            views: tokio::sync::Mutex::new(HashSet::new()),
            empty_views: std::sync::atomic::AtomicBool::new(false),
            confined: std::sync::atomic::AtomicBool::new(false),
            probe_timeout: API_PROBE_TIMEOUT,
        })
    }

    /// The driver with `timeout` for [`Driver::test_connection`] (tests).
    pub fn with_probe_timeout(mut self, timeout: Duration) -> Self {
        self.probe_timeout = timeout;
        self
    }

    /// The first error of the last refresh, when it failed (in this
    /// process, since the last refresh that succeeded).
    pub fn last_refresh_error(&self) -> Option<String> {
        lock(&FAILED_AT)
            .get(self.store.dir())
            .map(|(_, error)| error.clone())
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    pub fn store(&self) -> &TableStore {
        &self.store
    }

    /// The modification time of the newest table file.
    fn newest_file(&self) -> Option<SystemTime> {
        self.source
            .tables()
            .iter()
            .filter_map(|t| std::fs::metadata(self.store.parquet(t)).ok())
            .filter_map(|m| m.modified().ok())
            .max()
    }

    /// Whether the tables are due a refresh: the newest file is older than
    /// the source's [`ApiSource::refresh_ttl`] (or there is none), and no refresh failed in
    /// the last [`API_RETRY_AFTER`].
    fn refresh_due(&self) -> bool {
        let ttl = self.source.refresh_ttl();
        let stale = self
            .newest_file()
            .is_none_or(|t| t.elapsed().map_or(true, |age| age >= ttl));
        let failed_recently = lock(&FAILED_AT)
            .get(self.store.dir())
            .is_some_and(|(at, _)| at.elapsed() < API_RETRY_AFTER);
        stale && !failed_recently
    }

    /// Starts a background refresh when one is due and none is running.
    fn maybe_refresh(&self) {
        if !self.refresh_due() {
            return;
        }
        let Some(claim) = claim_refresh(self.store.dir()) else {
            return;
        };
        let source = self.source.clone();
        let store = self.store.clone();
        tokio::spawn(async move {
            let _claim = claim;
            // A task of its own, so a panic is logged like a failure.
            let run = tokio::spawn(async move { refresh_tables(&*source, &store).await });
            if let Err(e) = run.await {
                log::warn!("API refresh failed: {e}");
            }
        });
    }

    /// Refreshes every table now, waiting for a refresh already running to
    /// end first. The error is the first table's that failed; the tables
    /// that did not fail are refreshed all the same.
    pub async fn refresh_now(&self) -> Result<()> {
        let claim = loop {
            if let Some(claim) = claim_refresh(self.store.dir()) {
                break claim;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let result = refresh_tables(&*self.source, &self.store).await;
        drop(claim);
        result
    }

    async fn run(&self, sql: &str) -> Result<QueryResult> {
        self.duck.query(sql, &[], &QueryOptions::default()).await
    }

    /// Confines the DuckDB to this connection's cache directory before any
    /// SQL of a model runs: `read_parquet`, `read_csv`, `ATTACH`, `COPY` and
    /// the like of any other path fail (another connection's cache among
    /// them), and the settings are locked so no SQL can lift that. Every
    /// view reads a file of the directory, so the views keep working,
    /// including after a refresh replaces their files.
    async fn confine(&self) -> Result<()> {
        let mut dir = self.store.dir().to_string_lossy().into_owned();
        if !dir.ends_with(std::path::MAIN_SEPARATOR) {
            dir.push(std::path::MAIN_SEPARATOR);
        }
        // Extensions load from DuckDB's own directory, which the
        // confinement closes: `parquet` (the views) is loaded first, and
        // `json` when it can be (a model's SQL may use it).
        if self.run("LOAD parquet").await.is_err() {
            self.run("INSTALL parquet")
                .await
                .and(self.run("LOAD parquet").await)
                .map_err(|e| store_error(format!("cannot load DuckDB's parquet extension: {e}")))?;
        }
        if let Err(e) = self.run("LOAD json").await {
            log::debug!("{}: DuckDB's json extension not loaded: {e}", self.source.service_name());
        }
        for sql in [
            format!("SET allowed_directories = [{}]", literal(&dir)),
            "SET enable_external_access = false".to_string(),
            "SET lock_configuration = true".to_string(),
        ] {
            self.run(&sql)
                .await
                .map_err(|e| store_error(format!("cannot confine DuckDB to its directory: {e}")))?;
        }
        Ok(())
    }

    /// Starts a refresh when due, then makes every table's view: over its
    /// file when it has one, else empty with the table's columns (until the
    /// first refresh writes it, the tree lists it and a query answers no
    /// rows). A view reads its file at each query, so a file replaced by a
    /// refresh needs no new view.
    async fn ensure_views(&self) -> Result<()> {
        use std::sync::atomic::Ordering;
        self.maybe_refresh();
        let mut made = self.views.lock().await;
        if !self.confined.load(Ordering::SeqCst) {
            self.confine().await?;
            self.confined.store(true, Ordering::SeqCst);
        }
        let schema = self.source.schema();
        let first = !self.empty_views.load(Ordering::SeqCst);
        if first {
            self.run(&format!("CREATE SCHEMA IF NOT EXISTS {}", ident(schema)))
                .await?;
        }
        for table in self.source.tables() {
            if made.contains(*table) {
                continue;
            }
            let parquet = self.store.parquet(table);
            if !parquet.is_file() {
                if first {
                    let columns: Vec<String> = self
                        .source
                        .columns(table)
                        .iter()
                        .map(|(name, ty)| format!("CAST(NULL AS {ty}) AS {}", ident(name)))
                        .collect();
                    if columns.is_empty() {
                        continue;
                    }
                    let view = format!(
                        "CREATE OR REPLACE VIEW {}.{} AS SELECT {} WHERE false",
                        ident(schema),
                        ident(table),
                        columns.join(", ")
                    );
                    self.run(&view).await?;
                }
                continue;
            }
            let view = format!(
                "CREATE OR REPLACE VIEW {}.{} AS SELECT * FROM read_parquet({})",
                ident(schema),
                ident(table),
                literal(&parquet.to_string_lossy())
            );
            match self.run(&view).await {
                Ok(_) => {
                    made.insert(table.to_string());
                }
                Err(e) => log::warn!(
                    "{}: {schema}.{table} cannot be read: {e}",
                    self.source.service_name()
                ),
            }
        }
        self.empty_views.store(true, Ordering::SeqCst);
        Ok(())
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
        self.run("SELECT 1").await?;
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
        self.ensure_views().await?;
        self.duck.query(sql, params, options).await
    }

    async fn stream(
        &self,
        sql: &str,
        params: &[Value],
        options: &StreamOptions,
    ) -> Result<StreamTableData> {
        self.ensure_views().await?;
        self.duck.stream(sql, params, options).await
    }

    fn to_generic_type(
        &self,
        db_type: &str,
        precision: Option<i64>,
        scale: Option<i64>,
    ) -> GenericType {
        self.duck.to_generic_type(db_type, precision, scale)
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
        self.ensure_views().await?;
        let data = self
            .duck
            .query(
                &self.information_schema_query(),
                &[],
                &QueryOptions::default(),
            )
            .await?;
        Ok(information_columns_to_structure(&data))
    }

    async fn release(&self) -> Result<()> {
        self.duck.release().await
    }
}

#[cfg(all(test, any(feature = "ga4", feature = "youtube")))]
mod tests;
