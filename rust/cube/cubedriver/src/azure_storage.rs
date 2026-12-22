//! Azure Storage Account: connects to an account and lists what it holds,
//! its Blob containers and its Azure Files shares. With a query connection
//! (a ClickHouse one, such as SofiaDB) it also runs statements over the
//! account's files there ([`crate::azure_sql`]):
//!
//! * `azureBlobStorage('<container>', '<path or glob>', '<format>')` reads
//!   files (Parquet, CSV…) with the account's credential, added here;
//! * `blob_ls('<container>', '<prefix>')` lists the files under a prefix, at
//!   every level (path, name, size, last_modified), quickly on any tree;
//! * `h5_sample('<container>', '<path.h5>'[, '<dataset>'[, points[, '<from>'[, '<to>']]]])`
//!   reads every n-th value of a dataset (5,000 values by default), between two
//!   UTC times when given, a row each with its sample, channel and time;
//! * `h5_slice('<container>', '<path.h5>', '<dataset>', '<samples>'[, '<channels>'])`
//!   reads a slice of a dataset as it is: each axis `start:end[:step]`, the
//!   samples also `from : to[ : step]` in UTC; 15,000 values at most;
//! * `h5_ls('<container>', '<path.h5>')` lists what an HDF5 file holds (a row
//!   per group and dataset: path, kind, shape, dtype, attributes), read from
//!   its header with Range requests, never the whole file.
//!
//! The listing becomes the schema tree the Playground already shows:
//!
//! * each container and each share is a schema (a share whose name a
//!   container already has is listed as `<name> (share)`);
//! * each entry at its top is a table: a folder as `name/`, a file by name;
//! * a folder's columns are what it holds (type `folder`, or `file` with the
//!   size), a file's column is its size.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_AZURE_ACCOUNT` | `CUBEJS_DB_USER` | the storage account's name |
//! | `CUBEJS_DB_AZURE_KEY` | `CUBEJS_DB_PASS` | an access key of the account (Shared Key) |
//! | `CUBEJS_DB_AZURE_SAS_TOKEN` | | a SAS token, in place of the key |
//! | `CUBEJS_DB_AZURE_AUTH` | `key` (or `sas`) | `cli`: the Azure CLI login of the server's machine ([`crate::azure_cli`]), no key or SAS; Blob only |
//! | `CUBEJS_DB_AZURE_QUERY_CONNECTION` | | the ClickHouse connection statements run on |
//! | `CUBEJS_DB_AZURE_CONTAINER` | `CUBEJS_DB_NAME` | the only container or share listed; every one without |
//! | `CUBEJS_DB_AZURE_ENDPOINT_SUFFIX` | `core.windows.net` | another Azure cloud |
//! | `CUBEJS_DB_AZURE_BLOB_ENDPOINT`, `CUBEJS_DB_AZURE_FILE_ENDPOINT` | `https://<account>.blob\|file.<suffix>` | e.g. Azurite |
//!
//! All of them honour `CUBEJS_DS_<NAME>_…`.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;

use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::driver::Driver;
use crate::error::{DriverError, Result};
use crate::types::{DatabaseStructure, QueryOptions, QueryResult, SchemaColumn};

const POOL_NAME: &str = "azurestorage";
const API_VERSION: &str = "2021-08-06";
/// Entries listed at the top of a container or share.
const TOP_ENTRIES: usize = 1000;
/// Folders whose content is listed, per container or share.
const FOLDERS_OPENED: usize = 50;
/// Entries listed inside a folder.
const FOLDER_ENTRIES: usize = 200;
/// Pages read for one listing at most.
const MAX_PAGES: usize = 20;
/// The pages a filtered listing reads at most: 100 million blobs.
const MAX_MATCH_PAGES: usize = 20_000;
/// Folders a sample looks into at most, and the blobs of the one page it reads of each:
/// a full page of 5,000 takes Azure many seconds.
const MAX_SAMPLE_FOLDERS: usize = 200;
const SAMPLE_PAGE: usize = 1000;
/// Bytes one request of a download reads.
pub const DOWNLOAD_CHUNK: u64 = 32 * 1024 * 1024;

#[derive(Clone)]
pub struct AzureStorageConfig {
    pub driver: DriverConfig,
    pub account: String,
    pub key: Option<String>,
    /// A SAS token, without the leading `?`.
    pub sas: Option<String>,
    /// The only container or share listed.
    pub only: Option<String>,
    /// The Azure CLI login authenticates (no key, no SAS).
    pub cli: bool,
    /// The connection statements run on.
    pub query_connection: Option<String>,
    pub blob_endpoint: String,
    pub file_endpoint: String,
}

impl std::fmt::Debug for AzureStorageConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AzureStorageConfig")
            .field("account", &self.account)
            .field("key", &self.key.as_ref().map(|_| "***"))
            .field("sas", &self.sas.as_ref().map(|_| "***"))
            .field("only", &self.only)
            .field("cli", &self.cli)
            .field("query_connection", &self.query_connection)
            .field("blob_endpoint", &self.blob_endpoint)
            .field("file_endpoint", &self.file_endpoint)
            .finish()
    }
}

