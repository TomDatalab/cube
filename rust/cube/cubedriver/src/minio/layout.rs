//! What a folder of a bucket holds, from the names of its files, and the
//! DuckDB table function that reads it.

/// How a folder's files are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Format {
    Parquet { ext: &'static str },
    /// CSV or TSV (DuckDB sniffs the delimiter), compressed or not.
    Csv { ext: &'static str },
    /// JSON documents or one per line.
    Json { ext: &'static str },
    /// A Delta Lake table: `_delta_log/` at the folder's root.
    Delta,
    /// An Iceberg table: `metadata/*.metadata.json`.
    Iceberg,
    /// A folder of raw files (DAS/DTS): its catalog, a local Parquet the
    /// driver builds from the files' headers.
    Catalog { parquet: String },
}

impl Format {
    /// The DuckDB extension it needs besides `httpfs`.
    pub fn extension(&self) -> Option<&'static str> {
        match self {
            Format::Delta => Some("delta"),
            Format::Iceberg => Some("iceberg"),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Format::Parquet { .. } => "parquet",
            Format::Csv { .. } => "csv",
            Format::Json { .. } => "json",
            Format::Delta => "delta",
            Format::Iceberg => "iceberg",
            Format::Catalog { .. } => "catalog",
        }
    }
}

/// A folder that reads as a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dataset {
    pub bucket: String,
    /// The top-level folder, without slashes.
    pub folder: String,
    pub format: Format,
    /// Hive-style partition folders (`ano=2026/`) under it.
    pub hive: bool,
}

/// The file extensions read as data, compressed ones first so `.csv.gz`
/// is not taken for `.gz`.
const EXTENSIONS: &[(&str, fn(&'static str) -> Format)] = &[
    ("csv.gz", |e| Format::Csv { ext: e }),
    ("csv.zst", |e| Format::Csv { ext: e }),
    ("tsv.gz", |e| Format::Csv { ext: e }),
    ("json.gz", |e| Format::Json { ext: e }),
    ("jsonl.gz", |e| Format::Json { ext: e }),
    ("ndjson.gz", |e| Format::Json { ext: e }),
    ("parquet", |e| Format::Parquet { ext: e }),
    ("parq", |e| Format::Parquet { ext: e }),
    ("csv", |e| Format::Csv { ext: e }),
    ("tsv", |e| Format::Csv { ext: e }),
    ("json", |e| Format::Json { ext: e }),
    ("jsonl", |e| Format::Json { ext: e }),
    ("ndjson", |e| Format::Json { ext: e }),
];

/// A file to leave out: Hadoop/Spark markers (`_SUCCESS`, `_committed_…`),
/// checksums (`.part-0.parquet.crc`) and other hidden files.
pub(crate) fn hidden(key: &str) -> bool {
    key.split('/')
        .any(|part| part.starts_with('_') || part.starts_with('.'))
        || key.ends_with(".crc")
}

/// The format of a data file's name.
fn format_of(key: &str) -> Option<Format> {
    let name = key.rsplit('/').next().unwrap_or(key).to_ascii_lowercase();
    EXTENSIONS.iter().find_map(|(ext, make)| {
        let dotted = format!(".{ext}");
        name.ends_with(&dotted).then(|| make(ext))
    })
}

/// How a folder reads, from its keys relative to it; `None` without data.
/// The format most files have wins; partition folders make it Hive's.
/// More non-tabular files than tabular ones means no table (`None`).
pub fn classify(keys: &[String]) -> Option<(Format, bool)> {
    if keys.iter().any(|k| k.starts_with("_delta_log/")) {
        return Some((Format::Delta, false));
    }
    if keys
        .iter()
        .any(|k| k.starts_with("metadata/") && k.ends_with(".metadata.json"))
    {
        return Some((Format::Iceberg, false));
    }
    let mut counts: Vec<(Format, usize)> = Vec::new();
    let mut hive = false;
    let mut other = 0usize;
    for key in keys.iter().filter(|k| !k.ends_with('/') && !hidden(k)) {
        let Some(format) = format_of(key) else {
            other += 1;
            continue;
        };
        if let Some((dirs, _)) = key.rsplit_once('/') {
            hive |= dirs.split('/').any(|d| d.contains('='));
        }
        match counts.iter_mut().find(|(f, _)| *f == format) {
            Some((_, n)) => *n += 1,
            None => counts.push((format, 1)),
        }
    }
    if other > counts.iter().map(|(_, n)| n).sum::<usize>() {
        return None;
    }
    // The first seen wins a tie: the order of the listing is stable.
    let mut best: Option<(Format, usize)> = None;
    for (format, n) in counts {
        if best.as_ref().is_none_or(|(_, m)| n > *m) {
            best = Some((format, n));
        }
    }
    best.map(|(format, _)| (format, hive))
}

/// What a folder without data holds, for the log: `h5 ×812, json ×3`,
/// most first; `none` when it is empty.
pub fn extensions_seen(keys: &[String]) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for key in keys.iter().filter(|k| !k.ends_with('/')) {
        let name = key.rsplit('/').next().unwrap_or(key);
        let ext = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
            _ => "(no extension)".to_string(),
        };
        match counts.iter_mut().find(|(e, _)| *e == ext) {
            Some((_, n)) => *n += 1,
            None => counts.push((ext, 1)),
        }
    }
    if counts.is_empty() {
        return "none".to_string();
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counts
        .iter()
        .map(|(e, n)| format!("{e} ×{n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

impl Dataset {
    /// The folder's URL, `s3://bucket/folder`.
    pub fn url(&self) -> String {
        format!("s3://{}/{}", self.bucket, self.folder)
    }

    /// The DuckDB table function that reads every file of the folder.
    pub fn reader(&self) -> String {
        let url = self.url();
        let hive = if self.hive { "true" } else { "false" };
        let files = |ext: &str| quoted(&format!("{url}/**/*.{ext}"));
        match &self.format {
            Format::Parquet { ext } => format!(
                "read_parquet({}, hive_partitioning = {hive}, union_by_name = true)",
                files(ext)
            ),
            Format::Csv { ext } => format!(
                "read_csv({}, hive_partitioning = {hive}, union_by_name = true)",
                files(ext)
            ),
            Format::Json { ext } => format!(
                "read_json_auto({}, hive_partitioning = {hive}, union_by_name = true)",
                files(ext)
            ),
            Format::Delta => format!("delta_scan({})", quoted(&url)),
            Format::Iceberg => format!("iceberg_scan({}, allow_moved_paths = true)", quoted(&url)),
            // A local file: the catalog is never written to the bucket.
            Format::Catalog { parquet } => format!("read_parquet({})", quoted(parquet)),
        }
    }
}
