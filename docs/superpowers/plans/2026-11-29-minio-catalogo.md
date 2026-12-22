# Catálogo de arquivos no MinIO — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every top-level folder of a MinIO bucket without tabular data becomes a catalog table (one row per file, any depth) with file columns and the SEG-Y / TDMS / HDF5 header metadata.

**Architecture:** Pure header readers (`minio/catalog/{segy,tdms,hdf5}.rs`) parse bytes fetched through a `Ranged` reader (S3 `GET` with `Range`). A background builder (`minio/catalog/build.rs`) lists a folder recursively, reads the headers of new or changed files (by ETag), and writes `<folder>.parquet` plus an index into a local cache directory. The driver lists catalog folders as `Format::Catalog` datasets whose DuckDB view reads that local Parquet; builds are started from the bucket listing's background refresh.

**Tech Stack:** Rust, cubedriver feature `minio` (DuckDB + aws-sdk-s3), `hdf5-reader` 0.13 (pure Rust), tokio.

**Spec:** `docs/superpowers/specs/2026-11-29-minio-catalogo-design.md`

## Global Constraints

- Build and test only with `env -i HOME=$HOME PATH=$PATH CARGO_INCREMENTAL=0 cargo test -j 4 -p cubedriver --features minio --lib minio` (and `-j 4` for every cargo command); the machine runs out of memory otherwise. Never run `cargo fmt` on the workspace.
- No new C libraries. New dependencies allowed: `hdf5-reader = "0.13"` (optional, enabled by feature `minio`), and as dev-dependency `hdf5-writer = "0.13"` for fixtures.
- Never write to the user's bucket: the catalog lives only in the local cache directory.
- A header is read with `Range` requests only, never the whole object; at most `HEADER_MAX_BYTES = 8 * 1024 * 1024` bytes per file, beyond which the row gets `header_error`.
- Cache directory: env `CUBEJS_MINIO_CATALOG_DIR`, default `minio-catalog` relative to the server's working directory; one subdirectory per listing key = hex of the first 8 bytes of `sha2::Sha256(listing_key)`; inside, `<bucket>/<folder>.parquet` and `<bucket>/<folder>.index.json`.
- Max files per folder: env `CUBEJS_MINIO_CATALOG_MAX_FILES`, default `200000`; above it the folder is catalogued up to the limit (listing order) and `log::warn!` says so.
- Header reads at once: `HEADER_CONCURRENCY = 16` (global semaphore); folder builds at once: `BUILD_CONCURRENCY = 2` (global semaphore).
- Catalog columns, in this order and with these DuckDB types: `path VARCHAR` (key relative to the folder), `file_name VARCHAR`, `extension VARCHAR` (lower case, no dot, `''` when none), `size_bytes BIGINT`, `last_modified TIMESTAMP`, `format VARCHAR` (`segy` | `tdms` | `hdf5` | `file`), `start_time TIMESTAMP`, `end_time TIMESTAMP`, `duration_s DOUBLE`, `sample_rate_hz DOUBLE`, `samples_per_trace BIGINT`, `channel_count BIGINT`, `channel_spacing_m DOUBLE`, `gauge_length_m DOUBLE`, `instrument VARCHAR`, `header_json VARCHAR`, `header_error VARCHAR`. Timestamps are UTC.
- Extensions read for headers: `sgy`, `segy` → segy; `tdms` → tdms; `h5`, `hdf5`, `he5` → hdf5; anything else → `file` (header columns null, `header_json` null, `header_error` null).
- A folder becomes a catalog when its sample (the existing 1000-key `sample`) holds at least one non-hidden file and `layout::classify` returns `None`. Folders that are tables today stay as they are.
- Code style: comments explain why, in the repo's terse English; error/log text in English like the surrounding code.

## Review Focus

1. A SEG-Y file in little-endian byte order (some DAS exporters write it) — expected: detected by the format code, fields read correctly.
2. A truncated or zero-byte `.sgy`/`.tdms`/`.h5` file — expected: a row with file columns and `header_error`, never a failed folder.
3. A file replaced in place (same key, new ETag) — expected: its header is read again on the next build; unchanged files are not re-read.
4. Keys with spaces, accents or `=` in the path — expected: Range GET works and `path` keeps the key as is.
5. A write to the bucket through Cube or the catalog directory deleted while the server runs — expected: the next listing refresh rebuilds; a missing Parquet means no view, not an error.

