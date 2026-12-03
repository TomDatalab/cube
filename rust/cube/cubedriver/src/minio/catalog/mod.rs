//! Catalog of raw DAS/DTS files: one row per object with the file columns and
//! the header fields read with ranged requests (never the whole object).

pub mod build;
pub mod hdf5;
pub mod segy;
pub mod tdms;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{DriverError, Result};

/// Upper bound of bytes read from one object to get its header.
pub const HEADER_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Version of the header readers' output. Bump it whenever a reader's output
/// changes: rows read by an older one are read again (reuse is otherwise on
/// key + ETag + size, so a mapping fix would never reach catalogued files).
pub const READER_VERSION: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub start_time: Option<DateTime<Utc>>,
    pub end_time: Option<DateTime<Utc>>,
    pub duration_s: Option<f64>,
    pub sample_rate_hz: Option<f64>,
    pub samples_per_trace: Option<i64>,
    pub channel_count: Option<i64>,
    pub channel_spacing_m: Option<f64>,
    pub gauge_length_m: Option<f64>,
    pub instrument: Option<String>,
    pub json: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CatalogRow {
    /// Key relative to the folder.
    pub path: String,
    pub file_name: String,
    pub extension: String,
    pub size_bytes: i64,
    pub last_modified: Option<DateTime<Utc>>,
    pub format: String,
    pub header: Header,
    pub header_error: Option<String>,
}

/// Random access to one object. `read` returns fewer bytes than asked only at
/// the end of the object.
#[async_trait]
pub trait Ranged: Send + Sync {
    fn size(&self) -> u64;
    async fn read(&self, offset: u64, len: u64) -> Result<Vec<u8>>;
}

/// In-memory object, for tests and reuse.
pub struct MemRanged(pub Vec<u8>);

#[async_trait]
impl Ranged for MemRanged {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }

    async fn read(&self, offset: u64, len: u64) -> Result<Vec<u8>> {
        let start = (offset as usize).min(self.0.len());
        let end = (offset.saturating_add(len) as usize).min(self.0.len());
        Ok(self.0[start..end].to_vec())
    }
}

/// Whether reading the header again may give another answer: the store or
/// the network failed (or timed out). A format error is the file's own.
pub fn retryable(e: &DriverError) -> bool {
    matches!(e, DriverError::Connection { .. } | DriverError::PoolTimeout(_))
}

/// Header format for a lower-case extension; anything unknown is a plain file.
pub fn format_of_extension(ext: &str) -> &'static str {
    match ext {
        "sgy" | "segy" => "segy",
        "tdms" => "tdms",
        "h5" | "hdf5" | "he5" => "hdf5",
        _ => "file",
    }
}

/// (file name, lower-case extension without dot) of a key.
pub fn split_name(path: &str) -> (String, String) {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_lowercase(),
        _ => String::new(),
    };
    (name.to_string(), ext)
}

#[cfg(test)]
mod build_tests;
#[cfg(test)]
pub(crate) mod tests;
