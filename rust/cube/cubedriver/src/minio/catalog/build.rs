//! Builds a folder's catalog: lists the folder, reads the headers of the new
//! or changed files and writes the Parquet the views read.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use chrono::{DateTime, Datelike, Utc};
use futures::stream::{FuturesUnordered, StreamExt};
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
/// The least time between two publications of a build under way.
pub const PUBLISH_INTERVAL: Duration = Duration::from_secs(30);
/// Listed files waiting for the build to take them.
const LISTED_BUFFER: usize = 1024;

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
fn write_index<'a>(entries: impl IntoIterator<Item = &'a IndexEntry>, path: &Path) -> Result<()> {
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

/// Whether a build publishes its Parquet now, after `read` header reads:
/// at the first read, then every [`PUBLISH_INTERVAL`].
pub(crate) fn publish_due(read: usize, since_last: Duration, published_once: bool) -> bool {
    read > 0 && (!published_once || since_last >= PUBLISH_INTERVAL)
}

/// The previous row of `o` when it can be kept: same ETag and size, no
/// transient failure, read by this reader. Without an ETag a replaced file
/// cannot be told apart.
fn reusable(e: &IndexEntry, o: &ObjectInfo) -> bool {
    !o.etag.is_empty()
        && e.etag == o.etag
        && e.row.size_bytes == o.size
        && (e.row.header_error.is_none() || e.permanent)
        && (e.row.format == "file" || e.reader_version == READER_VERSION)
}

/// Lists `bucket/folder/` and writes its Parquet and index. Files whose key,
/// ETag and size are in the previous index are not read again, nor are files
/// whose header failed with a format error. The headers are read as the
/// listing finds the files, and the Parquet is published while the build
/// goes on (see [`publish_due`]): the rows so far plus the previous rows not
/// seen yet, which are presumed still there. The last Parquet holds exactly
/// the files listed. A failed listing is an error, publishes nothing more
/// and leaves the index as the last checkpoint wrote it. A publication may
/// come before such a failure: the progressive publication wins over
/// keeping the previous Parquet, which a failed build that published marks
/// stale (an epoch mtime), so the next build writes it again.
pub async fn build_folder(
    driver: &MinioDriver,
    bucket: &str,
    folder: &str,
    paths: &CatalogPaths,
    max: usize,
) -> Result<usize> {
    build_folder_checkpointed(driver, bucket, folder, paths, max, CHECKPOINT_ROWS).await
}

/// [`build_folder`], writing the index every `checkpoint_rows` reads.
pub(crate) async fn build_folder_checkpointed(
    driver: &MinioDriver,
    bucket: &str,
    folder: &str,
    paths: &CatalogPaths,
    max: usize,
    checkpoint_rows: usize,
) -> Result<usize> {
    let checkpoint_rows = checkpoint_rows.max(1);
    let _slot = BUILD_SLOTS.acquire().await.map_err(catalog_error)?;
    log::info!("MinIO catalog: building s3://{bucket}/{folder}");
    let started = std::time::Instant::now();
    let probe = paths.clone();
    blocking(move || prepare_dir(&probe)).await??;
    let prefix = format!("{folder}/");
    let index = paths.index.clone();
    let mut previous = blocking(move || load_index(&index)).await?;
    let mut entries: Vec<IndexEntry> = Vec::new();
    let (mut reused, mut read, mut published) = (0usize, 0usize, false);

    let (tx, mut listed) = futures::channel::mpsc::channel::<ObjectInfo>(LISTED_BUFFER);
    let failed = AtomicBool::new(false);
    let walk = async {
        let walked = driver.walk(bucket, &prefix, max, tx).await;
        if walked.is_err() {
            failed.store(true, Ordering::SeqCst);
        }
        walked
    };
    let consume = async {
        // The previous rows of the files being read again: a publication
        // shows them until the new ones come.
        let mut rereading: HashMap<String, IndexEntry> = HashMap::new();
        let mut reads = FuturesUnordered::new();
        let mut listing = true;
        let (mut tried, mut last_try) = (false, std::time::Instant::now());
        loop {
            // A failed listing hands out nothing more; the reads in flight end.
            if failed.load(Ordering::SeqCst) {
                listing = false;
            }
            tokio::select! {
                o = listed.next(), if listing && reads.len() < HEADER_CONCURRENCY => {
                    let Some(o) = o else {
                        listing = false;
                        continue;
                    };
                    if o.key.ends_with('/') {
                        continue;
                    }
                    let Some(rel) = o.key.strip_prefix(prefix.as_str()).map(str::to_string) else {
                        continue;
                    };
                    if layout::hidden(&rel) {
                        continue;
                    }
                    match previous.remove(&o.key) {
                        Some(e) if reusable(&e, &o) => {
                            entries.push(e);
                            reused += 1;
                        }
                        old => {
                            if let Some(e) = old {
                                rereading.insert(o.key.clone(), e);
                            }
                            reads.push(read_entry(driver, bucket, o, rel));
                        }
                    }
                }
                Some(entry) = reads.next(), if !reads.is_empty() => {
                    rereading.remove(&entry.key);
                    entries.push(entry);
                    read += 1;
                    if read % checkpoint_rows == 0 {
                        // The rows read so far, and the previous rows not
                        // read again yet: a build cut short loses no reuse.
                        // A key is in one set only.
                        let index = paths.index.clone();
                        let sets = (
                            std::mem::take(&mut entries),
                            std::mem::take(&mut previous),
                            std::mem::take(&mut rereading),
                        );
                        let (back, written) = blocking(move || {
                            let written = write_index(
                                sets.0.iter().chain(sets.1.values()).chain(sets.2.values()),
                                &index,
                            );
                            (sets, written)
                        })
                        .await?;
                        (entries, previous, rereading) = back;
                        if let Err(e) = written {
                            log::warn!("MinIO catalog: s3://{bucket}/{folder}: index not saved: {e}");
                        }
                    }
                    if !failed.load(Ordering::SeqCst) && publish_due(read, last_try.elapsed(), tried) {
                        let sets = (
                            std::mem::take(&mut entries),
                            std::mem::take(&mut previous),
                            std::mem::take(&mut rereading),
                        );
                        let (back, written) = publish(sets, paths, max).await?;
                        (entries, previous, rereading) = back;
                        (tried, last_try) = (true, std::time::Instant::now());
                        match written {
                            Ok(rows) => {
                                published = true;
                                log::info!(
                                    "MinIO catalog: s3://{bucket}/{folder} published while building: {rows} rows, {read} read"
                                );
                            }
                            Err(e) => log::warn!("MinIO catalog: s3://{bucket}/{folder}: not published: {e}"),
                        }
                    }
                }
                else => break,
            }
        }
        Ok::<_, DriverError>(())
    };
    let (walked, consumed) = futures::join!(walk, consume);

    let built = async {
        let truncated = walked?;
        consumed?;
        if truncated {
            log::warn!("MinIO: s3://{bucket}/{folder} has more than {max} files; only {max} are catalogued");
        }
        // Nothing new, changed or gone: the Parquet holds these rows already.
        if read == 0 && previous.is_empty() && parquet_is_current(paths) {
            touch(&paths.parquet, std::time::SystemTime::now()).await?;
            log::info!(
                "MinIO catalog: s3://{bucket}/{folder} unchanged: {reused} rows, {:.1} s",
                started.elapsed().as_secs_f64()
            );
            return Ok(reused);
        }
        drop(previous);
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
    .await;
    // A publication is newer than the index: without this, a later build
    // that finds nothing to read would keep its presumed rows.
    if built.is_err() && published {
        let _ = touch(&paths.parquet, std::time::SystemTime::UNIX_EPOCH).await;
    }
    built
}

/// Sets `path`'s modification time.
async fn touch(path: &Path, time: std::time::SystemTime) -> Result<()> {
    let path = path.to_path_buf();
    blocking(move || {
        std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(time))
    })
    .await?
    .map_err(catalog_error)
}

type BuildSets = (
    Vec<IndexEntry>,
    HashMap<String, IndexEntry>,
    HashMap<String, IndexEntry>,
);

/// Writes the Parquet of a build under way from every row of `sets`, in key
/// order; the index is left alone. The sets come back with how many rows
/// were written, or why not.
async fn publish(
    sets: BuildSets,
    paths: &CatalogPaths,
    max: usize,
) -> Result<(BuildSets, Result<usize>)> {
    let ndjson = partial_ndjson(paths);
    let to = ndjson.clone();
    let (sets, written) = blocking(move || {
        let written = {
            // Listed in this build: the rows so far and the rows read again.
            let listed = sets.0.iter().chain(sets.2.values());
            let rows = publication_rows(listed, sets.1.values(), |e| e.key.as_str(), max);
            write_ndjson(&rows, &to).map(|()| rows.len())
        };
        (sets, written)
    })
    .await?;
    let written = match written {
        Ok(rows) => write_parquet(&ndjson, paths).await.map(|()| rows),
        Err(e) => {
            let _ = std::fs::remove_file(&ndjson);
            Err(e)
        }
    };
    Ok((sets, written))
}

/// The rows of a publication, in key order: every row `listed` in this
/// build, then the previous rows not seen yet, the first ones by key, up to
/// `max` rows in all (the cap the final catalog has).
pub(crate) fn publication_rows<T>(
    listed: impl Iterator<Item = T>,
    unseen: impl Iterator<Item = T>,
    key: impl Fn(&T) -> &str,
    max: usize,
) -> Vec<T> {
    let mut rows: Vec<T> = listed.take(max).collect();
    let room = max - rows.len();
    if room > 0 {
        let mut unseen: Vec<T> = unseen.collect();
        unseen.sort_unstable_by(|a, b| key(a).cmp(key(b)));
        rows.extend(unseen.into_iter().take(room));
    }
    rows.sort_unstable_by(|a, b| key(a).cmp(key(b)));
    rows
}

/// The rows of a publication on their way to DuckDB: a name apart from the
/// final build's.
fn partial_ndjson(paths: &CatalogPaths) -> PathBuf {
    let mut name = paths.ndjson.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    paths.ndjson.with_file_name(name)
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
    let written = blocking(move || {
        write_index(&entries, &index)?;
        let rows: Vec<&IndexEntry> = entries.iter().collect();
        write_ndjson(&rows, &ndjson)
    })
    .await
    .and_then(|r| r);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&paths.ndjson);
        return Err(e);
    }
    write_parquet(&paths.ndjson, paths).await
}

/// The Parquet from the rows in `ndjson`, through a temp file renamed into
/// place. `ndjson` is removed.
async fn write_parquet(ndjson: &Path, paths: &CatalogPaths) -> Result<()> {
    let parquet_tmp = tmp_of(&paths.parquet);
    let result = async {
        copy_to_parquet(ndjson, &parquet_tmp).await?;
        std::fs::rename(&parquet_tmp, &paths.parquet).map_err(catalog_error)
    }
    .await;
    let _ = std::fs::remove_file(ndjson);
    if result.is_err() {
        let _ = std::fs::remove_file(&parquet_tmp);
    }
    result
}

fn write_ndjson(entries: &[&IndexEntry], path: &Path) -> Result<()> {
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
