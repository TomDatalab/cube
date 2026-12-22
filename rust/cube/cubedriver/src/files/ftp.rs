//! FTP (`CUBEJS_DB_TYPE=ftp`, each file a table; `ftpfolders`, each
//! folder a table): the data files under a folder of an FTP server, read
//! through [`super::FilesDriver`].
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_HOST` | | the server |
//! | `CUBEJS_DB_PORT` | `21` | |
//! | `CUBEJS_DB_USER` / `CUBEJS_DB_PASS` | `anonymous` | |
//! | `CUBEJS_DB_FTP_PATH` (or `CUBEJS_DB_NAME`) | the login folder | the folder read (absolute, or relative to the login folder), with its subfolders |
//! | `CUBEJS_DB_SSL` | `false` | `true`: explicit FTPS (`AUTH TLS`), the server's certificate checked |
//!
//! Folders are walked with `MLSD` (`LIST` when the server has no `MLSD`),
//! at most [`MAX_DEPTH`] deep. One control connection per sync, passive
//! mode, binary transfers.

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use suppaftp::list::File as Listed;
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::FileType;
use tokio::io::AsyncReadExt;
use tokio::sync::Mutex;

use super::{hash, reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

/// Folders walked below the root.
pub const MAX_DEPTH: usize = 10;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct FtpConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// The folder read, without a trailing `/`: absolute, relative to the
    /// login folder, or `""` for the login folder itself.
    pub root: String,
    pub tls: Option<crate::config::SslConfig>,
}

impl std::fmt::Debug for FtpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("root", &self.root)
            .field("tls", &self.tls.is_some())
            .finish_non_exhaustive()
    }
}

impl FtpConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let source = &driver.data_source;
        let host = source
            .host
            .clone()
            .map(|h| h.trim().trim_start_matches("ftp://").trim_end_matches('/').to_string())
            .filter(|h| !h.is_empty())
            .ok_or_else(|| DriverError::Config("FTP needs CUBEJS_DB_HOST (the server)".to_string()))?;
        let root = read("CUBEJS_DB_FTP_PATH")?
            .or_else(|| source.database.clone())
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/')
            .to_string();
        Ok(Self {
            host,
            port: source.port.unwrap_or(21),
            user: source.user.clone().filter(|u| !u.is_empty()).unwrap_or_else(|| "anonymous".to_string()),
            password: source.password.clone().unwrap_or_default(),
            // As given: absolute, or relative to the login folder.
            root: if root == "/" { "/".to_string() } else { root },
            tls: source.ssl.clone(),
        })
    }
}

pub struct FtpRemote {
    config: FtpConfig,
    /// The control connection, kept between the calls of a sync.
    session: Mutex<Option<AsyncRustlsFtpStream>>,
}

impl FtpRemote {
    pub fn new(config: FtpConfig) -> Self {
        Self { config, session: Mutex::new(None) }
    }

    fn error(message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "ftp".to_string(), message: format!("FTP: {message}") }
    }

    async fn connect(&self) -> Result<AsyncRustlsFtpStream> {
        let addr = format!("{}:{}", self.config.host, self.config.port);
        let mut ftp = tokio::time::timeout(TIMEOUT, AsyncRustlsFtpStream::connect(addr.as_str()))
            .await
            .map_err(|_| Self::error(format!("{addr}: no answer in {}s", TIMEOUT.as_secs())))?
            .map_err(|e| Self::error(format!("{addr}: {e}")))?;
        if let Some(ssl) = &self.config.tls {
            let tls = crate::postgres::client_config(ssl)?;
            let connector = AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(Arc::new(tls)));
            ftp = ftp.into_secure(connector, &self.config.host).await.map_err(|e| Self::error(format!("TLS: {e}")))?;
        }
        ftp.login(self.config.user.as_str(), self.config.password.as_str())
            .await
            .map_err(|e| Self::error(format!("login as {}: {e}", self.config.user)))?;
        ftp.transfer_type(FileType::Binary).await.map_err(Self::error)?;
        Ok(ftp)
    }

    /// The entries of `dir`: `MLSD`, else `LIST`.
    async fn entries(ftp: &mut AsyncRustlsFtpStream, dir: &str) -> Result<Vec<Listed>> {
        let at = if dir.is_empty() { "." } else { dir };
        match ftp.mlsd(Some(at)).await {
            Ok(lines) => Ok(lines.iter().filter_map(|l| suppaftp::list::ListParser::parse_mlsd(l).ok()).collect()),
            Err(_) => {
                let lines = ftp.list(Some(at)).await.map_err(|e| Self::error(format!("{at}: {e}")))?;
                Ok(lines.iter().filter_map(|l| l.parse::<Listed>().ok()).collect())
            }
        }
    }
}

#[async_trait]
impl Remote for FtpRemote {
    fn label(&self) -> &'static str {
        "FTP"
    }

    fn identity(&self) -> String {
        format!(
            "ftp\0{}\0{}\0{}\0{}\0{}",
            self.config.host,
            self.config.port,
            self.config.user,
            self.config.root,
            hash(&self.config.password)
        )
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        let mut session = self.session.lock().await;
        // A new connection each listing: an idle one may have been dropped.
        *session = Some(self.connect().await?);
        let ftp = session.as_mut().expect("just set");
        let root = if self.config.root.is_empty() {
            ftp.pwd().await.map_err(Self::error)?
        } else {
            self.config.root.clone()
        };
        let mut out = Vec::new();
        let mut pending = vec![(root.clone(), 0usize)];
        while let Some((dir, depth)) = pending.pop() {
            for entry in Self::entries(ftp, &dir).await? {
                let name = entry.name();
                if name == "." || name == ".." || name.is_empty() {
                    continue;
                }
                let full = format!("{}/{name}", dir.trim_end_matches('/'));
                if entry.is_directory() {
                    if depth < MAX_DEPTH {
                        pending.push((full, depth + 1));
                    }
                } else if entry.is_file() {
                    let modified = entry.modified().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs().to_string());
                    out.push(RemoteFile {
                        path: super::relative(&full, &root),
                        size: Some(entry.size() as u64),
                        modified,
                        handle: full,
                    });
                }
            }
        }
        Ok(out)
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        let mut session = self.session.lock().await;
        if session.is_none() {
            *session = Some(self.connect().await?);
        }
        let ftp = session.as_mut().expect("just set");
        let read = async {
            let mut stream = ftp.retr_as_stream(file.handle.as_str()).await.map_err(|e| Self::error(format!("{}: {e}", file.path)))?;
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await.map_err(|e| Self::error(format!("{}: {e}", file.path)))?;
            stream.finish().await.map_err(|e| Self::error(format!("{}: {e}", file.path)))?;
            Ok::<_, DriverError>(bytes)
        };
        let result = read.await;
        if result.is_err() {
            // Not reused after a failure.
            *session = None;
        }
        result
    }
}