impl AzureStorageConfig {
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let declared = data_sources(env);
        let ds = driver.data_source.data_source.clone();
        let pre_aggs = driver.data_source.pre_aggregations;
        let read = |origin: &str| -> Result<Option<String>> {
            let key = env_key(origin, &declared, Some(&ds), pre_aggs)?;
            Ok(env.get(&key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
        };
        let source = &driver.data_source;
        let account = read("CUBEJS_DB_AZURE_ACCOUNT")?
            .or_else(|| source.user.clone().filter(|u| !u.trim().is_empty()))
            .ok_or_else(|| {
                DriverError::Config(
                    "Azure Storage needs the account name (CUBEJS_DB_AZURE_ACCOUNT or CUBEJS_DB_USER)"
                        .to_string(),
                )
            })?;
        let cli = match read("CUBEJS_DB_AZURE_AUTH")?.map(|a| a.to_ascii_lowercase()).as_deref() {
            None | Some("key") | Some("sas") => false,
            Some("cli") => true,
            Some(other) => {
                return Err(DriverError::Config(format!(
                    "CUBEJS_DB_AZURE_AUTH is key, sas or cli, not {other}"
                )))
            }
        };
        let (sas, key) = if cli {
            (None, None)
        } else {
            (
                read("CUBEJS_DB_AZURE_SAS_TOKEN")?.map(|s| s.trim_start_matches('?').to_string()),
                read("CUBEJS_DB_AZURE_KEY")?.or_else(|| source.password.clone().filter(|p| !p.is_empty())),
            )
        };
        if !cli && sas.is_none() && key.is_none() {
            return Err(DriverError::Config(
                "Azure Storage needs an access key (CUBEJS_DB_AZURE_KEY or CUBEJS_DB_PASS), a SAS token (CUBEJS_DB_AZURE_SAS_TOKEN) or CUBEJS_DB_AZURE_AUTH=cli"
                    .to_string(),
            ));
        }
        if let Some(k) = &key {
            if sas.is_none() && base64::engine::general_purpose::STANDARD.decode(k).is_err() {
                return Err(DriverError::Config(
                    "The Azure Storage access key is not valid base64".to_string(),
                ));
            }
        }
        let suffix = read("CUBEJS_DB_AZURE_ENDPOINT_SUFFIX")?.unwrap_or_else(|| "core.windows.net".to_string());
        let endpoint = |var: &str, service: &str| -> Result<String> {
            Ok(read(var)?
                .unwrap_or_else(|| format!("https://{account}.{service}.{suffix}"))
                .trim_end_matches('/')
                .to_string())
        };
        Ok(Self {
            blob_endpoint: endpoint("CUBEJS_DB_AZURE_BLOB_ENDPOINT", "blob")?,
            file_endpoint: endpoint("CUBEJS_DB_AZURE_FILE_ENDPOINT", "file")?,
            only: read("CUBEJS_DB_AZURE_CONTAINER")?
                .or_else(|| source.database.clone())
                .map(|c| c.trim().trim_matches('/').to_string())
                .filter(|c| !c.is_empty()),
            query_connection: read("CUBEJS_DB_AZURE_QUERY_CONNECTION")?,
            cli,
            account,
            key,
            sas,
            driver,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Service {
    Blob,
    File,
}

/// One entry of a listing: a folder (blob prefix or directory) or a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub folder: bool,
    pub size: Option<u64>,
}

/// Makes the query connection's driver from its name (the server's factory).
pub type EngineFactory = std::sync::Arc<
    dyn Fn(String) -> futures::future::BoxFuture<'static, Result<std::sync::Arc<dyn Driver>>> + Send + Sync,
>;

pub struct AzureStorageDriver {
    api: Api,
    engine: Option<EngineFactory>,
}

/// The account's REST API with its credential.
#[derive(Clone)]
struct Api {
    config: AzureStorageConfig,
    http: reqwest::Client,
}

impl AzureStorageDriver {
    pub fn new(config: AzureStorageConfig) -> Result<Self> {
        // A page of a listing (5,000 blobs, a few MB of XML) can take more
        // than 30 s over a slow link: a request has 2 minutes, a connection 15 s.
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| DriverError::Config(e.to_string()))?;
        Ok(Self { api: Api { config, http }, engine: None })
    }

    /// Statements run on the query connection, made by `engine`.
    pub fn with_engine(mut self, engine: EngineFactory) -> Self {
        self.engine = Some(engine);
        self
    }

    fn connection_error(&self, message: String) -> DriverError {
        self.api.connection_error(message)
    }

    async fn get(&self, service: Service, segments: &[&str], query: &[(&str, &str)]) -> Result<String> {
        self.api.get(service, segments, query).await
    }
}

impl Api {
    fn connection_error(&self, message: String) -> DriverError {
        DriverError::Connection { pool_name: POOL_NAME.to_string(), message }
    }

    /// GET `path` (segments, unencoded) of `service` with `query`; the body.
    async fn get(&self, service: Service, segments: &[&str], query: &[(&str, &str)]) -> Result<String> {
        let response = self.send(service, segments, query, None).await?;
        response.text().await.map_err(|e| self.connection_error(e.to_string()))
    }

    /// GET with the credential, `range` (`x-ms-range`, inclusive) when given;
    /// the response once its status is a success.
    async fn send(
        &self,
        service: Service,
        segments: &[&str],
        query: &[(&str, &str)],
        range: Option<(u64, u64)>,
    ) -> Result<reqwest::Response> {
        let base = match service {
            Service::Blob => &self.config.blob_endpoint,
            Service::File => &self.config.file_endpoint,
        };
        let mut url = url::Url::parse(base).map_err(|e| DriverError::Config(format!("{base}: {e}")))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| DriverError::Config(format!("{base} cannot hold a path")))?;
            path.pop_if_empty();
            if segments.is_empty() {
                path.push("");
            }
            for s in segments {
                path.push(s);
            }
        }
        {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in query {
                pairs.append_pair(k, v);
            }
        }
        let date = chrono::Utc::now().format("%a, %d %b %Y %H:%M:%S GMT").to_string();
        let range = range.map(|(from, to)| format!("bytes={from}-{to}"));
        let mut ms_headers = vec![("x-ms-date", date.as_str()), ("x-ms-version", API_VERSION)];
        if let Some(range) = &range {
            ms_headers.push(("x-ms-range", range.as_str()));
        }
        let with_headers = |mut request: reqwest::RequestBuilder| {
            for (k, v) in &ms_headers {
                request = request.header(*k, *v);
            }
            request
        };
        let mut request = with_headers(self.http.get(url.clone()));
        if self.config.cli {
            let token = crate::azure_cli::storage_token().await?;
            request = request.header("Authorization", format!("Bearer {token}"));
        } else if let Some(sas) = &self.config.sas {
            let mut with_sas = url.clone();
            let joined = match with_sas.query() {
                Some(q) if !q.is_empty() => format!("{q}&{sas}"),
                _ => sas.clone(),
            };
            with_sas.set_query(Some(&joined));
            request = with_headers(self.http.get(with_sas));
        } else if let Some(key) = &self.config.key {
            let resource = canonical_resource(&self.config.account, url.path(), query);
            let signature = sign(key, &string_to_sign("GET", &ms_headers, &resource))?;
            request = request.header("Authorization", format!("SharedKey {}:{signature}", self.config.account));
        }
        let response = request
            .send()
            .await
            .map_err(|e| self.connection_error(format!("{}: {e}", url.host_str().unwrap_or(base))))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let message = text_of(&body, "Message").unwrap_or_else(|| body.chars().take(300).collect());
            return Err(self.connection_error(format!("{} ({status}): {message}", service_name(service))));
        }
        Ok(response)
    }
}

impl AzureStorageDriver {

    /// The account's Blob containers (or only the configured one).
    pub async fn containers(&self) -> Result<Vec<String>> {
        let body = self.get(Service::Blob, &[], &[("comp", "list"), ("maxresults", "5000")]).await?;
        Ok(self.keep(names_of(&body, "Container")))
    }

    /// The account's Azure Files shares (or only the configured one).
    pub async fn shares(&self) -> Result<Vec<String>> {
        // Azure Files takes an Azure AD token only for backup-like access.
        if self.api.config.cli {
            return Ok(Vec::new());
        }
        let body = self.get(Service::File, &[], &[("comp", "list"), ("maxresults", "5000")]).await?;
        Ok(self.keep(names_of(&body, "Share")))
    }

