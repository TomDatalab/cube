//! Oracle NetSuite (`CUBEJS_DB_TYPE=netsuite`): records read with SuiteQL
//! over the REST query service, each into one NDJSON file, a table of the
//! `netsuite` schema, through [`super::FilesDriver`].
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_NETSUITE_ACCOUNT` | | the account id (`1234567`, a sandbox `1234567_SB1`) |
//! | `CUBEJS_DB_NETSUITE_CONSUMER_KEY` / `_CONSUMER_SECRET` | | the integration record's |
//! | `CUBEJS_DB_NETSUITE_TOKEN_ID` / `_TOKEN_SECRET` | | the access token's (token-based authentication) |
//! | `CUBEJS_DB_NETSUITE_TABLES` | | comma-separated SuiteQL tables (`customer,transaction,item`) |
//! | `CUBEJS_DB_NETSUITE_MAX_ROWS` | `100000` | rows read per table |
//! | `CUBEJS_DB_NETSUITE_REFRESH_MINUTES` | `60` | how often they are read again |
//! | `CUBEJS_DB_NETSUITE_API_URL` | `https://<account>.suitetalk.api.netsuite.com` | |
//!
//! Each request is signed with OAuth 1.0a (HMAC-SHA256), as token-based
//! authentication asks. `SELECT * FROM <table>` in pages of 1000.

use async_trait::async_trait;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;

use super::odata::{flat_row, period, positive};
use super::{hash, reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const PAGE: usize = 1000;

#[derive(Clone)]
pub struct NetSuiteConfig {
    pub account: String,
    pub consumer_key: String,
    pub consumer_secret: String,
    pub token_id: String,
    pub token_secret: String,
    pub tables: Vec<String>,
    pub max_rows: usize,
    pub refresh_minutes: u64,
    pub api_url: String,
}

impl std::fmt::Debug for NetSuiteConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetSuiteConfig").field("account", &self.account).field("tables", &self.tables).finish_non_exhaustive()
    }
}

impl NetSuiteConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let needed = |var: &str| -> Result<String> { read(var)?.ok_or_else(|| DriverError::Config(format!("NetSuite needs {var}"))) };
        let account = needed("CUBEJS_DB_NETSUITE_ACCOUNT")?;
        if !account.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err(DriverError::Config(format!("{account} is not a NetSuite account id")));
        }
        let tables: Vec<String> = needed("CUBEJS_DB_NETSUITE_TABLES")?
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if let Some(bad) = tables.iter().find(|t| !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
            return Err(DriverError::Config(format!("{bad} is not a SuiteQL table name")));
        }
        let host = account.to_ascii_lowercase().replace('_', "-");
        Ok(Self {
            api_url: read("CUBEJS_DB_NETSUITE_API_URL")?
                .unwrap_or_else(|| format!("https://{host}.suitetalk.api.netsuite.com"))
                .trim_end_matches('/')
                .to_string(),
            consumer_key: needed("CUBEJS_DB_NETSUITE_CONSUMER_KEY")?,
            consumer_secret: needed("CUBEJS_DB_NETSUITE_CONSUMER_SECRET")?,
            token_id: needed("CUBEJS_DB_NETSUITE_TOKEN_ID")?,
            token_secret: needed("CUBEJS_DB_NETSUITE_TOKEN_SECRET")?,
            max_rows: positive(&read, "CUBEJS_DB_NETSUITE_MAX_ROWS", 100_000)? as usize,
            refresh_minutes: positive(&read, "CUBEJS_DB_NETSUITE_REFRESH_MINUTES", 60)?,
            account,
            tables,
        })
    }
}

