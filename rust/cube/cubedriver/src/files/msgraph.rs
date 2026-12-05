//! OneDrive (`CUBEJS_DB_TYPE=onedrive` / `onedrivefolders`) and SharePoint
//! (`sharepoint` / `sharepointfolders`): the data files of a user's OneDrive
//! or of a SharePoint document library, through Microsoft Graph with an app
//! registration (client credentials), read by [`super::FilesDriver`].
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_MS_TENANT_ID` | both | the Microsoft Entra tenant (id or domain) |
//! | `CUBEJS_DB_MS_CLIENT_ID` | both | the app registration's client id |
//! | `CUBEJS_DB_MS_CLIENT_SECRET` | both | its client secret |
//! | `CUBEJS_DB_ONEDRIVE_USER` | onedrive | the user (`ana@contoso.com` or its id) |
//! | `CUBEJS_DB_SHAREPOINT_SITE_URL` | sharepoint | `https://contoso.sharepoint.com/sites/Financas` |
//! | `CUBEJS_DB_SHAREPOINT_LIBRARY` | sharepoint | the document library (`Documents`, the site's first, by default) |
//! | `CUBEJS_DB_MS_PATH` | both | the folder read, with its subfolders (the top by default) |
//! | `CUBEJS_DB_MS_GRAPH_URL`, `CUBEJS_DB_MS_LOGIN_URL` | both | Graph and the identity platform (tests, national clouds) |
//!
//! The app needs the Microsoft Graph application permission
//! `Files.Read.All` (OneDrive) or `Sites.Read.All` (SharePoint), with admin
//! consent.

use async_trait::async_trait;
use serde_json::Value;

use super::{hash, reader_of, Remote, RemoteFile};
use crate::api::auth::RefreshTokenProvider;
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub const GRAPH_URL: &str = "https://graph.microsoft.com/v1.0";
pub const LOGIN_URL: &str = "https://login.microsoftonline.com";
const GRAPH_SCOPE: &str = "https://graph.microsoft.com/.default";
pub const MAX_DEPTH: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    OneDrive { user: String },
    SharePoint { site_url: String, library: Option<String> },
}

#[derive(Clone)]
pub struct GraphConfig {
    pub tenant: String,
    pub client_id: String,
    pub client_secret: String,
    pub place: Place,
    /// The folder read, without slashes at its ends.
    pub path: String,
    pub graph_url: String,
    pub login_url: String,
}

impl std::fmt::Debug for GraphConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphConfig")
            .field("tenant", &self.tenant)
            .field("client_id", &self.client_id)
            .field("place", &self.place)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl GraphConfig {
    fn common(driver: &DriverConfig, env: &dyn EnvSource, label: &str, place: impl FnOnce(&dyn Fn(&str) -> Result<Option<String>>) -> Result<Place>) -> Result<Self> {
        let read = reader_of(driver, env);
        let needed = |var: &str| -> Result<String> {
            read(var)?.ok_or_else(|| DriverError::Config(format!("{label} needs {var}")))
        };
        Ok(Self {
            tenant: needed("CUBEJS_DB_MS_TENANT_ID")?,
            client_id: needed("CUBEJS_DB_MS_CLIENT_ID")?,
            client_secret: needed("CUBEJS_DB_MS_CLIENT_SECRET")?,
            place: place(&read)?,
            path: read("CUBEJS_DB_MS_PATH")?.unwrap_or_default().trim_matches('/').to_string(),
            graph_url: read("CUBEJS_DB_MS_GRAPH_URL")?.unwrap_or_else(|| GRAPH_URL.to_string()).trim_end_matches('/').to_string(),
            login_url: read("CUBEJS_DB_MS_LOGIN_URL")?.unwrap_or_else(|| LOGIN_URL.to_string()).trim_end_matches('/').to_string(),
        })
    }

    pub fn onedrive(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        Self::common(driver, env, "OneDrive", |read| {
            let user = read("CUBEJS_DB_ONEDRIVE_USER")?
                .ok_or_else(|| DriverError::Config("OneDrive needs CUBEJS_DB_ONEDRIVE_USER (the user's e-mail or id)".to_string()))?;
            Ok(Place::OneDrive { user })
        })
    }

    pub fn sharepoint(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        Self::common(driver, env, "SharePoint", |read| {
            let site_url = read("CUBEJS_DB_SHAREPOINT_SITE_URL")?.ok_or_else(|| {
                DriverError::Config("SharePoint needs CUBEJS_DB_SHAREPOINT_SITE_URL (https://<tenant>.sharepoint.com/sites/<site>)".to_string())
            })?;
            site_path(&site_url)?;
            Ok(Place::SharePoint { site_url, library: read("CUBEJS_DB_SHAREPOINT_LIBRARY")? })
        })
    }
}

/// `(host, /sites/<site>)` of a site URL.
pub fn site_path(url: &str) -> Result<(String, String)> {
    let parsed = url::Url::parse(url.trim()).map_err(|e| DriverError::Config(format!("CUBEJS_DB_SHAREPOINT_SITE_URL: {e}")))?;
    let host = parsed
        .host_str()
        .filter(|h| h.ends_with(".sharepoint.com") || h.contains("sharepoint"))
        .ok_or_else(|| DriverError::Config(format!("{url} is not a SharePoint site URL")))?
        .to_string();
    let path = parsed.path().trim_end_matches('/').to_string();
    Ok((host, path))
}