    fn keep(&self, names: Vec<String>) -> Vec<String> {
        match &self.api.config.only {
            Some(only) => names.into_iter().filter(|n| n == only).collect(),
            None => names,
        }
    }

    /// What a container holds under `prefix` (`""` or `folder/`), one level.
    pub async fn blobs(&self, container: &str, prefix: &str, max: usize) -> Result<Vec<Entry>> {
        let size = max.to_string();
        let mut entries = Vec::new();
        let mut marker: Option<String> = None;
        // A page may stop short of `maxresults`, even empty, with a
        // `NextMarker`: Azure ends a page after scanning a large folder.
        for _ in 0..MAX_PAGES {
            let mut query = vec![("restype", "container"), ("comp", "list"), ("delimiter", "/"), ("maxresults", size.as_str())];
            if !prefix.is_empty() {
                query.push(("prefix", prefix));
            }
            if let Some(m) = &marker {
                query.push(("marker", m.as_str()));
            }
            let body = self.get(Service::Blob, &[container], &query).await?;
            entries.extend(blob_entries(&body, prefix));
            marker = text_of(&body, "NextMarker").filter(|m| !m.is_empty());
            if marker.is_none() || entries.len() >= max {
                break;
            }
        }
        entries.truncate(max);
        Ok(entries)
    }

    /// The files whose path starts with `prefix`, at every level (a flat
    /// listing), `max` at most.
    pub async fn blobs_under(&self, container: &str, prefix: &str, max: usize) -> Result<Vec<crate::azure_sql::Blob>> {
        let pages = MAX_PAGES.max(max.div_ceil(5000) * 2);
        self.list_blobs(container, prefix, max, pages, max.clamp(1, 5000), |_| true).await
    }

    /// The blobs under `prefix` whose path `keep` accepts, `max` of them at most: the listing goes
    /// on past the blobs it leaves out (a container may hold millions of other files before the
    /// first one kept), up to [`MAX_MATCH_PAGES`] pages of 5,000.
    pub async fn blobs_matching(
        &self,
        container: &str,
        prefix: &str,
        max: usize,
        keep: impl Fn(&str) -> bool,
    ) -> Result<Vec<crate::azure_sql::Blob>> {
        // Full pages: most of what comes back may be left out.
        self.list_blobs(container, prefix, max, MAX_MATCH_PAGES, 5000, keep).await
    }

    /// A few blobs under `prefix` that `keep` accepts, `max` at most, found quickly: the first
    /// page under `prefix`, then the first page of each folder below it in turn. Unlike
    /// [`Self::blobs_matching`], it never pages through a folder of other files (say a
    /// million files ahead of the first match), so it may miss matches deep in one: for a
    /// preview, not for a run.
    pub async fn blobs_sample(
        &self,
        container: &str,
        prefix: &str,
        max: usize,
        keep: impl Fn(&str) -> bool,
    ) -> Result<Vec<crate::azure_sql::Blob>> {
        let mut out = self.list_blobs(container, prefix, max, 1, SAMPLE_PAGE, &keep).await?;
        if out.len() >= max {
            return Ok(out);
        }
        let folders: Vec<String> = self
            .blobs(container, prefix, MAX_SAMPLE_FOLDERS)
            .await?
            .into_iter()
            .filter(|e| e.folder)
            .map(|e| format!("{prefix}{}", e.name))
            .collect();
        for folder in folders {
            if out.len() >= max {
                break;
            }
            for b in self.list_blobs(container, &folder, max, 1, SAMPLE_PAGE, &keep).await? {
                if !out.iter().any(|o| o.path == b.path) {
                    out.push(b);
                }
            }
        }
        out.truncate(max);
        Ok(out)
    }

    async fn list_blobs(
        &self,
        container: &str,
        prefix: &str,
        max: usize,
        pages: usize,
        page_size: usize,
        keep: impl Fn(&str) -> bool,
    ) -> Result<Vec<crate::azure_sql::Blob>> {
        let size = page_size.to_string();
        let mut out = Vec::new();
        let mut marker: Option<String> = None;
        // Pages of 5,000 at most (Azure's limit), and some may come short.
        for _ in 0..pages {
            let mut query = vec![("restype", "container"), ("comp", "list"), ("maxresults", size.as_str())];
            if !prefix.is_empty() {
                query.push(("prefix", prefix));
            }
            if let Some(m) = &marker {
                query.push(("marker", m.as_str()));
            }
            let body = self.get(Service::Blob, &[container], &query).await?;
            out.extend(elements(&body, "Blob").iter().filter_map(|e| {
                let path = text_of(e, "Name")?;
                if !keep(&path) {
                    return None;
                }
                Some(crate::azure_sql::Blob {
                    path,
                    size: text_of(e, "Content-Length").and_then(|s| s.parse().ok()).unwrap_or(0),
                    last_modified: text_of(e, "Last-Modified")
                        .and_then(|t| chrono::DateTime::parse_from_rfc2822(&t).ok())
                        .map(|t| t.naive_utc().format("%Y-%m-%d %H:%M:%S").to_string())
                        .unwrap_or_default(),
                })
            }));
            marker = text_of(&body, "NextMarker").filter(|m| !m.is_empty());
            if marker.is_none() || out.len() >= max {
                break;
            }
        }
        out.truncate(max);
        Ok(out)
    }

    /// What a share holds in `dir` (`""` for its root), one level.
    pub async fn files(&self, share: &str, dir: &str, max: usize) -> Result<Vec<Entry>> {
        let size = max.to_string();
        let mut segments = vec![share];
        segments.extend(dir.split('/').filter(|s| !s.is_empty()));
        let mut entries = Vec::new();
        let mut marker: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![("restype", "directory"), ("comp", "list"), ("maxresults", size.as_str())];
            if let Some(m) = &marker {
                query.push(("marker", m.as_str()));
            }
            let body = self.get(Service::File, &segments, &query).await?;
            entries.extend(file_entries(&body));
            marker = text_of(&body, "NextMarker").filter(|m| !m.is_empty());
            if marker.is_none() || entries.len() >= max {
                break;
            }
        }
        entries.truncate(max);
        Ok(entries)
    }

    async fn listing(&self) -> Result<DatabaseStructure> {
        let (containers, shares) = (self.containers().await, self.shares().await);
        if let (Err(a), Err(b)) = (&containers, &shares) {
            return Err(self.connection_error(format!("{a}; {b}")));
        }
        let mut out = DatabaseStructure::new();
        for container in containers.unwrap_or_default() {
            let top = self.blobs(&container, "", TOP_ENTRIES).await?;
            let mut inside = BTreeMap::new();
            for folder in top.iter().filter(|e| e.folder).take(FOLDERS_OPENED) {
                inside.insert(folder.name.clone(), self.blobs(&container, &folder.name, FOLDER_ENTRIES).await?);
            }
            out.insert(container, tables_of(&top, &inside));
        }
        for share in shares.unwrap_or_default() {
            let top = self.files(&share, "", TOP_ENTRIES).await?;
            let mut inside = BTreeMap::new();
            for folder in top.iter().filter(|e| e.folder).take(FOLDERS_OPENED) {
                inside.insert(folder.name.clone(), self.files(&share, &folder.name, FOLDER_ENTRIES).await?);
            }
            let schema = if out.contains_key(&share) { format!("{share} (share)") } else { share };
            out.insert(schema, tables_of(&top, &inside));
        }
        Ok(out)
    }
}

