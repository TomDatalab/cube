//! MinIO (or any S3-compatible object store) driver.
//!
//! MinIO keeps files, not tables, so this driver gives each bucket's
//! folders a table's shape and answers SQL over them with an embedded
//! DuckDB (the `duckdb` driver) and its `httpfs` extension:
//!
//! * a bucket is a schema, each top-level folder of it a table
//!   (`s3://vendas/pedidos/**` → `"vendas"."pedidos"`), its rows every data
//!   file under the folder, whatever the depth;
//! * the folder's files say how it is read: Parquet, CSV/TSV, JSON/NDJSON
//!   (compressed or not), a Delta Lake table (`_delta_log/`) or an Iceberg
//!   table (`metadata/*.metadata.json`); Hive-style partition folders
//!   (`ano=2026/mes=11/…`, as Spark and Hadoop write them) become columns;
//!   Hadoop's `_SUCCESS`, `.crc` and other hidden files are skipped;
//! * the folders are listed with the S3 API (`ListObjectsV2`), then each
//!   becomes a DuckDB view; they are listed again whenever the schema is
//!   read, and after a `COPY … TO 's3://…'` wrote a new folder.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_MINIO_ENDPOINT` | `http(s)://CUBEJS_DB_HOST:CUBEJS_DB_PORT` | the S3 API's URL |
//! | `CUBEJS_DB_HOST`, `CUBEJS_DB_PORT` | port `9000` | when no endpoint; `https` with `CUBEJS_DB_SSL=true` |
//! | `CUBEJS_DB_MINIO_ACCESS_KEY` | `CUBEJS_DB_USER` | access key |
//! | `CUBEJS_DB_MINIO_SECRET_KEY` | `CUBEJS_DB_PASS` | secret key |
//! | `CUBEJS_DB_MINIO_BUCKET` | `CUBEJS_DB_NAME` | the only bucket listed; every bucket without |
//! | `CUBEJS_DB_MINIO_REGION` | `us-east-1` | |
//!
//! All of them honour `CUBEJS_DS_<NAME>_…`. The `delta` and `iceberg`
//! extensions are installed when a folder needs them (DuckDB downloads them
//! the first time, as `httpfs`).

pub mod catalog;
pub mod layout;

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use serde_json::Value;

use crate::config::{data_sources, env_key, DriverConfig, EnvSource, ProcessEnv};
use crate::driver::{information_columns_to_structure, Driver};
use crate::duckdb::{DuckDbConfig, DuckDbDriver};
use crate::error::{DriverError, Result};
use crate::types::{
    DatabaseStructure, GenericType, QueryOptions, QueryResult, StreamOptions, StreamTableData,
};

use catalog::Ranged;
pub use layout::{Dataset, Format};

const POOL_NAME: &str = "minio";

/// The most keys read from one folder to tell its format.
const SAMPLE_KEYS: i32 = 1000;

/// How long a bucket's listing is fresh. Every request makes a driver of
/// its own, and a large bucket takes many seconds to list. An older listing
/// still answers at once while a new one is read.
const LISTING_TTL: Duration = Duration::from_secs(5 * 60);

/// Folders sampled at once.
const SAMPLE_CONCURRENCY: usize = 8;

/// `ListObjectsV2` pages in flight in one catalog walk.
const LIST_CONCURRENCY: usize = 8;

/// How a catalog walk lists a prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListMode {
    /// The whole tree below it, no delimiter: the fewest calls.
    Recursive,
    /// Its own level (delimiter `/`), each subfolder apart.
    Delimited,
}

/// The longest one page of a whole-tree listing may take: past it the
/// prefix is listed level by level. Some prefixes of this MinIO answer
/// recursive pages in seconds and level pages in over 10 min; others the
/// other way round.
const RECURSIVE_PAGE_TIMEOUT: Duration = Duration::from_secs(90);

/// Objects a catalog walk holds for its receiver before it starts no new
/// pages (a page is up to 1000).
const WALK_BUFFER: usize = 4000;

/// The least time between two progress lines of a catalog walk.
const LIST_PROGRESS_INTERVAL: Duration = Duration::from_secs(30);

/// The longest one S3 call may take, retries included, and one attempt of
/// it: a stalled server must not hold a header slot or a build forever.
const S3_OPERATION_TIMEOUT: Duration = Duration::from_secs(60);
const S3_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(30);

