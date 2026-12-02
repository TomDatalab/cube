//! Where each entity's data lives, and the records that say which
//! credentials have been shown to read it.
//!
//! * An entity (a property, page, channel, ad account...) has its own
//!   directory, `<cache root>/entities/<hex SHA-256 of schema, scope and
//!   entity id>`: no secret names it, so a new token, or another entity
//!   added to the connection, finds the same history.
//! * `<cache root>/.gate/` holds, per entity, the SHA-256 of each
//!   credential a live check proved can read it (`verified-<dir name>`),
//!   the entities a connection found through the API
//!   (`discovered-<connection>`) and the entities whose rows were taken
//!   over from the connection's cache of before (`adopted-<connection>`).
//!   It is outside every directory a connection's DuckDB may read, like
//!   TikTok's `.secrets`; the directory is 0700 and its files 0600.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Hashes of credentials kept per entity: the newest ones (a connection
/// alternating between a few credentials does not re-verify each time).
const KEPT_HASHES: usize = 16;

/// The hex SHA-256 of `text`.
pub fn hex_sha256(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The cache root of a connection whose own directory is `connection`.
pub fn root_of(connection: &Path) -> PathBuf {
    connection
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `entity`'s directory under `root`.
pub fn entity_dir(root: &Path, schema: &str, scope: &str, entity: &str) -> PathBuf {
    root.join("entities")
        .join(hex_sha256(&format!("{schema}\0{scope}\0{entity}")))
}

fn gate_dir(root: &Path) -> PathBuf {
    root.join(".gate")
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read_list(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Vec<String>>(&text).ok()
}

/// Writes `list` to `path` atomically, the directory 0700 and the file 0600.
fn write_list(path: &Path, list: &[String]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.{}.{}.tmp",
        name_of(path),
        std::process::id(),
        TMP.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = (|| {
        let mut file = options.open(&tmp)?;
        file.write_all(serde_json::to_string(list).unwrap_or_default().as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

static TMP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One read-modify-write of a record at a time in the process.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn verified_path(root: &Path, entity_dir: &Path) -> PathBuf {
    gate_dir(root).join(format!("verified-{}", name_of(entity_dir)))
}

/// Whether a credential of SHA-256 `hash` has been shown to read the
/// entity of `entity_dir`.
pub fn is_verified(root: &Path, entity_dir: &Path, hash: &str) -> bool {
    read_list(&verified_path(root, entity_dir)).is_some_and(|l| l.iter().any(|h| h == hash))
}

/// Notes that a credential of SHA-256 `hash` can read the entity of
/// `entity_dir`.
pub fn record_verified(root: &Path, entity_dir: &Path, hash: &str) -> std::io::Result<()> {
    let _one = super::lock(&WRITING);
    let path = verified_path(root, entity_dir);
    let mut list = read_list(&path).unwrap_or_default();
    list.retain(|h| h != hash);
    list.push(hash.to_string());
    if list.len() > KEPT_HASHES {
        list.drain(..list.len() - KEPT_HASHES);
    }
    write_list(&path, &list)
}

fn discovered_path(root: &Path, connection: &Path) -> PathBuf {
    gate_dir(root).join(format!("discovered-{}", name_of(connection)))
}

/// The entities the connection found through the API last time.
pub fn discovered(root: &Path, connection: &Path) -> Vec<String> {
    read_list(&discovered_path(root, connection)).unwrap_or_default()
}

/// When the connection last found its entities through the API.
pub fn discovered_at(root: &Path, connection: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(discovered_path(root, connection))
        .and_then(|m| m.modified())
        .ok()
}

pub fn record_discovered(root: &Path, connection: &Path, list: &[String]) -> std::io::Result<()> {
    let _one = super::lock(&WRITING);
    write_list(&discovered_path(root, connection), list)
}

fn adopted_path(root: &Path, connection: &Path) -> PathBuf {
    gate_dir(root).join(format!("adopted-{}", name_of(connection)))
}

/// The entities whose rows were taken over from `connection`'s directory.
pub fn adopted(root: &Path, connection: &Path) -> HashSet<String> {
    read_list(&adopted_path(root, connection))
        .unwrap_or_default()
        .into_iter()
        .collect()
}

pub fn record_adopted(root: &Path, connection: &Path, entity: &str) -> std::io::Result<()> {
    let _one = super::lock(&WRITING);
    let path = adopted_path(root, connection);
    let mut list = read_list(&path).unwrap_or_default();
    if !list.iter().any(|e| e == entity) {
        list.push(entity.to_string());
    }
    write_list(&path, &list)
}