impl AzureStorageDriver {
    /// The connection string the query connection reads `container` with.
    async fn credential(&self, container: &str) -> Result<String> {
        let config = &self.api.config;
        let endpoint = format!("{}/", config.blob_endpoint);
        if config.cli {
            let sas = crate::azure_cli::container_sas(&config.account, container).await?;
            return Ok(format!("BlobEndpoint={endpoint};SharedAccessSignature={sas}"));
        }
        if let Some(sas) = &config.sas {
            return Ok(format!("BlobEndpoint={endpoint};SharedAccessSignature={sas}"));
        }
        let key = config.key.as_deref().unwrap_or_default();
        Ok(format!(
            "DefaultEndpointsProtocol=https;AccountName={};AccountKey={key};BlobEndpoint={endpoint}",
            config.account
        ))
    }

    /// Downloads the blob `path` of `container` into the file `dest`, in
    /// ranges of [`DOWNLOAD_CHUNK`] bytes (each one request, so a large blob
    /// never meets the request timeout); its size.
    pub async fn download_to(&self, container: &str, path: &str, dest: &std::path::Path) -> Result<u64> {
        use crate::minio::catalog::Ranged;
        use tokio::io::AsyncWriteExt;
        let blob = BlobRange::open(self.api.clone(), container, path).await?;
        let write_error = |e: std::io::Error| DriverError::Query(format!("{}: {e}", dest.display()));
        let mut file = tokio::fs::File::create(dest).await.map_err(write_error)?;
        let mut offset = 0u64;
        while offset < blob.size {
            let bytes = blob.read(offset, DOWNLOAD_CHUNK.min(blob.size - offset)).await?;
            if bytes.is_empty() {
                return Err(DriverError::Query(format!("{container}/{path}: the download stopped at byte {offset}")));
            }
            file.write_all(&bytes).await.map_err(write_error)?;
            offset += bytes.len() as u64;
        }
        file.flush().await.map_err(write_error)?;
        Ok(blob.size)
    }

    /// The header of the HDF5 blob `path` of `container`, read in ranges.
    pub async fn h5_header(&self, container: &str, path: &str) -> Result<crate::minio::catalog::Header> {
        let blob = BlobRange::open(self.api.clone(), container, path).await?;
        crate::minio::catalog::hdf5::read_header(std::sync::Arc::new(blob))
            .await
            .map_err(|e| DriverError::Query(format!("{container}/{path}: {e}")))
    }
}

/// A blob read in byte ranges.
struct BlobRange {
    api: Api,
    container: String,
    path: String,
    size: u64,
}

impl BlobRange {
    /// Its size, from the first byte's `Content-Range`.
    async fn open(api: Api, container: &str, path: &str) -> Result<Self> {
        let mut blob = Self { api, container: container.to_string(), path: path.to_string(), size: 0 };
        // A missing file is the query's mistake, not a lost connection: say
        // which, and where to find the right path.
        let response = blob.request(0, 0).await.map_err(|e| match &e {
            DriverError::Connection { message, .. } if message.contains("404") => DriverError::Query(format!(
                "{container}/{path}: no such file in the storage account; \
                 list the files with blob_ls('{container}', '<folder>/') and copy the path"
            )),
            _ => e,
        })?;
        let total = response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| DriverError::Query(format!("{container}/{path}: no size in the answer")))?;
        blob.size = total;
        Ok(blob)
    }

    async fn request(&self, from: u64, to: u64) -> Result<reqwest::Response> {
        let mut segments = vec![self.container.as_str()];
        segments.extend(self.path.split('/').filter(|s| !s.is_empty()));
        self.api.send(Service::Blob, &segments, &[], Some((from, to))).await
    }
}

#[async_trait]
impl crate::minio::catalog::Ranged for BlobRange {
    fn size(&self) -> u64 {
        self.size
    }

    async fn read(&self, offset: u64, len: u64) -> Result<Vec<u8>> {
        if len == 0 || offset >= self.size {
            return Ok(Vec::new());
        }
        let to = (offset + len).min(self.size) - 1;
        let response = self.request(offset, to).await?;
        let bytes = response.bytes().await.map_err(|e| self.api.connection_error(e.to_string()))?;
        Ok(bytes.to_vec())
    }
}

fn service_name(service: Service) -> &'static str {
    match service {
        Service::Blob => "Azure Blob Storage",
        Service::File => "Azure Files",
    }
}

#[async_trait]
impl Driver for AzureStorageDriver {
    fn config(&self) -> &DriverConfig {
        &self.api.config.driver
    }

    /// Lists the containers and shares, and the top of each: either service
    /// may be closed to the credentials (a Blob-only SAS), not both.
    async fn test_connection(&self) -> Result<()> {
        let (containers, shares) = (self.containers().await, self.shares().await);
        match (containers, shares) {
            (Err(a), Err(b)) => Err(self.connection_error(format!("{a}; {b}"))),
            (containers, shares) => {
                for c in containers.unwrap_or_default() {
                    self.blobs(&c, "", 1).await?;
                }
                for s in shares.unwrap_or_default() {
                    self.files(&s, "", 1).await?;
                }
                Ok(())
            }
        }
    }

    fn test_connection_timeout(&self) -> Duration {
        Duration::from_secs(30)
    }

