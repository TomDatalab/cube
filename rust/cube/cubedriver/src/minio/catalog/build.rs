//! Builds a folder's catalog: lists the folder, reads the headers of the new
//! or changed files and writes the Parquet the views read.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use chrono::{DateTime, Datelike, Utc};
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::{
    format_of_extension, hdf5, retryable, segy, split_name, CatalogRow, Header, Ranged, READER_VERSION,
};
use crate::driver::Driver;
use crate::duckdb::{DuckDbConfig, DuckDbDriver};
use crate::error::{DriverError, Result};
use crate::minio::{layout, literal, s3_error, MinioDriver, ObjectInfo};
use crate::types::QueryOptions;

/// Header reads at once, over every build.
pub const HEADER_CONCURRENCY: usize = 16;
/// Folder builds at once.
pub const BUILD_CONCURRENCY: usize = 2;
/// The longest one header read may take; the S3 client's own timeouts
/// bound each request, this bounds a reader that makes many.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// Newly read rows between two writes of the index, so a build cut short
/// (a restart, a late failure) keeps what it read.
pub const CHECKPOINT_ROWS: usize = 5000;

static HEADER_SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(HEADER_CONCURRENCY));
static BUILD_SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(BUILD_CONCURRENCY));

/// Where a folder's catalog lives.
#[derive(Clone)]
pub struct CatalogPaths {
    pub parquet: PathBuf,
    pub index: PathBuf,
    /// The rows on their way to DuckDB, which reads them by a glob pattern:
    /// its name never holds the folder's.
    pub ndjson: PathBuf,
}

/// One file of the index: what was read, and the ETag it was read at.
#[derive(Serialize, Deserialize)]
struct IndexEntry {
    key: String,
    etag: String,
    row: CatalogRow,
    /// The header error is the file's own (a format error): reading the
    /// same bytes again gives it again. Indexes written before this field
    /// say no, so their errors are retried once.
    #[serde(default)]
    permanent: bool,
    /// [`READER_VERSION`] that read the row; 0 in indexes before it existed.
    #[serde(default)]
    reader_version: u32,
}

