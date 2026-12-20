//! Files kept somewhere else (a folder of the server, a URL, FTP, SFTP,
//! Google Drive, OneDrive, SharePoint, Kaggle; ERP and CRM records) read as tables, the engine
//! every file connector shares.
//!
//! A [`Remote`] only lists its files and downloads one; this engine keeps a
//! copy of each data file in a cache directory (downloaded again when its
//! size or modification time changes) and answers SQL with an embedded
//! DuckDB whose views read those copies, as the MinIO driver reads a bucket:
//!
//! * the files read are CSV/TSV, Parquet, JSON/NDJSON and Excel (`.xlsx`,
//!   through DuckDB's `excel` extension), compressed CSV and JSON included;
//!   others are left out, and so is a file larger than
//!   `CUBEJS_FILES_MAX_MB` (100) or past the first `CUBEJS_FILES_MAX_FILES`
//!   (500);
//! * with [`Layout::Files`] each file is a table of the connector's schema
//!   (`vendas/2026.csv` → `vendas_2026`), each sheet of a workbook one of
//!   its own (`<file>_<sheet>`);
//! * with [`Layout::Folders`] each folder is a table whose rows are every
//!   file of its most common format directly in it (by column name); the
//!   files at the top make the table `root`;
//! * the listing is kept [`LIST_TTL`] per connection, so the drivers made
//!   for each request do not list again; one sync at a time per cache.

pub mod local;

#[cfg(feature = "ftp")]
pub mod ftp;
#[cfg(feature = "sftp")]
pub mod sftp;
#[cfg(feature = "gdrive")]
pub mod gdrive;
#[cfg(feature = "msgraph")]
pub mod msgraph;
#[cfg(feature = "kaggle")]
pub mod kaggle;
#[cfg(feature = "gem")]
pub mod gem;
#[cfg(feature = "huggingface")]
pub mod huggingface;
#[cfg(feature = "erp")]
pub mod netsuite;
#[cfg(feature = "erp")]
pub mod odata;
#[cfg(feature = "erp")]
pub mod oracle_erp;
#[cfg(feature = "erp")]
pub mod salesforce;
#[cfg(feature = "rest")]
pub mod rest;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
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

/// How long a listing is kept before the files are listed again.
pub const LIST_TTL: Duration = Duration::from_secs(5 * 60);
pub const DEFAULT_MAX_FILES: usize = 500;
pub const DEFAULT_MAX_MB: u64 = 100;

/// A file as its remote lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteFile {
    /// Its path under the connection's root, `/`-separated, no leading `/`.
    pub path: String,
    pub size: Option<u64>,
    /// What changes when the file does (a date, a version, an etag).
    pub modified: Option<String>,
    /// What [`Remote::download`] needs to find it (a path, an id, a URL).
    pub handle: String,
}

/// Where the files are: lists them and downloads one.
#[async_trait]
pub trait Remote: Send + Sync + 'static {
    /// The service, in messages (`FTP`, `Google Drive`).
    fn label(&self) -> &'static str;
    /// What identifies the place and the credential (secret parts hashed):
    /// the cache directory is named by it.
    fn identity(&self) -> String;
    /// Every file under the root, folders walked.
    async fn list(&self) -> Result<Vec<RemoteFile>>;
    /// The file's bytes.
    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>>;
}

/// What a table is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Each file (each sheet of a workbook).
    Files,
    /// Each folder, its files together.
    Folders,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Format {
    Csv,
    Parquet,
    Json,
    Xlsx,
}

impl Format {
    /// The format of `path`, by its extension (a `.gz`/`.zst` before it).
    pub fn of(path: &str) -> Option<Self> {
        let lower = path.to_ascii_lowercase();
        let bare = lower
            .strip_suffix(".gz")
            .or_else(|| lower.strip_suffix(".zst"))
            .unwrap_or(&lower);
        let compressed = bare.len() != lower.len();
        let ext = bare.rsplit_once('.').map(|(_, e)| e)?;
        match ext {
            "csv" | "tsv" => Some(Self::Csv),
            "json" | "jsonl" | "ndjson" => Some(Self::Json),
            "parquet" if !compressed => Some(Self::Parquet),
            "xlsx" if !compressed => Some(Self::Xlsx),
            _ => None,
        }
    }
}

