//! The STORAGE: files of a workspace's `storage` folders, kept in an object
//! store with the S3 API (an embedded Apache Ozone, see `start-all.sh`).
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBE_STORAGE_ENDPOINT` | | the S3 endpoint (`http://127.0.0.1:9878`); unset, the STORAGE is off |
//! | `CUBE_STORAGE_BUCKET` | `cube-storage` | created at start when missing |
//! | `CUBE_STORAGE_ACCESS_KEY` / `_SECRET_KEY` | `cube` | any value on a non-secure Ozone |
//! | `CUBE_STORAGE_REGION` | `us-east-1` | |
//! | `CUBE_STORAGE_MAX_UPLOAD_MB` | `512` | the largest file an upload takes |
//!
//! A file is the key `<workspace>/<folder>/<name>`: renaming or moving a
//! folder touches no file. Each workspace has two root storage folders,
//! `public` (whoever views the organization reads it) and `private` (the
//! workspace's only); see [`root_folders`].

use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;
use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use aws_sdk_s3::primitives::ByteStream;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::authz::Relationship;
use super::handlers::folders::folder_ref;
use super::handlers::organizations::organization_ref;
use super::store::{Folder, Store, StoreTx};

/// The `kind` of the folders that hold files.
pub const KIND: &str = "storage";
/// The root folder whoever views the organization reads.
pub const PUBLIC: &str = "public";
/// The root folder only the workspace reaches.
pub const PRIVATE: &str = "private";
/// Who the audit columns name for the root folders.
pub const CREATED_BY: &str = "system";

pub const DEFAULT_BUCKET: &str = "cube-storage";
pub const DEFAULT_MAX_UPLOAD_MB: usize = 512;

/// The largest upload (`CUBE_STORAGE_MAX_UPLOAD_MB`), in bytes.
pub fn max_upload() -> usize {
    std::env::var("CUBE_STORAGE_MAX_UPLOAD_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_MAX_UPLOAD_MB)
        .saturating_mul(1024 * 1024)
}

/// Whether `path` (with its base path) is a file upload's route,
/// `…/v1/folders/{id}/files/{name}`, whose body limit is [`max_upload`].
pub fn is_file_path(path: &str) -> bool {
    let Some(at) = path.find("/v1/folders/") else {
        return false;
    };
    let rest = &path[at + "/v1/folders/".len()..];
    let mut parts = rest.splitn(3, '/');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(id), Some("files"), Some(name)) if !id.is_empty() && !name.is_empty()
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
    pub modified: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct FileBody {
    pub bytes: Bytes,
    pub content_type: Option<String>,
}

/// The object store the files live in.
#[async_trait]
pub trait FileStore: Send + Sync + std::fmt::Debug {
    /// The files directly under `prefix` (which ends in `/`), by name.
    async fn list(&self, prefix: &str) -> Result<Vec<FileEntry>, String>;
    async fn put(&self, key: &str, body: Bytes, content_type: Option<&str>) -> Result<(), String>;
    /// `None` when there is no such file.
    async fn get(&self, key: &str) -> Result<Option<FileBody>, String>;
    async fn exists(&self, key: &str) -> Result<bool, String>;
    async fn delete(&self, key: &str) -> Result<(), String>;
    async fn copy(&self, from: &str, to: &str) -> Result<(), String>;
    /// Whether any file starts with `prefix`.
    async fn any_under(&self, prefix: &str) -> Result<bool, String>;
    /// Deletes every file starting with `prefix`; how many.
    async fn delete_under(&self, prefix: &str) -> Result<usize, String>;
    /// Every file starting with `prefix`, at any depth: its key after
    /// `prefix`, size and time.
    async fn walk(&self, prefix: &str) -> Result<Vec<(String, FileEntry)>, String>;
}

/// The key of a file.
pub fn key(workspace: Uuid, folder: Uuid, name: &str) -> String {
    format!("{workspace}/{folder}/{name}")
}

/// The prefix of a folder's files.
pub fn folder_prefix(workspace: Uuid, folder: Uuid) -> String {
    format!("{workspace}/{folder}/")
}

/// A file name: trimmed, 1-255 bytes, no `/`, `\` or control characters,
/// not `.` or `..`.
pub fn file_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("The file name cannot be empty".into());
    }
    if name.len() > 255 {
        return Err("The file name takes at most 255 bytes".into());
    }
    if name == "." || name == ".." || name.chars().any(|c| c == '/' || c == '\\' || c.is_control())
    {
        return Err("The file name cannot be . or .., nor hold /, \\ or control characters".into());
    }
    Ok(name.to_string())
}

