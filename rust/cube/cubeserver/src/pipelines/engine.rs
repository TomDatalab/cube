//! Runs a pipeline: each source is loaded into DuckDB, each transformation
//! becomes a view (or a table when several components read it, or with
//! detailed metrics), and each destination streams its input out. A
//! preview runs only what one component reads and answers its first rows.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use cubeplanner::Dialect;
use serde::Serialize;
use serde_json::{json, Map, Value};

use super::compile::{compile, ident, literal, Col, Input};
use super::definition::{component, display, Category, Definition, Node};
use super::duck::{self, Cell, Class, Duck};
use super::formats::{self, Column, Reader};
use super::sql_out;

/// Rows a preview reads from a database, an API or a stream at most.
pub const PREVIEW_SOURCE_ROWS: u64 = 10_000;
/// Outputs a run lists (a stream writes one file per window).
pub const MAX_OUTPUTS: usize = 1_000;
/// Log lines a run keeps.
pub const MAX_LOGS: usize = 2_000;
/// Files one read of a file source holds at most (a partitioned run reads
/// any number, a few per partition).
pub const MAX_FILES_PER_READ: usize = 10_000;
/// Files a file source lists at most.
pub const MAX_LISTED_FILES: usize = 1_000_000;
/// Files of one read downloaded at the same time.
pub const PARALLEL_DOWNLOADS: usize = 4;
/// HDF5 headers a file source reads at the same time (`read: headers`).
pub const PARALLEL_HEADERS: usize = 16;

/// A file of a file source (`source.storage`, `source.azure`).
#[derive(Debug, Clone, PartialEq)]
pub struct SourceFile {
    /// Its name in the folder (Storage) or its path in the container (Azure).
    pub name: String,
    pub size: u64,
    /// When it last changed, `YYYY-MM-DD hh:mm:ss` UTC; empty when unknown.
    pub modified: String,
}

/// The file sources: their files are listed, and can be partitioned.
pub fn is_file_source(kind: &str) -> bool {
    matches!(kind, "source.storage" | "source.azure")
}

// ---- what a run reaches outside DuckDB ------------------------------------

/// A connection of the workspace, as the user who runs reaches it.
#[async_trait]
pub trait Conn: Send + Sync {
    fn dialect(&self) -> Dialect;
    async fn read(&self, sql: &str, limit: u64) -> Result<Vec<Value>, String>;
    async fn execute(&self, sql: String) -> Result<(), String>;
}

/// The Storage, the connections and the network, with the permissions of
/// who runs.
#[async_trait]
pub trait Io: Send + Sync {
    /// The files at `path` (`folder/sub/name`, a `*` glob in the name).
    async fn read_files(&self, path: &str) -> Result<Vec<(String, Bytes)>, String>;
    /// Writes `name` into the folder `folder` (a path); the path written.
    async fn write_file(&self, folder: &str, name: &str, bytes: Bytes, content_type: &str, overwrite: bool) -> Result<String, String>;
    async fn connection(&self, name: &str, write: bool) -> Result<Arc<dyn Conn>, String>;
    /// Whether HTTP and WebSocket components may reach private addresses.
    fn private_network(&self) -> bool {
        false
    }
    /// Sends an e-mail with the server's SMTP (`notify.email`, provider
    /// `server`).
    async fn send_mail(&self, to: &str, subject: &str, text: &str) -> Result<(), String> {
        let _ = (to, subject, text);
        Err("This server sends no e-mail".into())
    }
    /// The files the file source `node` reads, sorted by name, `max` at most.
    async fn list_source_files(&self, node: &Node, max: usize) -> Result<Vec<SourceFile>, String> {
        if node.kind != "source.storage" {
            return Err(format!("{}: no files here", display(node)));
        }
        let mut files: Vec<SourceFile> = self
            .read_files(cfg_str(&node.config, "path"))
            .await?
            .into_iter()
            .map(|(name, bytes)| SourceFile { name, size: bytes.len() as u64, modified: String::new() })
            .collect();
        files.sort_by(|a, b| a.name.cmp(&b.name));
        files.truncate(max);
        Ok(files)
    }
    /// A few files of the file source `node`, `max` at most, found quickly: what a preview
    /// shows. By default, the first ones listed.
    async fn sample_source_files(&self, node: &Node, max: usize) -> Result<Vec<SourceFile>, String> {
        self.list_source_files(node, max).await
    }
    /// Copies the file `name` (as listed) of the file source `node` into
    /// `dest`; its size.
    async fn fetch_source_file(&self, node: &Node, name: &str, dest: &Path) -> Result<u64, String> {
        let path = cfg_str(&node.config, "path");
        let found = self.read_files(path).await?.into_iter().find(|(n, _)| n == name).ok_or_else(|| format!("No file {name}"))?;
        std::fs::write(dest, &found.1).map_err(|e| e.to_string())?;
        Ok(found.1.len() as u64)
    }
    /// The HDF5 header of the file `name` (as listed) of the file source
    /// `node`, read without fetching the file: `{"attributes", "datasets"}`.
    async fn read_source_header(&self, node: &Node, name: &str) -> Result<Value, String> {
        let _ = name;
        Err(format!("{}: no headers here", display(node)))
    }
}

// ---- progress ---------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NodeMetric {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// Streaming: windows this component ran in, events it received.
    #[serde(skip_serializing_if = "is_zero")]
    pub windows: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub events: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize)]
pub struct LogLine {
    pub at: String,
    pub level: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    pub node: String,
    /// `storage`, `connection` or `kafka`.
    pub kind: &'static str,
    /// Storage: the file written (`folder/name`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    /// Connection: the table; Kafka: the topic.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
}

impl Output {
    fn new(node: &str, kind: &'static str, rows: u64) -> Output {
        Output { node: node.to_string(), kind, path: None, connection: None, table: None, topic: None, rows, bytes: None, format: None }
    }
}

/// Adds the rows (and bytes) of a window to the output of the same target.
fn add_output(p: &mut Progress, out: Output) {
    if let Some(o) = p.outputs.iter_mut().find(|o| o.node == out.node && o.path == out.path && o.table == out.table && o.topic == out.topic) {
        o.rows += out.rows;
        o.bytes = match (o.bytes, out.bytes) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
    } else if p.outputs.len() < MAX_OUTPUTS {
        p.outputs.push(out);
    }
}

/// What a run has done so far, read by the API while it runs.
#[derive(Debug, Default)]
pub struct Progress {
    pub nodes: BTreeMap<String, NodeMetric>,
    pub logs: VecDeque<LogLine>,
    pub rows_read: u64,
    pub rows_written: u64,
    pub bytes_written: u64,
    pub outputs: Vec<Output>,
    /// Streaming: events received, windows done, events of the last window.
    pub events: u64,
    pub windows: u64,
    pub last_window_events: u64,
    pub last_window_at: Option<String>,
    pub events_per_second: f64,
    /// Time spent reading (sources), transforming and writing
    /// (destinations), every partition added up.
    pub stages: Stages,
    /// A partitioned run: its partitions.
    pub partitions: Option<Partitions>,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stages {
    pub read_ms: u64,
    pub transform_ms: u64,
    pub write_ms: u64,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Partitions {
    pub total: u64,
    pub done: u64,
    pub failed: u64,
    pub running: u64,
    /// Partitions run at the same time.
    pub parallel: u64,
    /// Files listed for the partitioned source.
    pub files: u64,
    pub bytes: u64,
}

pub type Shared = Arc<Mutex<Progress>>;

fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn log(progress: &Shared, level: &'static str, node: Option<&str>, message: impl Into<String>) {
    let mut p = progress.lock().unwrap_or_else(|e| e.into_inner());
    if p.logs.len() >= MAX_LOGS {
        p.logs.pop_front();
    }
    p.logs.push_back(LogLine { at: now(), level, node: node.map(str::to_string), message: message.into() });
}

fn set(progress: &Shared, node: &str, f: impl FnOnce(&mut NodeMetric)) {
    let mut p = progress.lock().unwrap_or_else(|e| e.into_inner());
    f(p.nodes.entry(node.to_string()).or_default());
}

// ---- naming -------------------------------------------------------------------

/// The relation of a node's output port.
pub fn rel(node: &str, port: &str) -> String {
    ident(&table_name(node, port))
}

pub fn table_name(node: &str, port: &str) -> String {
    if port == "out" {
        format!("n_{node}")
    } else {
        format!("n_{node}__{port}")
    }
}

/// What names a run's files.
#[derive(Debug, Clone)]
pub struct Names {
    pub pipeline: String,
    pub run: String,
    pub started: DateTime<Utc>,
}

/// A file name from a template (`{pipeline} {run} {date} {time} {window}`),
/// with its extension.
pub fn file_name(template: &str, names: &Names, window: Option<&str>, ext: &str) -> Result<String, String> {
    let mut t = if template.trim().is_empty() { "{pipeline}-{date}".to_string() } else { template.trim().to_string() };
    if let Some(w) = window {
        if !t.contains("{window}") {
            t = match t.rfind('.') {
                Some(i) if i > 0 => format!("{}-{{window}}{}", &t[..i], &t[i..]),
                _ => format!("{t}-{{window}}"),
            };
        }
        t = t.replace("{window}", w);
    }
    let safe_pipeline: String = names.pipeline.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).collect();
    let name = t
        .replace("{pipeline}", &safe_pipeline)
        .replace("{run}", &names.run)
        .replace("{date}", &names.started.format("%Y-%m-%d").to_string())
        .replace("{time}", &names.started.format("%H%M%S").to_string());
    let name = if name.to_lowercase().ends_with(&format!(".{ext}")) { name } else { format!("{name}.{ext}") };
    crate::rbac::storage::file_name(&name)
}

// ---- HTTP ---------------------------------------------------------------------

/// Refuses URLs that reach this server's network (loopback, private,
/// link-local) unless `private` allows them.
pub async fn check_url(url: &str, schemes: &[&str], private: bool) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(url.trim()).map_err(|e| format!("{url}: {e}"))?;
    if !schemes.contains(&parsed.scheme()) {
        return Err(format!("{url}: use {}", schemes.join(" or ")));
    }
    let host = parsed.host_str().ok_or_else(|| format!("{url}: no host"))?.to_string();
    if private {
        return Ok(parsed);
    }
    let port = parsed.port_or_known_default().unwrap_or(80);
    let addrs = tokio::net::lookup_host((host.trim_matches(['[', ']']), port)).await.map_err(|e| format!("{host}: {e}"))?;
    for addr in addrs {
        let ip = addr.ip();
        let internal = match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast() || v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]),
            std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80,
        };
        if internal {
            return Err(format!("{host} is a private address: set CUBE_PIPELINES_PRIVATE_NETWORK=true to allow it"));
        }
    }
    Ok(parsed)
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(60))
        .user_agent("cube-pipelines")
        .build()
        .unwrap_or_default()
}