/// The file connectors' shared settings (`CUBEJS_FILES_*`, server-wide).
#[derive(Clone, Debug)]
pub struct FilesOptions {
    /// The schema of the tables (`ftp`, `gdrive`).
    pub schema: &'static str,
    pub layout: Layout,
    pub max_files: usize,
    pub max_bytes: u64,
    /// Where the copies are kept: `<cache>/files/<identity hash>`.
    pub cache_root: PathBuf,
}

impl FilesOptions {
    pub fn from_env(schema: &'static str, layout: Layout, env: &dyn EnvSource) -> Result<Self> {
        let number = |var: &str, default: u64| -> Result<u64> {
            match env.get(var).or_else(|| std::env::var(var).ok()).map(|v| v.trim().to_string()) {
                None => Ok(default),
                Some(v) if v.is_empty() => Ok(default),
                Some(v) => v
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| DriverError::Config(format!("{var} must be a positive whole number, not {v}"))),
            }
        };
        Ok(Self {
            schema,
            layout,
            max_files: number("CUBEJS_FILES_MAX_FILES", DEFAULT_MAX_FILES as u64)? as usize,
            max_bytes: number("CUBEJS_FILES_MAX_MB", DEFAULT_MAX_MB)? * 1024 * 1024,
            cache_root: crate::api::cache_root(env).join("files"),
        })
    }
}

/// A file kept in the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    pub path: String,
    pub file: PathBuf,
    pub format: Format,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Each connection's listing (by cache directory) and when it was made.
static LISTINGS: std::sync::LazyLock<Mutex<HashMap<PathBuf, (Instant, Vec<RemoteFile>)>>> =
    std::sync::LazyLock::new(Default::default);
/// One sync at a time per cache directory.
static SYNCS: std::sync::LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    std::sync::LazyLock::new(Default::default);

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A table name from a path: letters, digits and `_`, lower case.
pub fn table_name(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() {
        "file".to_string()
    } else {
        out
    }
}

/// `path` without its extensions (`a/b.csv.gz` → `a/b`).
fn stem(path: &str) -> &str {
    let name_at = path.rfind('/').map_or(0, |i| i + 1);
    match path[name_at..].find('.') {
        Some(0) | None => path,
        Some(dot) => &path[..name_at + dot],
    }
}

/// The folder of `path` (`""` at the top).
fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Names made unique: a second `x` becomes `x_2`.
fn unique(name: String, taken: &mut HashMap<String, usize>) -> String {
    let n = taken.entry(name.clone()).or_insert(0);
    *n += 1;
    if *n == 1 {
        name
    } else {
        format!("{name}_{n}")
    }
}

/// The sheet names of an `.xlsx` (its `xl/workbook.xml`), in order.
pub fn xlsx_sheets(file: &Path) -> Result<Vec<String>> {
    use std::io::Read;
    let bad = |e: String| DriverError::Query(format!("{}: not a readable .xlsx: {e}", file.display()));
    let reader = std::fs::File::open(file).map_err(|e| bad(e.to_string()))?;
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| bad(e.to_string()))?;
    let mut xml = String::new();
    zip.by_name("xl/workbook.xml")
        .map_err(|e| bad(e.to_string()))?
        .read_to_string(&mut xml)
        .map_err(|e| bad(e.to_string()))?;
    let mut sheets = Vec::new();
    let mut rest = xml.as_str();
    while let Some(at) = rest.find("<sheet ") {
        let tag_end = rest[at..].find('>').map_or(rest.len(), |e| at + e);
        let tag = &rest[at..tag_end];
        if let Some(name_at) = tag.find("name=\"") {
            let value = &tag[name_at + 6..];
            if let Some(end) = value.find('"') {
                sheets.push(
                    value[..end]
                        .replace("&amp;", "&")
                        .replace("&lt;", "<")
                        .replace("&gt;", ">")
                        .replace("&quot;", "\"")
                        .replace("&apos;", "'"),
                );
            }
        }
        rest = &rest[tag_end..];
    }
    Ok(sheets)
}