fn hex8(text: &str) -> String {
    Sha256::digest(text.as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `dir/<hash of the listing key>/<bucket>/<folder>.{parquet,index.json}`.
/// The hash keeps each connection's catalog apart; the folder name is a
/// file name, so its separators are replaced. DuckDB reads the Parquet by a
/// glob pattern, so a name with glob characters (or too long for a file
/// name) is a hash; it starts with `_`, which no catalog folder does.
pub fn paths(dir: &Path, listing_key: &str, bucket: &str, folder: &str) -> CatalogPaths {
    let name = if folder.len() > 200 || folder.contains(['[', ']', '*', '?', '{', '}']) {
        format!("_h{}", hex8(folder))
    } else {
        folder.replace(['/', '\0'], "_")
    };
    let base = dir.join(hex8(listing_key)).join(bucket);
    CatalogPaths {
        parquet: base.join(format!("{name}.parquet")),
        index: base.join(format!("{name}.index.json")),
        ndjson: base.join(format!(".{}.ndjson.tmp", hex8(folder))),
    }
}

pub fn catalog_dir() -> PathBuf {
    std::env::var("CUBEJS_MINIO_CATALOG_DIR")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map_or_else(|| PathBuf::from("minio-catalog"), PathBuf::from)
}

pub fn max_files() -> usize {
    std::env::var("CUBEJS_MINIO_CATALOG_MAX_FILES")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(200_000)
}

fn catalog_error(e: impl std::fmt::Display) -> DriverError {
    DriverError::Query(format!("MinIO catalog: {e}"))
}

/// Runs `f` on a blocking thread: file I/O, JSON and big loops stay off the
/// runtime's workers.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(catalog_error)
}

/// `fut`, or a connection error (which is retried) after `limit`.
pub async fn timed<T>(
    limit: Duration,
    what: &str,
    fut: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(limit, fut)
        .await
        .unwrap_or_else(|_| Err(s3_error(format!("{what} timed out after {} s", limit.as_secs_f64()))))
}

/// The previous index; a missing or unreadable one is empty (everything is
/// read again), an unreadable line is a file read again. One entry per line;
/// a JSON array is the format before that.
fn load_index(path: &Path) -> HashMap<String, IndexEntry> {
    let Ok(file) = std::fs::File::open(path) else {
        return HashMap::new();
    };
    let mut reader = BufReader::new(file);
    let array = reader
        .fill_buf()
        .ok()
        .and_then(|b| b.iter().find(|c| !c.is_ascii_whitespace()))
        == Some(&b'[');
    let entries: Vec<IndexEntry> = if array {
        serde_json::from_reader(reader).unwrap_or_default()
    } else {
        reader
            .lines()
            .map_while(std::result::Result::ok)
            .filter_map(|line| serde_json::from_str(&line).ok())
            .collect()
    };
    entries.into_iter().map(|e| (e.key.clone(), e)).collect()
}

/// Writes the index through a temp file and renames it into place.
fn write_index(entries: &[IndexEntry], path: &Path) -> Result<()> {
    let tmp = tmp_of(path);
    let written = (|| {
        let mut out = BufWriter::new(std::fs::File::create(&tmp)?);
        for e in entries {
            serde_json::to_writer(&mut out, e)?;
            out.write_all(b"\n")?;
        }
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, path)
    })()
    .map_err(|e: std::io::Error| catalog_error(format!("{}: {e}", path.display())));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Makes the catalog's directory and writes to it once, so a directory that
/// cannot be written fails the build before hours of header reads.
fn prepare_dir(paths: &CatalogPaths) -> Result<()> {
    let probe = &paths.ndjson;
    let made = (|| {
        if let Some(parent) = probe.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(probe, b"")?;
        std::fs::remove_file(probe)
    })();
    made.map_err(|e| catalog_error(format!("{}: {e}", probe.display())))
}

/// The Parquet was written after the index: no build failed since.
fn parquet_is_current(paths: &CatalogPaths) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified());
    matches!(
        (modified(&paths.parquet), modified(&paths.index)),
        (Ok(parquet), Ok(index)) if parquet >= index
    )
}

async fn read_header(format: &str, ranged: Arc<dyn Ranged>) -> Result<Header> {
    match format {
        "segy" => segy::read_header(ranged.as_ref()).await,
        "tdms" => super::tdms::read_header(ranged.as_ref()).await,
        "hdf5" => hdf5::read_header(ranged).await,
        _ => Ok(Header::default()),
    }
}

/// The row of a file not in the index (or changed): its header is read.
async fn read_entry(
    driver: &MinioDriver,
    bucket: &str,
    o: ObjectInfo,
    rel: String,
) -> IndexEntry {
    let (file_name, extension) = split_name(&rel);
    let format = format_of_extension(&extension);
    let (header, header_error, permanent) = if format == "file" {
        (Header::default(), None, false)
    } else {
        let _slot = HEADER_SLOTS.acquire().await;
        let ranged = driver.ranged(bucket, &o.key, o.size.max(0) as u64);
        match timed(HEADER_TIMEOUT, "header read", read_header(format, ranged)).await {
            Ok(h) => (h, None, false),
            Err(e) => (Header::default(), Some(e.to_string()), !retryable(&e)),
        }
    };
    IndexEntry {
        row: CatalogRow {
            path: rel,
            file_name,
            extension,
            size_bytes: o.size,
            last_modified: o.last_modified,
            format: format.to_string(),
            header,
            header_error,
        },
        key: o.key,
        etag: o.etag,
        permanent,
        reader_version: READER_VERSION,
    }
}

