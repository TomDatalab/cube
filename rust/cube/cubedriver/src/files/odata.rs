//! SAP S/4HANA (`CUBEJS_DB_TYPE=sap_s4hana`) and SAP extractors
//! (`sap_extractors`): the entity sets of OData services (V2 or V4), each
//! read page by page into one NDJSON file, a table of the connector's
//! schema, through [`super::FilesDriver`].
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_SAP_URL` | | comma-separated service roots (`https://host/sap/opu/odata/sap/API_SALES_ORDER_SRV`) |
//! | `CUBEJS_DB_USER` / `CUBEJS_DB_PASS` | | a communication user (basic authentication) |
//! | `CUBEJS_DB_SAP_ENTITY_SETS` | every set of the service | comma-separated (`A_SalesOrder,A_SalesOrderItem`) |
//! | `CUBEJS_DB_SAP_CLIENT` | | the `sap-client` |
//! | `CUBEJS_DB_SAP_MAX_ROWS` | `100000` | rows read per entity set |
//! | `CUBEJS_DB_SAP_REFRESH_MINUTES` | `60` | how often the sets are read again |
//!
//! `sap_extractors` reads the ODP services an S/4HANA or BW system exposes
//! for its extractors (SEGW, "Redefine › ODP Extraction"): without a list,
//! the sets named `FactsOf…`, `AttrOf…` and `TextsOf…`. Each refresh reads
//! a set whole (no delta queue).
//!
//! Rows keep their scalar fields; V2's `/Date(ms)/` becomes an ISO
//! timestamp, `__metadata` and navigation links are left out.

use async_trait::async_trait;
use serde_json::{Map, Value};

use super::{hash, reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const PAGE: usize = 5000;
pub const DEFAULT_MAX_ROWS: usize = 100_000;
pub const DEFAULT_REFRESH_MINUTES: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    S4Hana,
    Extractors,
}

#[derive(Clone)]
pub struct ODataConfig {
    pub kind: Kind,
    pub services: Vec<String>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub entity_sets: Vec<String>,
    pub client: Option<String>,
    pub max_rows: usize,
    pub refresh_minutes: u64,
}

impl std::fmt::Debug for ODataConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ODataConfig")
            .field("kind", &self.kind)
            .field("services", &self.services)
            .field("user", &self.user)
            .field("entity_sets", &self.entity_sets)
            .finish_non_exhaustive()
    }
}

/// A positive number setting, or `default`.
pub(crate) fn positive(read: &impl Fn(&str) -> Result<Option<String>>, var: &str, default: u64) -> Result<u64> {
    match read(var)? {
        None => Ok(default),
        Some(v) => v
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| DriverError::Config(format!("{var} must be a positive whole number, not {v}"))),
    }
}

/// What changes once per refresh period: the files are read again then.
pub(crate) fn period(minutes: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    (now / (minutes.max(1) * 60)).to_string()
}

impl ODataConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource, kind: Kind) -> Result<Self> {
        let read = reader_of(driver, env);
        let label = label(kind);
        let services: Vec<String> = read("CUBEJS_DB_SAP_URL")?
            .ok_or_else(|| DriverError::Config(format!("{label} needs CUBEJS_DB_SAP_URL (the OData service roots)")))?
            .split(',')
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .collect();
        for s in &services {
            if !(s.starts_with("https://") || s.starts_with("http://")) {
                return Err(DriverError::Config(format!("{s} is not an http(s) URL")));
            }
        }
        Ok(Self {
            kind,
            services,
            user: driver.data_source.user.clone().filter(|u| !u.is_empty()),
            password: driver.data_source.password.clone(),
            entity_sets: read("CUBEJS_DB_SAP_ENTITY_SETS")?
                .map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
                .unwrap_or_default(),
            client: read("CUBEJS_DB_SAP_CLIENT")?,
            max_rows: positive(&read, "CUBEJS_DB_SAP_MAX_ROWS", DEFAULT_MAX_ROWS as u64)? as usize,
            refresh_minutes: positive(&read, "CUBEJS_DB_SAP_REFRESH_MINUTES", DEFAULT_REFRESH_MINUTES)?,
        })
    }
}

fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::S4Hana => "SAP S/4HANA",
        Kind::Extractors => "SAP extractors",
    }
}

/// `/Date(1700000000000)/` or `/Date(1700000000000+0060)/` as ISO.
fn v2_date(text: &str) -> Option<String> {
    let inner = text.strip_prefix("/Date(")?.strip_suffix(")/")?;
    let millis: i64 = inner.split(['+', '-']).next().filter(|s| !s.is_empty())?.parse().ok()?;
    let at = chrono::DateTime::from_timestamp_millis(millis)?;
    Some(at.format("%Y-%m-%dT%H:%M:%S%.3f").to_string())
}

/// A row with its scalar fields only (`__metadata`, navigation links,
/// nested objects and `@odata.*` annotations left out).
pub fn flat_row(row: &Value) -> Value {
    let mut out = Map::new();
    if let Some(fields) = row.as_object() {
        for (k, v) in fields {
            if k.starts_with("__") || k.starts_with('@') || k.contains("@odata.") {
                continue;
            }
            match v {
                Value::Object(_) | Value::Array(_) => continue,
                Value::String(s) => {
                    out.insert(k.clone(), Value::String(v2_date(s).unwrap_or_else(|| s.clone())));
                }
                other => {
                    out.insert(k.clone(), other.clone());
                }
            }
        }
    }
    Value::Object(out)
}

/// The rows of a page (V2 `d.results` or `d`, V4 `value`) and its next link.
pub fn page_of(answer: &Value) -> (Vec<Value>, Option<String>) {
    if let Some(d) = answer.get("d") {
        let rows = d.get("results").and_then(Value::as_array).cloned().or_else(|| d.as_array().cloned()).unwrap_or_default();
        let next = d.get("__next").and_then(Value::as_str).map(str::to_string);
        return (rows, next);
    }
    let rows = answer.get("value").and_then(Value::as_array).cloned().unwrap_or_default();
    let next = answer.get("@odata.nextLink").and_then(Value::as_str).map(str::to_string);
    (rows, next)
}