    /// Runs `sql` on the query connection, with `azureBlobStorage` given the
    /// account's credential and every `blob_ls`, `h5_sample`, `h5_slice` and
    /// `h5_ls` call replaced by its rows.
    /// What the query connection answers is scrubbed of the credential.
    async fn query(&self, sql: &str, params: &[Value], options: &QueryOptions) -> Result<QueryResult> {
        let (Some(engine), Some(name)) = (&self.engine, &self.api.config.query_connection) else {
            return Err(DriverError::Query(
                "This Azure Storage connection runs no queries: name a ClickHouse connection in CUBEJS_DB_AZURE_QUERY_CONNECTION"
                    .to_string(),
            ));
        };
        let prefixes = crate::azure_sql::ls_prefixes(sql)?;
        // A ClickHouse query connection takes the listings beside the
        // statement as tables, so a prefix may hold a million files; any
        // other gets them written in the statement, a thousand at most.
        let external = !prefixes.is_empty() && {
            let probe = engine(name.clone()).await?;
            let yes = probe.supports_external_tables();
            let _ = probe.release().await;
            yes
        };
        let max = if external { crate::azure_sql::MAX_LS_ROWS } else { crate::azure_sql::MAX_INLINE_LS_ROWS };
        let mut listed = std::collections::HashMap::new();
        let mut tables = Vec::new();
        for (container, prefix) in &prefixes {
            let blobs = self.blobs_under(container, prefix, max).await?;
            if external {
                let table = crate::azure_sql::ls_table_name(tables.len());
                tables.push(cubedriver_external(&table, container, &blobs));
                listed.insert((container.clone(), prefix.clone()), (Some(table), Vec::new()));
            } else {
                listed.insert((container.clone(), prefix.clone()), (None, blobs));
            }
        }
        let budget = crate::azure_sql::MAX_LS_BYTES / prefixes.len().max(1);
        let sql = crate::azure_sql::with_ls(sql, &|c, p| match listed.get(&(c.to_string(), p.to_string())) {
            Some((Some(table), _)) => crate::azure_sql::ls_table_subquery(table),
            Some((None, blobs)) => crate::azure_sql::ls_subquery(c, blobs, budget),
            None => crate::azure_sql::ls_subquery(c, &[], budget),
        })?;
        // h5_sample and h5_slice share the values: counted as written.
        let readers = crate::azure_sql::readers(&sql);
        let mut samples = std::collections::HashMap::new();
        for (_, call) in crate::azure_sql::sample_calls_in(&sql, readers)? {
            if !samples.contains_key(&call) {
                let blob = BlobRange::open(self.api.clone(), &call.container, &call.path).await?;
                let (from, to) = call.window();
                let sample =
                    crate::minio::catalog::hdf5::read_sample(std::sync::Arc::new(blob), &call.dataset, call.points, from, to)
                        .await
                    .map_err(|e| DriverError::Query(format!("{}/{}: {e}", call.container, call.path)))?;
                samples.insert(call, sample);
            }
        }
        let sql = crate::azure_sql::with_samples(&sql, readers, &|c| match samples.get(c) {
            Some(sample) => crate::azure_sql::sample_subquery(c, sample),
            None => String::new(),
        })?;
        let mut slices = std::collections::HashMap::new();
        for (_, call) in crate::azure_sql::slice_calls_in(&sql, readers)? {
            if !slices.contains_key(&call) {
                let blob = BlobRange::open(self.api.clone(), &call.container, &call.path).await?;
                let selection = crate::minio::catalog::hdf5::Selection::Slice {
                    axis0: call.axis0.clone(),
                    axis1: call.axis1.clone(),
                    limit: call.limit,
                };
                let read = crate::minio::catalog::hdf5::read_selection(std::sync::Arc::new(blob), &call.dataset, selection)
                    .await
                    .map_err(|e| DriverError::Query(format!("{}/{}: {e}", call.container, call.path)))?;
                slices.insert(call, read);
            }
        }
        let sql = crate::azure_sql::with_slices(&sql, readers, &|c| match slices.get(c) {
            Some(read) => crate::azure_sql::rows_subquery(&c.container, &c.path, read),
            None => String::new(),
        })?;
        let sql = sql.as_str();
        let mut objects = std::collections::HashMap::new();
        for (container, path) in crate::azure_sql::h5_files(sql)? {
            let header = self.h5_header(&container, &path).await?;
            let rows = crate::azure_sql::h5_objects(header.json.as_ref().unwrap_or(&Value::Null));
            objects.insert((container, path), rows);
        }
        let sql = crate::azure_sql::with_h5(sql, &|c, p| {
            let rows = objects.get(&(c.to_string(), p.to_string())).map(Vec::as_slice).unwrap_or(&[]);
            crate::azure_sql::h5_subquery(c, p, rows)
        })?;
        let mut credentials = std::collections::HashMap::new();
        for container in crate::azure_sql::blob_containers(&sql)? {
            let credential = self.credential(&container).await?;
            credentials.insert(container, credential);
        }
        let sql = crate::azure_sql::with_credentials(&sql, &|c| credentials.get(c).cloned().unwrap_or_default())?;
        let secrets: Vec<String> = credentials
            .values()
            .cloned()
            .chain(self.api.config.key.clone())
            .chain(self.api.config.sas.clone())
            .collect();
        // The query connection refuses a statement over 256 KiB.
        if sql.len() > 250_000 {
            return Err(DriverError::Query(format!(
                "The statement is {} KB with the rows of blob_ls, h5_ls and h5_sample: ask for fewer points or a narrower folder",
                sql.len() / 1000
            )));
        }
        let driver = engine(name.clone()).await?;
        let result = if tables.is_empty() {
            driver.query(&sql, params, options).await
        } else {
            driver.query_with_tables(&sql, params, options, &tables).await
        };
        let _ = driver.release().await;
        result.map_err(|e| DriverError::Query(crate::azure_sql::scrub(&e.to_string(), &secrets)))
    }

    fn read_only(&self) -> bool {
        true
    }

    async fn tables_schema(&self) -> Result<DatabaseStructure> {
        self.listing().await
    }
}

/// The listing of `blob_ls` as the table `name` sent beside a statement.
fn cubedriver_external(name: &str, container: &str, blobs: &[crate::azure_sql::Blob]) -> crate::driver::ExternalTable {
    crate::driver::ExternalTable {
        name: name.to_string(),
        structure: crate::azure_sql::LS_STRUCTURE.to_string(),
        tsv: crate::azure_sql::ls_tsv(container, blobs),
    }
}

// ---- Shared Key ----

/// The string Shared Key signs for a request without a body
/// (<https://learn.microsoft.com/rest/api/storageservices/authorize-with-shared-key>).
fn string_to_sign(verb: &str, ms_headers: &[(&str, &str)], resource: &str) -> String {
    let mut headers: Vec<(String, &str)> = ms_headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), *v)).collect();
    headers.sort();
    let canonical: String = headers.iter().map(|(k, v)| format!("{k}:{}\n", v.trim())).collect();
    // Content-Encoding, -Language, -Length, -MD5, -Type, Date, If-Modified-Since,
    // If-Match, If-None-Match, If-Unmodified-Since, Range: all empty here.
    format!("{verb}\n\n\n\n\n\n\n\n\n\n\n\n{canonical}{resource}")
}

/// `/<account><path>` and the query's parameters, by name, one per line.
fn canonical_resource(account: &str, path: &str, query: &[(&str, &str)]) -> String {
    let mut params: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (k, v) in query {
        params.entry(k.to_ascii_lowercase()).or_default().push(v);
    }
    let mut out = format!("/{account}{path}");
    for (k, mut values) in params {
        values.sort();
        out.push_str(&format!("\n{k}:{}", values.join(",")));
    }
    out
}