---

### Task 1: Catalog row, ranged reads and the SEG-Y header

**Files:**
- Create: `rust/cube/cubedriver/src/minio/catalog/mod.rs`, `rust/cube/cubedriver/src/minio/catalog/segy.rs`
- Modify: `rust/cube/cubedriver/src/minio/mod.rs` (add `pub mod catalog;`)
- Test: `rust/cube/cubedriver/src/minio/catalog/tests.rs`

**Interfaces:**
- Produces (in `catalog/mod.rs`):
  - `#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)] pub struct Header { pub start_time: Option<chrono::DateTime<Utc>>, pub end_time: Option<DateTime<Utc>>, pub duration_s: Option<f64>, pub sample_rate_hz: Option<f64>, pub samples_per_trace: Option<i64>, pub channel_count: Option<i64>, pub channel_spacing_m: Option<f64>, pub gauge_length_m: Option<f64>, pub instrument: Option<String>, pub json: Option<serde_json::Value> }`
  - `#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)] pub struct CatalogRow { pub path: String, pub file_name: String, pub extension: String, pub size_bytes: i64, pub last_modified: Option<DateTime<Utc>>, pub format: String, pub header: Header, pub header_error: Option<String> }`
  - `#[async_trait] pub trait Ranged: Send + Sync { fn size(&self) -> u64; async fn read(&self, offset: u64, len: u64) -> Result<Vec<u8>>; }` — `read` returns fewer bytes only at end of object.
  - `pub struct MemRanged(pub Vec<u8>)` implementing `Ranged` (for tests and reuse).
  - `pub const HEADER_MAX_BYTES: u64 = 8 * 1024 * 1024;`
  - `pub fn format_of_extension(ext: &str) -> &'static str` (the mapping in Global Constraints).
  - `pub fn split_name(path: &str) -> (String, String)` → (file_name, extension).
- Produces (in `segy.rs`): `pub async fn read_header(r: &dyn Ranged) -> Result<Header>`.

SEG-Y rules (rev 0/1/2): read bytes `0..3840` (3200 textual + 400 binary + first 240-byte trace header). Binary header fields at file offsets: sample interval µs `3216..3218` (u16), samples per trace `3220..3222` (u16), format code `3224..3226` (u16), revision `3500..3502`, extended textual headers count `3504..3506` (i16). Byte order: big-endian unless the big-endian format code is outside `1..=16` and the little-endian one is inside it. Bytes per sample from the format code (SEG-Y rev 2 table): 1,2,4,5,10→4; 3,11→2; 6,9,12→8; 7,15→3; 8,16→1; any other code is an error. `channel_count` = traces = `(size - 3600 - ext*3200) / (240 + samples*bps)`. `sample_rate_hz = 1e6 / interval`. `duration_s = samples * interval / 1e6`. `start_time` from the first trace header: year `156..158`, day of year `158..160`, hour `160..162`, minute `162..164`, second `164..166` (null when year is 0). `end_time = start_time + duration_s`. `instrument` = null. `json` = `{"textual_header": <EBCDIC→ASCII when byte 0 is 0xC3 ('C' in EBCDIC), else ASCII, trimmed lines>, "binary": {interval_us, samples_per_trace, format_code, revision, byte_order, extended_headers}}`.

- [ ] **Step 1: Write the failing tests** in `catalog/tests.rs` with a helper `fn segy(big_endian: bool, interval_us: u16, samples: u16, format: u16, traces: usize, ebcdic: bool) -> Vec<u8>` that builds a file:
  - `segy_big_endian_reads_rate_samples_and_traces`: `segy(true, 500, 1000, 5, 3, true)` → `sample_rate_hz == Some(2000.0)`, `samples_per_trace == Some(1000)`, `channel_count == Some(3)`, `duration_s == Some(0.5)`, `json["binary"]["byte_order"] == "big"`, textual header starts with `"C 1"`.
  - `segy_little_endian_is_detected`: `segy(false, 1000, 200, 5, 2, false)` → `sample_rate_hz == Some(1000.0)`, `channel_count == Some(2)`, byte order `"little"`.
  - `segy_start_time_comes_from_the_first_trace`: year 2024, day 100, 12:34:56 → `start_time == 2024-04-09T12:34:56Z`, `end_time` = start + duration.
  - `segy_truncated_is_an_error`: 100 bytes → `Err`.
  - `split_name_and_format`: `split_name("a/b/x.SGY") == ("x.SGY", "sgy")`, `split_name("README") == ("README", "")`, `format_of_extension("he5") == "hdf5"`, `format_of_extension("dat") == "file"`.