fn headers(config: &Value) -> Vec<(String, String)> {
    config["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| Some((h["name"].as_str()?.trim().to_string(), h["value"].as_str().unwrap_or("").to_string())))
        .filter(|(n, _)| !n.is_empty())
        .collect()
}

/// One call of `source.http` / `stream.http_poll`: its body.
pub async fn http_call(config: &Value, url: &reqwest::Url) -> Result<String, String> {
    let method = config["method"].as_str().unwrap_or("GET").to_uppercase();
    let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| format!("Unknown method {method}"))?;
    let mut req = http_client().request(method, url.clone());
    for (k, v) in headers(config) {
        req = req.header(k, v);
    }
    if let Some(body) = config["body"].as_str().filter(|b| !b.trim().is_empty()) {
        req = req.body(body.to_string());
        if !headers(config).iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
            req = req.header("Content-Type", "application/json");
        }
    }
    let res = req.send().await.map_err(|e| format!("{}: {e}", url.host_str().unwrap_or("")))?;
    let status = res.status();
    let text = res.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        return Err(format!("{} answered {status}: {snippet}", url.host_str().unwrap_or("")));
    }
    Ok(text)
}

/// The records of a JSON or NDJSON body at `recordPath`.
pub fn body_records(body: &str, format: &str, path: &str) -> Result<Vec<Map<String, Value>>, String> {
    if format == "ndjson" {
        return body
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str::<Value>(l).map_err(|e| format!("NDJSON: {e}")))
            .map(|v| v.map(|v| match v {
                Value::Object(m) => m,
                other => Map::from_iter([("value".to_string(), other)]),
            }))
            .collect();
    }
    let value: Value = serde_json::from_str(body).map_err(|e| format!("The answer is not JSON: {e}"))?;
    formats::json_records(&value, path)
}

// ---- the executor ---------------------------------------------------------------

/// Writes records as NDJSON; how many.
fn write_ndjson(path: &PathBuf, records: &[Map<String, Value>]) -> Result<u64, String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut w = std::io::BufWriter::new(file);
    for r in records {
        serde_json::to_writer(&mut w, r).map_err(|e| e.to_string())?;
        w.write_all(b"\n").map_err(|e| e.to_string())?;
    }
    w.flush().map_err(|e| e.to_string())?;
    Ok(records.len() as u64)
}

fn cfg_str<'a>(c: &'a Value, key: &str) -> &'a str {
    c[key].as_str().map(str::trim).unwrap_or("")
}

/// The generator's SELECT of `rows` rows.
pub fn generator_sql(config: &Value, rows: u64, offset: u64) -> Result<String, String> {
    let mut items = Vec::new();
    for c in config["columns"].as_array().into_iter().flatten() {
        let name = cfg_str(c, "name");
        if name.is_empty() {
            return Err("Generator: each column has a name".into());
        }
        let num = |k: &str, d: f64| c[k].as_f64().or_else(|| c[k].as_str().and_then(|s| s.parse().ok())).unwrap_or(d);
        let i = format!("(range + {offset})");
        let expr = match cfg_str(c, "kind") {
            "" | "sequence" => format!("{} + {i} * {}", num("start", 1.0) as i64, num("step", 1.0) as i64),
            "random_int" => {
                let (lo, hi) = (num("min", 0.0) as i64, num("max", 100.0) as i64);
                format!("CAST(floor(random() * ({hi} - {lo} + 1)) + {lo} AS BIGINT)")
            }
            "random_float" => {
                let (lo, hi) = (num("min", 0.0), num("max", 1.0));
                format!("round({lo} + random() * ({hi} - {lo}), 4)")
            }
            "uuid" => "CAST(uuid() AS VARCHAR)".into(),
            "timestamp" => {
                let start = cfg_str(c, "start");
                let base = if start.is_empty() { "CAST(now() AS TIMESTAMP)".to_string() } else { format!("CAST({} AS TIMESTAMP)", literal(start)) };
                format!("{base} + to_milliseconds(CAST({i} * {} * 1000 AS BIGINT))", num("step", 1.0))
            }
            "choice" => {
                let values: Vec<String> = c["values"]
                    .as_array()
                    .map(|a| a.iter().map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).collect())
                    .or_else(|| c["values"].as_str().map(|s| s.split(',').map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect()))
                    .unwrap_or_default();
                if values.is_empty() {
                    return Err(format!("Generator {name}: list the values to choose from"));
                }
                let list: Vec<String> = values.iter().map(|v| literal(v)).collect();
                format!("([{}])[1 + CAST(floor(random() * {}) AS INTEGER)]", list.join(", "), values.len())
            }
            "text" => format!("{} || {i}", literal(if cfg_str(c, "prefix").is_empty() { name } else { cfg_str(c, "prefix") })),
            other => return Err(format!("Generator {name}: unknown kind {other}")),
        };
        items.push(format!("{expr} AS {}", ident(name)));
    }
    if items.is_empty() {
        return Err("Generator: add a column".into());
    }
    Ok(format!("SELECT {} FROM range({rows})", items.join(", ")))
}

/// What a stream source hands to one window.
/// Files a preview reads of a file source at most.
pub const PREVIEW_FILES: usize = 5;

/// The local copies of the files of a read, removed when it ends.
struct Copies(Vec<PathBuf>);

impl Drop for Copies {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Where a file source reads, as its configuration says.
pub fn source_place(node: &Node) -> String {
    let c = &node.config;
    if node.kind == "source.azure" {
        let pattern = if cfg_str(c, "pattern").is_empty() { "*" } else { cfg_str(c, "pattern") };
        format!("{}/{}{}", cfg_str(c, "container"), cfg_str(c, "prefix"), pattern)
    } else {
        cfg_str(c, "path").to_string()
    }
}

#[derive(Debug)]
pub enum StreamBatch {
    Records(Vec<Map<String, Value>>),
    /// `stream.generator`: `rows` new events, numbered from `offset`.
    Generate { rows: u64, offset: u64 },
}

pub struct Executor {
    pub io: Arc<dyn Io>,
    pub def: Definition,
    pub duck: Duck,
    pub progress: Shared,
    pub names: Names,
    pub preview: bool,
    /// Edges out of each (node, port).
    consumers: HashMap<(String, String), usize>,
    /// Streaming: the label of the window being written.
    pub window: Option<String>,
    /// Streaming: the events of the window, by stream source.
    pub stream_batches: HashMap<String, StreamBatch>,
    /// A partition: the files its partitioned source reads (by node id).
    pub partition_files: Option<(String, Vec<SourceFile>)>,
    files: usize,
}

impl Executor {
    pub fn new(io: Arc<dyn Io>, def: Definition, progress: Shared, names: Names, preview: bool, dir: PathBuf) -> Result<Executor, String> {
        let excel = def.nodes.iter().any(|n| n.config["format"] == "xlsx" || (n.kind == "source.storage" && cfg_str(&n.config, "path").to_lowercase().ends_with(".xlsx")));
        let duck = Duck::open(
            dir,
            &duck::Options { threads: def.settings.threads, memory_limit_mb: def.settings.memory_limit_mb, excel },
        )?;
        let mut consumers = HashMap::new();
        for e in def.edges.iter().filter(|e| !e.is_control()) {
            *consumers.entry((e.from.clone(), e.from_port.clone())).or_insert(0) += 1;
        }
        {
            let mut p = progress.lock().unwrap_or_else(|e| e.into_inner());
            for n in &def.nodes {
                p.nodes.entry(n.id.clone()).or_insert_with(|| NodeMetric { status: "pending".into(), ..Default::default() });
            }
        }
        Ok(Executor { io, def, duck, progress, names, preview, consumers, window: None, stream_batches: HashMap::new(), partition_files: None, files: 0 })
    }

