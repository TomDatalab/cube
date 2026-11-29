//! Builds a folder's catalog: lists the folder, reads the headers of the new
//! or changed files and writes the Parquet the views read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use chrono::{DateTime, Utc};
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::{format_of_extension, hdf5, segy, split_name, CatalogRow, Header, Ranged};
use crate::driver::Driver;
use crate::duckdb::{DuckDbConfig, DuckDbDriver};
use crate::error::{DriverError, Result};
use crate::minio::{layout, literal, MinioDriver};
use crate::types::QueryOptions;

/// Header reads at once, over every build.
pub const HEADER_CONCURRENCY: usize = 16;
/// Folder builds at once.
pub const BUILD_CONCURRENCY: usize = 2;

static HEADER_SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(HEADER_CONCURRENCY));
static BUILD_SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(BUILD_CONCURRENCY));

/// Where a folder's catalog lives.
pub struct CatalogPaths {
    pub parquet: PathBuf,
    pub index: PathBuf,
}

/// One file of the index: what was read, and the ETag it was read at.
#[derive(Serialize, Deserialize)]
struct IndexEntry {
    key: String,
    etag: String,
    row: CatalogRow,
}

/// `dir/<hash of the listing key>/<bucket>/<folder>.{parquet,index.json}`.
/// The hash keeps each connection's catalog apart; the folder name is a
/// file name, so its separators are replaced.
pub fn paths(dir: &Path, listing_key: &str, bucket: &str, folder: &str) -> CatalogPaths {
    let hash: String = Sha256::digest(listing_key.as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let name = folder.replace(['/', '\0'], "_");
    let base = dir.join(hash).join(bucket);
    CatalogPaths {
        parquet: base.join(format!("{name}.parquet")),
        index: base.join(format!("{name}.index.json")),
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

/// The previous index; a missing or unreadable one is empty (everything is
/// read again).
fn load_index(path: &Path) -> HashMap<String, IndexEntry> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<IndexEntry>>(&b).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.key.clone(), e))
        .collect()
}

async fn read_header(format: &str, ranged: Arc<dyn Ranged>) -> Result<Header> {
    match format {
        "segy" => segy::read_header(ranged.as_ref()).await,
        "tdms" => super::tdms::read_header(ranged.as_ref()).await,
        "hdf5" => hdf5::read_header(ranged).await,
        _ => Ok(Header::default()),
    }
}

/// Lists `bucket/folder/` and writes its Parquet and index. Files whose key
/// and ETag are in the previous index are not read again. A failed listing
/// is an error and leaves the previous catalog as it was.
pub async fn build_folder(
    driver: &MinioDriver,
    bucket: &str,
    folder: &str,
    paths: &CatalogPaths,
    max: usize,
) -> Result<usize> {
    let _slot = BUILD_SLOTS.acquire().await.map_err(catalog_error)?;
    let prefix = format!("{folder}/");
    let (objects, truncated) = driver.list_all(bucket, &prefix, max).await?;
    if truncated {
        log::warn!("MinIO: s3://{bucket}/{folder} has more than {max} files; only the first {max} are catalogued");
    }
    let mut previous = load_index(&paths.index);
    let work: Vec<_> = objects
        .into_iter()
        .filter(|o| !o.key.ends_with('/'))
        .filter_map(|o| {
            let rel = o.key.strip_prefix(&prefix)?.to_string();
            (!layout::hidden(&rel)).then_some((o, rel))
        })
        .map(|(o, rel)| {
            let kept = previous
                .remove(&o.key)
                // A failed header is retried (the failure may be transient);
                // without an ETag a replaced file cannot be told apart.
                .filter(|e| {
                    !o.etag.is_empty()
                        && e.etag == o.etag
                        && e.row.size_bytes == o.size
                        && e.row.header_error.is_none()
                })
                .map(|e| e.row);
            (o, rel, kept)
        })
        .collect();

    let entries: Vec<IndexEntry> = stream::iter(work)
        .map(|(o, rel, kept)| async move {
            let row = match kept {
                Some(row) => row,
                None => {
                    let (file_name, extension) = split_name(&rel);
                    let format = format_of_extension(&extension);
                    let (header, header_error) = if format == "file" {
                        (Header::default(), None)
                    } else {
                        let _slot = HEADER_SLOTS.acquire().await;
                        let ranged = driver.ranged(bucket, &o.key, o.size.max(0) as u64);
                        match read_header(format, ranged).await {
                            Ok(h) => (h, None),
                            Err(e) => (Header::default(), Some(e.to_string())),
                        }
                    };
                    CatalogRow {
                        path: rel,
                        file_name,
                        extension,
                        size_bytes: o.size,
                        last_modified: o.last_modified,
                        format: format.to_string(),
                        header,
                        header_error,
                    }
                }
            };
            IndexEntry {
                key: o.key,
                etag: o.etag,
                row,
            }
        })
        .buffered(HEADER_CONCURRENCY)
        .collect()
        .await;

    write_catalog(&entries, paths).await?;
    Ok(entries.len())
}