/// Listing calls (and bucket checks) get longer: this MinIO answers
/// ListObjectsV2 pages of big prefixes in over a minute.
const S3_LIST_OPERATION_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const S3_LIST_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The longest a bucket's listing may take (above one list call); past it
/// the read fails and the next request starts another.
const LISTING_TIMEOUT: Duration = Duration::from_secs(30 * 60);

type Listing = futures::future::Shared<
    futures::future::BoxFuture<'static, std::result::Result<Vec<Dataset>, String>>,
>;

/// The listings read, by [`MinioDriver::listing_key`].
static LISTINGS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, Vec<Dataset>)>>,
> = std::sync::LazyLock::new(Default::default);

/// The listings being read, each with its number: whoever asks meanwhile
/// waits on the same one. Only the read still here when it ends is kept, so
/// one begun before a write does not bring back what the write changed.
static READING: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, (u64, Listing)>>,
> = std::sync::LazyLock::new(Default::default);
static NEXT_READ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The Parquet files being built: a folder is never built twice at once.
static BUILDING: std::sync::LazyLock<std::sync::Mutex<HashSet<PathBuf>>> =
    std::sync::LazyLock::new(Default::default);

/// A folder's place in [`BUILDING`], given back when dropped, so a build
/// that panics does not keep its folder from ever being built again.
struct BuildClaim(PathBuf);

impl Drop for BuildClaim {
    fn drop(&mut self) {
        lock(&BUILDING).remove(&self.0);
    }
}

/// Claims the build of `parquet`; `None` when one is running.
fn claim_build(parquet: &std::path::Path) -> Option<BuildClaim> {
    lock(&BUILDING)
        .insert(parquet.to_path_buf())
        .then(|| BuildClaim(parquet.to_path_buf()))
}

/// The listing keys written to since their catalogs were last built: the
/// next listing rebuilds them whatever the age of their Parquet.
static DUE: std::sync::LazyLock<std::sync::Mutex<HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Configuration of [`MinioDriver`].
#[derive(Clone, Default)]
pub struct MinioConfig {
    pub driver: DriverConfig,
    /// The S3 API's URL, `http://host:9000`.
    pub endpoint: String,
    pub access_key: Option<String>,
    pub secret_key: Option<String>,
    /// The only bucket listed; every bucket when `None`.
    pub bucket: Option<String>,
    pub region: String,
    /// Where the catalogs of raw-file folders are kept
    /// (`CUBEJS_MINIO_CATALOG_DIR`); [`catalog::build::catalog_dir`] without.
    pub catalog_dir: Option<PathBuf>,
}

impl std::fmt::Debug for MinioConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MinioConfig")
            .field("endpoint", &self.endpoint)
            .field("access_key", &self.access_key)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .finish()
    }
}

impl MinioConfig {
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
        let source = &driver.data_source;
        let endpoint = match read("CUBEJS_DB_MINIO_ENDPOINT")? {
            Some(url) => url,
            None => {
                let host = source
                    .host
                    .clone()
                    .filter(|h| !h.trim().is_empty())
                    .ok_or_else(|| {
                        DriverError::Config(
                            "MinIO needs CUBEJS_DB_MINIO_ENDPOINT or CUBEJS_DB_HOST".to_string(),
                        )
                    })?;
                endpoint_of(host.trim(), source.port, source.ssl.is_some())
            }
        };
        let endpoint = endpoint.trim_end_matches('/').to_string();
        if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
            return Err(DriverError::Config(format!(
                "The MinIO endpoint must be an http:// or https:// URL, not {endpoint}"
            )));
        }
        Ok(Self {
            access_key: read("CUBEJS_DB_MINIO_ACCESS_KEY")?.or_else(|| source.user.clone()),
            secret_key: read("CUBEJS_DB_MINIO_SECRET_KEY")?.or_else(|| source.password.clone()),
            bucket: read("CUBEJS_DB_MINIO_BUCKET")?
                .or_else(|| source.database.clone())
                .map(|b| b.trim().trim_matches('/').to_string())
                .filter(|b| !b.is_empty()),
            region: read("CUBEJS_DB_MINIO_REGION")?.unwrap_or_else(|| "us-east-1".to_string()),
            catalog_dir: read("CUBEJS_MINIO_CATALOG_DIR")?.map(PathBuf::from),
            endpoint,
            driver,
        })
    }

    /// `host:port` as DuckDB's S3 secret wants it, and whether it is TLS.
    fn duck_endpoint(&self) -> (String, bool) {
        let tls = self.endpoint.starts_with("https://");
        let rest = self
            .endpoint
            .trim_start_matches("https://")
            .trim_start_matches("http://");
        (rest.split('/').next().unwrap_or(rest).to_string(), tls)
    }
}

