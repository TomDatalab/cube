//! Google Drive (`CUBEJS_DB_TYPE=gdrive`, each file a table;
//! `gdrivefolders`, each folder a table) and Google Sheets (`gsheets`, each
//! sheet of each spreadsheet a table), through the Drive API v3 with a
//! service account, read by [`super::FilesDriver`].
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_GDRIVE_CREDENTIALS` | gdrive | the service account's JSON key, raw or base64 |
//! | `CUBEJS_DB_GDRIVE_FOLDER_ID` | gdrive | the folder read, with its subfolders; every file shared with the account without |
//! | `CUBEJS_DB_GSHEETS_CREDENTIALS` | gsheets | the service account's JSON key |
//! | `CUBEJS_DB_GSHEETS_SPREADSHEET_IDS` | gsheets | comma-separated ids or URLs |
//! | `CUBEJS_DB_GOOGLE_DRIVE_API_URL` | both | `https://www.googleapis.com` |
//!
//! Share the folder or spreadsheets with the service account's e-mail. A
//! Google Sheets spreadsheet (in a folder too) is exported as `.xlsx`, so
//! each of its sheets is a table; other Google documents are left out.

use async_trait::async_trait;
use serde_json::Value;

use super::{hash, reader_of, Remote, RemoteFile};
use crate::api::auth::{parse_service_account, service_account_fingerprint, service_account_token, ServiceAccount, TokenProvider};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const DRIVE_SCOPE: &str = "https://www.googleapis.com/auth/drive.readonly";
pub const DEFAULT_API_URL: &str = "https://www.googleapis.com";
const FOLDER: &str = "application/vnd.google-apps.folder";
const SPREADSHEET: &str = "application/vnd.google-apps.spreadsheet";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
/// Folders walked below the root.
pub const MAX_DEPTH: usize = 10;

/// What is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// A folder (or every file shared with the account).
    Folder(Option<String>),
    /// These spreadsheets.
    Spreadsheets(Vec<String>),
}

#[derive(Clone)]
pub struct DriveConfig {
    pub credentials: ServiceAccount,
    pub scope: Scope,
    pub api_url: String,
}

impl std::fmt::Debug for DriveConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriveConfig")
            .field("client_email", &self.credentials.client_email)
            .field("scope", &self.scope)
            .field("api_url", &self.api_url)
            .finish_non_exhaustive()
    }
}

/// The id in a spreadsheet's URL (`/spreadsheets/d/<id>/…`), or `text`.
pub fn spreadsheet_id(text: &str) -> String {
    let text = text.trim();
    match text.split_once("/d/") {
        Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or(rest).to_string(),
        None => text.to_string(),
    }
}

impl DriveConfig {
    pub fn drive(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let raw = read("CUBEJS_DB_GDRIVE_CREDENTIALS")?.ok_or_else(|| {
            DriverError::Config("Google Drive needs CUBEJS_DB_GDRIVE_CREDENTIALS (the service account's JSON key)".to_string())
        })?;
        Ok(Self {
            credentials: parse_service_account(&raw, "CUBEJS_DB_GDRIVE_CREDENTIALS")?,
            scope: Scope::Folder(read("CUBEJS_DB_GDRIVE_FOLDER_ID")?.map(|f| spreadsheet_id(&f.replace("/folders/", "/d/")))),
            api_url: api_url(&read)?,
        })
    }

    pub fn sheets(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let raw = read("CUBEJS_DB_GSHEETS_CREDENTIALS")?.ok_or_else(|| {
            DriverError::Config("Google Sheets needs CUBEJS_DB_GSHEETS_CREDENTIALS (the service account's JSON key)".to_string())
        })?;
        let ids: Vec<String> = read("CUBEJS_DB_GSHEETS_SPREADSHEET_IDS")?
            .map(|v| v.split(',').map(spreadsheet_id).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        if ids.is_empty() {
            return Err(DriverError::Config(
                "Google Sheets needs CUBEJS_DB_GSHEETS_SPREADSHEET_IDS (ids or URLs, comma-separated)".to_string(),
            ));
        }
        Ok(Self {
            credentials: parse_service_account(&raw, "CUBEJS_DB_GSHEETS_CREDENTIALS")?,
            scope: Scope::Spreadsheets(ids),
            api_url: api_url(&read)?,
        })
    }
}

fn api_url(read: &impl Fn(&str) -> Result<Option<String>>) -> Result<String> {
    Ok(read("CUBEJS_DB_GOOGLE_DRIVE_API_URL")?
        .unwrap_or_else(|| DEFAULT_API_URL.to_string())
        .trim_end_matches('/')
        .to_string())
}

pub struct DriveRemote {
    config: DriveConfig,
    http: reqwest::Client,
    token: TokenProvider,
    label: &'static str,
}

impl DriveRemote {
    pub fn new(config: DriveConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .unwrap_or_default();
        let label = match config.scope {
            Scope::Folder(_) => "Google Drive",
            Scope::Spreadsheets(_) => "Google Sheets",
        };
        let token = service_account_token(config.credentials.clone(), http.clone(), DRIVE_SCOPE, label);
        Self { config, http, token, label }
    }

