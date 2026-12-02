//! Secrets a connector keeps across restarts (a refresh token TikTok
//! rotated, a Threads token refreshed): in `<cache root>/.secrets/<the
//! connection's directory name>/`, beside the cache directories, never
//! inside one, so no model SQL of any connection can read them. The
//! directories are 0700 and the files 0600.

use std::path::{Path, PathBuf};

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
    let tmp = dir.join(format!(".{file}.{}.tmp", std::process::id()));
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