/// `http://host:port` from a host that may already carry its scheme or port.
fn endpoint_of(host: &str, port: Option<u16>, ssl: bool) -> String {
    let (scheme, bare) = if let Some(rest) = host.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = host.strip_prefix("http://") {
        ("http", rest)
    } else {
        (if ssl { "https" } else { "http" }, host)
    };
    let bare = bare.trim_end_matches('/');
    let has_port = bare
        .rsplit_once(':')
        .is_some_and(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    match port {
        Some(port) if !has_port => format!("{scheme}://{bare}:{port}"),
        None if !has_port => format!("{scheme}://{bare}:9000"),
        _ => format!("{scheme}://{bare}"),
    }
}

/// Text in single quotes for DuckDB.
fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// An object found by [`MinioDriver::walk`].
#[derive(Clone, Debug)]
pub(crate) struct ObjectInfo {
    pub key: String,
    pub size: i64,
    pub etag: String,
    pub last_modified: Option<chrono::DateTime<chrono::Utc>>,
}

/// One object read with `Range` requests.
struct S3Ranged {
    s3: aws_sdk_s3::Client,
    bucket: String,
    key: String,
    size: u64,
}

#[async_trait]
impl Ranged for S3Ranged {
    fn size(&self) -> u64 {
        self.size
    }

    async fn read(&self, offset: u64, len: u64) -> Result<Vec<u8>> {
        // Clamped here so the server never sees a range it answers with 416.
        let end = offset.saturating_add(len).min(self.size);
        if offset >= end {
            return Ok(Vec::new());
        }
        let out = self
            .s3
            .get_object()
            .bucket(&self.bucket)
            .key(&self.key)
            .range(format!("bytes={offset}-{}", end - 1))
            .send()
            .await
            .map_err(|e| s3_error(format!("{}/{}: {}", self.bucket, self.key, sdk_message(e))))?;
        let bytes = out
            .body
            .collect()
            .await
            .map_err(|e| s3_error(format!("{}/{}: {e}", self.bucket, self.key)))?;
        Ok(bytes.into_bytes().to_vec())
    }
}

/// MinIO driver: S3 listing for the structure, DuckDB for the queries.
pub struct MinioDriver {
    config: MinioConfig,
    duck: DuckDbDriver,
    s3: aws_sdk_s3::Client,
    /// Same endpoint with the long listing timeouts.
    s3_list: aws_sdk_s3::Client,
    /// Whether the views were made, and by whom right now.
    views: tokio::sync::Mutex<bool>,
    /// A statement wrote to the bucket: list the folders again.
    stale: AtomicBool,
    /// How long one page of a whole-tree listing may take before the walk
    /// lists that prefix level by level.
    recursive_page_timeout: Duration,
}

impl std::fmt::Debug for MinioDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MinioDriver").field("config", &self.config).finish()
    }
}

fn s3_error(e: impl std::fmt::Display) -> DriverError {
    DriverError::Connection {
        pool_name: POOL_NAME.to_string(),
        message: e.to_string(),
    }
}

/// The message of an S3 SDK error, with its service code when it has one.
fn sdk_message<E, R>(e: aws_sdk_s3::error::SdkError<E, R>) -> String
where
    E: aws_sdk_s3::error::ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug,
{
    use aws_sdk_s3::error::DisplayErrorContext;
    let meta = e.as_service_error().map(|s| (s.code().map(str::to_string), s.message().map(str::to_string)));
    match meta {
        Some((Some(code), Some(message))) => format!("{code}: {message}"),
        Some((Some(code), None)) => code,
        _ => DisplayErrorContext(&e).to_string(),
    }
}

impl MinioDriver {
    pub fn new(config: MinioConfig) -> Result<Self> {
        Self::with_list_timeouts(config, S3_LIST_OPERATION_TIMEOUT, S3_LIST_ATTEMPT_TIMEOUT)
    }

