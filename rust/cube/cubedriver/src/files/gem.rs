//! Global Energy Monitor (`CUBEJS_DB_TYPE=gem`): the workbooks of GEM's
//! trackers (CC BY 4.0), each sheet a table of the `gem` schema, read by
//! [`super::FilesDriver`].
//!
//! GEM hands its data out after a download form: this connector fills it in
//! as its browser form does (the submission API, then a presigned link per
//! tracker) and reads the workbooks.
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_GEM_NAME` | | full name |
//! | `CUBEJS_DB_GEM_EMAIL` | | e-mail address |
//! | `CUBEJS_DB_GEM_ORGANIZATION` | | organization |
//! | `CUBEJS_DB_GEM_SECTOR` | | one of [`SECTORS`] |
//! | `CUBEJS_DB_GEM_COUNTRY` | | country |
//! | `CUBEJS_DB_GEM_USE_CASE` | | how the data will be used, 100 characters at least |
//! | `CUBEJS_DB_GEM_TRACKERS` | `oil-gas-extraction-tracker` | tracker slugs, comma-separated |
//! | `CUBEJS_DB_GEM_EMAIL_UPDATES` | `true` | the form's e-mail updates and newsletter boxes |
//! | `CUBEJS_DB_GEM_REFRESH_DAYS` | `7` | how often the form is sent again for new releases |
//! | `CUBEJS_DB_GEM_API_URL` | [`API_URL`] | |
//! | `CUBEJS_DB_GEM_KEY` | the form's own | its public (publishable) key |
//!
//! Tables are named `<tracker>_<sheet>` (`oil_gas_extraction_tracker_field_level_main_data`),
//! the same from one release to the next; a new release (another file name)
//! is downloaded again. The form is sent once per [`refresh`](GemConfig::refresh)
//! per connection, not at each listing, and again when a link has expired.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{json, Value};

use super::{reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const API_URL: &str = "https://auxunjnrktkmeqyoyngm.supabase.co";
/// The download form's own key: public, in the form's script.
pub const FORM_KEY: &str = "sb_publishable_8mQAV8B2HhveNc5T8VGqPQ_1lgsFAvz";
pub const DEFAULT_TRACKERS: &str = "oil-gas-extraction-tracker";
pub const SECTORS: [&str; 7] = [
    "Academic / Research",
    "Civil Society / NGO",
    "Financial / Investor",
    "Government",
    "Industry",
    "Journalism / Media",
    "Other",
];
const USE_CASE_MIN_CHARS: usize = 100;
const LICENSE: &str = "Creative Commons Attribution 4.0 International (CC BY 4.0) \u{2014} /creative-commons-license";
const PAGE_URL: &str = "https://globalenergymonitor.org/";

#[derive(Clone)]
pub struct GemConfig {
    pub name: String,
    pub email: String,
    pub organization: String,
    pub sector: String,
    pub country: String,
    pub use_case: String,
    /// Tracker slugs.
    pub trackers: Vec<String>,
    pub email_updates: bool,
    pub refresh: Duration,
    pub api_url: String,
    pub key: String,
}

impl std::fmt::Debug for GemConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GemConfig").field("trackers", &self.trackers).finish_non_exhaustive()
    }
}

/// The form's sector for `text`, spaces and case aside (`Academic/Research`).
fn sector_of(text: &str) -> Option<&'static str> {
    let squeeze = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    let wanted = squeeze(text);
    SECTORS.into_iter().find(|s| squeeze(s) == wanted)
}

impl GemConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let needed = |var: &str, what: &str| -> Result<String> {
            read(var)?
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| DriverError::Config(format!("Global Energy Monitor needs {var} ({what})")))
        };
        let name = needed("CUBEJS_DB_GEM_NAME", "full name")?;
        let email = needed("CUBEJS_DB_GEM_EMAIL", "e-mail address")?;
        if !email.contains('@') {
            return Err(DriverError::Config(format!("{email} is not an e-mail address")));
        }
        let organization = needed("CUBEJS_DB_GEM_ORGANIZATION", "organization")?;
        let raw_sector = needed("CUBEJS_DB_GEM_SECTOR", "sector")?;
        let sector = sector_of(&raw_sector)
            .ok_or_else(|| DriverError::Config(format!("{raw_sector} is not a GEM sector: {}", SECTORS.join(", "))))?
            .to_string();
        let country = needed("CUBEJS_DB_GEM_COUNTRY", "country")?;
        let use_case = needed("CUBEJS_DB_GEM_USE_CASE", "how the data will be used")?;
        if use_case.chars().count() < USE_CASE_MIN_CHARS {
            return Err(DriverError::Config(format!(
                "GEM asks for {USE_CASE_MIN_CHARS} characters at least on how the data will be used (CUBEJS_DB_GEM_USE_CASE has {})",
                use_case.chars().count()
            )));
        }
        let trackers: Vec<String> = read("CUBEJS_DB_GEM_TRACKERS")?
            .unwrap_or_else(|| DEFAULT_TRACKERS.to_string())
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if let Some(bad) = trackers.iter().find(|s| !s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')) {
            return Err(DriverError::Config(format!("{bad} is not a GEM tracker slug (oil-gas-extraction-tracker)")));
        }
        if trackers.is_empty() {
            return Err(DriverError::Config("CUBEJS_DB_GEM_TRACKERS names no tracker".into()));
        }
        let email_updates = !matches!(read("CUBEJS_DB_GEM_EMAIL_UPDATES")?.as_deref().map(str::trim), Some("false" | "0" | "no"));
        let days = match read("CUBEJS_DB_GEM_REFRESH_DAYS")? {
            Some(v) => v
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|d| *d >= 1)
                .ok_or_else(|| DriverError::Config(format!("CUBEJS_DB_GEM_REFRESH_DAYS: {v} is not a number of days")))?,
            None => 7,
        };
        Ok(Self {
            name,
            email,
            organization,
            sector,
            country,
            use_case,
            trackers,
            email_updates,
            refresh: Duration::from_secs(days * 86_400),
            api_url: read("CUBEJS_DB_GEM_API_URL")?.unwrap_or_else(|| API_URL.to_string()).trim_end_matches('/').to_string(),
            key: read("CUBEJS_DB_GEM_KEY")?.unwrap_or_else(|| FORM_KEY.to_string()),
        })
    }

    /// What the form sends.
    fn form(&self) -> Value {
        let mut form = json!({
            "name": self.name,
            "email": self.email,
            "organization": self.organization,
            "sector": self.sector,
            "country": self.country,
            "use_case": self.use_case,
            "license_text": LICENSE,
            "email_optin": self.email_updates,
            "request_mode": "slugs",
            "useragent": "cube-gem-connector",
            "page_url": PAGE_URL,
            "requested_slugs": self.trackers,
        });
        // The oil and gas trackers' newsletter box.
        if self.email_updates && self.trackers.iter().any(|t| t.starts_with("oil-") || t.contains("gas")) {
            form["custom_fields"] = json!({"inside_gas": "on"});
        }
        form
    }
}

/// What the form last gave each connection, and when.
static GIVEN: Mutex<Option<HashMap<String, (Instant, Vec<RemoteFile>)>>> = Mutex::new(None);

pub struct GemRemote {
    config: GemConfig,
    http: reqwest::Client,
}

impl GemRemote {
    pub fn new(config: GemConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .user_agent("cube-gem-connector")
            .build()
            .unwrap_or_default();
        Self { config, http }
    }

    fn error(message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "gem".to_string(), message: format!("Global Energy Monitor: {message}") }
    }

    async fn post(&self, path: &str, request: reqwest::RequestBuilder) -> Result<Value> {
        let response = request.send().await.map_err(|e| Self::error(e.without_url()))?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(Self::error(format!("{path} ({}) {}", status.as_u16(), body.chars().take(300).collect::<String>())));
        }
        serde_json::from_str(&body).map_err(|e| Self::error(format!("{path}: {e}")))
    }

    /// Sends the form, then asks for a link to each tracker's file.
    async fn submit(&self) -> Result<Vec<RemoteFile>> {
        let base = &self.config.api_url;
        let minted = self
            .post(
                "mint_submission",
                self.http
                    .post(format!("{base}/rest/v1/rpc/mint_submission"))
                    .header("apikey", &self.config.key)
                    .header("authorization", format!("Bearer {}", self.config.key))
                    .json(&self.config.form()),
            )
            .await?;
        let token = minted["capability_token"]
            .as_str()
            .ok_or_else(|| Self::error(format!("the form gave no download ({})", minted["mode"])))?;
        let links = self
            .post(
                "presign",
                self.http.post(format!("{base}/functions/v1/presign")).header("authorization", format!("Bearer {token}")).header("content-type", "application/json"),
            )
            .await?;
        let mut out = Vec::new();
        for link in links["urls"].as_array().cloned().unwrap_or_default() {
            let (Some(url), Some(filename)) = (link["url"].as_str(), link["filename"].as_str()) else { continue };
            let slug = link["slug"].as_str().unwrap_or("gem");
            let ext = filename.rsplit_once('.').map_or("xlsx", |(_, e)| e).to_ascii_lowercase();
            out.push(RemoteFile {
                // The tracker, not the release: its tables keep their names.
                path: format!("{}.{ext}", slug.replace('-', "_")),
                size: None,
                modified: Some(filename.to_string()),
                handle: format!("{slug}\t{url}"),
            });
        }
        if out.is_empty() {
            return Err(Self::error("the form gave no file"));
        }
        Ok(out)
    }

    async fn listing(&self, fresh: bool) -> Result<Vec<RemoteFile>> {
        let id = self.identity();
        if !fresh {
            let given = GIVEN.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, files)) = given.as_ref().and_then(|m| m.get(&id)) {
                if at.elapsed() < self.config.refresh {
                    return Ok(files.clone());
                }
            }
        }
        let files = self.submit().await?;
        GIVEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(id, (Instant::now(), files.clone()));
        Ok(files)
    }

    async fn fetch(&self, url: &str) -> std::result::Result<Vec<u8>, (bool, DriverError)> {
        let response = self.http.get(url).send().await.map_err(|e| (false, Self::error(e.without_url())))?;
        let status = response.status();
        if !status.is_success() {
            // An expired link answers 403 (or 400): ask for a new one.
            let expired = matches!(status.as_u16(), 400 | 401 | 403);
            return Err((expired, Self::error(format!("download ({})", status.as_u16()))));
        }
        response.bytes().await.map(|b| b.to_vec()).map_err(|e| (false, Self::error(e.without_url())))
    }
}

#[async_trait]
impl Remote for GemRemote {
    fn label(&self) -> &'static str {
        "Global Energy Monitor"
    }

    fn identity(&self) -> String {
        format!("gem\0{}\0{}\0{}", self.config.api_url, self.config.email, self.config.trackers.join(","))
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        self.listing(false).await
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        let (slug, url) = file.handle.split_once('\t').unwrap_or(("", &file.handle));
        match self.fetch(url).await {
            Ok(bytes) => Ok(bytes),
            Err((true, _)) => {
                let files = self.listing(true).await?;
                let again = files
                    .iter()
                    .find(|f| f.handle.split_once('\t').map(|(s, _)| s) == Some(slug))
                    .ok_or_else(|| Self::error(format!("{slug} is no longer offered")))?;
                let url = again.handle.split_once('\t').map_or("", |(_, u)| u);
                self.fetch(url).await.map_err(|(_, e)| e)
            }
            Err((false, e)) => Err(e),
        }
    }
}