// ------------------------------------------------------------------- S3

#[derive(Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
    pub region: String,
}

impl std::fmt::Debug for S3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .finish_non_exhaustive()
    }
}

impl S3Config {
    /// `None` when `CUBE_STORAGE_ENDPOINT` is unset: the STORAGE is off.
    pub fn from_env() -> Result<Option<Self>, String> {
        let var = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let Some(endpoint) = var("CUBE_STORAGE_ENDPOINT") else {
            return Ok(None);
        };
        if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
            return Err(format!("CUBE_STORAGE_ENDPOINT {endpoint} is not an http(s) URL"));
        }
        let bucket = var("CUBE_STORAGE_BUCKET").unwrap_or_else(|| DEFAULT_BUCKET.into());
        let valid = (3..=63).contains(&bucket.len())
            && bucket
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.');
        if !valid {
            return Err(format!(
                "CUBE_STORAGE_BUCKET {bucket} is not a bucket name (3-63 lowercase letters, digits, '-', '.')"
            ));
        }
        Ok(Some(Self {
            endpoint: endpoint.trim_end_matches('/').to_string(),
            bucket,
            access_key: var("CUBE_STORAGE_ACCESS_KEY").unwrap_or_else(|| "cube".into()),
            secret_key: var("CUBE_STORAGE_SECRET_KEY").unwrap_or_else(|| "cube".into()),
            region: var("CUBE_STORAGE_REGION").unwrap_or_else(|| "us-east-1".into()),
        }))
    }
}

#[derive(Debug)]
pub struct S3FileStore {
    client: aws_sdk_s3::Client,
    bucket: String,
}

fn s3_error(what: &str, e: impl std::fmt::Display) -> String {
    format!("Storage: {what}: {e}")
}

impl S3FileStore {
    /// The client, with the bucket created when missing.
    pub async fn connect(config: S3Config) -> Result<Self, String> {
        let credentials = Credentials::new(
            config.access_key.clone(),
            config.secret_key.clone(),
            None,
            None,
            "cube-storage",
        );
        let client = aws_sdk_s3::Client::from_conf(
            aws_sdk_s3::config::Builder::new()
                .behavior_version(BehaviorVersion::latest())
                .region(Region::new(config.region.clone()))
                .credentials_provider(credentials)
                .endpoint_url(config.endpoint.clone())
                .force_path_style(true)
                .timeout_config(
                    aws_sdk_s3::config::timeout::TimeoutConfig::builder()
                        .operation_timeout(std::time::Duration::from_secs(600))
                        .build(),
                )
                .build(),
        );
        let store = Self { client, bucket: config.bucket };
        if store.client.head_bucket().bucket(&store.bucket).send().await.is_err() {
            store
                .client
                .create_bucket()
                .bucket(&store.bucket)
                .send()
                .await
                .map_err(|e| {
                    s3_error(
                        &format!("cannot create bucket {} at {}", store.bucket, config.endpoint),
                        aws_sdk_s3::error::DisplayErrorContext(e),
                    )
                })?;
        }
        Ok(store)
    }