fn sign(key: &str, text: &str) -> Result<String> {
    let engine = base64::engine::general_purpose::STANDARD;
    let key = engine
        .decode(key)
        .map_err(|_| DriverError::Config("The Azure Storage access key is not valid base64".to_string()))?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).map_err(|e| DriverError::Config(e.to_string()))?;
    mac.update(text.as_bytes());
    Ok(engine.encode(mac.finalize().into_bytes()))
}

// ---- Listings (XML) ----

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The inner text of every `<tag>…</tag>` (or `<tag attr…>…</tag>`), in order.
fn elements<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    loop {
        let Some(at) = rest.find(&format!("<{tag}")) else { break };
        let after = &rest[at + tag.len() + 1..];
        // `<Blob>` must not match `<BlobPrefix>`.
        let Some(first) = after.chars().next() else { break };
        if first != '>' && first != ' ' && first != '/' {
            rest = after;
            continue;
        }
        if first == '/' {
            rest = after;
            continue;
        }
        let Some(open_end) = after.find('>') else { break };
        let body = &after[open_end + 1..];
        let Some(end) = body.find(&close) else { break };
        out.push(&body[..end]);
        rest = &body[end + close.len()..];
    }
    out
}

fn text_of(xml: &str, tag: &str) -> Option<String> {
    elements(xml, tag).first().map(|t| unescape(t))
}

fn names_of(xml: &str, tag: &str) -> Vec<String> {
    elements(xml, tag).iter().filter_map(|e| text_of(e, "Name")).collect()
}

/// A container listing's entries, named relative to `prefix`.
fn blob_entries(xml: &str, prefix: &str) -> Vec<Entry> {
    let strip = |n: String| n.strip_prefix(prefix).map(str::to_string).unwrap_or(n);
    let mut out: Vec<Entry> = elements(xml, "BlobPrefix")
        .iter()
        .filter_map(|e| text_of(e, "Name"))
        .map(|n| Entry { name: strip(n), folder: true, size: None })
        .collect();
    out.extend(elements(xml, "Blob").iter().filter_map(|e| {
        Some(Entry {
            name: strip(text_of(e, "Name")?),
            folder: false,
            size: text_of(e, "Content-Length").and_then(|s| s.parse().ok()),
        })
    }));
    out.retain(|e| !e.name.is_empty());
    out
}

/// A directory listing's entries; folders end in `/`.
fn file_entries(xml: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = elements(xml, "Directory")
        .iter()
        .filter_map(|e| text_of(e, "Name"))
        .map(|n| Entry { name: format!("{n}/"), folder: true, size: None })
        .collect();
    out.extend(elements(xml, "File").iter().filter_map(|e| {
        Some(Entry {
            name: text_of(e, "Name")?,
            folder: false,
            size: text_of(e, "Content-Length").and_then(|s| s.parse().ok()),
        })
    }));
    out
}

fn size_label(size: Option<u64>) -> String {
    match size {
        Some(n) => format!("file, {n} bytes"),
        None => "file".to_string(),
    }
}

fn column(name: &str, type_: String) -> SchemaColumn {
    SchemaColumn { name: name.to_string(), type_, attributes: Vec::new(), foreign_keys: Vec::new() }
}