/// The DuckDB reader of `files` of one `format` (one sheet's, for Excel).
fn reader(format: Format, files: &[&Path], sheet: Option<&str>) -> String {
    let list = format!(
        "[{}]",
        files.iter().map(|f| literal(&f.display().to_string())).collect::<Vec<_>>().join(", ")
    );
    match format {
        Format::Csv => format!("read_csv({list}, union_by_name = true)"),
        Format::Parquet => format!("read_parquet({list}, union_by_name = true)"),
        Format::Json => format!("read_json_auto({list}, union_by_name = true)"),
        Format::Xlsx => {
            // One workbook per read_xlsx: several are put together by name.
            let one = |f: &&Path| match sheet {
                Some(s) => format!("SELECT * FROM read_xlsx({}, sheet = {})", literal(&f.display().to_string()), literal(s)),
                None => format!("SELECT * FROM read_xlsx({})", literal(&f.display().to_string())),
            };
            format!("({})", files.iter().map(one).collect::<Vec<_>>().join(" UNION ALL BY NAME "))
        }
    }
}

/// Each table of `files` and the SELECT it is: [`Layout::Files`] or
/// [`Layout::Folders`].
pub fn plan(files: &[Local], layout: Layout) -> Vec<(String, String)> {
    let mut taken = HashMap::new();
    let mut out = Vec::new();
    match layout {
        Layout::Files => {
            for f in files {
                let base = table_name(stem(&f.path));
                if f.format == Format::Xlsx {
                    match xlsx_sheets(&f.file) {
                        Ok(sheets) => {
                            for s in sheets {
                                let name = unique(format!("{base}_{}", table_name(&s)), &mut taken);
                                out.push((name, format!("SELECT * FROM {}", reader(f.format, &[&f.file], Some(&s)))));
                            }
                        }
                        Err(e) => log::warn!("{e}"),
                    }
                } else {
                    let name = unique(base, &mut taken);
                    out.push((name, format!("SELECT * FROM {}", reader(f.format, &[&f.file], None))));
                }
            }
        }
        Layout::Folders => {
            let mut folders: BTreeMap<&str, Vec<&Local>> = BTreeMap::new();
            for f in files {
                folders.entry(folder_of(&f.path)).or_default().push(f);
            }
            for (folder, items) in folders {
                // The folder's most common format; the others are left out.
                let mut count: BTreeMap<Format, usize> = BTreeMap::new();
                for f in &items {
                    *count.entry(f.format).or_default() += 1;
                }
                let Some((&format, _)) = count.iter().max_by_key(|(fmt, n)| (**n, std::cmp::Reverse(**fmt))) else {
                    continue;
                };
                let paths: Vec<&Path> = items.iter().filter(|f| f.format == format).map(|f| f.file.as_path()).collect();
                let name = unique(if folder.is_empty() { "root".to_string() } else { table_name(folder) }, &mut taken);
                out.push((name, format!("SELECT * FROM {}", reader(format, &paths, None))));
            }
        }
    }
    out
}

/// The cache's record of each copy: `path → (size, modified)`.
type Manifest = BTreeMap<String, (Option<u64>, Option<String>)>;