fn timestamp(t: Option<DateTime<Utc>>) -> Value {
    t.map_or(Value::Null, |t| {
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

/// Writes the index and the Parquet through temp files, then renames both.
/// The Parquet goes through DuckDB so it has the exact columns and types
/// even with no rows.
async fn write_catalog(entries: &[IndexEntry], paths: &CatalogPaths) -> Result<()> {
    for target in [&paths.parquet, &paths.index] {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(catalog_error)?;
        }
    }
    let index_tmp = tmp_of(&paths.index);
    let parquet_tmp = tmp_of(&paths.parquet);
    let ndjson_tmp = tmp_of(&paths.parquet.with_extension("ndjson"));
    let result = write_files(entries, paths, &index_tmp, &parquet_tmp, &ndjson_tmp).await;
    let _ = std::fs::remove_file(&ndjson_tmp);
    if result.is_err() {
        let _ = std::fs::remove_file(&index_tmp);
        let _ = std::fs::remove_file(&parquet_tmp);
    }
    result
}

async fn write_files(
    entries: &[IndexEntry],
    paths: &CatalogPaths,
    index_tmp: &Path,
    parquet_tmp: &Path,
    ndjson_tmp: &Path,
) -> Result<()> {
    std::fs::write(
        index_tmp,
        serde_json::to_vec(entries).map_err(catalog_error)?,
    )
    .map_err(catalog_error)?;
    let mut ndjson = String::new();
    for e in entries {
        ndjson.push_str(&ndjson_row(&e.row).to_string());
        ndjson.push('\n');
    }
    std::fs::write(ndjson_tmp, ndjson).map_err(catalog_error)?;
    let path_text = |p: &Path| literal(&p.to_string_lossy());
    let sql = format!(
        "COPY (SELECT path, file_name, extension, size_bytes, \
         CAST(last_modified AS TIMESTAMP) AS last_modified, format, \
         CAST(start_time AS TIMESTAMP) AS start_time, CAST(end_time AS TIMESTAMP) AS end_time, \
         duration_s, sample_rate_hz, samples_per_trace, channel_count, channel_spacing_m, \
         gauge_length_m, instrument, header_json, header_error \
         FROM read_json({}, format = 'newline_delimited', columns = {{\
         path: 'VARCHAR', file_name: 'VARCHAR', extension: 'VARCHAR', size_bytes: 'BIGINT', \
         last_modified: 'VARCHAR', format: 'VARCHAR', start_time: 'VARCHAR', end_time: 'VARCHAR', \
         duration_s: 'DOUBLE', sample_rate_hz: 'DOUBLE', samples_per_trace: 'BIGINT', \
         channel_count: 'BIGINT', channel_spacing_m: 'DOUBLE', gauge_length_m: 'DOUBLE', \
         instrument: 'VARCHAR', header_json: 'VARCHAR', header_error: 'VARCHAR'}})) \
         TO {} (FORMAT parquet)",
        path_text(ndjson_tmp),
        path_text(parquet_tmp),
    );
    let duck = DuckDbDriver::new(DuckDbConfig::default())?;
    let copied = duck.query(&sql, &[], &QueryOptions::default()).await;
    let _ = duck.release().await;
    copied.map_err(catalog_error)?;
    std::fs::rename(parquet_tmp, &paths.parquet).map_err(catalog_error)?;
    std::fs::rename(index_tmp, &paths.index).map_err(catalog_error)?;
    Ok(())
}