    fn error(&self, message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "gdrive".to_string(), message: format!("{}: {message}", self.label) }
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<reqwest::Response> {
        let token = self.token.access_token().await?;
        let response = self
            .http
            .get(format!("{}/drive/v3/{path}", self.config.api_url))
            .query(query)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| self.error(e.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let message = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
                .unwrap_or_else(|| body.chars().take(300).collect());
            return Err(self.error(format!("({}) {message}", status.as_u16())));
        }
        Ok(response)
    }

    async fn json(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.get(path, query).await?.json().await.map_err(|e| self.error(e))
    }

    /// The files and folders directly in `folder` (every file the account
    /// sees, without one), page by page.
    async fn children(&self, folder: Option<&str>) -> Result<Vec<Value>> {
        let q = match folder {
            Some(id) => format!("'{}' in parents and trashed = false", id.replace('\'', "\\'")),
            None => "trashed = false".to_string(),
        };
        let mut out = Vec::new();
        let mut page: Option<String> = None;
        loop {
            let mut query = vec![
                ("q", q.as_str()),
                ("fields", "nextPageToken, files(id, name, mimeType, size, modifiedTime, md5Checksum)"),
                ("pageSize", "1000"),
                ("supportsAllDrives", "true"),
                ("includeItemsFromAllDrives", "true"),
            ];
            if let Some(token) = &page {
                query.push(("pageToken", token.as_str()));
            }
            let answer = self.json("files", &query).await?;
            out.extend(answer["files"].as_array().cloned().unwrap_or_default());
            match answer["nextPageToken"].as_str() {
                Some(next) if !next.is_empty() => page = Some(next.to_string()),
                _ => return Ok(out),
            }
        }
    }

    /// A Drive file as a [`RemoteFile`] under `dir`; `None` for a folder
    /// or a Google document that is not a spreadsheet.
    fn file(item: &Value, dir: &str) -> Option<RemoteFile> {
        let id = item["id"].as_str()?;
        let name = item["name"].as_str()?.replace('/', "_");
        let mime = item["mimeType"].as_str().unwrap_or_default();
        let at = |n: &str| if dir.is_empty() { n.to_string() } else { format!("{dir}/{n}") };
        let modified = item["md5Checksum"].as_str().or(item["modifiedTime"].as_str()).map(str::to_string);
        if mime == SPREADSHEET {
            return Some(RemoteFile { path: at(&format!("{name}.xlsx")), size: None, modified, handle: format!("export:{id}") });
        }
        if mime.starts_with("application/vnd.google-apps.") {
            return None;
        }
        Some(RemoteFile {
            path: at(&name),
            size: item["size"].as_str().and_then(|s| s.parse().ok()),
            modified,
            handle: format!("media:{id}"),
        })
    }
}

#[async_trait]
impl Remote for DriveRemote {
    fn label(&self) -> &'static str {
        self.label
    }

    fn identity(&self) -> String {
        format!("gdrive\0{}\0{:?}\0{}", self.config.api_url, self.config.scope, hash(&service_account_fingerprint(&self.config.credentials)))
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        let mut out = Vec::new();
        match &self.config.scope {
            Scope::Spreadsheets(ids) => {
                for id in ids {
                    let item = self.json(&format!("files/{id}"), &[("fields", "id, name, mimeType, modifiedTime"), ("supportsAllDrives", "true")]).await?;
                    if item["mimeType"].as_str() != Some(SPREADSHEET) {
                        return Err(self.error(format!("{id} is not a Google Sheets spreadsheet")));
                    }
                    out.extend(Self::file(&item, ""));
                }
            }
            Scope::Folder(None) => {
                for item in self.children(None).await? {
                    out.extend(Self::file(&item, ""));
                }
            }
            Scope::Folder(Some(root)) => {
                let mut pending = vec![(root.clone(), String::new(), 0usize)];
                while let Some((id, dir, depth)) = pending.pop() {
                    for item in self.children(Some(&id)).await? {
                        if item["mimeType"].as_str() == Some(FOLDER) {
                            if depth < MAX_DEPTH {
                                if let (Some(child), Some(name)) = (item["id"].as_str(), item["name"].as_str()) {
                                    let path = if dir.is_empty() { name.replace('/', "_") } else { format!("{dir}/{}", name.replace('/', "_")) };
                                    pending.push((child.to_string(), path, depth + 1));
                                }
                            }
                        } else {
                            out.extend(Self::file(&item, &dir));
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        let response = match file.handle.split_once(':') {
            Some(("export", id)) => self.get(&format!("files/{id}/export"), &[("mimeType", XLSX)]).await?,
            Some(("media", id)) => self.get(&format!("files/{id}"), &[("alt", "media"), ("supportsAllDrives", "true")]).await?,
            _ => return Err(self.error(format!("{}: unknown handle", file.path))),
        };
        Ok(response.bytes().await.map_err(|e| self.error(e))?.to_vec())
    }
}
