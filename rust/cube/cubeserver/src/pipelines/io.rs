//! What a run reaches on this server, as the user it runs as: the
//! workspace's Storage (`read_files` / `write_files` on each folder) and its
//! connections (the SQL runner's RBAC rewrite to read, `sql_write` to write).

use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use cubeplanner::Dialect;
use serde_json::Value;
use uuid::Uuid;

use super::definition::Node;
use super::engine::{Conn, Io, SourceFile};
use crate::app::AppState;
use crate::handlers::sql_runner::PipelineConnection;
use crate::rbac::handlers::folders::visible_folder;
use crate::rbac::storage::{self, FileStore};
use crate::rbac::store::Folder;
use crate::services::RequestContext;

/// Files a source reads at most (a glob).
pub const MAX_FILES: usize = 1000;

pub struct ServerIo {
    pub state: AppState,
    pub ctx: RequestContext,
    pub workspace: Uuid,
}

/// `public/Reports/2026`: a folder's names from its root.
pub fn folder_path(folders: &[Folder], folder: &Folder) -> String {
    let mut names = vec![folder.name.clone()];
    let mut parent = folder.parent_id;
    while let Some(id) = parent {
        let Some(f) = folders.iter().find(|f| f.id == id) else { break };
        if names.len() > folders.len() {
            break;
        }
        names.push(f.name.clone());
        parent = f.parent_id;
    }
    names.reverse();
    names.join("/")
}