    async fn keys_under(&self, prefix: &str, delimiter: bool) -> Result<Vec<(String, u64, Option<DateTime<Utc>>)>, String> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut request = self.client.list_objects_v2().bucket(&self.bucket).prefix(prefix);
            if delimiter {
                request = request.delimiter("/");
            }
            if let Some(t) = &token {
                request = request.continuation_token(t);
            }
            let page = request
                .send()
                .await
                .map_err(|e| s3_error("list", aws_sdk_s3::error::DisplayErrorContext(e)))?;
            for o in page.contents() {
                let Some(key) = o.key() else { continue };
                let modified = o
                    .last_modified()
                    .and_then(|t| DateTime::<Utc>::from_timestamp(t.secs(), t.subsec_nanos()));
                out.push((key.to_string(), o.size().unwrap_or(0).max(0) as u64, modified));
            }
            match page.next_continuation_token() {
                Some(t) if page.is_truncated().unwrap_or(false) => token = Some(t.to_string()),
                _ => return Ok(out),
            }
        }
    }
}

#[async_trait]
impl FileStore for S3FileStore {
    async fn walk(&self, prefix: &str) -> Result<Vec<(String, FileEntry)>, String> {
        Ok(self
            .keys_under(prefix, false)
            .await?
            .into_iter()
            .filter_map(|(key, size, modified)| {
                let rest = key.strip_prefix(prefix)?.to_string();
                let name = rest.rsplit('/').next().unwrap_or_default().to_string();
                (!name.is_empty()).then_some((rest, FileEntry { name, size, modified }))
            })
            .collect())
    }

    async fn list(&self, prefix: &str) -> Result<Vec<FileEntry>, String> {
        let mut files: Vec<FileEntry> = self
            .keys_under(prefix, true)
            .await?
            .into_iter()
            .filter_map(|(key, size, modified)| {
                let name = key.strip_prefix(prefix)?;
                (!name.is_empty() && !name.contains('/')).then(|| FileEntry {
                    name: name.to_string(),
                    size,
                    modified,
                })
            })
            .collect();
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(files)
    }

    async fn put(&self, key: &str, body: Bytes, content_type: Option<&str>) -> Result<(), String> {
        let mut request = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .body(ByteStream::from(body));
        if let Some(t) = content_type {
            request = request.content_type(t);
        }
        request
            .send()
            .await
            .map(|_| ())
            .map_err(|e| s3_error("upload", aws_sdk_s3::error::DisplayErrorContext(e)))
    }

    async fn get(&self, key: &str) -> Result<Option<FileBody>, String> {
        let answer = match self.client.get_object().bucket(&self.bucket).key(key).send().await {
            Ok(answer) => answer,
            Err(e) => {
                if e.as_service_error().is_some_and(|s| s.is_no_such_key()) {
                    return Ok(None);
                }
                return Err(s3_error("download", aws_sdk_s3::error::DisplayErrorContext(e)));
            }
        };
        let content_type = answer.content_type().map(str::to_string);
        let bytes = answer
            .body
            .collect()
            .await
            .map_err(|e| s3_error("download", e))?
            .into_bytes();
        Ok(Some(FileBody { bytes, content_type }))
    }

    async fn exists(&self, key: &str) -> Result<bool, String> {
        match self.client.head_object().bucket(&self.bucket).key(key).send().await {
            Ok(_) => Ok(true),
            Err(e) if e.as_service_error().is_some_and(|s| s.is_not_found()) => Ok(false),
            Err(e) => Err(s3_error("read", aws_sdk_s3::error::DisplayErrorContext(e))),
        }
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .map(|_| ())
            .map_err(|e| s3_error("delete", aws_sdk_s3::error::DisplayErrorContext(e)))
    }

    async fn copy(&self, from: &str, to: &str) -> Result<(), String> {
        let source = format!("{}/{}", self.bucket, encode_key(from));
        self.client
            .copy_object()
            .bucket(&self.bucket)
            .copy_source(source)
            .key(to)
            .send()
            .await
            .map(|_| ())
            .map_err(|e| s3_error("copy", aws_sdk_s3::error::DisplayErrorContext(e)))
    }