    fn local(&mut self, stem: &str, ext: &str) -> PathBuf {
        self.files += 1;
        self.duck.dir().join(format!("{stem}_{}.{ext}", self.files))
    }

    fn source_limit(&self) -> u64 {
        if self.preview {
            PREVIEW_SOURCE_ROWS.min(self.def.settings.max_source_rows.max(1))
        } else {
            self.def.settings.max_source_rows.max(1)
        }
    }

    /// Runs every node in order; the first failure stops the run (the nodes
    /// after it are skipped).
    pub async fn run(&mut self, only: Option<&[String]>) -> Result<(), String> {
        let order: Vec<Node> = self.def.order().map_err(|_| "The links make a cycle".to_string())?.into_iter().cloned().collect();
        // a partition of a partitioned run: the notifications are the run's
        let partition = self.partition_files.is_some();
        for node in &order {
            if only.is_some_and(|o| !o.contains(&node.id)) || (partition && is_notification(node)) {
                continue;
            }
            // a notification for failures waits for one
            if is_notification(node) && super::notify::when(node) == "failure" {
                continue;
            }
            if let Err(e) = self.node(node).await {
                set(&self.progress, &node.id, |m| {
                    m.status = "failed".into();
                    m.error = Some(e.clone());
                });
                log(&self.progress, "error", Some(&node.id), format!("{}: {e}", display(node)));
                if partition {
                    return Err(format!("{}: {e}", display(node)));
                }
                {
                    let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
                    for m in p.nodes.values_mut() {
                        if m.status == "pending" {
                            m.status = "skipped".into();
                        }
                    }
                }
                let failure = format!("{}: {e}", display(node));
                self.notify_failure(&failure).await;
                return Err(failure);
            }
        }
        if !partition {
            self.skip_failure_notifications();
        }
        Ok(())
    }

    /// The notifications sent when the run fails (`when`: failure or
    /// always), the ones not sent yet; a failure to send one is logged.
    pub async fn notify_failure(&mut self, failure: &str) {
        if self.preview {
            return;
        }
        let nodes: Vec<Node> = self.def.nodes.iter().filter(|n| is_notification(n) && super::notify::when(n) != "success").cloned().collect();
        for node in nodes {
            let sent = self.progress.lock().unwrap_or_else(|e| e.into_inner()).nodes.get(&node.id).is_some_and(|m| m.status == "succeeded");
            if sent {
                continue;
            }
            set(&self.progress, &node.id, |m| m.status = "running".into());
            match self.notify(&node, Some(failure)).await {
                Ok(()) => set(&self.progress, &node.id, |m| {
                    m.status = "succeeded".into();
                    m.error = None;
                }),
                Err(e) => {
                    set(&self.progress, &node.id, |m| {
                        m.status = "failed".into();
                        m.error = Some(e.clone());
                    });
                    log(&self.progress, "error", Some(&node.id), format!("{}: {e}", display(&node)));
                }
            }
        }
    }

    /// A run that succeeded: its failure-only notifications are skipped.
    pub fn skip_failure_notifications(&self) {
        let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        for n in self.def.nodes.iter().filter(|n| is_notification(n) && super::notify::when(n) == "failure") {
            if let Some(m) = p.nodes.get_mut(&n.id) {
                m.status = "skipped".into();
            }
        }
    }

    /// Sends the notification of `node`, the run failed when `failure`.
    async fn notify(&mut self, node: &Node, failure: Option<&str>) -> Result<(), String> {
        let ctx = {
            let p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
            super::notify::Context {
                pipeline: self.names.pipeline.clone(),
                run: self.names.run.clone(),
                status: if failure.is_some() { "failed".into() } else { "succeeded".into() },
                error: failure.map(str::to_string),
                rows_read: p.rows_read,
                rows_written: p.rows_written,
                outputs: p.outputs.iter().map(|o| o.path.clone().or_else(|| o.table.clone()).or_else(|| o.topic.clone()).unwrap_or_default()).filter(|s| !s.is_empty()).collect(),
                started: self.names.started,
            }
        };
        let node = node.clone();
        let secrets = super::notify::secrets(&node);
        let sent = super::notify::send(&node, &ctx, self.io.as_ref()).await.map_err(|e| {
            secrets.iter().fold(e, |e, s| e.replace(s.as_str(), "***"))
        })?;
        log(&self.progress, "info", Some(&node.id), format!("{}: {sent}", display(&node)));
        Ok(())
    }

    /// Runs one node and records its metrics.
    pub async fn node(&mut self, node: &Node) -> Result<(), String> {
        let started = Instant::now();
        set(&self.progress, &node.id, |m| {
            m.status = "running".into();
            m.started_at = Some(now());
            m.error = None;
        });
        let category = component(&node.kind).map(|c| c.category).ok_or_else(|| format!("Unknown component {}", node.kind))?;
        let rows = match category {
            Category::Source => {
                let n = self.source(node).await?;
                self.progress.lock().unwrap_or_else(|e| e.into_inner()).rows_read += n;
                Some(n)
            }
            Category::Stream => {
                let n = self.stream_source(node).await?;
                let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
                p.rows_read += n;
                Some(n)
            }
            Category::Transform => self.transform(node).await?,
            Category::Control => None,
            Category::Notify if self.preview => None,
            Category::Notify => {
                self.notify(node, None).await?;
                None
            }
            Category::Destination if self.preview => None,
            Category::Destination => {
                let n = self.sink(node).await?;
                self.progress.lock().unwrap_or_else(|e| e.into_inner()).rows_written += n;
                Some(n)
            }
        };
        let ms = started.elapsed().as_millis() as u64;
        {
            let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
            match category {
                Category::Source | Category::Stream => p.stages.read_ms += ms,
                Category::Transform => p.stages.transform_ms += ms,
                Category::Destination => p.stages.write_ms += ms,
                Category::Control | Category::Notify => {}
            }
        }
        set(&self.progress, &node.id, |m| {
            m.status = "succeeded".into();
            m.duration_ms += ms;
            if let Some(n) = rows {
                m.rows = Some(m.rows.unwrap_or(0) * u64::from(self.window.is_some()) + n);
            }
            if self.window.is_some() {
                m.windows += 1;
            }
        });
        if !self.preview && self.window.is_none() {
            let rows = rows.map(|n| format!(", {n} rows")).unwrap_or_default();
            log(&self.progress, "info", Some(&node.id), format!("{} done in {ms} ms{rows}", display(node)));
        }
        Ok(())
    }

    /// Loads the window's events of a stream source into its table.
    async fn stream_source(&mut self, node: &Node) -> Result<u64, String> {
        let batch = self.stream_batches.remove(&node.id).unwrap_or(StreamBatch::Records(Vec::new()));
        match batch {
            StreamBatch::Records(records) => self.load_records(node, records).await,
            StreamBatch::Generate { rows, offset } => {
                let sql = generator_sql(&node.config, rows, offset)?;
                let table = rel(&node.id, "out");
                self.duck
                    .call(move |c| {
                        c.execute_batch(&format!("CREATE OR REPLACE TABLE {table} AS SELECT *, CAST(now() AS TIMESTAMP) AS \"_received_at\" FROM ({sql})"))
                            .map_err(|e| e.to_string())?;
                        duck::count(c, &table)
                    })
                    .await
            }
        }
    }

    /// Stops the statement DuckDB runs now.
    pub fn interrupter(&self) -> Arc<duckdb::InterruptHandle> {
        self.duck.interrupter()
    }

    /// Loads records into the node's table.
    pub(crate) async fn load_records(&mut self, node: &Node, records: Vec<Map<String, Value>>) -> Result<u64, String> {
        let table = rel(&node.id, "out");
        if records.is_empty() {
            self.duck
                .call(move |c| c.execute_batch(&format!("CREATE OR REPLACE TABLE {table} AS SELECT CAST(NULL AS VARCHAR) AS \"_empty\" WHERE FALSE")).map_err(|e| e.to_string()))
                .await?;
            return Ok(0);
        }
        let path = self.local(&format!("src_{}", node.id), "ndjson");
        write_ndjson(&path, &records)?;
        let p = path.to_string_lossy().to_string();
        self.duck
            .call(move |c| {
                c.execute_batch(&format!(
                    "CREATE OR REPLACE TABLE {table} AS SELECT * FROM read_json({}, format = 'newline_delimited', sample_size = 20480)",
                    literal(&p)
                ))
                .map_err(|e| e.to_string())?;
                let _ = std::fs::remove_file(&p);
                duck::count(c, &table)
            })
            .await
    }