    pub(crate) fn with_list_timeouts(
        config: MinioConfig,
        list_op: Duration,
        list_attempt: Duration,
    ) -> Result<Self> {
        let mut duck = DuckDbConfig::from_driver_config(config.driver.clone());
        duck.extensions = Some(vec!["httpfs".to_string()]);
        let credentials = Credentials::new(
            config.access_key.clone().unwrap_or_default(),
            config.secret_key.clone().unwrap_or_default(),
            None,
            None,
            "minio",
        );
        let client = |op: Duration, attempt: Duration| {
            aws_sdk_s3::Client::from_conf(
                aws_sdk_s3::config::Builder::new()
                    .behavior_version(BehaviorVersion::latest())
                    .region(Region::new(config.region.clone()))
                    .credentials_provider(credentials.clone())
                    .endpoint_url(config.endpoint.clone())
                    .force_path_style(true)
                    .timeout_config(
                        aws_sdk_s3::config::timeout::TimeoutConfig::builder()
                            .operation_timeout(op)
                            .operation_attempt_timeout(attempt)
                            .build(),
                    )
                    .build(),
            )
        };
        Ok(Self {
            duck: DuckDbDriver::new(duck)?,
            s3: client(S3_OPERATION_TIMEOUT, S3_ATTEMPT_TIMEOUT),
            s3_list: client(list_op, list_attempt),
            views: tokio::sync::Mutex::new(false),
            stale: AtomicBool::new(false),
            recursive_page_timeout: RECURSIVE_PAGE_TIMEOUT,
            config,
        })
    }

    /// The recursive page timeout, shortened by tests.
    #[cfg(test)]
    pub(crate) fn set_recursive_page_timeout(&mut self, timeout: Duration) {
        self.recursive_page_timeout = timeout;
    }

    pub fn from_env(data_source: Option<&str>) -> Result<Self> {
        let driver = DriverConfig::from_env(data_source)?;
        Self::new(MinioConfig::from_env_source(driver, &ProcessEnv)?)
    }

    pub fn minio_config(&self) -> &MinioConfig {
        &self.config
    }

    /// The buckets the connection reads: the configured one, or all.
    pub async fn buckets(&self) -> Result<Vec<String>> {
        if let Some(bucket) = &self.config.bucket {
            self.s3_list
                .head_bucket()
                .bucket(bucket)
                .send()
                .await
                .map_err(|e| s3_error(format!("Bucket {bucket}: {}", sdk_message(e))))?;
            return Ok(vec![bucket.clone()]);
        }
        let out = self
            .s3_list
            .list_buckets()
            .send()
            .await
            .map_err(|e| s3_error(sdk_message(e)))?;
        let mut names: Vec<String> = out
            .buckets()
            .iter()
            .filter_map(|b| b.name().map(str::to_string))
            .collect();
        names.sort();
        Ok(names)
    }

