//! Kaggle (`CUBEJS_DB_TYPE=kaggle`): the files of Kaggle datasets, each a
//! table of the `kaggle` schema, read by [`super::FilesDriver`].
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_KAGGLE_USERNAME` | | the account (kaggle.json's `username`) |
//! | `CUBEJS_DB_KAGGLE_KEY` | | its API key (kaggle.json's `key`) |
//! | `CUBEJS_DB_KAGGLE_DATASETS` | | comma-separated `owner/dataset` (or their URLs) |
//! | `CUBEJS_DB_KAGGLE_API_URL` | `https://www.kaggle.com/api/v1` | |
//!
//! A dataset's files are listed with `datasets/list/<owner>/<dataset>` and
//! downloaded with `datasets/download/<owner>/<dataset>/<file>`; a file
//! Kaggle sends zipped is unzipped. Tables are named `<dataset>_<file>`.

use async_trait::async_trait;
use base64::Engine;
use serde_json::Value;

use super::{hash, reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const API_URL: &str = "https://www.kaggle.com/api/v1";

#[derive(Clone)]
pub struct KaggleConfig {
    pub username: String,
    pub key: String,
    /// `owner/dataset`.
    pub datasets: Vec<String>,
    pub api_url: String,
}

impl std::fmt::Debug for KaggleConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KaggleConfig").field("username", &self.username).field("datasets", &self.datasets).finish_non_exhaustive()
    }
}

/// `owner/dataset` from itself or a dataset URL.
pub fn dataset_ref(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/');
    let rest = text.split_once("/datasets/").map_or(text, |(_, r)| r);
    let mut parts = rest.split(['/', '?', '#']).filter(|p| !p.is_empty());
    let (owner, dataset) = (parts.next()?, parts.next()?);
    let ok = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    (ok(owner) && ok(dataset)).then(|| format!("{owner}/{dataset}"))
}

impl KaggleConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let needed = |var: &str, what: &str| -> Result<String> {
            read(var)?.ok_or_else(|| DriverError::Config(format!("Kaggle needs {var} ({what})")))
        };
        let username = needed("CUBEJS_DB_KAGGLE_USERNAME", "kaggle.json's username")?;
        let key = needed("CUBEJS_DB_KAGGLE_KEY", "kaggle.json's key")?;
        let raw = needed("CUBEJS_DB_KAGGLE_DATASETS", "owner/dataset, comma-separated")?;
        let mut datasets = Vec::new();
        for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            datasets.push(dataset_ref(item).ok_or_else(|| DriverError::Config(format!("{item} is not a Kaggle dataset (owner/dataset)")))?);
        }
        Ok(Self {
            username,
            key,
            datasets,
            api_url: read("CUBEJS_DB_KAGGLE_API_URL")?.unwrap_or_else(|| API_URL.to_string()).trim_end_matches('/').to_string(),
        })
    }
}

pub struct KaggleRemote {
    config: KaggleConfig,
    http: reqwest::Client,
}

impl KaggleRemote {
    pub fn new(config: KaggleConfig) -> Self {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(300)).build().unwrap_or_default();
        Self { config, http }
    }

    fn error(message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "kaggle".to_string(), message: format!("Kaggle: {message}") }
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<reqwest::Response> {
        let auth = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", self.config.username, self.config.key));
        let response = self
            .http
            .get(format!("{}/{path}", self.config.api_url))
            .query(query)
            .header("Authorization", format!("Basic {auth}"))
            .send()
            .await
            .map_err(|e| Self::error(e.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let message = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_string))
                .unwrap_or_else(|| body.chars().take(300).collect());
            return Err(Self::error(format!("{path} ({}) {message}", status.as_u16())));
        }
        Ok(response)
    }
}

/// The first file of a zip, when `bytes` is one and `name` is not.
fn unzipped(bytes: Vec<u8>, name: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    let zip_name = name.to_ascii_lowercase().ends_with(".zip") || name.to_ascii_lowercase().ends_with(".xlsx");
    if zip_name || !bytes.starts_with(b"PK\x03\x04") {
        return Ok(bytes);
    }
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| Kaggle::error(format!("{name}: {e}")))?;
    let mut first = archive.by_index(0).map_err(|e| Kaggle::error(format!("{name}: {e}")))?;
    let mut out = Vec::new();
    first.read_to_end(&mut out).map_err(|e| Kaggle::error(format!("{name}: {e}")))?;
    Ok(out)
}

type Kaggle = KaggleRemote;

#[async_trait]
impl Remote for KaggleRemote {
    fn label(&self) -> &'static str {
        "Kaggle"
    }

    fn identity(&self) -> String {
        format!("kaggle\0{}\0{}\0{}\0{}", self.config.api_url, self.config.username, self.config.datasets.join(","), hash(&self.config.key))
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        let mut out = Vec::new();
        for dataset in &self.config.datasets {
            let mut page: Option<String> = None;
            loop {
                let mut query = vec![];
                if let Some(token) = &page {
                    query.push(("pageToken", token.as_str()));
                }
                let answer: Value = self
                    .get(&format!("datasets/list/{dataset}"), &query)
                    .await?
                    .json()
                    .await
                    .map_err(Self::error)?;
                let name = dataset.split('/').nth(1).unwrap_or(dataset);
                for f in answer["datasetFiles"].as_array().cloned().unwrap_or_default() {
                    let Some(file) = f["name"].as_str() else { continue };
                    out.push(RemoteFile {
                        path: format!("{name}/{file}"),
                        size: f["totalBytes"].as_u64(),
                        modified: f["creationDate"].as_str().map(str::to_string),
                        handle: format!("{dataset}\t{file}"),
                    });
                }
                match answer["nextPageToken"].as_str() {
                    Some(t) if !t.is_empty() => page = Some(t.to_string()),
                    _ => break,
                }
            }
        }
        Ok(out)
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        let (dataset, name) = file.handle.split_once('\t').unwrap_or(("", &file.handle));
        let encoded: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect::<String>().replace('+', "%20");
        let bytes = self.get(&format!("datasets/download/{dataset}/{encoded}"), &[]).await?.bytes().await.map_err(Self::error)?.to_vec();
        unzipped(bytes, name)
    }
}