    /// Loads a source; its rows.
    /// Reads the files of a file source (those of its partition, in a
    /// partitioned run) into its table: each is copied into the run's
    /// directory, a few at a time, then read by DuckDB (or here: H5, JSON,
    /// XML); the copies are removed once read.
    async fn file_source(&mut self, node: &Node) -> Result<u64, String> {
        use futures::StreamExt;
        let c = node.config.clone();
        let files: Vec<SourceFile> = match &self.partition_files {
            Some((id, files)) if *id == node.id => files.clone(),
            _ => {
                // A preview lists only the files it shows: past them, listing a large container
                // (or one whose first pages hold no match) would only make it wait.
                if self.preview {
                    self.io.sample_source_files(node, PREVIEW_FILES).await?
                } else {
                    let listed = self.io.list_source_files(node, MAX_FILES_PER_READ + 1).await?;
                    if listed.len() > MAX_FILES_PER_READ {
                        return Err(format!("More than {MAX_FILES_PER_READ} files to read at once: partition the run by file (Settings)"));
                    }
                    listed
                }
            }
        };
        if files.is_empty() {
            return Err(format!("No file at {}", source_place(node)));
        }
        if cfg_str(&c, "read") == "headers" {
            return self.header_source(node, files).await;
        }
        let names: Vec<String> = files.into_iter().map(|f| f.name).collect();
        let mut format = cfg_str(&c, "format").to_string();
        if format.is_empty() || format == "auto" {
            format = formats::by_extension(&names[0]).to_string();
        }
        let options = c["options"].clone();
        let mut targets = Vec::new();
        for name in &names {
            let base = name.rsplit('/').next().unwrap_or(name);
            let ext = base.rsplit('.').next().filter(|e| e.len() <= 8 && *e != base).unwrap_or("dat").to_string();
            targets.push((name.clone(), self.local(&format!("src_{}", node.id), &ext)));
        }
        let copies = Copies(targets.iter().map(|(_, p)| p.clone()).collect());
        let mut jobs = Vec::new();
        for (name, dest) in targets.iter().cloned() {
            let (io, node) = (self.io.clone(), node.clone());
            jobs.push(async move { io.fetch_source_file(&node, &name, &dest).await.map_err(|e| format!("{name}: {e}")) });
        }
        let fetched: Vec<Result<u64, String>> = futures::stream::iter(jobs).buffered(PARALLEL_DOWNLOADS).collect().await;
        for r in fetched {
            r?;
        }
        let paths: Vec<String> = copies.0.iter().map(|p| p.to_string_lossy().to_string()).collect();
        let table = rel(&node.id, "out");
        let rows = match formats::reader(&format, &paths, &options)? {
            Reader::Duck(expr) => {
                self.duck
                    .call(move |c| {
                        c.execute_batch(&format!("CREATE OR REPLACE TABLE {table} AS SELECT * FROM {expr}")).map_err(|e| e.to_string())?;
                        duck::count(c, &table)
                    })
                    .await?
            }
            Reader::Rust if format == "h5" => {
                let dataset = c["options"]["dataset"].as_str().unwrap_or("").to_string();
                let name = table_name(&node.id, "out");
                for (i, p) in paths.iter().enumerate() {
                    let (p, dataset) = (p.clone(), dataset.clone());
                    let columns = tokio::task::spawn_blocking(move || {
                        let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
                        formats::read_h5(bytes, &dataset)
                    })
                    .await
                    .map_err(|e| e.to_string())??;
                    let (name, table) = (name.clone(), table.clone());
                    self.duck
                        .call(move |c| {
                            if i == 0 {
                                return duck::load_columns(c, &name, &columns);
                            }
                            // the next files are appended, by column name
                            let more = format!("{name}__more");
                            duck::load_columns(c, &more, &columns)?;
                            let more = ident(&more);
                            c.execute_batch(&format!("INSERT INTO {table} BY NAME SELECT * FROM {more}; DROP TABLE {more}")).map_err(|e| e.to_string())?;
                            Ok(0)
                        })
                        .await?;
                }
                self.duck.call(move |c| duck::count(c, &table)).await?
            }
            Reader::Rust => {
                let record_path = c["options"]["recordPath"].as_str().unwrap_or("").to_string();
                let mut records = Vec::new();
                for p in &paths {
                    let text = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
                    let found = if format == "xml" { formats::xml_records(&text, &record_path)? } else { body_records(&text, &format, &record_path)? };
                    records.extend(found);
                }
                self.load_records(node, records).await?
            }
        };
        drop(copies);
        Ok(rows)
    }

    /// `read: headers`: one row per file with its HDF5 header, read in
    /// ranges and never fetched whole. A file whose header fails is a row
    /// with the error, not a failed run.
    async fn header_source(&mut self, node: &Node, files: Vec<SourceFile>) -> Result<u64, String> {
        use futures::StreamExt;
        let jobs: Vec<_> = files
            .into_iter()
            .map(|f| {
                let (io, node) = (self.io.clone(), node.clone());
                async move {
                    let header = io.read_source_header(&node, &f.name).await;
                    (f, header)
                }
            })
            .collect();
        let mut read: Vec<(SourceFile, Result<Value, String>)> = futures::stream::iter(jobs).buffer_unordered(PARALLEL_HEADERS).collect().await;
        read.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        let mut lines = String::new();
        for (f, header) in read {
            let folder = f.name.split_once('/').map(|(d, _)| d).unwrap_or("");
            let (header, error) = match header {
                Ok(h) => (h, Value::Null),
                Err(e) => (Value::Null, Value::String(e)),
            };
            let modified = if f.modified.is_empty() { Value::Null } else { Value::String(f.modified.clone()) };
            let row = json!({
                "folder": folder,
                "source_path": f.name,
                "source_size_bytes": f.size,
                "source_last_modified": modified,
                "header": header,
                "header_error": error,
            });
            lines.push_str(&row.to_string());
            lines.push('\n');
        }
        let local = self.local(&format!("hdr_{}", node.id), "ndjson");
        std::fs::write(&local, lines).map_err(|e| e.to_string())?;
        let copies = Copies(vec![local.clone()]);
        let path = local.to_string_lossy().replace('\'', "''");
        let table = rel(&node.id, "out");
        let rows = self
            .duck
            .call(move |c| {
                c.execute_batch(&format!(
                    "CREATE OR REPLACE TABLE {table} AS SELECT folder, source_path, source_size_bytes, source_last_modified, header, header_error \
                     FROM read_json('{path}', format = 'newline_delimited', columns = {{folder: 'VARCHAR', source_path: 'VARCHAR', \
                     source_size_bytes: 'BIGINT', source_last_modified: 'TIMESTAMP', header: 'JSON', header_error: 'VARCHAR'}}) ORDER BY source_path"
                ))
                .map_err(|e| e.to_string())?;
                duck::count(c, &table)
            })
            .await?;
        drop(copies);
        Ok(rows)
    }

    async fn source(&mut self, node: &Node) -> Result<u64, String> {
        let c = node.config.clone();
        let table = rel(&node.id, "out");
        match node.kind.as_str() {
            "source.storage" | "source.azure" => self.file_source(node).await,
            "source.connection" => {
                let name = cfg_str(&c, "connection");
                let conn = self.io.connection(name, false).await?;
                let sql = if cfg_str(&c, "mode") == "sql" {
                    cfg_str(&c, "sql").to_string()
                } else {
                    format!("SELECT * FROM {}", sql_out::table(conn.dialect(), cfg_str(&c, "table"))?)
                };
                let limit = self.source_limit();
                let rows = conn.read(&sql, limit).await?;
                if rows.len() as u64 >= limit && !self.preview {
                    log(&self.progress, "warn", Some(&node.id), format!("{}: stopped at {limit} rows (settings: maxSourceRows)", display(node)));
                }
                let records: Vec<Map<String, Value>> = rows.into_iter().filter_map(|r| match r {
                    Value::Object(m) => Some(m),
                    _ => None,
                }).collect();
                self.load_records(node, records).await
            }
            "source.http" => {
                let url = check_url(cfg_str(&c, "url"), &["http", "https"], self.io.private_network()).await?;
                let format = if cfg_str(&c, "format").is_empty() { "json" } else { cfg_str(&c, "format") };
                let limit = self.source_limit() as usize;
                if format == "csv" {
                    let body = http_call(&c, &url).await?;
                    let p = self.local(&format!("src_{}", node.id), "csv");
                    std::fs::write(&p, body).map_err(|e| e.to_string())?;
                    let p = p.to_string_lossy().to_string();
                    return self
                        .duck
                        .call(move |c| {
                            c.execute_batch(&format!("CREATE OR REPLACE TABLE {table} AS SELECT * FROM read_csv({}, auto_detect = true)", literal(&p))).map_err(|e| e.to_string())?;
                            duck::count(c, &table)
                        })
                        .await;
                }
                let record_path = cfg_str(&c, "recordPath").to_string();
                let pagination = &c["pagination"];
                let kind = cfg_str(pagination, "kind");
                let max_pages = pagination["maxPages"].as_u64().unwrap_or(10).clamp(1, 1000);
                let param = match (cfg_str(pagination, "param"), kind) {
                    ("", "offset") => "offset".to_string(),
                    ("", _) => "page".to_string(),
                    (p, _) => p.to_string(),
                };
                let mut records = Vec::new();
                let mut page = 0u64;
                loop {
                    let mut u = url.clone();
                    match kind {
                        "page" => {
                            u.query_pairs_mut().append_pair(&param, &(page + pagination["start"].as_u64().unwrap_or(1)).to_string());
                        }
                        "offset" => {
                            u.query_pairs_mut().append_pair(&param, &records.len().to_string());
                        }
                        _ => {}
                    }
                    if let Some(size) = pagination["size"].as_u64() {
                        if let Some(size_param) = pagination["sizeParam"].as_str().filter(|s| !s.is_empty()) {
                            u.query_pairs_mut().append_pair(size_param, &size.to_string());
                        }
                    }
                    let body = http_call(&c, &u).await?;
                    let found = body_records(&body, format, &record_path)?;
                    let empty = found.is_empty();
                    records.extend(found);
                    page += 1;
                    if empty || kind.is_empty() || kind == "none" || page >= max_pages || records.len() >= limit {
                        break;
                    }
                }
                records.truncate(limit);
                self.load_records(node, records).await
            }
            "source.inline" => {
                let text = cfg_str(&c, "text").to_string();
                let p = self.local(&format!("src_{}", node.id), "csv");
                std::fs::write(&p, text).map_err(|e| e.to_string())?;
                let p = p.to_string_lossy().to_string();
                let delim = c["delimiter"].as_str().filter(|d| !d.is_empty()).map(|d| format!(", delim = {}", literal(d))).unwrap_or_default();
                self.duck
                    .call(move |c| {
                        c.execute_batch(&format!("CREATE OR REPLACE TABLE {table} AS SELECT * FROM read_csv({}, auto_detect = true{delim})", literal(&p))).map_err(|e| e.to_string())?;
                        duck::count(c, &table)
                    })
                    .await
            }
            "source.generator" => {
                let rows = c["rows"].as_u64().or_else(|| c["rows"].as_str().and_then(|s| s.parse().ok())).unwrap_or(1000);
                let rows = if self.preview { rows.min(PREVIEW_SOURCE_ROWS) } else { rows.min(1_000_000_000) };
                let sql = generator_sql(&c, rows, 0)?;
                self.duck
                    .call(move |c| {
                        c.execute_batch(&format!("CREATE OR REPLACE TABLE {table} AS {sql}")).map_err(|e| e.to_string())?;
                        duck::count(c, &table)
                    })
                    .await
            }
            other => Err(format!("{other} is not a source")),
        }
    }