- [ ] **Step 2: Run** the minio tests; expected FAIL (missing module).
- [ ] **Step 3: Implement** `catalog/mod.rs` and `segy.rs`.
- [ ] **Step 4: Run** tests; expected PASS, and the 15 existing minio tests still pass.
- [ ] **Step 5: Commit** `feat(minio): catalog rows and the SEG-Y header`.

### Task 2: The TDMS header

**Files:**
- Create: `rust/cube/cubedriver/src/minio/catalog/tdms.rs`
- Test: `rust/cube/cubedriver/src/minio/catalog/tests.rs`

**Interfaces:**
- Consumes: `Ranged`, `Header`, `HEADER_MAX_BYTES` from Task 1.
- Produces: `pub async fn read_header(r: &dyn Ranged) -> Result<Header>` in `tdms.rs`.

TDMS rules: lead-in 28 bytes (`TDSm` tag, ToC mask u32 LE, version u32, next segment offset u64, raw data offset u64); metadata follows the lead-in and is `raw data offset` bytes long (error when above `HEADER_MAX_BYTES`). ToC bit `1<<6` big-endian flag (`kTocBigEndian`) selects byte order for the metadata. Metadata: object count u32, per object: path (u32 len + UTF-8), raw data index u32 (`0xFFFFFFFF` none, `0x00000000` same as previous, else index length then the index: data type u32, dimension u32, value count u64, and for strings total size u64), property count u32, per property: name (string), type u32, value. Types: 1 i8, 2 i16, 3 i32, 4 i64, 5 u8, 6 u16, 7 u32, 8 u64, 9 f32, 10 f64, 0x20 string, 0x21 bool (u8), 0x44 timestamp (i64 seconds since 1904-01-01 UTC, then u64 fraction of 2^-64 s — LE order is fraction then seconds), 0x19 f32 with unit, 0x1A f64 with unit; any other type is an error naming it. Mapping, first property found wins, root then group then first channel; names compared case-insensitively ignoring spaces and the bracketed unit:
- `sample_rate_hz`: `SamplingFrequency`, `SampleRate`, `wf_increment` (as `1/wf_increment`)
- `channel_spacing_m`: `SpatialResolution`, `SpatialSamplingInterval`, `ChannelSpacing`
- `gauge_length_m`: `GaugeLength`
- `start_time`: `GPSTimeStamp`, `CPUTimeStamp`, `wf_start_time`, `StartTime`
- `channel_count`: property `NumberOfChannels` or `NumberOfLoci`, else the number of objects whose path has two segments (`/'group'/'channel'`)
- `samples_per_trace`: the first channel's raw index value count
- `instrument`: `name` of the root, `Instrument`, `Model`, `SystemInfo`
- `duration_s` = samples / rate when both known; `end_time` = start + duration.
- `json` = `{"objects": {path: {prop: value}}}` with at most 200 objects (the rest counted in `"objects_omitted"`).

- [ ] **Step 1: Write the failing tests** with a helper `fn tdms(props_root: &[(&str, TdmsValue)], channels: usize, samples: u64) -> Vec<u8>` writing a little-endian single-segment file:
  - `tdms_reads_vendor_properties`: root `SamplingFrequency[Hz]`=f64 1000.0, `SpatialResolution[m]`=f64 1.02, `GaugeLength`=f64 10.0, `GPSTimeStamp`=timestamp 2021-11-01T00:00:00Z, `name`="iDAS"; 4 channels × 30000 samples → rate 1000, spacing 1.02, gauge 10, start as given, `channel_count == Some(4)`, `samples_per_trace == Some(30000)`, `duration_s == Some(30.0)`, `instrument == Some("iDAS")`.
  - `tdms_without_known_properties_still_counts_channels`: no root props, 3 channels → `channel_count == Some(3)`, rate `None`.
  - `tdms_bad_tag_is_an_error`: first bytes `XXXX` → `Err`.
  - `tdms_metadata_too_large_is_an_error`: raw data offset `HEADER_MAX_BYTES + 1` → `Err` without reading it (assert with a `Ranged` that counts bytes read < 1 MiB).