pub struct GraphRemote {
    config: GraphConfig,
    http: reqwest::Client,
    token: RefreshTokenProvider,
    /// The drive's API path (`users/<u>/drive` or `drives/<id>`), found once.
    drive: tokio::sync::Mutex<Option<String>>,
}

fn encode(segment: &str) -> String {
    url::form_urlencoded::byte_serialize(segment.as_bytes()).collect::<String>().replace('+', "%20")
}

impl GraphRemote {
    pub fn new(config: GraphConfig) -> Self {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(120)).build().unwrap_or_default();
        let token = RefreshTokenProvider::client_credentials(
            format!("{}/{}/oauth2/v2.0/token", config.login_url, config.tenant),
            config.client_id.clone(),
            config.client_secret.clone(),
            http.clone(),
        )
        .with_scope(GRAPH_SCOPE)
        .with_service("Microsoft");
        Self { config, http, token, drive: tokio::sync::Mutex::new(None) }
    }

    fn label_of(&self) -> &'static str {
        match self.config.place {
            Place::OneDrive { .. } => "OneDrive",
            Place::SharePoint { .. } => "SharePoint",
        }
    }

    fn error(&self, message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "msgraph".to_string(), message: format!("{}: {message}", self.label_of()) }
    }

    async fn get(&self, url: &str) -> Result<reqwest::Response> {
        let token = self.token.access_token().await?;
        let response = self.http.get(url).bearer_auth(token).send().await.map_err(|e| self.error(e.without_url()))?;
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

    async fn json(&self, path: &str) -> Result<Value> {
        let url = if path.starts_with("https://") || path.starts_with("http://") { path.to_string() } else { format!("{}/{path}", self.config.graph_url) };
        self.get(&url).await?.json().await.map_err(|e| self.error(e))
    }

    async fn drive(&self) -> Result<String> {
        let mut drive = self.drive.lock().await;
        if let Some(d) = drive.as_ref() {
            return Ok(d.clone());
        }
        let found = match &self.config.place {
            Place::OneDrive { user } => format!("users/{}/drive", encode(user)),
            Place::SharePoint { site_url, library } => {
                let (host, path) = site_path(site_url)?;
                let site = self.json(&format!("sites/{host}:{path}")).await?;
                let site_id = site["id"].as_str().ok_or_else(|| self.error(format!("{site_url}: no site id")))?;
                let drives = self.json(&format!("sites/{site_id}/drives")).await?;
                let list = drives["value"].as_array().cloned().unwrap_or_default();
                let wanted = library.as_deref();
                let pick = list
                    .iter()
                    .find(|d| match wanted {
                        Some(name) => d["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)),
                        None => matches!(d["name"].as_str(), Some("Documents" | "Shared Documents" | "Documentos")),
                    })
                    .or(if wanted.is_none() { list.first() } else { None })
                    .ok_or_else(|| self.error(format!("{site_url} has no document library {}", wanted.unwrap_or("Documents"))))?;
                format!("drives/{}", pick["id"].as_str().unwrap_or_default())
            }
        };
        *drive = Some(found.clone());
        Ok(found)
    }

    /// The items directly in a folder, page by page.
    async fn children(&self, first: String) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut next = Some(first);
        while let Some(url) = next.take() {
            let page = self.json(&url).await?;
            out.extend(page["value"].as_array().cloned().unwrap_or_default());
            next = page["@odata.nextLink"].as_str().map(str::to_string);
        }
        Ok(out)
    }
}

const SELECT: &str = "$select=id,name,size,lastModifiedDateTime,eTag,folder,file&$top=999";

#[async_trait]
impl Remote for GraphRemote {
    fn label(&self) -> &'static str {
        self.label_of()
    }

    fn identity(&self) -> String {
        format!(
            "msgraph\0{}\0{}\0{}\0{:?}\0{}\0{}",
            self.config.graph_url,
            self.config.tenant,
            self.config.client_id,
            self.config.place,
            self.config.path,
            hash(&self.config.client_secret)
        )
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        let drive = self.drive().await?;
        let start = if self.config.path.is_empty() {
            format!("{drive}/root/children?{SELECT}")
        } else {
            let path: Vec<String> = self.config.path.split('/').map(encode).collect();
            format!("{drive}/root:/{}:/children?{SELECT}", path.join("/"))
        };
        let mut out = Vec::new();
        let mut pending = vec![(start, String::new(), 0usize)];
        while let Some((url, dir, depth)) = pending.pop() {
            for item in self.children(url).await? {
                let (Some(id), Some(name)) = (item["id"].as_str(), item["name"].as_str()) else { continue };
                let path = if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
                if item.get("folder").is_some_and(|f| !f.is_null()) {
                    if depth < MAX_DEPTH {
                        pending.push((format!("{drive}/items/{id}/children?{SELECT}"), path, depth + 1));
                    }
                } else if item.get("file").is_some_and(|f| !f.is_null()) {
                    out.push(RemoteFile {
                        path,
                        size: item["size"].as_u64(),
                        modified: item["eTag"].as_str().or(item["lastModifiedDateTime"].as_str()).map(str::to_string),
                        handle: format!("{drive}/items/{id}/content"),
                    });
                }
            }
        }
        Ok(out)
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        let response = self.get(&format!("{}/{}", self.config.graph_url, file.handle)).await?;
        Ok(response.bytes().await.map_err(|e| self.error(e))?.to_vec())
    }
}