    async fn any_under(&self, prefix: &str) -> Result<bool, String> {
        let page = self
            .client
            .list_objects_v2()
            .bucket(&self.bucket)
            .prefix(prefix)
            .max_keys(1)
            .send()
            .await
            .map_err(|e| s3_error("list", aws_sdk_s3::error::DisplayErrorContext(e)))?;
        Ok(!page.contents().is_empty())
    }

    async fn delete_under(&self, prefix: &str) -> Result<usize, String> {
        let keys = self.keys_under(prefix, false).await?;
        for (key, _, _) in &keys {
            self.delete(key).await?;
        }
        Ok(keys.len())
    }
}

/// A key as a `CopySource` takes it: percent-encoded, `/` kept.
fn encode_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for b in key.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// --------------------------------------------------------------- memory

/// Files in memory, for tests.
#[derive(Debug, Default)]
pub struct MemoryFileStore {
    files: Mutex<BTreeMap<String, FileBody>>,
}

#[async_trait]
impl FileStore for MemoryFileStore {
    async fn walk(&self, prefix: &str) -> Result<Vec<(String, FileEntry)>, String> {
        let files = self.files.lock().unwrap();
        Ok(files
            .iter()
            .filter_map(|(key, body)| {
                let rest = key.strip_prefix(prefix)?.to_string();
                let name = rest.rsplit('/').next().unwrap_or_default().to_string();
                (!name.is_empty()).then_some((
                    rest,
                    FileEntry { name, size: body.bytes.len() as u64, modified: None },
                ))
            })
            .collect())
    }

    async fn list(&self, prefix: &str) -> Result<Vec<FileEntry>, String> {
        let files = self.files.lock().unwrap();
        Ok(files
            .iter()
            .filter_map(|(key, body)| {
                let name = key.strip_prefix(prefix)?;
                (!name.contains('/')).then(|| FileEntry {
                    name: name.to_string(),
                    size: body.bytes.len() as u64,
                    modified: None,
                })
            })
            .collect())
    }