- [ ] **Step 2: Run**; expected FAIL.
- [ ] **Step 3: Implement** `tdms.rs`.
- [ ] **Step 4: Run**; expected PASS.
- [ ] **Step 5: Commit** `feat(minio): the TDMS header in the catalog`.

### Task 3: The HDF5 header

**Files:**
- Create: `rust/cube/cubedriver/src/minio/catalog/hdf5.rs`
- Modify: `rust/cube/cubedriver/Cargo.toml` (`hdf5-reader = { version = "0.13", optional = true }`, feature `minio` adds `"dep:hdf5-reader"`; dev-dependency `hdf5-writer = "0.13"`)
- Test: `rust/cube/cubedriver/src/minio/catalog/tests.rs`

**Interfaces:**
- Consumes: `Ranged`, `Header`, `HEADER_MAX_BYTES`.
- Produces: `pub async fn read_header(r: Arc<dyn Ranged>) -> Result<Header>` in `hdf5.rs`.

Approach: an `hdf5_reader::Storage` adapter over `Ranged` that fetches 64 KiB aligned blocks, keeps them in a map, and fails once more than `HEADER_MAX_BYTES` were fetched; it runs inside `tokio::task::spawn_blocking`, calling `Ranged::read` through `tokio::runtime::Handle::block_on` (the handle captured before spawning). Open with `hdf5_reader::Hdf5File::from_storage` (whatever the crate names its file type). Walk groups breadth-first to depth 3, at most 200 objects; read scalar or ≤64-element attributes (numbers, strings, string arrays) into `json` = `{"attributes": {"/path": {name: value}}, "datasets": {"/path": {"shape": [..], "dtype": ".."}}}`; do not read dataset data. Mapping (PRODML DAS v2 and common vendor names; case-insensitive, first found wins, root first then breadth-first):
- `sample_rate_hz`: `AcquisitionSampleRate`, `OutputDataRate`, `PulseRate`, `SamplingFrequency`, `SampleRate`
- `channel_spacing_m`: `SpatialSamplingInterval`, `SpatialResolution`, `ChannelSpacing`, `dx`
- `gauge_length_m`: `GaugeLength`
- `channel_count`: `NumberOfLoci`, `NumberOfChannels`, `nChannels`; else the smaller dimension of the largest 2-D dataset
- `samples_per_trace`: the other dimension of that dataset
- `start_time`: `MeasurementStartTime`, `PartStartTime`, `StartTime`, `t0` (ISO-8601 string, or a number of seconds/microseconds since the Unix epoch: > 1e14 means microseconds)
- `end_time`: `PartEndTime`, `EndTime`; else start + samples/rate
- `instrument`: `VendorCode`, `AcquisitionId`'s sibling `InterrogatorModel`, `Instrument`, `Model`, `SystemInfo`
- `duration_s` = end − start when both known.

- [ ] **Step 1: Write the failing tests**, building fixtures with `hdf5-writer` into bytes:
  - `hdf5_reads_prodml_acquisition`: root group `Acquisition` with attrs `PulseRate`=2000.0, `SpatialSamplingInterval`=1.0, `GaugeLength`=10.0, `NumberOfLoci`=500 (i64), `MeasurementStartTime`="2024-08-01T10:00:00Z", and dataset `Acquisition/Raw[0]/RawData` of shape `[60000, 500]` f32 → rate 2000, spacing 1, gauge 10, `channel_count == Some(500)`, `samples_per_trace == Some(60000)`, start as given, `end_time` = start + 30 s.
  - `hdf5_without_attributes_uses_the_dataset_shape`: one dataset `data` `[1000, 64]` → `channel_count == Some(64)`, `samples_per_trace == Some(1000)`.
  - `hdf5_reads_only_ranges`: on the first fixture padded with a 20 MiB dataset, a counting `Ranged` sees < 1 MiB read.
  - `hdf5_not_hdf5_is_an_error`: random 4 KiB → `Err`.