fn read_manifest(dir: &Path) -> Manifest {
    std::fs::read_to_string(dir.join("manifest.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Where the copy of `path` goes: under `data/`, never outside it.
fn copy_path(dir: &Path, path: &str) -> Option<PathBuf> {
    let mut out = dir.join("data");
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains('\\') {
            return None;
        }
        out.push(seg);
    }
    Some(out)
}

/// A driver over a [`Remote`]'s files.
pub struct FilesDriver {
    config: DriverConfig,
    remote: Arc<dyn Remote>,
    options: FilesOptions,
    duck: DuckDbDriver,
    dir: PathBuf,
    made: tokio::sync::Mutex<bool>,
}

impl std::fmt::Debug for FilesDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilesDriver")
            .field("service", &self.remote.label())
            .field("schema", &self.options.schema)
            .field("layout", &self.options.layout)
            .finish_non_exhaustive()
    }
}

impl FilesDriver {
    pub fn new(config: DriverConfig, remote: Arc<dyn Remote>, options: FilesOptions) -> Result<Self> {
        let duck = DuckDbDriver::new(DuckDbConfig::from_driver_config(config.clone()))?;
        let dir = options.cache_root.join(sha256_hex(&remote.identity()));
        Ok(Self { config, remote, options, duck, dir, made: tokio::sync::Mutex::new(false) })
    }

    fn error(&self, message: String) -> DriverError {
        DriverError::Connection { pool_name: self.options.schema.to_string(), message: format!("{}: {message}", self.remote.label()) }
    }

    /// The listing, kept [`LIST_TTL`] (`fresh` lists again).
    async fn listing(&self, fresh: bool) -> Result<Vec<RemoteFile>> {
        if !fresh {
            if let Some((at, files)) = lock(&LISTINGS).get(&self.dir) {
                if at.elapsed() < LIST_TTL {
                    return Ok(files.clone());
                }
            }
        }
        let files = self.remote.list().await?;
        lock(&LISTINGS).insert(self.dir.clone(), (Instant::now(), files.clone()));
        Ok(files)
    }

    /// Brings the cache in line with the listing: the data files it lacks
    /// or that changed are downloaded, the ones gone removed.
    pub async fn sync(&self, fresh: bool) -> Result<Vec<Local>> {
        let gate = lock(&SYNCS).entry(self.dir.clone()).or_default().clone();
        let _held = gate.lock().await;
        let mut listed: Vec<RemoteFile> =
            self.listing(fresh).await?.into_iter().filter(|f| Format::of(&f.path).is_some()).collect();
        listed.sort_by(|a, b| a.path.cmp(&b.path));
        if listed.len() > self.options.max_files {
            log::warn!(
                "{}: {} data files, only the first {} are read (CUBEJS_FILES_MAX_FILES)",
                self.remote.label(),
                listed.len(),
                self.options.max_files
            );
            listed.truncate(self.options.max_files);
        }
        std::fs::create_dir_all(self.dir.join("data")).map_err(|e| self.error(e.to_string()))?;
        let mut manifest = read_manifest(&self.dir);
        let mut kept = Manifest::new();
        let mut out = Vec::new();
        for f in &listed {
            let Some(copy) = copy_path(&self.dir, &f.path) else {
                log::warn!("{}: {} is not a path this driver keeps", self.remote.label(), f.path);
                continue;
            };
            if f.size.is_some_and(|s| s > self.options.max_bytes) {
                log::warn!("{}: {} is larger than CUBEJS_FILES_MAX_MB, not read", self.remote.label(), f.path);
                continue;
            }
            let state = (f.size, f.modified.clone());
            let current = copy.exists() && manifest.get(&f.path) == Some(&state);
            if !current {
                let bytes = self.remote.download(f).await?;
                if bytes.len() as u64 > self.options.max_bytes {
                    log::warn!("{}: {} is larger than CUBEJS_FILES_MAX_MB, not read", self.remote.label(), f.path);
                    continue;
                }
                if let Some(parent) = copy.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| self.error(e.to_string()))?;
                }
                let temp = copy.with_extension("part");
                std::fs::write(&temp, &bytes).map_err(|e| self.error(e.to_string()))?;
                std::fs::rename(&temp, &copy).map_err(|e| self.error(e.to_string()))?;
            }
            manifest.remove(&f.path);
            kept.insert(f.path.clone(), state);
            out.push(Local { path: f.path.clone(), file: copy, format: Format::of(&f.path).unwrap_or(Format::Csv) });
        }
        // The copies of files no longer listed go.
        for gone in manifest.keys() {
            if let Some(copy) = copy_path(&self.dir, gone) {
                let _ = std::fs::remove_file(copy);
            }
        }
        let text = serde_json::to_string(&kept).unwrap_or_default();
        std::fs::write(self.dir.join("manifest.json"), text).map_err(|e| self.error(e.to_string()))?;
        Ok(out)
    }

    async fn run(&self, sql: &str) -> Result<QueryResult> {
        self.duck.query(sql, &[], &QueryOptions::default()).await
    }

    /// Syncs and (re)makes the views, unless made and not `force`.
    async fn ensure_views(&self, force: bool) -> Result<()> {
        let mut made = self.made.lock().await;
        if *made && !force {
            return Ok(());
        }
        let files = self.sync(false).await?;
        if files.iter().any(|f| f.format == Format::Xlsx) {
            self.run("INSTALL excel").await?;
            self.run("LOAD excel").await?;
        }
        let schema = ident(self.options.schema);
        self.run(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await?;
        self.run(&format!("CREATE SCHEMA {schema}")).await?;
        for (table, select) in plan(&files, self.options.layout) {
            let view = format!("CREATE OR REPLACE VIEW {schema}.{} AS {select}", ident(&table));
            if let Err(e) = self.run(&view).await {
                log::warn!("{}: {table} cannot be read: {e}", self.remote.label());
            }
        }
        *made = true;
        Ok(())
    }
}

