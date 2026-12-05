//! Excel (`CUBEJS_DB_TYPE=excel`): workbooks (and CSV, Parquet, JSON) in a
//! folder of the server or at an `http(s)` URL, each sheet a table of the
//! `excel` schema ([`super::Layout::Files`]).
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBEJS_DB_EXCEL_PATH` (or `CUBEJS_DB_NAME`) | comma-separated | files or folders under the server's files folder, or URLs |
//! | `CUBEJS_FILES_LOCAL_ROOT` | server-wide | the only folder a connection may read (`files` in the server's directory) |
//! | `CUBEJS_FILES_ALLOW_PRIVATE_URLS` | server-wide | `true` lets a URL reach loopback and private addresses |
//!
//! A path outside `CUBEJS_FILES_LOCAL_ROOT` is refused, so a connection
//! cannot read the server's own files; so is a URL whose host is the server
//! or a private network unless the server allows it, so a connection cannot
//! reach the services next to it. Redirects are not followed.

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use async_trait::async_trait;

use super::{reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A file or folder, canonical, inside the files folder.
    Path(PathBuf),
    Url(url::Url),
}

#[derive(Clone, Debug)]
pub struct LocalConfig {
    pub sources: Vec<Source>,
    /// The files folder, canonical.
    pub root: PathBuf,
    pub allow_private: bool,
}

fn server_setting(env: &dyn EnvSource, var: &str) -> Option<String> {
    env.get(var)
        .or_else(|| std::env::var(var).ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

impl LocalConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let raw = read("CUBEJS_DB_EXCEL_PATH")?
            .or_else(|| driver.data_source.database.clone().filter(|d| !d.trim().is_empty()))
            .ok_or_else(|| {
                DriverError::Config(
                    "Excel needs CUBEJS_DB_EXCEL_PATH: files or folders under the server's files folder, or http(s) URLs"
                        .to_string(),
                )
            })?;
        let root = server_setting(env, "CUBEJS_FILES_LOCAL_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("files"));
        let root_abs = std::fs::canonicalize(&root).unwrap_or_else(|_| std::path::absolute(&root).unwrap_or(root.clone()));
        let allow_private = server_setting(env, "CUBEJS_FILES_ALLOW_PRIVATE_URLS").is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let mut sources = Vec::new();
        for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if item.starts_with("http://") || item.starts_with("https://") {
                let url = url::Url::parse(item).map_err(|e| DriverError::Config(format!("{item}: {e}")))?;
                sources.push(Source::Url(url));
                continue;
            }
            let given = Path::new(item);
            let full = if given.is_absolute() { given.to_path_buf() } else { root_abs.join(given) };
            let canonical = std::fs::canonicalize(&full)
                .map_err(|e| DriverError::Config(format!("Excel: {item} cannot be read ({e})")))?;
            if !canonical.starts_with(&root_abs) {
                return Err(DriverError::Config(format!(
                    "Excel: {item} is outside the server's files folder ({}); set CUBEJS_FILES_LOCAL_ROOT on the server to read another",
                    root_abs.display()
                )));
            }
            sources.push(Source::Path(canonical));
        }
        if sources.is_empty() {
            return Err(DriverError::Config("Excel needs at least one file, folder or URL in CUBEJS_DB_EXCEL_PATH".to_string()));
        }
        Ok(Self { sources, root: root_abs, allow_private })
    }
}

/// Loopback, private, link-local, unspecified or otherwise internal.
pub fn is_internal(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast()
                // 100.64.0.0/10 (carrier-grade NAT) and 169.254 metadata services.
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6.to_ipv4_mapped().is_some_and(|v4| is_internal(IpAddr::V4(v4)))
        }
    }
}

pub struct LocalRemote {
    config: LocalConfig,
    http: reqwest::Client,
}

impl LocalRemote {
    pub fn new(config: LocalConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|e| DriverError::Config(e.to_string()))?;
        Ok(Self { config, http })
    }

    fn error(message: String) -> DriverError {
        DriverError::Connection { pool_name: "excel".to_string(), message: format!("Excel: {message}") }
    }

    /// Refuses a URL whose host resolves to an internal address.
    async fn check_host(&self, url: &url::Url) -> Result<()> {
        if self.config.allow_private {
            return Ok(());
        }
        let host = url.host_str().ok_or_else(|| Self::error(format!("{url} has no host")))?;
        let port = url.port_or_known_default().unwrap_or(443);
        let addrs = tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
            .await
            .map_err(|e| Self::error(format!("{host}: {e}")))?;
        for addr in addrs {
            if is_internal(addr.ip()) {
                return Err(Self::error(format!(
                    "{host} is an internal address; the server must set CUBEJS_FILES_ALLOW_PRIVATE_URLS=true to read it"
                )));
            }
        }
        Ok(())
    }

    fn walk(dir: &Path, root: &Path, out: &mut Vec<RemoteFile>) -> Result<()> {
        let entries = std::fs::read_dir(dir).map_err(|e| Self::error(format!("{}: {e}", dir.display())))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                Self::walk(&path, root, out)?;
            } else if meta.is_file() {
                out.push(Self::file(&path, root, &meta));
            }
        }
        Ok(())
    }

    fn file(path: &Path, root: &Path, meta: &std::fs::Metadata) -> RemoteFile {
        let rel = path.strip_prefix(root).unwrap_or(path);
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis().to_string());
        RemoteFile {
            path: rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"),
            size: Some(meta.len()),
            modified,
            handle: path.display().to_string(),
        }
    }
}

#[async_trait]
impl Remote for LocalRemote {
    fn label(&self) -> &'static str {
        "Excel"
    }

    fn identity(&self) -> String {
        let sources: Vec<String> = self
            .config
            .sources
            .iter()
            .map(|s| match s {
                Source::Path(p) => p.display().to_string(),
                Source::Url(u) => u.to_string(),
            })
            .collect();
        format!("excel\0{}", sources.join("\0"))
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        let mut out = Vec::new();
        for source in &self.config.sources {
            match source {
                Source::Path(p) if p.is_dir() => Self::walk(p, &self.config.root, &mut out)?,
                Source::Path(p) => {
                    let meta = std::fs::metadata(p).map_err(|e| Self::error(format!("{}: {e}", p.display())))?;
                    out.push(Self::file(p, &self.config.root, &meta));
                }
                Source::Url(url) => {
                    self.check_host(url).await?;
                    let head = self.http.head(url.clone()).send().await.map_err(|e| Self::error(format!("{}: {}", url.host_str().unwrap_or(""), e.without_url())))?;
                    if !head.status().is_success() && head.status() != reqwest::StatusCode::METHOD_NOT_ALLOWED {
                        return Err(Self::error(format!("{url} answered {}", head.status())));
                    }
                    let header = |name: reqwest::header::HeaderName| {
                        head.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
                    };
                    let modified = header(reqwest::header::ETAG)
                        .or_else(|| header(reqwest::header::LAST_MODIFIED))
                        // Unknown: read again each time the files are listed.
                        .or_else(|| Some(format!("{:?}", std::time::SystemTime::now())));
                    let size = header(reqwest::header::CONTENT_LENGTH).and_then(|v| v.parse().ok());
                    let name = url.path_segments().and_then(|mut s| s.next_back()).filter(|s| !s.is_empty()).unwrap_or("file");
                    out.push(RemoteFile {
                        path: format!("{}/{name}", url.host_str().unwrap_or("web")),
                        size,
                        modified,
                        handle: url.to_string(),
                    });
                }
            }
        }
        Ok(out)
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        if file.handle.starts_with("http://") || file.handle.starts_with("https://") {
            let url = url::Url::parse(&file.handle).map_err(|e| Self::error(e.to_string()))?;
            self.check_host(&url).await?;
            let response = self.http.get(url.clone()).send().await.map_err(|e| Self::error(format!("{}: {}", file.path, e.without_url())))?;
            if !response.status().is_success() {
                return Err(Self::error(format!("{} answered {}", file.path, response.status())));
            }
            return Ok(response.bytes().await.map_err(|e| Self::error(e.to_string()))?.to_vec());
        }
        std::fs::read(&file.handle).map_err(|e| Self::error(format!("{}: {e}", file.path)))
    }
}