/// The tables of one container or share: its top entries, a folder's
/// columns being what `inside` lists in it.
fn tables_of(top: &[Entry], inside: &BTreeMap<String, Vec<Entry>>) -> BTreeMap<String, Vec<SchemaColumn>> {
    top.iter()
        .map(|e| {
            let columns = if e.folder {
                inside
                    .get(&e.name)
                    .map(|items| {
                        items
                            .iter()
                            .map(|i| column(&i.name, if i.folder { "folder".to_string() } else { size_label(i.size) }))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                vec![column("size", size_label(e.size))]
            };
            (e.name.clone(), columns)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::aws_test_server::{MockResponse, MockServer};

    // "key" in base64.
    const KEY: &str = "a2V5";

    fn config(pairs: &[(&str, &str)]) -> Result<AzureStorageConfig> {
        let env: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let driver = DriverConfig::from_env_source(&env, None, false)?;
        AzureStorageConfig::from_env_source(driver, &env)
    }

    #[test]
    fn reads_the_account_and_its_credentials() {
        let c = config(&[("CUBEJS_DB_TYPE", "azurestorage"), ("CUBEJS_DB_USER", "acct"), ("CUBEJS_DB_PASS", KEY)]).unwrap();
        assert_eq!(c.account, "acct");
        assert_eq!(c.blob_endpoint, "https://acct.blob.core.windows.net");
        assert_eq!(c.file_endpoint, "https://acct.file.core.windows.net");
        assert!(!format!("{c:?}").contains(KEY));

        let c = config(&[
            ("CUBEJS_DB_TYPE", "azurestorage"),
            ("CUBEJS_DB_AZURE_ACCOUNT", "acct"),
            ("CUBEJS_DB_AZURE_SAS_TOKEN", "?sv=1&sig=x"),
            ("CUBEJS_DB_NAME", "/raw/"),
        ])
        .unwrap();
        assert_eq!(c.sas.as_deref(), Some("sv=1&sig=x"));
        assert_eq!(c.only.as_deref(), Some("raw"));

        assert!(config(&[("CUBEJS_DB_TYPE", "azurestorage"), ("CUBEJS_DB_USER", "acct")]).is_err());
        assert!(config(&[("CUBEJS_DB_TYPE", "azurestorage"), ("CUBEJS_DB_PASS", KEY)]).is_err());
        assert!(config(&[("CUBEJS_DB_TYPE", "azurestorage"), ("CUBEJS_DB_USER", "acct"), ("CUBEJS_DB_PASS", "not base64!")]).is_err());
    }

    #[test]
    fn signs_as_shared_key_does() {
        let resource = canonical_resource("acct", "/raw", &[("restype", "container"), ("comp", "list"), ("delimiter", "/")]);
        assert_eq!(resource, "/acct/raw\ncomp:list\ndelimiter:/\nrestype:container");
        let text = string_to_sign(
            "GET",
            &[("x-ms-version", "2021-08-06"), ("x-ms-date", "Fri, 05 Dec 2026 12:00:00 GMT")],
            &resource,
        );
        assert_eq!(
            text,
            "GET\n\n\n\n\n\n\n\n\n\n\n\nx-ms-date:Fri, 05 Dec 2026 12:00:00 GMT\nx-ms-version:2021-08-06\n/acct/raw\ncomp:list\ndelimiter:/\nrestype:container"
        );
        // HMAC-SHA256 with the key "key", base64 (python: hmac.new(b"key", b"abc", sha256)).
        assert_eq!(sign(KEY, "abc").unwrap(), "nBluMtwBdfhvSxy4konWYZ3mvuaZ5MN45oMJ7Zehpqs=");
    }

    #[test]
    fn reads_the_listings() {
        let containers = "<EnumerationResults><Containers><Container><Name>raw</Name><Properties><Etag>x</Etag></Properties></Container><Container><Name>a&amp;b</Name></Container></Containers></EnumerationResults>";
        assert_eq!(names_of(containers, "Container"), ["raw", "a&b"]);
        let blobs = "<EnumerationResults><Prefix>das/</Prefix><Blobs><BlobPrefix><Name>das/2026/</Name></BlobPrefix><Blob><Name>das/a.sgy</Name><Properties><Content-Length>1024</Content-Length></Properties></Blob></Blobs></EnumerationResults>";
        assert_eq!(
            blob_entries(blobs, "das/"),
            [
                Entry { name: "2026/".into(), folder: true, size: None },
                Entry { name: "a.sgy".into(), folder: false, size: Some(1024) },
            ]
        );
        let files = "<EnumerationResults><Entries><Directory><Name>logs</Name></Directory><File><Name>x.csv</Name><Properties><Content-Length>7</Content-Length></Properties></File></Entries></EnumerationResults>";
        assert_eq!(
            file_entries(files),
            [
                Entry { name: "logs/".into(), folder: true, size: None },
                Entry { name: "x.csv".into(), folder: false, size: Some(7) },
            ]
        );
        assert_eq!(text_of("<Error><Code>AuthenticationFailed</Code><Message>Bad sig</Message></Error>", "Message").as_deref(), Some("Bad sig"));
    }

    fn reply(xml: &str) -> MockResponse {
        MockResponse { status: 200, headers: vec![("Content-Type".into(), "application/xml".into())], body: xml.as_bytes().to_vec() }
    }

    #[tokio::test]
    async fn keeps_listing_past_blobs_that_do_not_match() {
        // Three pages: two of other files, then the one that matches.
        let server = MockServer::start(|req| {
            let t = req.target.as_str();
            if t.contains("marker=m2") {
                reply("<EnumerationResults><Blobs><Blob><Name>z/c.h5</Name><Properties><Content-Length>7</Content-Length></Properties></Blob></Blobs><NextMarker/></EnumerationResults>")
            } else if t.contains("marker=m1") {
                reply("<EnumerationResults><Blobs><Blob><Name>b/2.sgy</Name></Blob></Blobs><NextMarker>m2</NextMarker></EnumerationResults>")
            } else {
                reply("<EnumerationResults><Blobs><Blob><Name>a/1.sgy</Name></Blob><Blob><Name>a/2.sgy</Name></Blob></Blobs><NextMarker>m1</NextMarker></EnumerationResults>")
            }
        })
        .await;
        let blob = format!("{}/blob", server.endpoint);
        let c = config(&[
            ("CUBEJS_DB_TYPE", "azurestorage"),
            ("CUBEJS_DB_USER", "acct"),
            ("CUBEJS_DB_PASS", KEY),
            ("CUBEJS_DB_AZURE_BLOB_ENDPOINT", &blob),
        ])
        .unwrap();
        let driver = AzureStorageDriver::new(c).unwrap();
        // The cap counts the files kept, not the files listed.
        let found = driver.blobs_matching("data", "", 2, |path| path.ends_with(".h5")).await.unwrap();
        assert_eq!(found.iter().map(|b| (b.path.as_str(), b.size)).collect::<Vec<_>>(), [("z/c.h5", 7)]);
        // Unfiltered, the cap still counts every file.
        assert_eq!(driver.blobs_under("data", "", 2).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_sample_looks_into_each_folder_instead_of_crossing_the_first() {
        // aux/ holds endless other files; das/ holds the matches. A sample never pages through aux/.
        let pages = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = pages.clone();
        let server = MockServer::start(move |req| {
            let t = req.target.as_str();
            if t.contains("marker=") || t.contains("maxresults=5000") {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            if t.contains("delimiter=") && !t.contains("prefix=") {
                reply("<EnumerationResults><Blobs><BlobPrefix><Name>aux/</Name></BlobPrefix><BlobPrefix><Name>das/</Name></BlobPrefix></Blobs><NextMarker/></EnumerationResults>")
            } else if t.contains("prefix=das%2F") {
                reply("<EnumerationResults><Blobs><Blob><Name>das/1.h5</Name></Blob><Blob><Name>das/2.h5</Name></Blob><Blob><Name>das/n.txt</Name></Blob></Blobs><NextMarker/></EnumerationResults>")
            } else {
                // The root, flat, and aux/: other files, and more of them after.
                reply("<EnumerationResults><Blobs><Blob><Name>aux/1.sgy</Name></Blob></Blobs><NextMarker>more</NextMarker></EnumerationResults>")
            }
        })
        .await;
        let blob = format!("{}/blob", server.endpoint);
        let c = config(&[
            ("CUBEJS_DB_TYPE", "azurestorage"),
            ("CUBEJS_DB_USER", "acct"),
            ("CUBEJS_DB_PASS", KEY),
            ("CUBEJS_DB_AZURE_BLOB_ENDPOINT", &blob),
        ])
        .unwrap();
        let driver = AzureStorageDriver::new(c).unwrap();
        let found = driver.blobs_sample("data", "", 5, |path| path.ends_with(".h5")).await.unwrap();
        assert_eq!(found.iter().map(|b| b.path.as_str()).collect::<Vec<_>>(), ["das/1.h5", "das/2.h5"]);
        assert_eq!(pages.load(std::sync::atomic::Ordering::SeqCst), 0, "a sample reads short first pages only");
    }

    #[tokio::test]
    async fn lists_containers_and_shares_as_the_schema_tree() {
        let server = MockServer::start(|req| {
            let t = req.target.as_str();
            if t.starts_with("/blob/?") {
                reply("<EnumerationResults><Containers><Container><Name>raw</Name></Container></Containers></EnumerationResults>")
            } else if t.starts_with("/blob/raw?") && t.contains("prefix=das%2F") {
                reply("<EnumerationResults><Blobs><Blob><Name>das/a.sgy</Name><Properties><Content-Length>10</Content-Length></Properties></Blob></Blobs></EnumerationResults>")
            } else if t.starts_with("/blob/raw?") {
                reply("<EnumerationResults><Blobs><BlobPrefix><Name>das/</Name></BlobPrefix><Blob><Name>readme.txt</Name><Properties><Content-Length>3</Content-Length></Properties></Blob></Blobs></EnumerationResults>")
            } else if t.starts_with("/file/?") {
                reply("<EnumerationResults><Shares><Share><Name>raw</Name></Share><Share><Name>docs</Name></Share></Shares></EnumerationResults>")
            } else if t.starts_with("/file/raw/logs?") || t.starts_with("/file/docs?") {
                reply("<EnumerationResults><Entries></Entries></EnumerationResults>")
            } else if t.starts_with("/file/raw?") {
                reply("<EnumerationResults><Entries><Directory><Name>logs</Name></Directory></Entries></EnumerationResults>")
            } else {
                MockResponse { status: 404, headers: vec![], body: b"<Error><Message>nope</Message></Error>".to_vec() }
            }
        })
        .await;
        let blob = format!("{}/blob", server.endpoint);
        let file = format!("{}/file", server.endpoint);
        let c = config(&[
            ("CUBEJS_DB_TYPE", "azurestorage"),
            ("CUBEJS_DB_USER", "acct"),
            ("CUBEJS_DB_PASS", KEY),
            ("CUBEJS_DB_AZURE_BLOB_ENDPOINT", &blob),
            ("CUBEJS_DB_AZURE_FILE_ENDPOINT", &file),
        ])
        .unwrap();
        let driver = AzureStorageDriver::new(c).unwrap();
        driver.test_connection().await.unwrap();
        let tree = driver.tables_schema().await.unwrap();
        let schemas: Vec<&String> = tree.keys().collect();
        assert_eq!(schemas, ["docs", "raw", "raw (share)"]);
        let raw = &tree["raw"];
        assert_eq!(raw["das/"].iter().map(|c| (c.name.as_str(), c.type_.as_str())).collect::<Vec<_>>(), [("a.sgy", "file, 10 bytes")]);
        assert_eq!(raw["readme.txt"][0].type_, "file, 3 bytes");
        assert!(tree["raw (share)"].contains_key("logs/"));
        // Every request was signed with the account's key.
        let requests = server.requests();
        assert!(requests.iter().all(|r| r.header("authorization").is_some_and(|a| a.starts_with("SharedKey acct:"))));
        assert!(driver.query("SELECT 1", &[], &QueryOptions::default()).await.is_err());
    }

    #[tokio::test]
    async fn follows_a_page_that_stops_short() {
        let server = MockServer::start(|req| {
            let t = req.target.as_str();
            if t.contains("marker=M1") {
                reply("<EnumerationResults><Blobs><BlobPrefix><Name>metadata/</Name></BlobPrefix></Blobs><NextMarker /></EnumerationResults>")
            } else {
                reply("<EnumerationResults><Blobs><BlobPrefix><Name>h5/</Name></BlobPrefix></Blobs><NextMarker>M1</NextMarker></EnumerationResults>")
            }
        })
        .await;
        let c = config(&[
            ("CUBEJS_DB_TYPE", "azurestorage"),
            ("CUBEJS_DB_USER", "acct"),
            ("CUBEJS_DB_AZURE_SAS_TOKEN", "sv=1&sig=x"),
            ("CUBEJS_DB_AZURE_BLOB_ENDPOINT", &server.endpoint),
        ])
        .unwrap();
        let driver = AzureStorageDriver::new(c).unwrap();
        let names: Vec<String> = driver.blobs("raw", "", 1000).await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["h5/", "metadata/"]);
    }

    #[tokio::test]
    async fn a_failure_says_what_the_service_answered() {
        let server = MockServer::start(|_| MockResponse {
            status: 403,
            headers: vec![],
            body: b"<Error><Code>AuthenticationFailed</Code><Message>Server failed to authenticate the request</Message></Error>".to_vec(),
        })
        .await;
        let c = config(&[
            ("CUBEJS_DB_TYPE", "azurestorage"),
            ("CUBEJS_DB_USER", "acct"),
            ("CUBEJS_DB_AZURE_SAS_TOKEN", "sv=1&sig=x"),
            ("CUBEJS_DB_AZURE_BLOB_ENDPOINT", &server.endpoint),
            ("CUBEJS_DB_AZURE_FILE_ENDPOINT", &server.endpoint),
        ])
        .unwrap();
        let err = AzureStorageDriver::new(c).unwrap().test_connection().await.unwrap_err().to_string();
        assert!(err.contains("failed to authenticate"), "{err}");
        // The SAS goes in the query, not in a header.
        assert!(server.requests().iter().all(|r| r.target.contains("sig=x") && r.header("authorization").is_none()));
    }

    #[tokio::test]
    async fn a_missing_file_is_the_querys_mistake() {
        let server = MockServer::start(|_| MockResponse {
            status: 404,
            headers: vec![],
            body: b"<Error><Code>BlobNotFound</Code><Message>The specified blob does not exist.</Message></Error>".to_vec(),
        })
        .await;
        let c = config(&[
            ("CUBEJS_DB_TYPE", "azurestorage"),
            ("CUBEJS_DB_USER", "acct"),
            ("CUBEJS_DB_AZURE_SAS_TOKEN", "sv=1&sig=x"),
            ("CUBEJS_DB_AZURE_BLOB_ENDPOINT", &server.endpoint),
            ("CUBEJS_DB_AZURE_FILE_ENDPOINT", &server.endpoint),
        ])
        .unwrap();
        let driver = AzureStorageDriver::new(c).unwrap();
        let err = BlobRange::open(driver.api.clone(), "curated", "GEO").await.err().expect("no such file");
        assert!(matches!(err, DriverError::Query(_)), "{err:?}");
        let text = err.to_string();
        assert!(text.contains("curated/GEO: no such file") && text.contains("blob_ls('curated'"), "{text}");
    }

    #[tokio::test]
    async fn a_blob_is_downloaded_in_ranges() {
        // The server answers the range asked, as Azure does.
        let content: Vec<u8> = (0u8..10).collect();
        let body = content.clone();
        let server = MockServer::start(move |req| {
            let range = req.header("x-ms-range").unwrap_or("bytes=0-9").trim_start_matches("bytes=").to_string();
            let (from, to) = range.split_once('-').unwrap();
            let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse::<usize>().unwrap().min(9));
            MockResponse {
                status: 206,
                headers: vec![("Content-Range".to_string(), format!("bytes {from}-{to}/10"))],
                body: body[from..=to].to_vec(),
            }
        })
        .await;
        let c = config(&[
            ("CUBEJS_DB_TYPE", "azurestorage"),
            ("CUBEJS_DB_USER", "acct"),
            ("CUBEJS_DB_AZURE_SAS_TOKEN", "sv=1&sig=x"),
            ("CUBEJS_DB_AZURE_BLOB_ENDPOINT", &server.endpoint),
            ("CUBEJS_DB_AZURE_FILE_ENDPOINT", &server.endpoint),
        ])
        .unwrap();
        let driver = AzureStorageDriver::new(c).unwrap();
        let dir = std::env::temp_dir().join(format!("azure-download-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("a.h5");
        assert_eq!(driver.download_to("raw", "day/a.h5", &dest).await.unwrap(), 10);
        assert_eq!(std::fs::read(&dest).unwrap(), content);
        assert!(server.requests().iter().all(|r| r.target.contains("/raw/day/a.h5")), "{:?}", server.requests().iter().map(|r| r.target.clone()).collect::<Vec<_>>());
        std::fs::remove_dir_all(&dir).unwrap();
    }

}
