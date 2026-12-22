//! Hugging Face (`CUBEJS_DB_TYPE=huggingface`): datasets of the Hugging
//! Face Hub, each config and split a table of the `huggingface` schema
//! (`<dataset>_<config>_<split>`), from the Parquet files the Hub's
//! dataset viewer makes of every dataset, read by [`super::FilesDriver`]
//! with [`super::Layout::Folders`].
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_HF_DATASETS` | | comma-separated `owner/dataset` (or their URLs) |
//! | `CUBEJS_DB_HF_TOKEN` | | an access token, for private or gated datasets |
//! | `CUBEJS_DB_HF_API_URL` | `https://datasets-server.huggingface.co` | |
//!
//! The files are listed with `GET /parquet?dataset=<owner/dataset>`. A
//! large dataset's shards count against `CUBEJS_FILES_MAX_MB` each.

use async_trait::async_trait;
use serde_json::Value;

use super::{hash, reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const API_URL: &str = "https://datasets-server.huggingface.co";

#[derive(Clone)]
pub struct HfConfig {
    pub datasets: Vec<String>,
    pub token: Option<String>,
    pub api_url: String,
}

impl std::fmt::Debug for HfConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HfConfig").field("datasets", &self.datasets).field("api_url", &self.api_url).finish_non_exhaustive()
    }
}

/// `owner/dataset` (or a bare `dataset`) from itself or its Hub URL.
pub fn dataset_ref(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/');
    let rest = text.split_once("/datasets/").map_or(text, |(_, r)| r);
    let parts: Vec<&str> = rest.split(['?', '#']).next()?.split('/').filter(|p| !p.is_empty()).collect();
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    match parts.as_slice() {
        [name] if ok(name) => Some(name.to_string()),
        [owner, name, ..] if ok(owner) && ok(name) => Some(format!("{owner}/{name}")),
        _ => None,
    }
}

impl HfConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let raw = read("CUBEJS_DB_HF_DATASETS")?
            .ok_or_else(|| DriverError::Config("Hugging Face needs CUBEJS_DB_HF_DATASETS (owner/dataset, comma-separated)".to_string()))?;
        let mut datasets = Vec::new();
        for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            datasets.push(dataset_ref(item).ok_or_else(|| DriverError::Config(format!("{item} is not a Hugging Face dataset (owner/dataset)")))?);
        }
        Ok(Self {
            datasets,
            token: read("CUBEJS_DB_HF_TOKEN")?,
            api_url: read("CUBEJS_DB_HF_API_URL")?.unwrap_or_else(|| API_URL.to_string()).trim_end_matches('/').to_string(),
        })
    }
}

pub struct HfRemote {
    config: HfConfig,
    http: reqwest::Client,
}

impl HfRemote {
    pub fn new(config: HfConfig) -> Self {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(600)).build().unwrap_or_default();
        Self { config, http }
    }

    fn error(message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "huggingface".to_string(), message: format!("Hugging Face: {message}") }
    }

    async fn get(&self, url: &str) -> Result<reqwest::Response> {
        let mut request = self.http.get(url);
        if let Some(token) = &self.config.token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(|e| Self::error(e.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let message = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_string))
                .unwrap_or_else(|| body.chars().take(300).collect());
            return Err(Self::error(format!("({}) {message}", status.as_u16())));
        }
        Ok(response)
    }
}

#[async_trait]
impl Remote for HfRemote {
    fn label(&self) -> &'static str {
        "Hugging Face"
    }

    fn identity(&self) -> String {
        format!("huggingface\0{}\0{}\0{}", self.config.api_url, self.config.datasets.join(","), hash(self.config.token.as_deref().unwrap_or("")))
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        let mut out = Vec::new();
        for dataset in &self.config.datasets {
            let url = format!("{}/parquet?dataset={}", self.config.api_url, url::form_urlencoded::byte_serialize(dataset.as_bytes()).collect::<String>());
            let answer: Value = self.get(&url).await?.json().await.map_err(Self::error)?;
            let name = dataset.rsplit('/').next().unwrap_or(dataset);
            for f in answer["parquet_files"].as_array().cloned().unwrap_or_default() {
                let (Some(config), Some(split), Some(file), Some(url)) =
                    (f["config"].as_str(), f["split"].as_str(), f["filename"].as_str(), f["url"].as_str())
                else {
                    continue;
                };
                out.push(RemoteFile {
                    path: format!("{name}/{config}/{split}/{file}"),
                    size: f["size"].as_u64(),
                    // The URL names the revision the shard comes from.
                    modified: Some(url.to_string()),
                    handle: url.to_string(),
                });
            }
        }
        Ok(out)
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        Ok(self.get(&file.handle).await?.bytes().await.map_err(Self::error)?.to_vec())
    }
}
