//! Secrets a connector keeps across restarts (a refresh token TikTok
//! rotated, a Threads token refreshed): in `<cache root>/.secrets/<the
//! connection's directory name>/`, beside the cache directories, never
//! inside one, so no model SQL of any connection can read them. The
//! directories are 0700 and the files 0600.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// `<cache root>/.secrets/<the connection's directory name>`: outside every
/// directory a connection's DuckDB may read.
pub fn secrets_dir_of(cache_dir: &Path) -> PathBuf {
    let root = cache_dir.parent().unwrap_or_else(|| Path::new("."));
    let name = cache_dir
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    root.join(".secrets").join(name)
}

/// Writes `contents` to `dir`/`file` atomically (a temp file renamed into
/// place), the directory and its parent 0700 and the file 0600.
pub fn persist(dir: &Path, file: &str, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let private = || std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(dir, private())?;
        if let Some(secrets) = dir.parent() {
            std::fs::set_permissions(secrets, private())?;
        }
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)?;
    let path = dir.join(file);
    // A temp file of its own per write: drivers of one connection in this
    // process may persist at once.
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{file}.{}.{n}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = (|| {
        let mut f = options.open(&tmp)?;
        f.write_all(contents.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// What `dir`/`file` holds, when it can be read.
pub fn read(dir: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(file)).ok()
}

/// One token renewal at a time per connection (its secrets directory) in
/// the process: a second driver of the same settings waits, then reads
/// what the first one kept.
static RENEWALS: std::sync::LazyLock<std::sync::Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    std::sync::LazyLock::new(Default::default);

/// The renewal lock of the connection whose secrets are in `dir`.
pub fn renewal_lock(dir: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let key = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    super::lock(&RENEWALS).entry(key).or_default().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drivers of one connection persisting at once: each write succeeds
    /// and the file is always one whole record, never a mix.
    #[test]
    fn concurrent_persists_leave_a_valid_file() {
        let dir = std::env::temp_dir()
            .join(format!("cube-secrets-test-{}", std::process::id()))
            .join("conn");
        let _ = std::fs::remove_dir_all(&dir);
        let records: Vec<String> = (0..8)
            .map(|i| format!("{{\"n\":{i},\"pad\":\"{}\"}}", "x".repeat(200_000 + i * 1000)))
            .collect();
        std::thread::scope(|scope| {
            for record in &records {
                let dir = &dir;
                scope.spawn(move || {
                    for _ in 0..20 {
                        persist(dir, "tokens", record).unwrap();
                    }
                });
            }
        });
        let kept = read(&dir, "tokens").unwrap();
        assert!(records.contains(&kept), "a mixed file of {} bytes", kept.len());
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n != "tokens")
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