/// Lists `bucket/folder/` and writes its Parquet and index. Files whose key,
/// ETag and size are in the previous index are not read again, nor are files
/// whose header failed with a format error. A failed listing is an error and
/// leaves the previous catalog as it was.
pub async fn build_folder(
    driver: &MinioDriver,
    bucket: &str,
    folder: &str,
    paths: &CatalogPaths,
    max: usize,
) -> Result<usize> {
    let _slot = BUILD_SLOTS.acquire().await.map_err(catalog_error)?;
    log::info!("MinIO catalog: building s3://{bucket}/{folder}");
    let started = std::time::Instant::now();
    let probe = paths.clone();
    blocking(move || prepare_dir(&probe)).await??;
    let prefix = format!("{folder}/");
    let (objects, truncated) = driver.list_all(bucket, &prefix, max).await?;
    if truncated {
        log::warn!("MinIO: s3://{bucket}/{folder} has more than {max} files; only the first {max} are catalogued");
    }
    let index = paths.index.clone();
    let mut previous = blocking(move || load_index(&index)).await?;
    let mut entries = Vec::new();
    let mut to_read = Vec::new();
    for o in objects.into_iter().filter(|o| !o.key.ends_with('/')) {
        let Some(rel) = o.key.strip_prefix(&prefix).map(str::to_string) else {
            continue;
        };
        if layout::hidden(&rel) {
            continue;
        }
        // A transient failure is retried; without an ETag a replaced file
        // cannot be told apart.
        let kept = previous.remove(&o.key).filter(|e| {
            !o.etag.is_empty()
                && e.etag == o.etag
                && e.row.size_bytes == o.size
                && (e.row.header_error.is_none() || e.permanent)
                && (e.row.format == "file" || e.reader_version == READER_VERSION)
        });
        match kept {
            Some(e) => entries.push(e),
            None => to_read.push((o, rel)),
        }
    }
    let reused = entries.len();
    // Nothing new, changed or gone: the Parquet holds these rows already.
    if to_read.is_empty() && previous.is_empty() && parquet_is_current(paths) {
        let parquet = paths.parquet.clone();
        blocking(move || {
            std::fs::File::options()
                .write(true)
                .open(&parquet)
                .and_then(|f| f.set_modified(std::time::SystemTime::now()))
        })
        .await?
        .map_err(catalog_error)?;
        log::info!(
            "MinIO catalog: s3://{bucket}/{folder} unchanged: {reused} rows, {:.1} s",
            started.elapsed().as_secs_f64()
        );
        return Ok(reused);
    }
    drop(previous);

    let mut reads = stream::iter(to_read)
        .map(|(o, rel)| read_entry(driver, bucket, o, rel))
        .buffer_unordered(HEADER_CONCURRENCY);
    let mut read = 0;
    while let Some(entry) = reads.next().await {
        entries.push(entry);
        read += 1;
        if read % CHECKPOINT_ROWS == 0 {
            let index = paths.index.clone();
            let (back, written) = blocking(move || {
                let written = write_index(&entries, &index);
                (entries, written)
            })
            .await?;
            entries = back;
            if let Err(e) = written {
                log::warn!("MinIO catalog: s3://{bucket}/{folder}: index not saved: {e}");
            }
        }
    }
    drop(reads);
    // Reads end in any order; the catalog is in key order.
    entries.sort_unstable_by(|a, b| a.key.cmp(&b.key));

    let rows = entries.len();
    write_catalog(entries, paths).await?;
    log::info!(
        "MinIO catalog: built s3://{bucket}/{folder}: {rows} rows, {reused} reused, {read} read, {:.1} s",
        started.elapsed().as_secs_f64()
    );
    Ok(rows)
}

/// DuckDB's `TIMESTAMP` has years 1 to 9999; anything else is no time.
fn timestamp(t: Option<DateTime<Utc>>) -> Value {
    t.filter(|t| (1..=9999).contains(&t.year()))
        .map_or(Value::Null, |t| {
            json!(t.format("%Y-%m-%d %H:%M:%S%.6f").to_string())
        })
}