    async fn put(&self, key: &str, bytes: Bytes, content_type: Option<&str>) -> Result<(), String> {
        self.files.lock().unwrap().insert(
            key.to_string(),
            FileBody { bytes, content_type: content_type.map(str::to_string) },
        );
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Option<FileBody>, String> {
        Ok(self.files.lock().unwrap().get(key).cloned())
    }

    async fn exists(&self, key: &str) -> Result<bool, String> {
        Ok(self.files.lock().unwrap().contains_key(key))
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        self.files.lock().unwrap().remove(key);
        Ok(())
    }

    async fn copy(&self, from: &str, to: &str) -> Result<(), String> {
        let mut files = self.files.lock().unwrap();
        let body = files.get(from).cloned().ok_or_else(|| format!("no file {from}"))?;
        files.insert(to.to_string(), body);
        Ok(())
    }

    async fn any_under(&self, prefix: &str) -> Result<bool, String> {
        Ok(self.files.lock().unwrap().keys().any(|k| k.starts_with(prefix)))
    }

    async fn delete_under(&self, prefix: &str) -> Result<usize, String> {
        let mut files = self.files.lock().unwrap();
        let before = files.len();
        files.retain(|k, _| !k.starts_with(prefix));
        Ok(before - files.len())
    }
}

// ---------------------------------------------------------- root folders

/// Whether `folder` is one of a workspace's two root storage folders.
pub fn is_root(folder: &Folder) -> bool {
    folder.kind == KIND && folder.parent_id.is_none()
}

/// The relationships of a root storage folder: its workspace, the
/// workspace's file permissions, and, for `public`, the organization.
pub fn root_placement(folder: &Folder, organization: Uuid) -> Vec<Relationship> {
    let mut rels = super::handlers::folders::placement(folder);
    if folder.name == PUBLIC {
        rels.push(Relationship {
            resource: folder_ref(folder.id),
            relation: "organization",
            subject: organization_ref(organization),
        });
    }
    rels
}

/// Creates, in `tx`, the root storage folders `ws` lacks; their
/// relationships, for the caller to write before committing.
pub async fn root_folders(
    tx: &StoreTx<'_>,
    ws: Uuid,
    organization: Uuid,
) -> Result<Vec<Relationship>, super::store::StoreError> {
    let existing = tx.folders_of_workspace(ws).await?;
    let mut rels = Vec::new();
    for name in [PUBLIC, PRIVATE] {
        if existing.iter().any(|f| f.kind == KIND && f.parent_id.is_none() && f.name == name) {
            continue;
        }
        let folder = tx.create_folder(ws, None, name, false, CREATED_BY, KIND).await?;
        rels.extend(root_placement(&folder, organization));
    }
    Ok(rels)
}

/// At start: every workspace gets the root storage folders it lacks (those
/// made before the STORAGE existed). Idempotent; returns how many
/// workspaces gained them.
pub async fn ensure_root_folders(store: &Store, authz: &dyn super::Authz) -> Result<usize, String> {
    let db = |e| format!("storage: cannot read or write the folders: {e}");
    let mut added = 0;
    for org in store.organization_ids().await.map_err(db)? {
        for ws in store.workspaces_of_organization(org).await.map_err(db)? {
            let folders = store.folders_of_workspace(ws.id).await.map_err(db)?;
            let has = |name: &str| {
                folders.iter().any(|f| f.kind == KIND && f.parent_id.is_none() && f.name == name)
            };
            if has(PUBLIC) && has(PRIVATE) {
                continue;
            }
            let tx = store.transaction().await.map_err(db)?;
            if !tx.lock_workspace(ws.id).await.map_err(db)? {
                continue;
            }
            let rels = root_folders(&tx, ws.id, org).await.map_err(db)?;
            if !rels.is_empty() {
                authz.touch(&rels).await.map_err(|e| {
                    format!("Cannot write the storage folders to SpiceDB (SPICEDB_ENDPOINT): {e}")
                })?;
            }
            tx.commit().await.map_err(db)?;
            added += 1;
        }
    }
    if added > 0 {
        tracing::info!("storage: {added} workspaces got their public and private folders");
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_paths() {
        assert_eq!(file_name(" a b.csv ").unwrap(), "a b.csv");
        for bad in ["", " ", ".", "..", "a/b", "a\\b", "a\nb"] {
            assert!(file_name(bad).is_err(), "{bad:?}");
        }
        assert!(file_name(&"x".repeat(256)).is_err());
        assert!(is_file_path("/cubejs-api/v1/folders/abc/files/x.csv"));
        assert!(is_file_path("/v1/folders/abc/files/x"));
        assert!(!is_file_path("/v1/folders/abc/files"));
        assert!(!is_file_path("/v1/folders/abc"));
        assert!(!is_file_path("/v1/objects/abc/files/x"));
        assert_eq!(encode_key("w/f/a b%ç.csv"), "w/f/a%20b%25%C3%A7.csv");
    }

    #[tokio::test]
    async fn memory_store_lists_one_level() {
        let s = MemoryFileStore::default();
        s.put("w/f/a.txt", Bytes::from_static(b"1"), Some("text/plain")).await.unwrap();
        s.put("w/f/b.txt", Bytes::from_static(b"22"), None).await.unwrap();
        s.put("w/g/c.txt", Bytes::from_static(b"3"), None).await.unwrap();
        let names: Vec<_> = s.list("w/f/").await.unwrap().into_iter().map(|f| (f.name, f.size)).collect();
        assert_eq!(names, [("a.txt".to_string(), 1), ("b.txt".to_string(), 2)]);
        assert!(s.any_under("w/g/").await.unwrap());
        s.copy("w/f/a.txt", "w/g/a.txt").await.unwrap();
        assert_eq!(s.delete_under("w/g/").await.unwrap(), 2);
        assert!(!s.any_under("w/g/").await.unwrap());
    }
}
