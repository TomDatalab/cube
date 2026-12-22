//! Salesforce (`CUBEJS_DB_TYPE=salesforce`): objects read with SOQL over
//! the REST API, each into one NDJSON file, a table of the `salesforce`
//! schema, through [`super::FilesDriver`].
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_SALESFORCE_URL` | | the org's My Domain URL (`https://acme.my.salesforce.com`) |
//! | `CUBEJS_DB_SALESFORCE_CLIENT_ID` / `_CLIENT_SECRET` | | the Connected App's consumer key and secret |
//! | `CUBEJS_DB_SALESFORCE_OBJECTS` | | comma-separated API names (`Account,Contact,Invoice__c`) |
//! | `CUBEJS_DB_SALESFORCE_MAX_ROWS` | `100000` | rows read per object |
//! | `CUBEJS_DB_SALESFORCE_REFRESH_MINUTES` | `60` | how often they are read again |
//! | `CUBEJS_DB_SALESFORCE_API_VERSION` | `v62.0` | |
//!
//! Login is the OAuth 2.0 client credentials flow: the Connected App has it
//! enabled and a "Run As" user, whose access is what the connector reads.
//! SOQL has no `SELECT *`: each object's describe gives its fields, every
//! one read except the compound `address`/`location` (their parts are
//! fields of their own); `nextRecordsUrl` pages until `done`.

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Mutex;

use super::odata::{flat_row, period, positive};
use super::{hash, reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DEFAULT_API_VERSION: &str = "v62.0";

#[derive(Clone)]
pub struct SalesforceConfig {
    pub url: String,
    pub client_id: String,
    pub client_secret: String,
    pub objects: Vec<String>,
    pub max_rows: usize,
    pub refresh_minutes: u64,
    pub api_version: String,
}

impl std::fmt::Debug for SalesforceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SalesforceConfig").field("url", &self.url).field("objects", &self.objects).finish_non_exhaustive()
    }
}

/// An object or field API name (`Account`, `Invoice__c`, `ns__Thing__c`).
pub fn is_api_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl SalesforceConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let needed = |var: &str| -> Result<String> {
            read(var)?.filter(|v| !v.trim().is_empty()).ok_or_else(|| DriverError::Config(format!("Salesforce needs {var}")))
        };
        let url = needed("CUBEJS_DB_SALESFORCE_URL")?.trim().trim_end_matches('/').to_string();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(DriverError::Config(format!("{url} is not an http(s) URL")));
        }
        let objects: Vec<String> = needed("CUBEJS_DB_SALESFORCE_OBJECTS")?
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if objects.is_empty() {
            return Err(DriverError::Config("Salesforce needs CUBEJS_DB_SALESFORCE_OBJECTS".into()));
        }
        if let Some(bad) = objects.iter().find(|t| !is_api_name(t)) {
            return Err(DriverError::Config(format!("{bad} is not a Salesforce object name")));
        }
        let api_version = read("CUBEJS_DB_SALESFORCE_API_VERSION")?
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(|v| if v.starts_with('v') { v } else { format!("v{v}") })
            .unwrap_or_else(|| DEFAULT_API_VERSION.to_string());
        if !api_version[1..].chars().all(|c| c.is_ascii_digit() || c == '.') || api_version.len() < 2 {
            return Err(DriverError::Config(format!("{api_version} is not a Salesforce API version (v62.0)")));
        }
        Ok(Self {
            url,
            client_id: needed("CUBEJS_DB_SALESFORCE_CLIENT_ID")?.trim().to_string(),
            client_secret: needed("CUBEJS_DB_SALESFORCE_CLIENT_SECRET")?.trim().to_string(),
            max_rows: positive(&read, "CUBEJS_DB_SALESFORCE_MAX_ROWS", 100_000)? as usize,
            refresh_minutes: positive(&read, "CUBEJS_DB_SALESFORCE_REFRESH_MINUTES", 60)?,
            objects,
            api_version,
        })
    }
}