    fn inputs(&self, node: &Node) -> Vec<(String, String)> {
        self.def.inputs_of(&node.id).map(|e| (e.to_port.clone(), rel(&e.from, &e.from_port))).collect()
    }

    /// Defines a transformation's outputs; its rows when they are counted.
    async fn transform(&mut self, node: &Node) -> Result<Option<u64>, String> {
        let inputs = self.inputs(node);
        let node_c = node.clone();
        let detailed = self.def.settings.metrics == "detailed";
        let fanout: Vec<(String, bool)> = super::definition::outputs(node)
            .into_iter()
            .map(|port| {
                let many = self.consumers.get(&(node.id.clone(), port.clone())).copied().unwrap_or(0) > 1;
                (port, many)
            })
            .collect();
        let preview = self.preview;
        self.duck
            .call(move |c| {
                let mut by_port: BTreeMap<String, Vec<Input>> = BTreeMap::new();
                for (port, relation) in inputs {
                    let columns = duck::describe(c, &relation)?;
                    by_port.entry(port).or_default().push(Input { relation, columns });
                }
                let compiled = compile(&node_c, &by_port)?;
                let mut rows = None;
                for (port, sql) in &compiled.outputs {
                    let r = rel(&node_c.id, port);
                    let materialize = !preview && (detailed || fanout.iter().any(|(p, many)| p == port && *many));
                    let kind = if materialize { "TABLE" } else { "VIEW" };
                    c.execute_batch(&format!("CREATE OR REPLACE {kind} {r} AS {sql}")).map_err(|e| e.to_string())?;
                    if materialize && port == compiled.outputs[0].0.as_str() {
                        rows = Some(duck::count(c, &r)?);
                    }
                }
                for check in &compiled.checks {
                    let broken: i64 = c.query_row(&check.count_sql, [], |r| r.get(0)).map_err(|e| e.to_string())?;
                    if broken > 0 {
                        return Err(format!("{} ({broken} rows)", check.message));
                    }
                }
                Ok(rows)
            })
            .await
    }

    /// The relation a destination writes.
    fn sink_input(&self, node: &Node) -> Result<String, String> {
        self.inputs(node).into_iter().next().map(|(_, r)| r).ok_or_else(|| format!("{}: connect its input", display(node)))
    }

    /// Writes a destination; its rows.
    async fn sink(&mut self, node: &Node) -> Result<u64, String> {
        let input = self.sink_input(node)?;
        let c = node.config.clone();
        match node.kind.as_str() {
            "sink.storage" => self.sink_storage(node, &input, &c).await,
            "sink.connection" => self.sink_connection(node, &input, &c).await,
            "sink.kafka" => self.sink_kafka(node, &input, &c).await,
            other => Err(format!("{other} is not a destination")),
        }
    }

    async fn sink_storage(&mut self, node: &Node, input: &str, c: &Value) -> Result<u64, String> {
        let format = cfg_str(c, "format").to_string();
        let ext = formats::extension(&format);
        let name = file_name(cfg_str(c, "fileName"), &self.names, self.window.as_deref(), ext)?;
        let local = self.local(&format!("out_{}", node.id), ext);
        let local_s = local.to_string_lossy().to_string();
        let options = c["options"].clone();
        let select = format!("SELECT * FROM {input}");
        let rows = if let Some(copy) = formats::copy_sql(&select, &local_s, &format, &options, cfg_str(c, "compression")) {
            self.duck
                .call(move |c| match c.query_row(&copy, [], |r| r.get::<_, i64>(0)) {
                    Ok(n) => Ok(n.max(0) as u64),
                    Err(duckdb::Error::QueryReturnedNoRows) => Ok(0),
                    Err(e) => Err(e.to_string()),
                })
                .await?
        } else {
            let input = input.to_string();
            let fmt = format.clone();
            let attrs = BTreeMap::from([
                ("pipeline".to_string(), self.names.pipeline.clone()),
                ("run".to_string(), self.names.run.clone()),
                ("created".to_string(), now()),
            ]);
            self.duck
                .call(move |c| {
                    let cols = duck::describe(c, &input)?;
                    let (sql, classes) = duck::typed_select(&input, &cols);
                    let names: Vec<String> = cols.iter().map(|c| c.name.clone()).collect();
                    let mut columns: Vec<Column> = classes
                        .iter()
                        .map(|k| match k {
                            Class::Int => Column::Int(Vec::new()),
                            Class::Float => Column::Float(Vec::new()),
                            Class::Bool => Column::Bool(Vec::new()),
                            _ => Column::Text(Vec::new()),
                        })
                        .collect();
                    let mut texts: Vec<Vec<Option<String>>> = Vec::new();
                    let rows = duck::for_each_batch(c, &sql, cols.len(), 8192, |batch| {
                        for row in batch {
                            if fmt == "h5" {
                                for (col, cell) in columns.iter_mut().zip(row) {
                                    match (col, cell) {
                                        (Column::Int(v), Cell::Int(i)) => v.push(Some(i)),
                                        (Column::Int(v), _) => v.push(None),
                                        (Column::Float(v), Cell::Float(f)) => v.push(Some(f)),
                                        (Column::Float(v), Cell::Int(i)) => v.push(Some(i as f64)),
                                        (Column::Float(v), _) => v.push(None),
                                        (Column::Bool(v), Cell::Bool(b)) => v.push(Some(b)),
                                        (Column::Bool(v), _) => v.push(None),
                                        (Column::Text(v), cell) => v.push(cell.text()),
                                    }
                                }
                            } else {
                                texts.push(row.iter().map(Cell::text).collect());
                            }
                        }
                        true
                    })?;
                    let bytes = match fmt.as_str() {
                        "h5" => {
                            let named: Vec<(String, Column)> = names.into_iter().zip(columns).collect();
                            formats::write_h5(&named, &attrs)?
                        }
                        "xml" => formats::write_xml(&names, texts.into_iter(), &options),
                        "fixed" => {
                            let widths = match formats::fixed_widths(&options) {
                                Ok(w) => w,
                                Err(_) => {
                                    // as wide as the widest value (or the name) of each column
                                    let mut start = 0;
                                    names
                                        .iter()
                                        .enumerate()
                                        .map(|(i, n)| {
                                            let w = texts.iter().map(|r| r[i].as_deref().map(|s| s.chars().count()).unwrap_or(0)).max().unwrap_or(0).max(n.chars().count()) as u64 + 1;
                                            let out = (n.clone(), start, w);
                                            start += w;
                                            out
                                        })
                                        .collect()
                                }
                            };
                            formats::write_fixed(&widths, texts.into_iter())
                        }
                        other => return Err(format!("Unknown format {other}")),
                    };
                    std::fs::write(&local_s, bytes).map_err(|e| e.to_string())?;
                    Ok(rows)
                })
                .await?
        };
        let bytes = Bytes::from(std::fs::read(&local).map_err(|e| e.to_string())?);
        let _ = std::fs::remove_file(&local);
        let size = bytes.len() as u64;
        let overwrite = cfg_str(c, "mode") != "new";
        let target = self.io.write_file(cfg_str(c, "folder"), &name, bytes, formats::content_type(&format), overwrite).await?;
        let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        p.bytes_written += size;
        add_output(&mut p, Output { path: Some(target), bytes: Some(size), format: Some(format), ..Output::new(&node.id, "storage", rows) });
        Ok(rows)
    }