    /// The bucket's top-level folders.
    pub async fn folders(&self, bucket: &str) -> Result<Vec<String>> {
        let mut folders = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let out = self
                .s3_list
                .list_objects_v2()
                .bucket(bucket)
                .delimiter("/")
                .set_continuation_token(token.take())
                .send()
                .await
                .map_err(|e| s3_error(format!("Bucket {bucket}: {}", sdk_message(e))))?;
            folders.extend(
                out.common_prefixes()
                    .iter()
                    .filter_map(|p| p.prefix())
                    .map(|p| p.trim_end_matches('/').to_string())
                    .filter(|p| !p.is_empty()),
            );
            match out.next_continuation_token() {
                Some(next) if out.is_truncated() == Some(true) => token = Some(next.to_string()),
                _ => break,
            }
        }
        Ok(folders)
    }

    /// Up to [`SAMPLE_KEYS`] keys under `bucket/folder/`, relative to it.
    async fn sample(&self, bucket: &str, folder: &str) -> Result<Vec<String>> {
        let prefix = format!("{folder}/");
        let out = self
            .s3_list
            .list_objects_v2()
            .bucket(bucket)
            .prefix(&prefix)
            .max_keys(SAMPLE_KEYS)
            .send()
            .await
            .map_err(|e| s3_error(format!("{bucket}/{folder}: {}", sdk_message(e))))?;
        Ok(out
            .contents()
            .iter()
            .filter_map(|o| o.key())
            .filter_map(|k| k.strip_prefix(&prefix))
            .map(str::to_string)
            .collect())
    }

    /// Every folder of every bucket that holds data, with how it is read.
    /// The folders are sampled a few at once; the order is the listing's.
    pub async fn datasets(&self) -> Result<Vec<Dataset>> {
        use futures::stream::{self, StreamExt, TryStreamExt};
        let mut out = Vec::new();
        for bucket in self.buckets().await? {
            let folders = self.folders(&bucket).await?;
            let sampled: Vec<(String, Vec<String>)> = stream::iter(folders)
                .map(|folder| {
                    let bucket = &bucket;
                    async move {
                        let keys = self.sample(bucket, &folder).await?;
                        Ok::<_, DriverError>((folder, keys))
                    }
                })
                .buffered(SAMPLE_CONCURRENCY)
                .try_collect()
                .await?;
            // Folders of raw files come after the tables of the bucket.
            let mut raw = Vec::new();
            for (folder, keys) in sampled {
                match layout::classify(&keys) {
                    Some((format, hive)) => out.push(Dataset {
                        bucket: bucket.clone(),
                        folder,
                        format,
                        hive,
                    }),
                    // `_staging/`, `.trash/`: hidden like the files in them.
                    None if layout::hidden(&folder) => {}
                    None if keys.iter().any(|k| !k.ends_with('/') && !layout::hidden(k)) => {
                        let paths = catalog::build::paths(
                            &self.catalog_dir(),
                            &self.listing_key(),
                            &bucket,
                            &folder,
                        );
                        raw.push(Dataset {
                            bucket: bucket.clone(),
                            folder,
                            format: Format::Catalog {
                                parquet: paths.parquet.to_string_lossy().into_owned(),
                            },
                            hive: false,
                        });
                    }
                    None => log::info!(
                        "MinIO: s3://{bucket}/{folder} has no data files (sampled: {})",
                        layout::extensions_seen(&keys)
                    ),
                }
            }
            out.extend(raw);
        }
        Ok(out)
    }

    /// One `ListObjectsV2` page of `prefix`: the whole tree below it
    /// ([`ListMode::Recursive`], which gives up after the driver's
    /// recursive page timeout: `None`) or its own level (delimiter `/`).
    async fn list_page(
        &self,
        bucket: &str,
        prefix: String,
        mode: ListMode,
        token: Option<String>,
    ) -> (
        String,
        ListMode,
        Option<Result<aws_sdk_s3::operation::list_objects_v2::ListObjectsV2Output>>,
    ) {
        let mut request = self
            .s3_list
            .list_objects_v2()
            .bucket(bucket)
            .prefix(&prefix)
            .set_continuation_token(token);
        if mode == ListMode::Delimited {
            request = request.delimiter("/");
        }
        let out = {
            let send = async {
                request
                    .send()
                    .await
                    .map_err(|e| s3_error(format!("{bucket}/{prefix}: {}", sdk_message(e))))
            };
            match mode {
                ListMode::Recursive => tokio::time::timeout(self.recursive_page_timeout, send)
                    .await
                    .ok(),
                ListMode::Delimited => Some(send.await),
            }
        };
        (prefix, mode, out)
    }

    /// Sends every object under `bucket/prefix`, whatever the depth, to
    /// `tx`, once each, up to `max` (the flag says the walk stopped there).
    /// The order is the pages' arrival. A closed receiver ends the walk.
    ///
    /// A prefix is listed whole first (no delimiter), page after page. When
    /// one of those pages takes longer than the recursive page timeout, the
    /// prefix is listed again from its start one level at a time (delimiter
    /// `/`): its own files, and each subfolder, which is tried whole first
    /// again. The keys sent already are not sent again. Up to
    /// [`LIST_CONCURRENCY`] pages, of any prefixes, are read at once. A
    /// failed page (not a slow whole one) fails the walk.
    ///
    /// The pages in flight are polled all along, even while the receiver
    /// is full: their timeouts run meanwhile. Found objects wait in a buffer
    /// of the walk's own, and a full buffer (or `max` objects found) stops
    /// new pages from starting, never the pages already asked for.
    pub(crate) async fn walk(
        &self,
        bucket: &str,
        prefix: &str,
        max: usize,
        mut tx: futures::channel::mpsc::Sender<ObjectInfo>,
    ) -> Result<bool> {
        use futures::stream::{FuturesUnordered, StreamExt};
        let mut queue: VecDeque<(String, ListMode, Option<String>)> =
            VecDeque::from([(prefix.to_string(), ListMode::Recursive, None)]);
        let mut pages = FuturesUnordered::new();
        let mut found: VecDeque<ObjectInfo> = VecDeque::new();
        // Every key found, sent or about to be: a prefix listed again level
        // by level finds again what its whole listing had found.
        let mut seen: HashSet<String> = HashSet::new();
        let (mut sent, mut folders) = (0usize, 0usize);
        let mut logged = Instant::now();
        loop {
            if sent >= max {
                return Ok(!found.is_empty() || !queue.is_empty() || !pages.is_empty());
            }
            while pages.len() < LIST_CONCURRENCY
                && found.len() < WALK_BUFFER
                && sent + found.len() < max
            {
                let Some((p, mode, token)) = queue.pop_front() else {
                    break;
                };
                pages.push(self.list_page(bucket, p, mode, token));
            }
            if pages.is_empty() && found.is_empty() {
                return Ok(!queue.is_empty());
            }
            tokio::select! {
                page = pages.next(), if !pages.is_empty() => {
                    let Some((p, mode, out)) = page else { continue };
                    let Some(out) = out else {
                        log::warn!(
                            "MinIO catalog: s3://{bucket}/{p} lists slowly; listing it folder by folder"
                        );
                        queue.push_back((p, ListMode::Delimited, None));
                        continue;
                    };
                    let out = out?;
                    if mode == ListMode::Delimited {
                        // A subfolder is below its parent: anything else would loop.
                        for sub in out.common_prefixes().iter().filter_map(|c| c.prefix()) {
                            if sub.len() > p.len() && sub.starts_with(p.as_str()) {
                                queue.push_back((sub.to_string(), ListMode::Recursive, None));
                                folders += 1;
                            }
                        }
                    }
                    match out.next_continuation_token() {
                        Some(next) if out.is_truncated() == Some(true) => {
                            queue.push_back((p, mode, Some(next.to_string())))
                        }
                        _ => {}
                    }
                    for o in out.contents() {
                        let Some(key) = o.key() else { continue };
                        if !seen.insert(key.to_string()) {
                            continue;
                        }
                        found.push_back(ObjectInfo {
                            key: key.to_string(),
                            size: o.size().unwrap_or(0),
                            etag: o.e_tag().unwrap_or("").to_string(),
                            last_modified: o.last_modified().and_then(|d| {
                                chrono::DateTime::from_timestamp(d.secs(), d.subsec_nanos())
                            }),
                        });
                    }
                    if logged.elapsed() >= LIST_PROGRESS_INTERVAL {
                        logged = Instant::now();
                        log::info!(
                            "MinIO catalog: listing s3://{bucket}/{prefix}: {folders} folders, {} files so far",
                            sent + found.len()
                        );
                    }
                }
                ready = futures::future::poll_fn(|cx| tx.poll_ready(cx)), if !found.is_empty() => {
                    if ready.is_err() {
                        return Ok(false);
                    }
                    // As many as the receiver takes now, up to `max`.
                    while sent < max {
                        let Some(object) = found.pop_front() else { break };
                        match tx.try_send(object) {
                            Ok(()) => sent += 1,
                            Err(e) if e.is_full() => {
                                found.push_front(e.into_inner());
                                break;
                            }
                            Err(_) => return Ok(false),
                        }
                    }
                }
            }
        }
    }

    /// Range reads of one object, for the catalog's header readers.
    pub(crate) fn ranged(&self, bucket: &str, key: &str, size: u64) -> Arc<dyn Ranged> {
        Arc::new(S3Ranged {
            s3: self.s3.clone(),
            bucket: bucket.to_string(),
            key: key.to_string(),
            size,
        })
    }

    fn catalog_dir(&self) -> PathBuf {
        self.config
            .catalog_dir
            .clone()
            .unwrap_or_else(catalog::build::catalog_dir)
    }

    /// Whose listing this driver reads: the same server, key and bucket
    /// see the same folders.
    pub(crate) fn listing_key(&self) -> String {
        format!(
            "{}\0{}\0{}",
            self.config.endpoint,
            self.config.access_key.as_deref().unwrap_or(""),
            self.config.bucket.as_deref().unwrap_or("")
        )
    }

    /// [`Self::datasets`], kept between drivers. A fresh listing answers;
    /// an older one answers too, while a new one is read; with none, the
    /// caller waits for it. The read goes on when the caller gives up (a
    /// timeout), so a slow bucket is listed once and kept. A failure is not
    /// kept.
    pub async fn cached_datasets(&self) -> Result<Vec<Dataset>> {
        let key = self.listing_key();
        let kept = lock(&LISTINGS).get(&key).cloned();
        match kept {
            Some((at, datasets)) if at.elapsed() < LISTING_TTL => Ok(datasets),
            Some((_, datasets)) => {
                drop(self.read_listing(key));
                Ok(datasets)
            }
            None => self.read_listing(key).await.map_err(s3_error),
        }
    }

    /// The listing being read for `key`, started when none is.
    fn read_listing(&self, key: String) -> Listing {
        let mut reading = lock(&READING);
        if let Some((_, listing)) = reading.get(&key) {
            return listing.clone();
        }
        let id = NEXT_READ.fetch_add(1, Ordering::SeqCst);
        let config = self.config.clone();
        let task_key = key.clone();
        let task = tokio::spawn(async move {
            let driver = match MinioDriver::new(config) {
                Ok(driver) => Arc::new(driver),
                Err(e) => return Err(e.to_string()),
            };
            let result = catalog::build::timed(LISTING_TIMEOUT, "listing the bucket", driver.datasets())
                .await
                .map_err(|e| e.to_string());
            let mut reading = lock(&READING);
            if reading.get(&task_key).is_some_and(|(n, _)| *n == id) {
                reading.remove(&task_key);
                if let Ok(datasets) = &result {
                    lock(&LISTINGS)
                        .insert(task_key.clone(), (std::time::Instant::now(), datasets.clone()));
                    // Only a listing that was kept builds, never a request.
                    start_catalog_builds(&driver, &task_key, datasets);
                }
            }
            result
        });
        use futures::FutureExt;
        let listing: Listing = async move {
            task.await.unwrap_or_else(|e| Err(format!("listing the bucket: {e}")))
        }
        .boxed()
        .shared();
        reading.insert(key, (id, listing.clone()));
        listing
    }

    /// Makes the kept listing older than [`LISTING_TTL`].
    #[cfg(test)]
    fn age_listing(&self) {
        if let Some((at, _)) = lock(&LISTINGS).get_mut(&self.listing_key()) {
            *at = std::time::Instant::now() - LISTING_TTL - Duration::from_secs(1);
        }
    }

    /// Whether a listing is kept, fresh or not.
    #[cfg(test)]
    fn listing_kept(&self) -> bool {
        lock(&LISTINGS).contains_key(&self.listing_key())
    }

    /// Drops the kept listing, so the next one reads the bucket.
    pub fn forget_listing(&self) {
        let key = self.listing_key();
        lock(&LISTINGS).remove(&key);
        // A read begun before the write may miss what it wrote.
        lock(&READING).remove(&key);
        lock(&DUE).insert(key);
    }

    async fn run(&self, sql: &str) -> Result<QueryResult> {
        self.duck.query(sql, &[], &QueryOptions::default()).await
    }

    /// Lists the folders and (re)makes their views, unless they are made
    /// and `force` is off.
    async fn ensure_views(&self, force: bool) -> Result<()> {
        let mut made = self.views.lock().await;
        let stale = self.stale.swap(false, Ordering::SeqCst);
        if *made && !force && !stale {
            return Ok(());
        }
        let (endpoint, tls) = self.config.duck_endpoint();
        self.run(&format!(
            "CREATE OR REPLACE SECRET cube_minio (TYPE S3, KEY_ID {}, SECRET {}, REGION {}, \
             ENDPOINT {}, URL_STYLE 'path', USE_SSL {tls})",
            literal(self.config.access_key.as_deref().unwrap_or("")),
            literal(self.config.secret_key.as_deref().unwrap_or("")),
            literal(&self.config.region),
            literal(&endpoint),
        ))
        .await
        .map_err(|e| s3_error(format!("DuckDB S3 secret: {e}")))?;

        if stale {
            self.forget_listing();
        }
        let datasets = self.cached_datasets().await?;
        let mut loaded: Vec<&str> = Vec::new();
        for ds in &datasets {
            if let Some(ext) = ds.format.extension() {
                if !loaded.contains(&ext) {
                    self.run(&format!("INSTALL {ext}")).await?;
                    self.run(&format!("LOAD {ext}")).await?;
                    if ext == "iceberg" {
                        self.run("SET unsafe_enable_version_guessing = true").await?;
                    }
                    loaded.push(ext);
                }
            }
        }
        // Views of folders that are gone go with their schema.
        let existing = self
            .run(
                "SELECT schema_name FROM information_schema.schemata \
                 WHERE catalog_name = current_database() \
                 AND schema_name NOT IN ('main', 'information_schema', 'pg_catalog')",
            )
            .await?;
        for row in existing.rows {
            if let Some(Value::String(schema)) = row.first() {
                self.run(&format!("DROP SCHEMA IF EXISTS {} CASCADE", ident(schema)))
                    .await?;
            }
        }
        for ds in &datasets {
            // Until its build ends a catalog has no file: no view, no error.
            if let Format::Catalog { parquet } = &ds.format {
                if !std::path::Path::new(parquet).exists() {
                    continue;
                }
            }
            self.run(&format!("CREATE SCHEMA IF NOT EXISTS {}", ident(&ds.bucket)))
                .await?;
            let view = format!(
                "CREATE OR REPLACE VIEW {}.{} AS SELECT * FROM {}",
                ident(&ds.bucket),
                ident(&ds.folder),
                ds.reader()
            );
            if let Err(e) = self.run(&view).await {
                log::warn!("MinIO: s3://{}/{} cannot be read: {e}", ds.bucket, ds.folder);
            }
        }
        *made = true;
        Ok(())
    }
}