- [ ] **Step 2: Run**; expected FAIL.
- [ ] **Step 3: Implement** `hdf5.rs` and the Cargo changes.
- [ ] **Step 4: Run**; expected PASS.
- [ ] **Step 5: Commit** `feat(minio): the HDF5 header in the catalog`.

### Task 4: Building a folder's catalog

**Files:**
- Create: `rust/cube/cubedriver/src/minio/catalog/build.rs`
- Modify: `rust/cube/cubedriver/src/minio/mod.rs` (an `S3Ranged` and a recursive `list_all` on `MinioDriver`, `pub(crate)`)
- Test: `rust/cube/cubedriver/src/minio/catalog/tests.rs`, `rust/cube/cubedriver/src/minio/tests.rs`

**Interfaces:**
- Consumes: Tasks 1–3 readers; `MinioDriver`, `MinioConfig`, `MockServer`.
- Produces:
  - `pub(crate) struct ObjectInfo { pub key: String, pub size: i64, pub etag: String, pub last_modified: Option<DateTime<Utc>> }`
  - `impl MinioDriver { pub(crate) async fn list_all(&self, bucket: &str, prefix: &str, max: usize) -> Result<(Vec<ObjectInfo>, bool /* truncated at max */)>; pub(crate) fn ranged(&self, bucket: &str, key: &str, size: u64) -> Arc<dyn Ranged> }`
  - `pub struct CatalogPaths { pub parquet: PathBuf, pub index: PathBuf }` and `pub fn paths(dir: &Path, listing_key: &str, bucket: &str, folder: &str) -> CatalogPaths` (Global Constraints layout; folder names are used as file names after replacing `/` and `\0`).
  - `pub fn catalog_dir() -> PathBuf` (env `CUBEJS_MINIO_CATALOG_DIR`, default `minio-catalog`) and `pub fn max_files() -> usize` (env `CUBEJS_MINIO_CATALOG_MAX_FILES`, default 200000).
  - `pub async fn build_folder(driver: &MinioDriver, bucket: &str, folder: &str, paths: &CatalogPaths, max: usize) -> Result<usize /* rows */>`: lists `folder/` recursively (hidden files per `layout::hidden` skipped), loads the previous index (`Vec<(etag, CatalogRow)>` as JSON, missing or unreadable = empty), reuses rows whose key and ETag match, reads the headers of the rest with `HEADER_CONCURRENCY`, a reader error becomes `header_error` (message) with header columns null, then writes the index and the Parquet atomically (write `*.tmp`, rename). Parquet is written with a fresh in-memory `DuckDbDriver`: rows to a temp NDJSON file, then `COPY (SELECT <columns cast to the Global Constraints types> FROM read_json('<tmp>', columns = {...})) TO '<parquet.tmp>' (FORMAT parquet)`, so the Parquet has exactly the 17 columns in order even with zero rows.
  - `pub const HEADER_CONCURRENCY: usize = 16; pub const BUILD_CONCURRENCY: usize = 2;`

- [ ] **Step 1: Write the failing tests** (MockServer answering `list-type=2` with pages of 2 keys via continuation tokens, and `GET` with `Range: bytes=a-b` from in-memory objects):
  - `build_lists_every_file_and_reads_headers`: folder `gdr` with `gdr/a/x.sgy` (Task 1 fixture), `gdr/b/y.tdms` (Task 2 fixture), `gdr/z.dat`, `gdr/_SUCCESS` → 3 rows; reading the Parquet with DuckDB gives the 17 column names in order; `x.sgy` row has `format = 'segy'`, `channel_count = 3`; `z.dat` has `format = 'file'` and null header columns.
  - `build_reuses_unchanged_files`: second build with the same ETags makes no `GET` with `Range`; changing `x.sgy`'s ETag makes exactly one file read again.
  - `a_bad_header_is_a_row_with_the_error`: a 10-byte `bad.sgy` → row present, `header_error` not null, build Ok.
  - `max_files_cuts_the_listing`: 5 files, max 3 → 3 rows and `truncated == true` from `list_all`.
  - `keys_with_spaces_and_accents`: `gdr/ação 1/x=1.sgy` → read through Range and `path == "ação 1/x=1.sgy"`.