    async fn sink_connection(&mut self, node: &Node, input: &str, c: &Value) -> Result<u64, String> {
        let conn = self.io.connection(cfg_str(c, "connection"), true).await?;
        let dialect = conn.dialect();
        let table = sql_out::table(dialect, cfg_str(c, "table"))?;
        let rel_name = input.to_string();
        let cols = self.duck.call(move |c| duck::describe(c, &rel_name)).await?;
        let names: Vec<String> = cols.iter().map(|c| c.name.clone()).collect();
        let (select, classes) = duck::typed_select(input, &cols);
        let defs: Vec<(String, Class, String)> = cols.iter().zip(&classes).map(|(c, k)| (c.name.clone(), *k, c.ty.clone())).collect();
        let mode = if cfg_str(c, "mode").is_empty() { "append" } else { cfg_str(c, "mode") };
        let keys = sql_out::TableKeys {
            order_by: c["orderBy"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default(),
            partition_by: c["partitionBy"].as_str().map(str::to_string),
        };
        // a window after the first appends: the table is there
        let first = self.window.is_none() || self.progress.lock().unwrap_or_else(|e| e.into_inner()).nodes.get(&node.id).is_none_or(|m| m.windows == 0);
        if first {
            match mode {
                "create" => conn.execute(sql_out::create_table(dialect, &table, &defs, &keys)?).await?,
                "replace" => {
                    conn.execute(sql_out::drop_table(dialect, &table)).await?;
                    conn.execute(sql_out::create_table(dialect, &table, &defs, &keys)?).await?;
                }
                "truncate" => conn.execute(sql_out::empty_table(dialect, &table)).await?,
                _ => {
                    if c["createIfMissing"].as_bool().unwrap_or(false) {
                        let _ = conn.execute(sql_out::create_table(dialect, &table, &defs, &keys)?).await;
                    }
                }
            }
        }
        let keys: Vec<usize> = if mode == "upsert" {
            c["keys"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|k| k.as_str())
                .map(|k| names.iter().position(|n| n == k).ok_or_else(|| format!("No column {k} to match on")))
                .collect::<Result<_, _>>()?
        } else {
            Vec::new()
        };
        let size = c["batchSize"].as_u64().unwrap_or(1000).clamp(1, 10_000) as usize;
        let parallel = if matches!(dialect, Dialect::Sqlite | Dialect::DuckDb) { 1 } else { 4 };
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<Vec<Cell>>>(parallel * 2);
        let width = cols.len();
        let produce = self.duck.call(move |c| duck::for_each_batch(c, &select, width, size, |b| tx.blocking_send(b).is_ok()));
        let consume = async {
            use futures::StreamExt;
            let batches = futures::stream::poll_fn(|cx| rx.poll_recv(cx));
            let mut results = batches
                .map(|batch| {
                    let conn = conn.clone();
                    let (table, names, classes, keys) = (table.clone(), names.clone(), classes.clone(), keys.clone());
                    async move {
                        if !keys.is_empty() {
                            conn.execute(sql_out::delete_keys(dialect, &table, &names, &classes, &keys, &batch)).await?;
                        }
                        conn.execute(sql_out::insert(dialect, &table, &names, &classes, &batch)).await?;
                        Ok::<u64, String>(batch.len() as u64)
                    }
                })
                .buffer_unordered(parallel);
            let mut written = 0u64;
            while let Some(r) = results.next().await {
                written += r?;
            }
            Ok::<u64, String>(written)
        };
        let (_, written) = tokio::try_join!(produce, consume)?;
        add_output(
            &mut self.progress.lock().unwrap_or_else(|e| e.into_inner()),
            Output { connection: Some(cfg_str(c, "connection").to_string()), table: Some(cfg_str(c, "table").to_string()), ..Output::new(&node.id, "connection", written) },
        );
        Ok(written)
    }

    async fn sink_kafka(&mut self, node: &Node, input: &str, c: &Value) -> Result<u64, String> {
        let mut producer = super::kafka::Producer::open(c).await?;
        let select = format!("SELECT CAST(to_json(t) AS VARCHAR) FROM (SELECT * FROM {input}) AS t");
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<Vec<Cell>>>(4);
        let produce = self.duck.call(move |c| duck::for_each_batch(c, &select, 1, 500, |b| tx.blocking_send(b).is_ok()));
        let consume = async {
            let mut sent = 0u64;
            while let Some(batch) = rx.recv().await {
                let n = batch.len() as u64;
                producer.send(batch.into_iter().filter_map(|r| r.into_iter().next().and_then(|c| c.text())).collect()).await?;
                sent += n;
            }
            Ok::<u64, String>(sent)
        };
        let (_, sent) = tokio::try_join!(produce, consume)?;
        add_output(
            &mut self.progress.lock().unwrap_or_else(|e| e.into_inner()),
            Output { topic: Some(cfg_str(c, "topic").to_string()), format: Some("json".into()), ..Output::new(&node.id, "kafka", sent) },
        );
        Ok(sent)
    }

    /// The first `limit` rows of the relation `node` produces (its input for a
    /// destination), with its columns and row count.
    pub async fn sample(&self, node: &Node, port: &str, limit: u64) -> Result<Value, String> {
        let relation = match component(&node.kind).map(|c| c.category) {
            Some(Category::Destination) => self.sink_input(node)?,
            _ => rel(&node.id, port),
        };
        self.duck
            .call(move |c| {
                let cols = duck::describe(c, &relation)?;
                let (select, classes) = duck::typed_select(&format!("(SELECT * FROM {relation} LIMIT {limit})"), &cols);
                let _ = classes;
                let mut rows = Vec::new();
                duck::for_each_batch(c, &select, cols.len(), 1000, |b| {
                    rows.extend(b.into_iter().map(|r| Value::Array(r.iter().map(Cell::json).collect())));
                    true
                })?;
                let total = duck::count(c, &relation)?;
                Ok(json!({
                    "columns": cols.iter().map(|c: &Col| json!({ "name": c.name, "type": c.ty })).collect::<Vec<_>>(),
                    "rows": rows,
                    "rowCount": total,
                }))
            })
            .await
    }
}

/// A `notify.*` node.
pub fn is_notification(node: &Node) -> bool {
    component(&node.kind).is_some_and(|c| c.category == Category::Notify)
}

/// Every node `node` reads from (itself included), and only those.
pub fn upstream_definition(def: &Definition, node: &str) -> Definition {
    let keep: Vec<String> = def.upstream(node).into_iter().map(|n| n.id.clone()).collect();
    let mut d = def.clone();
    d.nodes.retain(|n| keep.contains(&n.id));
    d.edges.retain(|e| keep.contains(&e.from) && keep.contains(&e.to));
    d
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::pipelines::definition::Definition;
    use serde_json::json;
    use std::sync::Mutex as StdMutex;

    /// Files in memory; connections answer fixed rows and record writes.
    #[derive(Default)]
    pub struct FakeIo {
        pub files: StdMutex<BTreeMap<String, Bytes>>,
        pub statements: Arc<StdMutex<Vec<String>>>,
        pub mails: Arc<StdMutex<Vec<(String, String)>>>,
        /// Blobs of the Azure source: path → its header, or why it fails.
        pub headers: StdMutex<BTreeMap<String, Result<Value, String>>>,
        /// Headers read, by path, and files fetched.
        pub header_reads: StdMutex<Vec<String>>,
        pub fetches: std::sync::atomic::AtomicUsize,
        /// How many files each listing asked for at most, and each sample.
        pub listed: StdMutex<Vec<usize>>,
        pub sampled: StdMutex<Vec<usize>>,
        /// Connections speak ClickHouse (SofiaDB) instead of Postgres.
        pub clickhouse: bool,
    }

    struct FakeConn(Arc<StdMutex<Vec<String>>>, Dialect);

    #[async_trait]
    impl Conn for FakeConn {
        fn dialect(&self) -> Dialect {
            self.1
        }
        async fn read(&self, _sql: &str, limit: u64) -> Result<Vec<Value>, String> {
            Ok((0..limit.min(3)).map(|i| json!({ "id": i, "region": if i % 2 == 0 { "Sul" } else { "Norte" } })).collect())
        }
        async fn execute(&self, sql: String) -> Result<(), String> {
            self.0.lock().unwrap().push(sql);
            Ok(())
        }
    }

    #[async_trait]
    impl Io for FakeIo {
        async fn read_files(&self, path: &str) -> Result<Vec<(String, Bytes)>, String> {
            let files = self.files.lock().unwrap();
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            let matches = |k: &str| k == path || k.rsplit_once('/').is_some_and(|(d, n)| d == dir && crate::pipelines::io::glob(name, n));
            Ok(files.iter().filter(|(k, _)| matches(k)).map(|(k, v)| (k.clone(), v.clone())).collect())
        }
        async fn write_file(&self, folder: &str, name: &str, bytes: Bytes, _: &str, _: bool) -> Result<String, String> {
            let path = format!("{folder}/{name}");
            self.files.lock().unwrap().insert(path.clone(), bytes);
            Ok(path)
        }
        async fn connection(&self, _name: &str, _write: bool) -> Result<Arc<dyn Conn>, String> {
            Ok(Arc::new(FakeConn(self.statements.clone(), if self.clickhouse { Dialect::ClickHouse } else { Dialect::Postgres })))
        }
        async fn send_mail(&self, to: &str, subject: &str, _text: &str) -> Result<(), String> {
            self.mails.lock().unwrap().push((to.to_string(), subject.to_string()));
            Ok(())
        }
        async fn list_source_files(&self, node: &Node, max: usize) -> Result<Vec<SourceFile>, String> {
            if node.kind != "source.azure" {
                let mut files: Vec<SourceFile> = self
                    .read_files(cfg_str(&node.config, "path"))
                    .await?
                    .into_iter()
                    .map(|(name, bytes)| SourceFile { name, size: bytes.len() as u64, modified: String::new() })
                    .collect();
                files.sort_by(|a, b| a.name.cmp(&b.name));
                files.truncate(max);
                return Ok(files);
            }
            self.listed.lock().unwrap().push(max);
            let headers = self.headers.lock().unwrap();
            Ok(headers
                .keys()
                .enumerate()
                .map(|(i, name)| SourceFile { name: name.clone(), size: 1000 + i as u64, modified: "2026-12-01 10:00:00".into() })
                .take(max)
                .collect())
        }
        async fn sample_source_files(&self, node: &Node, max: usize) -> Result<Vec<SourceFile>, String> {
            self.sampled.lock().unwrap().push(max);
            self.list_source_files(node, max).await
        }
        async fn fetch_source_file(&self, node: &Node, name: &str, dest: &Path) -> Result<u64, String> {
            self.fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let found = self.read_files(cfg_str(&node.config, "path")).await?.into_iter().find(|(n, _)| n == name).ok_or_else(|| format!("No file {name}"))?;
            std::fs::write(dest, &found.1).map_err(|e| e.to_string())?;
            Ok(found.1.len() as u64)
        }
        async fn read_source_header(&self, _node: &Node, name: &str) -> Result<Value, String> {
            self.header_reads.lock().unwrap().push(name.to_string());
            self.headers.lock().unwrap().get(name).cloned().unwrap_or_else(|| Err(format!("No file {name}")))
        }
    }

    /// An Azure source reading headers, into a JSON sink `out/h.json`.
    pub fn headers_pipeline() -> Value {
        json!({
            "nodes": [
                { "id": "src", "type": "source.azure", "config": { "connection": "az", "container": "data", "pattern": "*.h5", "read": "headers" } },
                { "id": "out", "type": "sink.storage", "config": { "folder": "out", "fileName": "h", "format": "json" } }
            ],
            "edges": [{ "from": "src", "to": "out" }]
        })
    }

    /// The rows of a JSON array file, and its text.
    fn json_rows(io: &FakeIo, path: &str) -> (Vec<Value>, String) {
        let bytes = io.files.lock().unwrap()[path].clone();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        (serde_json::from_str(&text).unwrap(), text)
    }

    #[tokio::test]
    async fn azure_headers_give_one_row_per_file() {
        let io = Arc::new(FakeIo::default());
        io.headers.lock().unwrap().insert("das_x/a.h5".into(), Ok(json!({ "attributes": { "/": { "k": 1 } }, "datasets": {} })));
        io.headers.lock().unwrap().insert("das_x/sub/b.h5".into(), Ok(json!({ "attributes": {}, "datasets": {} })));
        let (result, progress) = run(io.clone(), headers_pipeline()).await;
        result.unwrap();
        assert_eq!(progress.lock().unwrap().nodes["src"].rows, Some(2));
        let (rows, text) = json_rows(&io, "out/h.json");
        let columns = ["folder", "source_path", "source_size_bytes", "source_last_modified", "header", "header_error"];
        let at: Vec<usize> = columns.iter().map(|c| text.find(&format!("\"{c}\"")).unwrap_or_else(|| panic!("no {c}: {text}"))).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "column order: {text}");
        assert_eq!(rows[0].as_object().unwrap().len(), 6);
        assert_eq!(rows[0]["folder"], "das_x");
        assert_eq!(rows[0]["source_path"], "das_x/a.h5");
        assert_eq!(rows[0]["source_size_bytes"], 1000);
        assert_eq!(rows[0]["source_last_modified"], "2026-12-01 10:00:00");
        assert_eq!(rows[0]["header"]["attributes"]["/"]["k"], 1);
        assert_eq!(rows[0]["header_error"], Value::Null);
        assert_eq!(rows[1]["source_path"], "das_x/sub/b.h5");
    }