#[async_trait]
impl Driver for FilesDriver {
    fn config(&self) -> &DriverConfig {
        &self.config
    }

    /// Lists the files again.
    async fn test_connection(&self) -> Result<()> {
        self.listing(true).await.map(drop)
    }

    fn test_connection_timeout(&self) -> Duration {
        Duration::from_secs(60)
    }

    async fn query(&self, sql: &str, params: &[Value], options: &QueryOptions) -> Result<QueryResult> {
        self.ensure_views(false).await?;
        self.duck.query(sql, params, options).await
    }

    async fn stream(&self, sql: &str, params: &[Value], options: &StreamOptions) -> Result<StreamTableData> {
        self.ensure_views(false).await?;
        self.duck.stream(sql, params, options).await
    }

    fn to_generic_type(&self, db_type: &str, precision: Option<i64>, scale: Option<i64>) -> GenericType {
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
        self.ensure_views(true).await?;
        let data = self.duck.query(&self.information_schema_query(), &[], &QueryOptions::default()).await?;
        Ok(information_columns_to_structure(&data))
    }

    async fn release(&self) -> Result<()> {
        self.duck.release().await
    }
}

/// Reads a connection's setting: `CUBEJS_DS_<NAME>_…` honoured, blank as unset.
pub(crate) fn reader_of<'a>(
    driver: &'a DriverConfig,
    env: &'a dyn EnvSource,
) -> impl Fn(&str) -> Result<Option<String>> + 'a {
    let declared = crate::config::data_sources(env);
    let ds = driver.data_source.data_source.clone();
    let pre_aggs = driver.data_source.pre_aggregations;
    move |origin: &str| {
        let key = crate::config::env_key(origin, &declared, Some(&ds), pre_aggs)?;
        Ok(env.get(&key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
    }
}

/// A file's path made from a remote's own (leading `/` and the root off).
pub(crate) fn relative(full: &str, root: &str) -> String {
    let root = root.trim_matches('/');
    let full = full.trim_start_matches('/');
    let rest = if root.is_empty() { full } else { full.strip_prefix(root).unwrap_or(full) };
    rest.trim_start_matches('/').to_string()
}

#[allow(dead_code)]
pub(crate) fn hash(secret: &str) -> String {
    sha256_hex(secret)
}

#[cfg(test)]
mod tests;