- [ ] **Step 2: Run**; expected FAIL.
- [ ] **Step 3: Implement** `build.rs`, `list_all`, `ranged`.
- [ ] **Step 4: Run**; expected PASS.
- [ ] **Step 5: Commit** `feat(minio): build a folder's file catalog incrementally`.

### Task 5: Catalog tables in the driver

**Files:**
- Modify: `rust/cube/cubedriver/src/minio/layout.rs` (`Format::Catalog { parquet: String }`, `name() == "catalog"`, `reader()` = `read_parquet('<local path>')`)
- Modify: `rust/cube/cubedriver/src/minio/mod.rs` (`datasets`, `read_listing`, `ensure_views`, `forget_listing`)
- Test: `rust/cube/cubedriver/src/minio/tests.rs`

**Interfaces:**
- Consumes: Task 4 (`build_folder`, `paths`, `catalog_dir`, `max_files`, `BUILD_CONCURRENCY`).
- Produces: `datasets()` returns, after the tabular ones of each bucket, one `Dataset { format: Format::Catalog { parquet }, hive: false, .. }` per catalog folder (Global Constraints rule), in listing order. `ensure_views` makes a catalog view only when its Parquet exists (no warning when missing). After `read_listing`'s task stores a listing, it starts (detached, `BUILD_CONCURRENCY` global semaphore, one build per folder at a time via an in-flight set keyed by the Parquet path, skipped when the Parquet is younger than `LISTING_TTL` and no write happened since) `build_folder` for every catalog dataset; a build failure is `log::warn!` with bucket and folder. `forget_listing` also marks the bucket's catalogs as due (the next refresh rebuilds them regardless of age). The "has no data files" log line stays only for folders with no files at all.

- [ ] **Step 1: Write the failing tests**:
  - `a_folder_of_raw_files_is_a_catalog_table`: MockServer bucket `lake` with `vendas/part-0.parquet`-style keys (as today) plus `das/a.sgy` (fixture, Range served); with `CUBEJS_MINIO_CATALOG_DIR` set to a temp dir through the driver config (add `catalog_dir: Option<PathBuf>` to `MinioConfig`, read from env `CUBEJS_MINIO_CATALOG_DIR` in `from_env_source`; `catalog_dir()` is the fallback), `cached_datasets()` lists `das` as `catalog`; wait (≤ 5 s, polling) for the Parquet; then `tables_schema()` has `lake.das` with the 17 columns, and `query("SELECT format, channel_count FROM lake.das")` returns `["segy", 3]`.
  - `no_parquet_no_view`: before the build finishes (MockServer delaying Range GETs 500 ms), `tables_schema()` succeeds without `das`.
  - `a_write_marks_the_catalog_due`: after a build, `forget_listing()` then a listing refresh rebuilds (a new Range GET is seen even though the Parquet is younger than `LISTING_TTL`).
  - Existing `the_folders_with_data_are_the_tables` updated: `docs/README.md` is now a catalog dataset (`("docs", "catalog", false)` appended).
- [ ] **Step 2: Run**; expected FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** all minio tests and `cargo test -j 4 -p cubedriver --lib`; expected PASS.
- [ ] **Step 5: Commit** `feat(minio): folders of raw files are catalog tables`.

### Task 6: Live calibration on `das-dts` (controller deploys first)

**Files:**
- Modify: `rust/cube/cubedriver/src/minio/catalog/{segy,tdms,hdf5}.rs` mappings only, with a unit test per change built from what the real header showed.

The controller deploys Tasks 1–5 and waits for the `das-dts` catalogs. Through `POST /cube/v1/execute` with `{"connection":"bossa_minio","query":...}` (admin token as in the scratchpad `fed_live.py`; never print credentials), read per folder `SELECT format, count(*), count(header_error), any_value(header_json) ... GROUP BY format` and a few `header_error` values. For each vendor header that leaves a mapped column null although the value is in `header_json`, add its name to the mapping, with a unit test. Report the per-folder fill rate of each header column before and after.

- [ ] **Step 1:** Query each catalog folder; record fill rates and errors in the report.
- [ ] **Step 2:** Add the missing names with tests; run minio tests; PASS.
- [ ] **Step 3: Commit** `fix(minio): header names seen in das-dts`.