    #[tokio::test]
    async fn a_preview_lists_only_the_files_it_shows() {
        // More files than a run reads at once: the preview still answers, from the first ones.
        let io = Arc::new(FakeIo::default());
        for i in 0..MAX_FILES_PER_READ + 50 {
            io.headers.lock().unwrap().insert(format!("das_x/{i:05}.h5"), Ok(json!({ "attributes": {}, "datasets": {} })));
        }
        let def: Definition = serde_json::from_value(headers_pipeline()).unwrap();
        let d = upstream_definition(&def, "out");
        let mut ex = Executor::new(io.clone(), d.clone(), Default::default(), names(), true, workdir()).unwrap();
        ex.run(None).await.unwrap();
        let sample = ex.sample(d.node("out").unwrap(), "out", 10).await.unwrap();
        assert_eq!(sample["rowCount"], PREVIEW_FILES as u64);
        // A sample, not a listing that would cross whole folders of other files first.
        assert_eq!(*io.sampled.lock().unwrap(), vec![PREVIEW_FILES]);
        assert_eq!(io.header_reads.lock().unwrap().len(), PREVIEW_FILES);
    }

    #[tokio::test]
    async fn headers_keep_failed_files_as_rows() {
        let io = Arc::new(FakeIo::default());
        io.headers.lock().unwrap().insert("das_x/a.h5".into(), Ok(json!({ "attributes": {}, "datasets": {} })));
        io.headers.lock().unwrap().insert("das_x/b.h5".into(), Err("HDF5: bad superblock".into()));
        let (result, _) = run(io.clone(), headers_pipeline()).await;
        result.unwrap();
        let (rows, _) = json_rows(&io, "out/h.json");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["source_path"], "das_x/b.h5");
        assert_eq!(rows[1]["header"], Value::Null);
        assert_eq!(rows[1]["header_error"], "HDF5: bad superblock");
    }

    #[tokio::test]
    async fn replace_creates_with_keys() {
        let io = Arc::new(FakeIo { clickhouse: true, ..Default::default() });
        let d = json!({
            "nodes": [
                { "id": "src", "type": "source.inline", "config": { "text": "folder,deployment,start_key,n\na,borehole,2026-01-01 00:00:00,1\nb,telecom,2026-02-01 00:00:00,2" } },
                { "id": "tb", "type": "sink.connection", "config": {
                    "connection": "sfdb", "table": "das_catalog.h5_files", "mode": "replace",
                    "orderBy": ["folder", "start_key"], "partitionBy": "deployment, toYYYYMM(start_key)" } }
            ],
            "edges": [{ "from": "src", "to": "tb" }]
        });
        for _ in 0..2 {
            let (result, progress) = run(io.clone(), d.clone()).await;
            result.unwrap();
            assert_eq!(progress.lock().unwrap().nodes["tb"].rows, Some(2));
        }
        let statements = io.statements.lock().unwrap().clone();
        let creates: Vec<&String> = statements.iter().filter(|s| s.starts_with("CREATE TABLE")).collect();
        assert_eq!(statements.iter().filter(|s| s.starts_with("DROP TABLE")).count(), 2, "{statements:?}");
        assert_eq!(creates.len(), 2);
        assert!(creates[0].contains("ENGINE = MergeTree PARTITION BY (deployment, toYYYYMM(start_key)) ORDER BY (\"folder\", \"start_key\")"), "{}", creates[0]);
        assert!(creates[0].contains("\"deployment\" String"), "{}", creates[0]);
        assert!(creates[0].contains("\"n\" Nullable(Int64)"), "{}", creates[0]);
    }