/// Starts, detached, the build of every catalog of `datasets` that is due:
/// its Parquet is older than [`LISTING_TTL`] or missing, or the bucket was
/// written to. The builds are claimed here, before the tasks run, so a
/// folder never has two at once.
fn start_catalog_builds(driver: &Arc<MinioDriver>, key: &str, datasets: &[Dataset]) {
    let due = lock(&DUE).remove(key);
    for ds in datasets.iter().filter(|d| matches!(d.format, Format::Catalog { .. })) {
        let paths =
            catalog::build::paths(&driver.catalog_dir(), key, &ds.bucket, &ds.folder);
        let fresh = std::fs::metadata(&paths.parquet)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < LISTING_TTL));
        if fresh && !due {
            continue;
        }
        let Some(claim) = claim_build(&paths.parquet) else {
            // The running build may have listed before the write.
            if due {
                lock(&DUE).insert(key.to_string());
            }
            continue;
        };
        let driver = driver.clone();
        let (bucket, folder) = (ds.bucket.clone(), ds.folder.clone());
        tokio::spawn(async move {
            let _claim = claim;
            // In a task of its own, so a panic is logged like a failure.
            let build = tokio::spawn({
                let (bucket, folder) = (bucket.clone(), folder.clone());
                async move {
                    catalog::build::build_folder(
                        &driver,
                        &bucket,
                        &folder,
                        &paths,
                        catalog::build::max_files(),
                    )
                    .await
                }
            });
            match build.await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => log::warn!("MinIO: catalog of s3://{bucket}/{folder} not built: {e}"),
                Err(e) => log::warn!("MinIO: catalog of s3://{bucket}/{folder} not built: {e}"),
            }
        });
    }
}

