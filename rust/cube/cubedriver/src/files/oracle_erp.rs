//! Oracle Fusion Cloud ERP (`CUBEJS_DB_TYPE=oracle_erp`): REST resources of
//! the Fusion applications (invoices, suppliers, journals…), each read page
//! by page into one NDJSON file, a table of the `oracle_erp` schema, through
//! [`super::FilesDriver`].
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_ORACLE_ERP_URL` | | the pod (`https://<pod>.fa.<dc>.oraclecloud.com`) |
//! | `CUBEJS_DB_USER` / `CUBEJS_DB_PASS` | | a user with the resources' read privileges (basic authentication) |
//! | `CUBEJS_DB_ORACLE_ERP_RESOURCES` | | comma-separated resource paths (`fscmRestApi/resources/11.13.18.05/invoices`); a bare name (`invoices`) is under `fscmRestApi/resources/latest` |
//! | `CUBEJS_DB_ORACLE_ERP_MAX_ROWS` | `100000` | rows read per resource |
//! | `CUBEJS_DB_ORACLE_ERP_REFRESH_MINUTES` | `60` | how often they are read again |
//!
//! Pages of 500 (`limit`, `offset`, `onlyData=true`) until `hasMore` is
//! false; rows keep their scalar fields.

use async_trait::async_trait;
use serde_json::Value;

use super::odata::{flat_row, period, positive};
use super::{hash, reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const PAGE: usize = 500;

#[derive(Clone)]
pub struct OracleErpConfig {
    pub url: String,
    pub user: String,
    pub password: String,
    pub resources: Vec<String>,
    pub max_rows: usize,
    pub refresh_minutes: u64,
}

impl std::fmt::Debug for OracleErpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OracleErpConfig").field("url", &self.url).field("user", &self.user).field("resources", &self.resources).finish_non_exhaustive()
    }
}

/// A resource path: as given, or a bare name under `fscmRestApi/resources/latest`.
pub fn resource_path(text: &str) -> String {
    let t = text.trim().trim_matches('/');
    if t.contains('/') {
        t.to_string()
    } else {
        format!("fscmRestApi/resources/latest/{t}")
    }
}

impl OracleErpConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let url = read("CUBEJS_DB_ORACLE_ERP_URL")?
            .ok_or_else(|| DriverError::Config("Oracle ERP needs CUBEJS_DB_ORACLE_ERP_URL (https://<pod>.fa.<dc>.oraclecloud.com)".to_string()))?
            .trim_end_matches('/')
            .to_string();
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return Err(DriverError::Config(format!("{url} is not an http(s) URL")));
        }
        let user = driver.data_source.user.clone().filter(|u| !u.is_empty()).ok_or_else(|| DriverError::Config("Oracle ERP needs CUBEJS_DB_USER".to_string()))?;
        let resources: Vec<String> = read("CUBEJS_DB_ORACLE_ERP_RESOURCES")?
            .map(|v| v.split(',').map(resource_path).filter(|s| !s.ends_with('/')).collect())
            .unwrap_or_default();
        if resources.is_empty() {
            return Err(DriverError::Config("Oracle ERP needs CUBEJS_DB_ORACLE_ERP_RESOURCES (invoices, suppliers, …)".to_string()));
        }
        Ok(Self {
            url,
            user,
            password: driver.data_source.password.clone().unwrap_or_default(),
            resources,
            max_rows: positive(&read, "CUBEJS_DB_ORACLE_ERP_MAX_ROWS", 100_000)? as usize,
            refresh_minutes: positive(&read, "CUBEJS_DB_ORACLE_ERP_REFRESH_MINUTES", 60)?,
        })
    }
}

pub struct OracleErpRemote {
    config: OracleErpConfig,
    http: reqwest::Client,
}

impl OracleErpRemote {
    pub fn new(config: OracleErpConfig) -> Self {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(300)).build().unwrap_or_default();
        Self { config, http }
    }

    fn error(message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "oracle_erp".to_string(), message: format!("Oracle ERP: {message}") }
    }

    async fn page(&self, resource: &str, offset: usize, limit: usize) -> Result<Value> {
        let response = self
            .http
            .get(format!("{}/{resource}", self.config.url))
            .query(&[("limit", limit.to_string()), ("offset", offset.to_string()), ("onlyData", "true".to_string())])
            .header("Accept", "application/json")
            .basic_auth(&self.config.user, Some(&self.config.password))
            .send()
            .await
            .map_err(|e| Self::error(e.without_url()))?;
        let status = response.status();
        let body = response.text().await.map_err(Self::error)?;
        if !status.is_success() {
            let message = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v.get("title").or_else(|| v.get("detail")).and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| body.chars().take(300).collect());
            return Err(Self::error(format!("{resource} ({}) {message}", status.as_u16())));
        }
        serde_json::from_str(&body).map_err(|_| Self::error(format!("{resource}: the answer is not JSON")))
    }
}

#[async_trait]
impl Remote for OracleErpRemote {
    fn label(&self) -> &'static str {
        "Oracle ERP"
    }

    fn identity(&self) -> String {
        format!("oracle_erp\0{}\0{}\0{}\0{}", self.config.url, self.config.user, self.config.resources.join(","), hash(&self.config.password))
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        // The first resource answers: the credentials work.
        self.page(&self.config.resources[0], 0, 1).await?;
        Ok(self
            .config
            .resources
            .iter()
            .map(|r| RemoteFile {
                path: format!("{}.ndjson", r.rsplit('/').next().unwrap_or(r)),
                size: None,
                modified: Some(period(self.config.refresh_minutes)),
                handle: r.clone(),
            })
            .collect())
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        let mut lines = String::new();
        let mut offset = 0usize;
        loop {
            let limit = PAGE.min(self.config.max_rows - offset);
            let page = self.page(&file.handle, offset, limit).await?;
            let items = page.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
            for item in &items {
                lines.push_str(&flat_row(item).to_string());
                lines.push('\n');
            }
            offset += items.len();
            let more = page.get("hasMore").and_then(Value::as_bool).unwrap_or(false);
            if !more || items.is_empty() || offset >= self.config.max_rows {
                return Ok(lines.into_bytes());
            }
        }
    }
}