    #[tokio::test]
    async fn headers_mode_never_fetches_files() {
        let io = Arc::new(FakeIo::default());
        io.headers.lock().unwrap().insert("das_x/a.h5".into(), Ok(json!({ "attributes": {}, "datasets": {} })));
        let (result, _) = run(io.clone(), headers_pipeline()).await;
        result.unwrap();
        assert_eq!(io.fetches.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(*io.header_reads.lock().unwrap(), ["das_x/a.h5"]);
    }

    #[tokio::test]
    async fn headers_without_partition_respect_the_limit() {
        let io = Arc::new(FakeIo::default());
        {
            let mut h = io.headers.lock().unwrap();
            for i in 0..=MAX_FILES_PER_READ {
                h.insert(format!("d/{i:06}.h5"), Ok(json!({})));
            }
        }
        let (result, _) = run(io.clone(), headers_pipeline()).await;
        assert!(result.unwrap_err().contains("partition the run by file"));
        assert!(io.header_reads.lock().unwrap().is_empty());
    }

    pub fn names() -> Names {
        Names { pipeline: "Test".into(), run: "r1".into(), started: Utc::now() }
    }

    pub fn workdir() -> PathBuf {
        std::env::temp_dir().join(format!("cube-pipeline-test-{}", uuid::Uuid::new_v4()))
    }

    async fn run(io: Arc<FakeIo>, d: Value) -> (Result<(), String>, Shared) {
        let def: Definition = serde_json::from_value(d).unwrap();
        assert_eq!(def.validate().into_iter().filter(|p| p.level == "error").count(), 0, "{:?}", def.validate());
        let progress: Shared = Default::default();
        let mut ex = Executor::new(io, def, progress.clone(), names(), false, workdir()).unwrap();
        (ex.run(None).await, progress)
    }

    #[tokio::test]
    async fn dat_in_aggregate_h5_out() {
        let io = Arc::new(FakeIo::default());
        io.files.lock().unwrap().insert("raw/readings.dat".into(), Bytes::from("sensor|value|at\nA|1.5|2026-01-01 10:00:00\nA|2.5|2026-01-01 10:20:00\nB|4|2026-01-01 11:05:00\n"));
        let (result, progress) = run(io.clone(), json!({
            "nodes": [
                { "id": "src", "type": "source.storage", "config": { "path": "raw/readings.dat", "format": "auto", "options": { "delimiter": "|" } } },
                { "id": "agg", "type": "transform.aggregate", "config": { "groupBy": ["sensor"], "measures": [{ "column": "value", "fn": "avg", "as": "mean" }, { "fn": "count" }] } },
                { "id": "out", "type": "sink.storage", "config": { "folder": "curated", "fileName": "sensors", "format": "h5" } }
            ],
            "edges": [{ "from": "src", "to": "agg" }, { "from": "agg", "to": "out" }]
        })).await;
        result.unwrap();
        let p = progress.lock().unwrap();
        assert_eq!(p.nodes["src"].rows, Some(3));
        assert_eq!(p.nodes["out"].rows, Some(2));
        assert_eq!(p.outputs[0].path.as_deref(), Some("curated/sensors.h5"));
        drop(p);
        let bytes = io.files.lock().unwrap()["curated/sensors.h5"].to_vec();
        let cols = formats::read_h5(bytes, "").unwrap();
        let mean = cols.iter().find(|(n, _)| n == "mean").unwrap();
        let Column::Float(v) = &mean.1 else { panic!("{mean:?}") };
        let mut v: Vec<f64> = v.iter().map(|x| x.unwrap()).collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(v, vec![2.0, 4.0]);
    }

    #[tokio::test]
    async fn a_database_is_joined_split_and_written_to_parquet_and_a_table() {
        let io = Arc::new(FakeIo::default());
        let (result, progress) = run(io.clone(), json!({
            "nodes": [
                { "id": "db", "type": "source.connection", "config": { "connection": "warehouse", "mode": "table", "table": "orders" } },
                { "id": "ref", "type": "source.inline", "config": { "text": "region,manager\nSul,Ana\nNorte,Bia\n" } },
                { "id": "j", "type": "transform.join", "config": { "kind": "left", "on": [{ "left": "region", "right": "region" }] } },
                { "id": "s", "type": "transform.split", "config": { "branches": [{ "name": "south", "condition": "region = 'Sul'" }] } },
                { "id": "pq", "type": "sink.storage", "config": { "folder": "lake", "fileName": "south-{date}", "format": "parquet" } },
                { "id": "tb", "type": "sink.connection", "config": { "connection": "warehouse", "table": "public.others", "mode": "replace" } }
            ],
            "edges": [
                { "from": "db", "to": "j", "toPort": "left" },
                { "from": "ref", "to": "j", "toPort": "right" },
                { "from": "j", "to": "s" },
                { "from": "s", "fromPort": "south", "to": "pq" },
                { "from": "s", "fromPort": "default", "to": "tb" }
            ]
        })).await;
        result.unwrap();
        let p = progress.lock().unwrap();
        assert_eq!(p.nodes["pq"].rows, Some(2));
        assert_eq!(p.nodes["tb"].rows, Some(1));
        let statements = io.statements.lock().unwrap().clone();
        assert_eq!(statements[0], "DROP TABLE IF EXISTS \"public\".\"others\"");
        assert!(statements[1].starts_with("CREATE TABLE \"public\".\"others\" (\"id\" BIGINT, \"region\" TEXT, \"manager\" TEXT)"), "{statements:?}");
        assert_eq!(statements[2], "INSERT INTO \"public\".\"others\" (\"id\", \"region\", \"manager\") VALUES (1, 'Norte', 'Bia')");
        assert!(p.outputs.iter().any(|o| o.path.as_deref().is_some_and(|t| t.starts_with("lake/south-") && t.ends_with(".parquet"))));
    }

    #[tokio::test]
    async fn a_quality_rule_that_fails_stops_the_run_and_skips_the_rest() {
        let io = Arc::new(FakeIo::default());
        let (result, progress) = run(io, json!({
            "nodes": [
                { "id": "g", "type": "source.generator", "config": { "rows": 10, "columns": [{ "name": "k", "kind": "choice", "values": ["a"] }] } },
                { "id": "q", "type": "transform.quality", "config": { "action": "fail", "rules": [{ "column": "k", "check": "unique" }] } },
                { "id": "o", "type": "sink.storage", "config": { "folder": "x", "format": "csv" } }
            ],
            "edges": [{ "from": "g", "to": "q" }, { "from": "q", "to": "o" }]
        })).await;
        let err = result.unwrap_err();
        assert!(err.contains("rows break the rule k unique (10 rows)"), "{err}");
        let p = progress.lock().unwrap();
        assert_eq!(p.nodes["q"].status, "failed");
        assert_eq!(p.nodes["o"].status, "skipped");
    }

    #[tokio::test]
    async fn containers_run_in_turn_and_failures_are_notified() {
        let io = Arc::new(FakeIo::default());
        let gen = |n: u32| json!({ "rows": n, "columns": [{ "name": "k", "kind": "choice", "values": ["a"] }] });
        let (result, progress) = run(io.clone(), json!({
            "nodes": [
                { "id": "A", "type": "control.container" },
                { "id": "a1", "type": "source.generator", "config": gen(3), "parent": "A" },
                { "id": "a2", "type": "sink.storage", "config": { "folder": "x", "fileName": "a", "format": "csv" }, "parent": "A" },
                { "id": "B", "type": "control.container" },
                { "id": "b1", "type": "source.generator", "config": gen(4), "parent": "B" },
                { "id": "bq", "type": "transform.quality", "config": { "action": "fail", "rules": [{ "column": "k", "check": "unique" }] }, "parent": "B" },
                { "id": "b2", "type": "sink.storage", "config": { "folder": "x", "fileName": "b", "format": "csv" }, "parent": "B" },
                { "id": "ok", "type": "notify.email", "config": { "to": "ops@example.com" } },
                { "id": "bad", "type": "notify.email", "config": { "to": "ops@example.com", "when": "failure", "subject": "{pipeline} {status}" } }
            ],
            "edges": [
                { "from": "a1", "to": "a2" },
                { "from": "b1", "to": "bq" },
                { "from": "bq", "to": "b2" },
                { "from": "A", "fromPort": "done", "to": "B", "toPort": "after" },
                { "from": "B", "fromPort": "done", "to": "ok", "toPort": "after" }
            ]
        })).await;
        assert!(result.is_err());
        let p = progress.lock().unwrap();
        // A ran before B; B failed, so the success notice never went and the failure one did
        assert_eq!(p.nodes["a2"].status, "succeeded");
        assert_eq!(p.nodes["bq"].status, "failed");
        assert_eq!(p.nodes["ok"].status, "skipped");
        assert_eq!(p.nodes["bad"].status, "succeeded");
        assert_eq!(*io.mails.lock().unwrap(), vec![("ops@example.com".to_string(), "Test failed".to_string())]);
    }

    #[tokio::test]
    async fn a_preview_samples_a_component_without_writing() {
        let io = Arc::new(FakeIo::default());
        let def: Definition = serde_json::from_value(json!({
            "nodes": [
                { "id": "g", "type": "source.generator", "config": { "rows": 50, "columns": [{ "name": "n", "kind": "sequence" }] } },
                { "id": "f", "type": "transform.filter", "config": { "rules": [{ "column": "n", "op": "<=", "value": 5 }] } },
                { "id": "o", "type": "sink.storage", "config": { "folder": "x", "format": "csv" } }
            ],
            "edges": [{ "from": "g", "to": "f" }, { "from": "f", "to": "o" }]
        }))
        .unwrap();
        let d = upstream_definition(&def, "o");
        let mut ex = Executor::new(io.clone(), d.clone(), Default::default(), names(), true, workdir()).unwrap();
        ex.run(None).await.unwrap();
        let node = d.node("o").unwrap().clone();
        let sample = ex.sample(&node, "out", 3).await.unwrap();
        assert_eq!(sample["rowCount"], 5);
        assert_eq!(sample["rows"], json!([[1], [2], [3]]));
        assert_eq!(sample["columns"], json!([{ "name": "n", "type": "BIGINT" }]));
        assert!(io.files.lock().unwrap().is_empty());
    }

    #[test]
    fn file_names_fill_their_template() {
        let n = Names { pipeline: "Daily sales".into(), run: "r9".into(), started: "2026-12-21T10:11:12Z".parse().unwrap() };
        assert_eq!(file_name("{pipeline}-{date}", &n, None, "parquet").unwrap(), "Daily_sales-2026-12-21.parquet");
        assert_eq!(file_name("out.csv", &n, Some("w1"), "csv").unwrap(), "out-w1.csv");
        assert!(file_name("../x", &n, None, "csv").is_err() || !file_name("../x", &n, None, "csv").unwrap().contains('/'));
    }

    #[tokio::test]
    async fn private_addresses_are_refused() {
        assert!(check_url("http://127.0.0.1:4000/cube", &["http", "https"], false).await.is_err());
        assert!(check_url("http://10.0.0.1/x", &["http", "https"], false).await.is_err());
        assert!(check_url("file:///etc/passwd", &["http", "https"], false).await.is_err());
        assert!(check_url("http://127.0.0.1:4000/cube", &["http", "https"], true).await.is_ok());
    }
}