/// `COPY … TO 's3://…'`: a statement that writes to the bucket.
fn writes_to_bucket(sql: &str) -> bool {
    let head: String = sql
        .trim_start()
        .chars()
        .take(4)
        .collect::<String>()
        .to_ascii_uppercase();
    head == "COPY"
}

#[async_trait]
impl Driver for MinioDriver {
    fn config(&self) -> &DriverConfig {
        &self.config.driver
    }

    async fn test_connection(&self) -> Result<()> {
        for bucket in self.buckets().await? {
            self.folders(&bucket).await?;
        }
        Ok(())
    }

    fn test_connection_timeout(&self) -> Duration {
        Duration::from_secs(30)
    }

    async fn query(
        &self,
        sql: &str,
        params: &[Value],
        options: &QueryOptions,
    ) -> Result<QueryResult> {
        self.ensure_views(false).await?;
        let result = self.duck.query(sql, params, options).await;
        if result.is_ok() && writes_to_bucket(sql) {
            self.stale.store(true, Ordering::SeqCst);
            // Other drivers of the bucket see the new folder too.
            self.forget_listing();
        }
        result
    }

    async fn stream(
        &self,
        sql: &str,
        params: &[Value],
        options: &StreamOptions,
    ) -> Result<StreamTableData> {
        self.ensure_views(false).await?;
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
        false
    }

    fn information_schema_query(&self) -> String {
        format!(
            "{} AND columns.table_schema NOT IN ('main', 'pg_catalog')",
            crate::sql::information_schema_query(&|i| self.quote_identifier(i))
        )
    }

    async fn tables_schema(&self) -> Result<DatabaseStructure> {
        self.ensure_views(true).await?;
        let data = self
            .duck
            .query(&self.information_schema_query(), &[], &QueryOptions::default())
            .await?;
        Ok(information_columns_to_structure(&data))
    }

    async fn release(&self) -> Result<()> {
        self.duck.release().await
    }
}

#[cfg(test)]
mod tests;