/// The fields a describe answer lists that SOQL reads one by one.
pub fn fields_of(describe: &Value) -> Vec<String> {
    describe
        .get("fields")
        .and_then(Value::as_array)
        .map(|fields| {
            fields
                .iter()
                .filter(|f| !matches!(f.get("type").and_then(Value::as_str), Some("address" | "location")))
                .filter_map(|f| f.get("name").and_then(Value::as_str))
                .filter(|n| is_api_name(n))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Salesforce's error text: `[{"message", "errorCode"}]` or OAuth's `error_description`.
pub fn error_text(body: &str) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok();
    parsed
        .as_ref()
        .and_then(|v| {
            v.pointer("/0/message")
                .or_else(|| v.get("error_description"))
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.chars().take(300).collect())
}

#[derive(Clone)]
struct Token {
    access: String,
    instance: String,
}

pub struct SalesforceRemote {
    config: SalesforceConfig,
    http: reqwest::Client,
    token: Mutex<Option<Token>>,
}

impl SalesforceRemote {
    pub fn new(config: SalesforceConfig) -> Self {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(300)).build().unwrap_or_default();
        Self { config, http, token: Mutex::new(None) }
    }

    fn error(message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "salesforce".to_string(), message: format!("Salesforce: {message}") }
    }

    async fn token(&self, fresh: bool) -> Result<Token> {
        let mut kept = self.token.lock().await;
        if !fresh {
            if let Some(t) = kept.as_ref() {
                return Ok(t.clone());
            }
        }
        let response = self
            .http
            .post(format!("{}/services/oauth2/token", self.config.url))
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", self.config.client_id.as_str()),
                ("client_secret", self.config.client_secret.as_str()),
            ])
            .send()
            .await
            .map_err(|e| Self::error(e.without_url()))?;
        let status = response.status();
        let body = response.text().await.map_err(Self::error)?;
        if !status.is_success() {
            return Err(Self::error(format!("login ({}) {}", status.as_u16(), error_text(&body))));
        }
        let answer: Value = serde_json::from_str(&body).map_err(|_| Self::error("login: the answer is not JSON"))?;
        let access = answer.get("access_token").and_then(Value::as_str).ok_or_else(|| Self::error("login: no access_token"))?;
        let instance = answer
            .get("instance_url")
            .and_then(Value::as_str)
            .map(|u| u.trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| self.config.url.clone());
        let token = Token { access: access.to_string(), instance };
        *kept = Some(token.clone());
        Ok(token)
    }

    /// GET `path` (under the instance, or a full `/services/...` path) as
    /// JSON, logging in again once when the token expired.
    async fn get(&self, what: &str, path: &str, query: &[(&str, String)]) -> Result<Value> {
        let mut fresh = false;
        loop {
            let token = self.token(fresh).await?;
            let response = self
                .http
                .get(format!("{}{path}", token.instance))
                .query(query)
                .bearer_auth(&token.access)
                .send()
                .await
                .map_err(|e| Self::error(e.without_url()))?;
            let status = response.status();
            let body = response.text().await.map_err(Self::error)?;
            if status.as_u16() == 401 && !fresh {
                fresh = true;
                continue;
            }
            if !status.is_success() {
                return Err(Self::error(format!("{what} ({}) {}", status.as_u16(), error_text(&body))));
            }
            return serde_json::from_str(&body).map_err(|_| Self::error(format!("{what}: the answer is not JSON")));
        }
    }

    fn data(&self) -> String {
        format!("/services/data/{}", self.config.api_version)
    }

    async fn fields(&self, object: &str) -> Result<Vec<String>> {
        let describe = self.get(object, &format!("{}/sobjects/{object}/describe", self.data()), &[]).await?;
        let fields = fields_of(&describe);
        if fields.is_empty() {
            return Err(Self::error(format!("{object}: no fields can be read")));
        }
        Ok(fields)
    }
}

#[async_trait]
impl Remote for SalesforceRemote {
    fn label(&self) -> &'static str {
        "Salesforce"
    }

    fn identity(&self) -> String {
        format!(
            "salesforce\0{}\0{}\0{}\0{}",
            self.config.url,
            self.config.api_version,
            self.config.objects.join(","),
            hash(&format!("{}{}", self.config.client_id, self.config.client_secret))
        )
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        // Logs in, so a wrong credential fails the connection test.
        self.token(false).await?;
        Ok(self
            .config
            .objects
            .iter()
            .map(|o| RemoteFile { path: format!("{o}.ndjson"), size: None, modified: Some(period(self.config.refresh_minutes)), handle: o.clone() })
            .collect())
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        let object = &file.handle;
        let fields = self.fields(object).await?;
        let soql = format!("SELECT {} FROM {object} LIMIT {}", fields.join(","), self.config.max_rows);
        let mut page = self.get(object, &format!("{}/query", self.data()), &[("q", soql)]).await?;
        let mut lines = String::new();
        let mut rows = 0usize;
        loop {
            for record in page.get("records").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
                if rows >= self.config.max_rows {
                    break;
                }
                lines.push_str(&flat_row(record).to_string());
                lines.push('\n');
                rows += 1;
            }
            let next = page.get("nextRecordsUrl").and_then(Value::as_str).map(str::to_string);
            match next {
                Some(next) if rows < self.config.max_rows && !page.get("done").and_then(Value::as_bool).unwrap_or(true) => {
                    if !next.starts_with("/services/") {
                        return Err(Self::error(format!("{object}: unexpected next page {next}")));
                    }
                    page = self.get(object, &next, &[]).await?;
                }
                _ => return Ok(lines.into_bytes()),
            }
        }
    }
}
