//! SFTP (`CUBEJS_DB_TYPE=sftp`, each file a table; `sftpfolders`, each
//! folder a table): the data files under a folder of an SSH server, read
//! through [`super::FilesDriver`]. SSH in pure Rust (`russh`).
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_HOST` | | the server |
//! | `CUBEJS_DB_PORT` | `22` | |
//! | `CUBEJS_DB_USER` | | |
//! | `CUBEJS_DB_PASS` | | the password, or: |
//! | `CUBEJS_DB_SFTP_PRIVATE_KEY` | | a private key (OpenSSH or PEM text) |
//! | `CUBEJS_DB_SFTP_PASSPHRASE` | | its passphrase, when encrypted |
//! | `CUBEJS_DB_SFTP_PATH` (or `CUBEJS_DB_NAME`) | the login folder | the folder read, with its subfolders |
//! | `CUBEJS_DB_SFTP_HOST_KEY` | | the server key's SHA-256 fingerprint (`SHA256:…`): any other is refused |
//!
//! Without `CUBEJS_DB_SFTP_HOST_KEY` the server's key is accepted and its
//! fingerprint logged, to be set there.

use std::sync::Arc;

use async_trait::async_trait;
use russh::client::{self, AuthResult, Handle};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use tokio::sync::Mutex;

use super::{hash, reader_of, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

/// Folders walked below the root.
pub const MAX_DEPTH: usize = 10;

#[derive(Clone)]
pub struct SftpConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub passphrase: Option<String>,
    /// `""`: the login folder.
    pub root: String,
    pub host_key: Option<String>,
}

impl std::fmt::Debug for SftpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SftpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("root", &self.root)
            .field("host_key", &self.host_key)
            .finish_non_exhaustive()
    }
}

impl SftpConfig {
    pub fn from_env_source(driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let read = reader_of(driver, env);
        let source = &driver.data_source;
        let host = source
            .host
            .clone()
            .map(|h| h.trim().trim_start_matches("sftp://").trim_end_matches('/').to_string())
            .filter(|h| !h.is_empty())
            .ok_or_else(|| DriverError::Config("SFTP needs CUBEJS_DB_HOST (the server)".to_string()))?;
        let user = source
            .user
            .clone()
            .filter(|u| !u.trim().is_empty())
            .ok_or_else(|| DriverError::Config("SFTP needs CUBEJS_DB_USER".to_string()))?;
        let private_key = read("CUBEJS_DB_SFTP_PRIVATE_KEY")?.map(|k| k.replace("\\n", "\n"));
        let password = source.password.clone().filter(|p| !p.is_empty());
        if private_key.is_none() && password.is_none() {
            return Err(DriverError::Config(
                "SFTP needs a password (CUBEJS_DB_PASS) or a private key (CUBEJS_DB_SFTP_PRIVATE_KEY)".to_string(),
            ));
        }
        if let Some(key) = &private_key {
            russh::keys::decode_secret_key(key, read("CUBEJS_DB_SFTP_PASSPHRASE")?.as_deref())
                .map_err(|e| DriverError::Config(format!("CUBEJS_DB_SFTP_PRIVATE_KEY cannot be read: {e}")))?;
        }
        Ok(Self {
            host,
            port: source.port.unwrap_or(22),
            user,
            password,
            private_key,
            passphrase: read("CUBEJS_DB_SFTP_PASSPHRASE")?,
            root: read("CUBEJS_DB_SFTP_PATH")?
                .or_else(|| source.database.clone())
                .unwrap_or_default()
                .trim()
                .trim_end_matches('/')
                .to_string(),
            host_key: read("CUBEJS_DB_SFTP_HOST_KEY")?,
        })
    }
}

/// Checks the server's key against the fingerprint configured, if any.
struct Checker {
    expected: Option<String>,
    host: String,
}

impl client::Handler for Checker {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> std::result::Result<bool, Self::Error> {
        let fingerprint = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.fingerprint(HashAlg::Sha256).to_string(),
            PublicKeyOrCertificate::Certificate(cert) => cert.public_key().fingerprint(HashAlg::Sha256).to_string(),
        };
        match &self.expected {
            Some(expected) => Ok(expected.trim() == fingerprint),
            None => {
                log::warn!(
                    "SFTP: {}'s key {fingerprint} accepted unchecked; set CUBEJS_DB_SFTP_HOST_KEY={fingerprint} to pin it",
                    self.host
                );
                Ok(true)
            }
        }
    }
}

struct Session {
    _ssh: Handle<Checker>,
    sftp: SftpSession,
}

pub struct SftpRemote {
    config: SftpConfig,
    session: Mutex<Option<Session>>,
}

impl SftpRemote {
    pub fn new(config: SftpConfig) -> Self {
        Self { config, session: Mutex::new(None) }
    }

    fn error(message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: "sftp".to_string(), message: format!("SFTP: {message}") }
    }

    async fn connect(&self) -> Result<Session> {
        let config = Arc::new(client::Config {
            inactivity_timeout: Some(std::time::Duration::from_secs(60)),
            ..Default::default()
        });
        let checker = Checker { expected: self.config.host_key.clone(), host: self.config.host.clone() };
        let addr = (self.config.host.as_str(), self.config.port);
        let mut ssh = tokio::time::timeout(std::time::Duration::from_secs(30), client::connect(config, addr, checker))
            .await
            .map_err(|_| Self::error(format!("{}:{}: no answer in 30s", self.config.host, self.config.port)))?
            .map_err(|e| match e {
                russh::Error::UnknownKey => Self::error(format!(
                    "{}'s key is not the one in CUBEJS_DB_SFTP_HOST_KEY",
                    self.config.host
                )),
                e => Self::error(format!("{}:{}: {e}", self.config.host, self.config.port)),
            })?;
        let auth = match &self.config.private_key {
            Some(pem) => {
                let key = russh::keys::decode_secret_key(pem, self.config.passphrase.as_deref()).map_err(Self::error)?;
                let hash = ssh.best_supported_rsa_hash().await.map_err(Self::error)?.flatten();
                ssh.authenticate_publickey(&self.config.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                    .await
                    .map_err(Self::error)?
            }
            None => ssh
                .authenticate_password(&self.config.user, self.config.password.clone().unwrap_or_default())
                .await
                .map_err(Self::error)?,
        };
        if !matches!(auth, AuthResult::Success) {
            return Err(Self::error(format!("the server refused {}'s credentials", self.config.user)));
        }
        let channel = ssh.channel_open_session().await.map_err(Self::error)?;
        channel.request_subsystem(true, "sftp").await.map_err(Self::error)?;
        let sftp = SftpSession::new(channel.into_stream()).await.map_err(Self::error)?;
        Ok(Session { _ssh: ssh, sftp })
    }

    async fn root(&self, sftp: &SftpSession) -> Result<String> {
        if self.config.root.is_empty() {
            sftp.canonicalize(".").await.map_err(Self::error)
        } else {
            Ok(self.config.root.clone())
        }
    }
}

#[async_trait]
impl Remote for SftpRemote {
    fn label(&self) -> &'static str {
        "SFTP"
    }

    fn identity(&self) -> String {
        format!(
            "sftp\0{}\0{}\0{}\0{}\0{}",
            self.config.host,
            self.config.port,
            self.config.user,
            self.config.root,
            hash(&format!(
                "{}\0{}",
                self.config.password.as_deref().unwrap_or(""),
                self.config.private_key.as_deref().unwrap_or("")
            ))
        )
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        let mut session = self.session.lock().await;
        *session = Some(self.connect().await?);
        let sftp = &session.as_ref().expect("just set").sftp;
        let root = self.root(sftp).await?;
        let mut out = Vec::new();
        let mut pending = vec![(root.clone(), 0usize)];
        while let Some((dir, depth)) = pending.pop() {
            let entries = sftp.read_dir(dir.as_str()).await.map_err(|e| Self::error(format!("{dir}: {e}")))?;
            for entry in entries {
                let name = entry.file_name();
                if name == "." || name == ".." {
                    continue;
                }
                let full = format!("{}/{name}", dir.trim_end_matches('/'));
                let meta = entry.metadata();
                if meta.is_dir() {
                    if depth < MAX_DEPTH {
                        pending.push((full, depth + 1));
                    }
                } else if meta.file_type().is_file() {
                    out.push(RemoteFile {
                        path: super::relative(&full, &root),
                        size: meta.size,
                        modified: meta.mtime.map(|t| t.to_string()),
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
        let result = session
            .as_ref()
            .expect("just set")
            .sftp
            .read(file.handle.as_str())
            .await
            .map_err(|e| Self::error(format!("{}: {e}", file.path)));
        if result.is_err() {
            *session = None;
        }
        result
    }
}