/// Whether `name` matches `pattern` (`*` any run, `?` one character).
pub fn glob(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

impl ServerIo {
    fn files(&self) -> Result<&dyn FileStore, String> {
        let rbac = self.state.rbac.as_ref().ok_or("The Storage needs RBAC")?;
        rbac.storage.get().map(|s| s.as_ref()).ok_or_else(|| "The Storage is not configured".to_string())
    }

    fn user(&self) -> Result<&str, String> {
        self.ctx.user.as_deref().ok_or_else(|| "No user to run as".to_string())
    }

    /// The storage folder at `path` (`public/raw`), after `permission`
    /// (`read` / `write`) on it.
    async fn folder(&self, path: &str, permission: &'static str) -> Result<Folder, String> {
        let rbac = self.state.rbac.as_ref().ok_or("The Storage needs RBAC")?;
        let path = path.trim().trim_matches('/');
        if path.is_empty() {
            return Err("Choose a Storage folder".into());
        }
        let folders: Vec<Folder> = rbac
            .store
            .folders_of_workspace(self.workspace)
            .await
            .map_err(|e| format!("Storage: {e}"))?
            .into_iter()
            .filter(|f| f.kind == storage::KIND)
            .collect();
        let found = folders
            .iter()
            .find(|f| folder_path(&folders, f) == path || f.id.to_string() == path)
            .or_else(|| folders.iter().find(|f| folder_path(&folders, f).eq_ignore_ascii_case(path)))
            .ok_or_else(|| format!("No Storage folder {path}"))?;
        visible_folder(rbac, found.id, permission, self.user()?)
            .await
            .map_err(|e| format!("Storage folder {path}: {}", e.body.error))
    }
}

impl ServerIo {
    /// The Azure Storage account of `connection`, once the user who runs may
    /// read it (as any connection a pipeline reads).
    async fn azure(&self, connection: &str) -> Result<cubedriver::azure_storage::AzureStorageDriver, String> {
        if connection.is_empty() {
            return Err("Choose an Azure Storage connection".into());
        }
        self.connection(connection, false).await?;
        crate::orchestrator_adapter::azure_storage(connection)
    }
}

struct ServerConn {
    state: AppState,
    ctx: RequestContext,
    conn: PipelineConnection,
}

#[async_trait]
impl Conn for ServerConn {
    fn dialect(&self) -> Dialect {
        self.conn.dialect
    }

    async fn read(&self, sql: &str, limit: u64) -> Result<Vec<Value>, String> {
        let _ = &self.state;
        self.conn.read(&self.ctx, sql, limit).await.map_err(|e| e.body.error)
    }

    async fn execute(&self, sql: String) -> Result<(), String> {
        self.conn.execute(&self.ctx, sql).await.map_err(|e| e.body.error)
    }
}

#[async_trait]
impl Io for ServerIo {
    async fn read_files(&self, path: &str) -> Result<Vec<(String, Bytes)>, String> {
        let path = path.trim().trim_matches('/');
        let (dir, name) = path.rsplit_once('/').ok_or_else(|| format!("{path}: give the folder and the file (public/raw/file.csv)"))?;
        let folder = self.folder(dir, "read").await?;
        let files = self.files()?;
        let mut out = Vec::new();
        if name.contains(['*', '?']) {
            let mut entries = files.list(&storage::folder_prefix(folder.workspace_id, folder.id)).await?;
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            for e in entries.into_iter().filter(|e| glob(name, &e.name)).take(MAX_FILES) {
                if let Some(body) = files.get(&storage::key(folder.workspace_id, folder.id, &e.name)).await? {
                    out.push((e.name.clone(), body.bytes));
                }
            }
        } else {
            let name = storage::file_name(name)?;
            let body = files.get(&storage::key(folder.workspace_id, folder.id, &name)).await?.ok_or_else(|| format!("No file {path}"))?;
            out.push((name, body.bytes));
        }
        Ok(out)
    }

    async fn write_file(&self, folder: &str, name: &str, bytes: Bytes, content_type: &str, overwrite: bool) -> Result<String, String> {
        let f = self.folder(folder, "write").await?;
        let files = self.files()?;
        let mut name = storage::file_name(name)?;
        if !overwrite {
            let (stem, ext) = match name.rfind('.') {
                Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
                _ => (name.clone(), String::new()),
            };
            let mut n = 1;
            while files.exists(&storage::key(f.workspace_id, f.id, &name)).await? {
                n += 1;
                name = format!("{stem}-{n}{ext}");
                if n > 10_000 {
                    return Err("Too many files with this name".into());
                }
            }
        }
        files.put(&storage::key(f.workspace_id, f.id, &name), bytes, Some(content_type)).await?;
        let rbac = self.state.rbac.as_ref().ok_or("The Storage needs RBAC")?;
        let all = rbac.store.folders_of_workspace(self.workspace).await.map_err(|e| e.to_string())?;
        Ok(format!("{}/{name}", folder_path(&all, &f)))
    }

    async fn connection(&self, name: &str, write: bool) -> Result<Arc<dyn Conn>, String> {
        if name.trim().is_empty() {
            return Err("Choose a connection".into());
        }
        let conn = PipelineConnection::open(&self.state, &self.ctx, name.trim(), write).await.map_err(|e| {
            if e.status == axum::http::StatusCode::FORBIDDEN && write {
                format!("Writing into {name} needs the permission \"Write with SQL\"")
            } else {
                format!("{name}: {}", e.body.error)
            }
        })?;
        Ok(Arc::new(ServerConn { state: self.state.clone(), ctx: self.ctx.clone(), conn }))
    }

    async fn sample_source_files(&self, node: &Node, max: usize) -> Result<Vec<SourceFile>, String> {
        if node.kind != "source.azure" {
            return self.list_source_files(node, max).await;
        }
        let c = &node.config;
        let text = |k: &str| c[k].as_str().unwrap_or("").trim().to_string();
        let account = self.azure(&text("connection")).await?;
        let pattern = match text("pattern") {
            p if p.is_empty() => "*".to_string(),
            p => p,
        };
        let keep = |path: &str| !path.ends_with('/') && glob(&pattern, path.rsplit('/').next().unwrap_or(path));
        let mut files: Vec<SourceFile> = account
            .blobs_sample(&text("container"), &text("prefix"), max, keep)
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|b| SourceFile { name: b.path, size: b.size, modified: b.last_modified })
            .collect();
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(files)
    }
    async fn list_source_files(&self, node: &Node, max: usize) -> Result<Vec<SourceFile>, String> {
        let c = &node.config;
        let text = |k: &str| c[k].as_str().unwrap_or("").trim().to_string();
        match node.kind.as_str() {
            "source.storage" => {
                let path = text("path");
                let path = path.trim_matches('/');
                let (dir, name) = path.rsplit_once('/').ok_or_else(|| format!("{path}: give the folder and the file (public/raw/file.csv)"))?;
                let folder = self.folder(dir, "read").await?;
                let mut files: Vec<SourceFile> = self
                    .files()?
                    .list(&storage::folder_prefix(folder.workspace_id, folder.id))
                    .await?
                    .into_iter()
                    .filter(|e| if name.contains(['*', '?']) { glob(name, &e.name) } else { e.name == name })
                    .map(|e| SourceFile { name: e.name, size: e.size, modified: String::new() })
                    .collect();
                files.sort_by(|a, b| a.name.cmp(&b.name));
                files.truncate(max);
                Ok(files)
            }
            "source.azure" => {
                let connection = text("connection");
                let account = self.azure(&connection).await?;
                let pattern = match text("pattern") {
                    p if p.is_empty() => "*".to_string(),
                    p => p,
                };
                let prefix = text("prefix");
                let mut files: Vec<SourceFile> = Vec::new();
                // Only the files that match count toward the cap: the container may hold
                // millions of others listed before them.
                let keep = |path: &str| !path.ends_with('/') && glob(&pattern, path.rsplit('/').next().unwrap_or(path));
                for b in account
                    .blobs_matching(&text("container"), &prefix, azure_listing_cap(max), keep)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    files.push(SourceFile { name: b.path, size: b.size, modified: b.last_modified });
                }
                files.sort_by(|a, b| a.name.cmp(&b.name));
                files.truncate(max);
                Ok(files)
            }
            _ => Err(format!("{}: no files here", node.kind)),
        }
    }

    async fn fetch_source_file(&self, node: &Node, name: &str, dest: &std::path::Path) -> Result<u64, String> {
        let c = &node.config;
        let text = |k: &str| c[k].as_str().unwrap_or("").trim().to_string();
        match node.kind.as_str() {
            "source.storage" => {
                let path = text("path");
                let dir = path.trim_matches('/').rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
                let folder = self.folder(&dir, "read").await?;
                let name = storage::file_name(name)?;
                let body = self.files()?.get(&storage::key(folder.workspace_id, folder.id, &name)).await?.ok_or_else(|| format!("No file {dir}/{name}"))?;
                tokio::fs::write(dest, &body.bytes).await.map_err(|e| e.to_string())?;
                Ok(body.bytes.len() as u64)
            }
            "source.azure" => {
                let account = self.azure(&text("connection")).await?;
                account.download_to(&text("container"), name, dest).await.map_err(|e| e.to_string())
            }
            _ => Err(format!("{}: no files here", node.kind)),
        }
    }

    async fn read_source_header(&self, node: &Node, name: &str) -> Result<serde_json::Value, String> {
        if node.kind != "source.azure" {
            return Err(format!("{}: HDF5 headers are read from Azure Storage only", node.kind));
        }
        let c = &node.config;
        let text = |k: &str| c[k].as_str().unwrap_or("").trim().to_string();
        let account = self.azure(&text("connection")).await?;
        let header = account.h5_header(&text("container"), name).await.map_err(|e| e.to_string())?;
        Ok(header.json.unwrap_or_else(|| serde_json::json!({})))
    }

    fn private_network(&self) -> bool {
        std::env::var("CUBE_PIPELINES_PRIVATE_NETWORK").is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "yes"))
    }
    /// With the server's SMTP (CUBE_SMTP_*): its credentials never leave the
    /// server, and are never shown.
    async fn send_mail(&self, to: &str, subject: &str, text: &str) -> Result<(), String> {
        let rbac = self.state.rbac.as_ref().ok_or("E-mail needs RBAC")?;
        let mailer = rbac.accounts().mailer.clone();
        if format!("{mailer:?}").starts_with("LogMailer") {
            return Err("This server has no SMTP configured (CUBE_SMTP_HOST)".into());
        }
        mailer
            .send(crate::rbac::accounts::mailer::Mail { to: to.to_string(), subject: subject.to_string(), text: text.to_string() })
            .await
    }
}

/// The files an Azure listing reads at most: those asked for (Azure answers in name order,
/// so the first ones are the first by name), never more than a run lists.
fn azure_listing_cap(max: usize) -> usize {
    max.min(super::engine::MAX_LISTED_FILES)
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn an_azure_listing_stops_at_the_files_asked_for() {
        // A preview asks for 5: the listing stops there, not at the million a run may list.
        assert_eq!(super::azure_listing_cap(5), 5);
        assert_eq!(super::azure_listing_cap(10_001), 10_001);
        assert_eq!(super::azure_listing_cap(usize::MAX), super::super::engine::MAX_LISTED_FILES);
    }

    #[test]
    fn globs_match_names() {
        assert!(glob("*.csv", "a.csv"));
        assert!(glob("sales-202?-*.dat", "sales-2026-01.dat"));
        assert!(!glob("*.csv", "a.csv.gz"));
        assert!(glob("*", ""));
    }
}