/// The entity sets of a service document (V2 `d.EntitySets`, V4 `value[].name`).
pub fn entity_sets_of(doc: &Value) -> Vec<String> {
    if let Some(sets) = doc.pointer("/d/EntitySets").and_then(Value::as_array) {
        return sets.iter().filter_map(|s| s.as_str().map(str::to_string)).collect();
    }
    doc.get("value")
        .and_then(Value::as_array)
        .map(|v| {
            v.iter()
                .filter(|s| s.get("kind").and_then(Value::as_str).is_none_or(|k| k == "EntitySet"))
                .filter_map(|s| s.get("name").or_else(|| s.get("url")).and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// `next` resolved against the service root (V2 often sends it relative).
fn absolute(service: &str, next: &str) -> String {
    if next.starts_with("http://") || next.starts_with("https://") {
        next.to_string()
    } else {
        format!("{service}/{}", next.trim_start_matches('/'))
    }
}

pub struct ODataRemote {
    config: ODataConfig,
    http: reqwest::Client,
}

impl ODataRemote {
    pub fn new(config: ODataConfig) -> Self {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(300)).build().unwrap_or_default();
        Self { config, http }
    }

    fn error(&self, message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "sap".to_string(), message: format!("{}: {message}", label(self.config.kind)) }
    }

    async fn get(&self, url: &str, query: &[(&str, String)]) -> Result<Value> {
        let mut request = self.http.get(url).header("Accept", "application/json");
        let mut query: Vec<(&str, String)> = query.to_vec();
        if !url.contains("$format=") {
            query.push(("$format", "json".to_string()));
        }
        if let Some(client) = &self.config.client {
            if !url.contains("sap-client=") {
                query.push(("sap-client", client.clone()));
            }
        }
        request = request.query(&query);
        if let Some(user) = &self.config.user {
            request = request.basic_auth(user, self.config.password.as_deref());
        }
        let response = request.send().await.map_err(|e| self.error(e.without_url()))?;
        let status = response.status();
        let body = response.text().await.map_err(|e| self.error(e))?;
        if !status.is_success() {
            let parsed: Option<Value> = serde_json::from_str(&body).ok();
            let message = parsed
                .as_ref()
                .and_then(|v| v.pointer("/error/message/value").or_else(|| v.pointer("/error/message")))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| body.chars().take(300).collect());
            return Err(self.error(format!("({}) {message}", status.as_u16())));
        }
        serde_json::from_str(&body).map_err(|_| self.error(format!("{url}: the answer is not JSON")))
    }

    async fn sets_of(&self, service: &str) -> Result<Vec<String>> {
        if !self.config.entity_sets.is_empty() {
            return Ok(self.config.entity_sets.clone());
        }
        let all = entity_sets_of(&self.get(&format!("{service}/"), &[]).await?);
        Ok(match self.config.kind {
            Kind::S4Hana => all,
            Kind::Extractors => all
                .into_iter()
                .filter(|s| s.starts_with("FactsOf") || s.starts_with("AttrOf") || s.starts_with("TextsOf"))
                .collect(),
        })
    }
}

/// `https://h/sap/opu/odata/sap/API_X_SRV` → `API_X_SRV`.
fn service_name(service: &str) -> String {
    service.rsplit('/').next().unwrap_or(service).to_string()
}

#[async_trait]
impl Remote for ODataRemote {
    fn label(&self) -> &'static str {
        label(self.config.kind)
    }

    fn identity(&self) -> String {
        format!(
            "odata\0{:?}\0{}\0{}\0{}\0{}\0{}",
            self.config.kind,
            self.config.services.join(","),
            self.config.user.as_deref().unwrap_or(""),
            self.config.entity_sets.join(","),
            self.config.client.as_deref().unwrap_or(""),
            hash(self.config.password.as_deref().unwrap_or(""))
        )
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        let mut out = Vec::new();
        let several = self.config.services.len() > 1;
        for service in &self.config.services {
            let sets = self.sets_of(service).await?;
            if sets.is_empty() {
                return Err(self.error(format!("{service} has no entity sets to read")));
            }
            for set in sets {
                let name = if several { format!("{}/{set}.ndjson", service_name(service)) } else { format!("{set}.ndjson") };
                out.push(RemoteFile {
                    path: name,
                    size: None,
                    modified: Some(period(self.config.refresh_minutes)),
                    handle: format!("{service}\t{set}"),
                });
            }
        }
        Ok(out)
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        let (service, set) = file.handle.split_once('\t').ok_or_else(|| self.error("bad handle"))?;
        let mut lines = String::new();
        let mut count = 0usize;
        let mut url = format!("{service}/{set}");
        let mut skip = 0usize;
        let mut server_paged = false;
        loop {
            let query: Vec<(&str, String)> = if server_paged {
                Vec::new()
            } else {
                vec![("$top", PAGE.min(self.config.max_rows - count).to_string()), ("$skip", skip.to_string())]
            };
            let answer = self.get(&url, &query).await?;
            let (rows, next) = page_of(&answer);
            let got = rows.len();
            for row in rows {
                lines.push_str(&flat_row(&row).to_string());
                lines.push('\n');
                count += 1;
                if count >= self.config.max_rows {
                    break;
                }
            }
            if count >= self.config.max_rows || got == 0 {
                break;
            }
            match next {
                // The server pages: follow its link.
                Some(next) => {
                    url = absolute(service, &next);
                    server_paged = true;
                }
                None if server_paged => break,
                None if got < PAGE => break,
                None => skip += got,
            }
        }
        Ok(lines.into_bytes())
    }
}