/// RFC 3986 percent-encoding (only unreserved characters stay).
pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The OAuth 1.0a `Authorization` header of `method url?query`.
pub fn oauth_header(config: &NetSuiteConfig, method: &str, url: &str, query: &[(&str, String)], timestamp: u64, nonce: &str) -> Result<String> {
    let oauth = [
        ("oauth_consumer_key", config.consumer_key.clone()),
        ("oauth_nonce", nonce.to_string()),
        ("oauth_signature_method", "HMAC-SHA256".to_string()),
        ("oauth_timestamp", timestamp.to_string()),
        ("oauth_token", config.token_id.clone()),
        ("oauth_version", "1.0".to_string()),
    ];
    let mut params: Vec<(String, String)> =
        oauth.iter().chain(query.iter()).map(|(k, v)| (encode(k), encode(v))).collect();
    params.sort();
    let joined = params.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
    let base = format!("{method}&{}&{}", encode(url), encode(&joined));
    let key = format!("{}&{}", encode(&config.consumer_secret), encode(&config.token_secret));
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).map_err(|e| DriverError::Config(e.to_string()))?;
    mac.update(base.as_bytes());
    let signature = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    let realm = config.account.to_ascii_uppercase().replace('-', "_");
    let fields = oauth.iter().map(|(k, v)| format!("{k}=\"{}\"", encode(v))).collect::<Vec<_>>().join(", ");
    Ok(format!("OAuth realm=\"{realm}\", {fields}, oauth_signature=\"{}\"", encode(&signature)))
}

pub struct NetSuiteRemote {
    config: NetSuiteConfig,
    http: reqwest::Client,
}

impl NetSuiteRemote {
    pub fn new(config: NetSuiteConfig) -> Self {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(300)).build().unwrap_or_default();
        Self { config, http }
    }

    fn error(message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "netsuite".to_string(), message: format!("NetSuite: {message}") }
    }

    async fn page(&self, table: &str, offset: usize, limit: usize) -> Result<Value> {
        let url = format!("{}/services/rest/query/v1/suiteql", self.config.api_url);
        let query = [("limit", limit.to_string()), ("offset", offset.to_string())];
        let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let nonce: String = hash(&format!("{timestamp}{table}{offset}{:?}", std::time::Instant::now()))[..20].to_string();
        let auth = oauth_header(&self.config, "POST", &url, &query, timestamp, &nonce)?;
        let response = self
            .http
            .post(&url)
            .query(&query)
            .header("Authorization", auth)
            .header("Prefer", "transient")
            .json(&json!({ "q": format!("SELECT * FROM {table}") }))
            .send()
            .await
            .map_err(|e| Self::error(e.without_url()))?;
        let status = response.status();
        let body = response.text().await.map_err(Self::error)?;
        if !status.is_success() {
            let message = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| {
                    v.pointer("/o:errorDetails/0/detail").or_else(|| v.get("title")).and_then(Value::as_str).map(str::to_string)
                })
                .unwrap_or_else(|| body.chars().take(300).collect());
            return Err(Self::error(format!("{table} ({}) {message}", status.as_u16())));
        }
        serde_json::from_str(&body).map_err(|_| Self::error(format!("{table}: the answer is not JSON")))
    }
}

#[async_trait]
impl Remote for NetSuiteRemote {
    fn label(&self) -> &'static str {
        "NetSuite"
    }

    fn identity(&self) -> String {
        format!(
            "netsuite\0{}\0{}\0{}\0{}",
            self.config.api_url,
            self.config.account,
            self.config.tables.join(","),
            hash(&format!("{}{}{}{}", self.config.consumer_key, self.config.consumer_secret, self.config.token_id, self.config.token_secret))
        )
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        self.page(&self.config.tables[0], 0, 1).await?;
        Ok(self
            .config
            .tables
            .iter()
            .map(|t| RemoteFile { path: format!("{t}.ndjson"), size: None, modified: Some(period(self.config.refresh_minutes)), handle: t.clone() })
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
            if !page.get("hasMore").and_then(Value::as_bool).unwrap_or(false) || items.is_empty() || offset >= self.config.max_rows {
                return Ok(lines.into_bytes());
            }
        }
    }
}