fn ndjson_row(r: &CatalogRow) -> Value {
    let h = &r.header;
    json!({
        "path": r.path,
        "file_name": r.file_name,
        "extension": r.extension,
        "size_bytes": r.size_bytes,
        "last_modified": timestamp(r.last_modified),
        "format": r.format,
        "start_time": timestamp(h.start_time),
        "end_time": timestamp(h.end_time),
        "duration_s": h.duration_s,
        "sample_rate_hz": h.sample_rate_hz,
        "samples_per_trace": h.samples_per_trace,
        "channel_count": h.channel_count,
        "channel_spacing_m": h.channel_spacing_m,
        "gauge_length_m": h.gauge_length_m,
        "instrument": h.instrument,
        "header_json": h.json.as_ref().map(Value::to_string),
        "header_error": r.header_error,
    })
}

/// `*.tmp` next to `path`, so the rename stays on one file system.
fn tmp_of(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

/// Writes the index, then the Parquet through a temp file renamed into
/// place. The index goes first: a later failure keeps the reads, and the
/// Parquet being older than the index says it is to be written again. The
/// Parquet goes through DuckDB so it has the exact columns and types even
/// with no rows.
async fn write_catalog(entries: Vec<IndexEntry>, paths: &CatalogPaths) -> Result<()> {
    let (index, ndjson) = (paths.index.clone(), paths.ndjson.clone());
    let parquet_tmp = tmp_of(&paths.parquet);
    let result = async {
        blocking(move || {
            write_index(&entries, &index)?;
            write_ndjson(&entries, &ndjson)
        })
        .await??;
        copy_to_parquet(&paths.ndjson, &parquet_tmp).await?;
        std::fs::rename(&parquet_tmp, &paths.parquet).map_err(catalog_error)
    }
    .await;
    let _ = std::fs::remove_file(&paths.ndjson);
    if result.is_err() {
        let _ = std::fs::remove_file(&parquet_tmp);
    }
    result
}

fn write_ndjson(entries: &[IndexEntry], path: &Path) -> Result<()> {
    let written = (|| {
        let mut out = BufWriter::new(std::fs::File::create(path)?);
        for e in entries {
            serde_json::to_writer(&mut out, &ndjson_row(&e.row))?;
            out.write_all(b"\n")?;
        }
        out.flush()
    })();
    written.map_err(|e: std::io::Error| catalog_error(format!("{}: {e}", path.display())))
}

/// The times go through `TRY_CAST`: one the cast refuses is a null, not a
/// failed folder.
async fn copy_to_parquet(ndjson: &Path, parquet: &Path) -> Result<()> {
    let path_text = |p: &Path| literal(&p.to_string_lossy());
    let sql = format!(
        "COPY (SELECT path, file_name, extension, size_bytes, \
         TRY_CAST(last_modified AS TIMESTAMP) AS last_modified, format, \
         TRY_CAST(start_time AS TIMESTAMP) AS start_time, \
         TRY_CAST(end_time AS TIMESTAMP) AS end_time, \
         duration_s, sample_rate_hz, samples_per_trace, channel_count, channel_spacing_m, \
         gauge_length_m, instrument, header_json, header_error \
         FROM read_json({}, format = 'newline_delimited', columns = {{\
         path: 'VARCHAR', file_name: 'VARCHAR', extension: 'VARCHAR', size_bytes: 'BIGINT', \
         last_modified: 'VARCHAR', format: 'VARCHAR', start_time: 'VARCHAR', end_time: 'VARCHAR', \
         duration_s: 'DOUBLE', sample_rate_hz: 'DOUBLE', samples_per_trace: 'BIGINT', \
         channel_count: 'BIGINT', channel_spacing_m: 'DOUBLE', gauge_length_m: 'DOUBLE', \
         instrument: 'VARCHAR', header_json: 'VARCHAR', header_error: 'VARCHAR'}})) \
         TO {} (FORMAT parquet)",
        path_text(ndjson),
        path_text(parquet),
    );
    let duck = DuckDbDriver::new(DuckDbConfig::default())?;
    let copied = duck.query(&sql, &[], &QueryOptions::default()).await;
    let _ = duck.release().await;
    copied.map(drop).map_err(catalog_error)
}
