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

/// How long a check of a credential holds: after it, the credential is
/// checked again in the background, its rows still visible meanwhile (a
/// credential that lost access is refused at that check and stops seeing
/// the rows other connections keep fetching into the entity).
pub const VERIFIED_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// How long a check keeps the rows visible while it cannot be made again
/// (the platform does not answer, or limits the requests): past it, with
/// no check passed, the rows are hidden until one does.
pub const VERIFIED_GRACE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The record's (hash, seconds since the epoch of its check), as
/// `<hash>:<seconds>`; an entry of another form is no check.
fn checks(path: &Path) -> Vec<(String, u64)> {
    read_list(path)
        .unwrap_or_default()
        .iter()
        .filter_map(|e| {
            let (hash, at) = e.split_once(':')?;
            Some((hash.to_string(), at.parse().ok()?))
        })
        .collect()
}

fn write_checks(path: &Path, checks: &[(String, u64)]) -> std::io::Result<()> {
    let list: Vec<String> = checks.iter().map(|(h, at)| format!("{h}:{at}")).collect();
    write_list(path, &list)
}

/// How long ago a credential of SHA-256 `hash` was last shown to read the
/// entity of `entity_dir`, if it was. An empty hash never was.
fn check_age(root: &Path, entity_dir: &Path, hash: &str) -> Option<u64> {
    if hash.is_empty() {
        return None;
    }
    let now = now_secs();
    checks(&verified_path(root, entity_dir))
        .iter()
        .filter(|(h, _)| h == hash)
        .map(|(_, at)| now.saturating_sub(*at))
        .min()
}

/// Whether the entity of `entity_dir` is shown to a credential of SHA-256
/// `hash`: a check of it passed less than [`VERIFIED_GRACE`] ago and was
/// not refused since. An empty hash never is.
pub fn is_verified(root: &Path, entity_dir: &Path, hash: &str) -> bool {
    check_age(root, entity_dir, hash).is_some_and(|age| age < VERIFIED_GRACE.as_secs())
}

/// Whether a credential of SHA-256 `hash` was shown to read the entity of
/// `entity_dir` less than [`VERIFIED_TTL`] ago (no new check is due).
pub fn is_fresh(root: &Path, entity_dir: &Path, hash: &str) -> bool {
    check_age(root, entity_dir, hash).is_some_and(|age| age < VERIFIED_TTL.as_secs())
}

/// Notes that a credential of SHA-256 `hash` can read the entity of
/// `entity_dir`, now. An empty hash is refused.
pub fn record_verified(root: &Path, entity_dir: &Path, hash: &str) -> std::io::Result<()> {
    if hash.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "no credential to note",
        ));
    }
    let _one = super::lock(&WRITING);
    let path = verified_path(root, entity_dir);
    let mut list = checks(&path);
    list.retain(|(h, _)| h != hash);
    list.push((hash.to_string(), now_secs()));
    if list.len() > KEPT_HASHES {
        list.drain(..list.len() - KEPT_HASHES);
    }
    write_checks(&path, &list)
}

/// Forgets that a credential of SHA-256 `hash` can read the entity of
/// `entity_dir` (it was refused): its rows are hidden from it at once.
pub fn forget_verified(root: &Path, entity_dir: &Path, hash: &str) -> std::io::Result<()> {
    let _one = super::lock(&WRITING);
    let path = verified_path(root, entity_dir);
    let mut list = checks(&path);
    let before = list.len();
    list.retain(|(h, _)| h != hash);
    if list.len() == before {
        return Ok(());
    }
    write_checks(&path, &list)
}

/// Makes every check of the entity of `entity_dir` `by` older (tests).
#[cfg(test)]
pub fn age_checks(root: &Path, entity_dir: &Path, by: std::time::Duration) {
    let path = verified_path(root, entity_dir);
    let list: Vec<(String, u64)> = checks(&path)
        .into_iter()
        .map(|(h, at)| (h, at.saturating_sub(by.as_secs())))
        .collect();
    write_checks(&path, &list).unwrap();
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
