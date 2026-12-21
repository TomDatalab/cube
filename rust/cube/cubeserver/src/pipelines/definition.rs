//! A pipeline's definition (`version: 1`): its components (nodes), the links
//! between their ports (edges), settings, streaming options and parameters;
//! its validation and the order its nodes run in. See
//! `docs/superpowers/specs/2026-12-21-data-pipelines-design.md`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The definition version this server reads and writes.
pub const VERSION: u32 = 1;
/// Components a pipeline may hold.
pub const MAX_NODES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Batch,
    Streaming,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Batch => "batch",
            Mode::Streaming => "streaming",
        }
    }

    pub fn parse(text: &str) -> Option<Mode> {
        match text {
            "batch" => Some(Mode::Batch),
            "streaming" => Some(Mode::Streaming),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Position {
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub position: Position,
    #[serde(default = "empty_object")]
    pub config: Value,
    /// The container the node sits in (`control.container`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

/// The port a node or container says it is done on, and the one a node
/// or container waits on: a link between them carries no rows, only the
/// order (run after).
pub const DONE_PORT: &str = "done";
pub const AFTER_PORT: &str = "after";
/// A container: the nodes dropped in it run as one step.
pub const CONTAINER: &str = "control.container";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    #[serde(default)]
    pub id: String,
    pub from: String,
    #[serde(default = "out_port", rename = "fromPort")]
    pub from_port: String,
    pub to: String,
    #[serde(default = "in_port", rename = "toPort")]
    pub to_port: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// DuckDB threads; 0 = DuckDB's default (every core).
    #[serde(default)]
    pub threads: u32,
    /// DuckDB memory limit in MiB; 0 = DuckDB's default (80% of RAM).
    #[serde(default)]
    pub memory_limit_mb: u64,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    /// Rows a connection or HTTP source reads at most.
    #[serde(default = "default_max_source_rows")]
    pub max_source_rows: u64,
    /// `fast`: rows counted at sources and destinations; `detailed`: at
    /// every node (each one materialized).
    #[serde(default = "default_metrics")]
    pub metrics: String,
    /// Runs the pipeline once per group of files of one file source, a few
    /// groups at the same time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<Partition>,
}

/// A partitioned run: the files of `source` (a file source) are cut into
/// groups of `files_per_partition`; each group runs the whole pipeline on a
/// DuckDB of its own, `parallel` groups at the same time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Partition {
    pub source: String,
    #[serde(default = "default_files_per_partition")]
    pub files_per_partition: u32,
    #[serde(default = "default_parallel")]
    pub parallel: u32,
}

/// Partitions a run holds at most at the same time.
pub const MAX_PARALLEL: u32 = 64;

fn default_files_per_partition() -> u32 {
    1
}
fn default_parallel() -> u32 {
    4
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            threads: 0,
            memory_limit_mb: 0,
            timeout_seconds: default_timeout(),
            max_source_rows: default_max_source_rows(),
            metrics: default_metrics(),
            partition: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Streaming {
    #[serde(default = "default_window")]
    pub window_seconds: u64,
    /// 0 = until stopped.
    #[serde(default)]
    pub max_runtime_minutes: u64,
    #[serde(default = "default_buffer")]
    pub max_buffered_events: u64,
}

impl Default for Streaming {
    fn default() -> Self {
        Streaming {
            window_seconds: default_window(),
            max_runtime_minutes: 0,
            max_buffered_events: default_buffer(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Parameter {
    pub name: String,
    #[serde(default)]
    pub default: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Definition {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub streaming: Streaming,
    #[serde(default)]
    pub parameters: Vec<Parameter>,
}

impl Default for Definition {
    fn default() -> Self {
        Definition {
            version: VERSION,
            mode: Mode::Batch,
            nodes: Vec::new(),
            edges: Vec::new(),
            settings: Settings::default(),
            streaming: Streaming::default(),
            parameters: Vec::new(),
        }
    }
}

impl Edge {
    /// A link of order (`done` → `after`), not of rows.
    pub fn is_control(&self) -> bool {
        self.to_port == AFTER_PORT
    }
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}
fn out_port() -> String {
    "out".into()
}
fn in_port() -> String {
    "in".into()
}
fn default_version() -> u32 {
    VERSION
}
fn default_timeout() -> u64 {
    3600
}
fn default_max_source_rows() -> u64 {
    5_000_000
}
fn default_metrics() -> String {
    "fast".into()
}
fn default_window() -> u64 {
    10
}
fn default_buffer() -> u64 {
    1_000_000
}

/// What a component is, for its ports and where it may stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Source,
    Transform,
    Destination,
    /// A continuous source (streaming pipelines only).
    Stream,
    /// A container of nodes that run as one step.
    Control,
    /// A notification (e-mail, SMS, chat, webhook), sent once the nodes it
    /// runs after are done, or when the run fails.
    Notify,
}

/// A component type this server runs.
#[derive(Debug, Clone, Copy)]
pub struct Component {
    pub kind: &'static str,
    pub label: &'static str,
    pub category: Category,
    /// The input ports; `["in"]` for most; empty for sources.
    pub inputs: &'static [&'static str],
    /// Whether `in` takes several edges (union).
    pub many: bool,
    /// The config keys that must be set (not empty).
    pub required: &'static [&'static str],
    pub streaming_only: bool,
    pub description: &'static str,
}

const IN: &[&str] = &["in"];
const NONE: &[&str] = &[];

macro_rules! component {
    ($kind:literal, $label:literal, $cat:ident, $inputs:expr, $required:expr, $desc:literal) => {
        Component {
            kind: $kind,
            label: $label,
            category: Category::$cat,
            inputs: $inputs,
            many: false,
            required: $required,
            streaming_only: false,
            description: $desc,
        }
    };
}

/// Every component type, in palette order.
pub const COMPONENTS: &[Component] = &[
    component!("source.connection", "Database", Source, NONE, &["connection"], "Reads a table or a SELECT of a connection, with your access rules."),
    component!("source.storage", "File (Storage)", Source, NONE, &["path"], "Reads CSV, DAT, fixed width, Parquet, JSON, XLSX, H5 or XML files of the Storage."),
    component!("source.azure", "Azure Storage", Source, NONE, &["connection", "container"], "Reads CSV, DAT, Parquet, JSON, H5 or XML files of an Azure Storage connection, any number of them."),
    component!("source.http", "HTTP / REST", Source, NONE, &["url"], "Reads JSON, NDJSON or CSV from a URL, with pagination."),
    component!("source.inline", "Inline data", Source, NONE, &["text"], "Rows typed in the editor (CSV)."),
    component!("source.generator", "Data generator", Source, NONE, &["columns"], "Synthetic rows for tests and load."),
    component!("transform.filter", "Filter", Transform, IN, &[], "Keeps the rows that match rules or a condition."),
    component!("transform.select", "Select columns", Transform, IN, &["columns"], "Keeps, renames and orders columns."),
    component!("transform.derive", "Derived column", Transform, IN, &["columns"], "Adds columns computed from expressions."),
    component!("transform.convert", "Data conversion", Transform, IN, &["columns"], "Changes column types."),
    component!("transform.aggregate", "Aggregate", Transform, IN, &["measures"], "Groups rows and computes sums, averages, counts and more."),
    component!("transform.sort", "Sort", Transform, IN, &["keys"], "Orders the rows."),
    component!("transform.distinct", "Remove duplicates", Transform, IN, &[], "Keeps one row per key."),
    Component {
        kind: "transform.join",
        label: "Join",
        category: Category::Transform,
        inputs: &["left", "right"],
        many: false,
        required: &["on"],
        streaming_only: false,
        description: "Combines two inputs by key (inner, left, right, full, semi, anti).",
    },
    Component {
        kind: "transform.union",
        label: "Union",
        category: Category::Transform,
        inputs: IN,
        many: true,
        required: &[],
        streaming_only: false,
        description: "Stacks the rows of several inputs.",
    },
    component!("transform.split", "Conditional split", Transform, IN, &["branches"], "Sends each row to the first branch whose condition it meets."),
    component!("transform.pivot", "Pivot", Transform, IN, &["column", "value"], "Turns the values of a column into columns."),
    component!("transform.unpivot", "Unpivot", Transform, IN, &["columns"], "Turns columns into rows of name and value."),
    component!("transform.window", "Window functions", Transform, IN, &["functions"], "Rankings, running totals, moving averages, lag and lead."),
    component!("transform.fill", "Fill missing values", Transform, IN, &["columns"], "Replaces nulls with a value, the previous or next value, or the mean."),
    component!("transform.split_column", "Split column", Transform, IN, &["column", "into"], "Splits a text column into several by a delimiter."),
    component!("transform.flatten", "Flatten JSON", Transform, IN, &["column"], "Unnests a JSON list or object column."),
    component!("transform.limit", "Limit / sample", Transform, IN, &[], "Keeps the first rows or a random sample."),
    component!("transform.quality", "Data quality", Transform, IN, &["rules"], "Checks rules; fails, drops or flags the rows that break them."),
    component!("transform.sql", "SQL", Transform, IN, &["sql"], "Any DuckDB SELECT over the input."),
    component!("sink.storage", "File (Storage)", Destination, IN, &["folder", "format"], "Writes Parquet, CSV, DAT, fixed width, JSON, XLSX, H5 or XML to the Storage."),
    component!("sink.connection", "Database table", Destination, IN, &["connection", "table"], "Appends, replaces, truncates, creates or upserts a table."),
    // Inside a custom component only: what flows in and out of it.
    component!("component.input", "Component input", Source, NONE, &[], "What flows into a custom component, on the port it names."),
    component!("component.output", "Component output", Destination, IN, &[], "What flows out of a custom component, on the port it names."),
    component!("control.container", "Container", Control, NONE, &[], "Groups components that run as one step; link it to run before or after others."),
    component!("notify.email", "E-mail", Notify, NONE, &["to"], "Sends an e-mail: the server's SMTP, an SMTP server of yours or SendGrid."),
    component!("notify.sms", "SMS", Notify, NONE, &["to", "accountSid", "authToken", "from"], "Sends an SMS with Twilio."),
    component!("notify.teams", "Microsoft Teams", Notify, NONE, &["webhookUrl"], "Posts a card to a Teams channel (Workflows or incoming webhook)."),
    component!("notify.slack", "Slack", Notify, NONE, &["webhookUrl"], "Posts a message to a Slack channel (incoming webhook)."),
    component!("notify.discord", "Discord", Notify, NONE, &["webhookUrl"], "Posts a message to a Discord channel (webhook)."),
    component!("notify.telegram", "Telegram", Notify, NONE, &["botToken", "chatId"], "Sends a message with a Telegram bot."),
    component!("notify.webhook", "Webhook", Notify, NONE, &["url"], "Calls any URL with the run's outcome (PagerDuty, Opsgenie, your API...)."),
    Component {
        kind: "sink.kafka",
        label: "Kafka topic",
        category: Category::Destination,
        inputs: IN,
        many: false,
        required: &["brokers", "topic"],
        streaming_only: false,
        description: "Publishes each row as a JSON message.",
    },
    Component {
        kind: "stream.kafka",
        label: "Kafka",
        category: Category::Stream,
        inputs: NONE,
        many: false,
        required: &["brokers", "topic"],
        streaming_only: true,
        description: "Consumes a Kafka topic.",
    },
    Component {
        kind: "stream.websocket",
        label: "WebSocket",
        category: Category::Stream,
        inputs: NONE,
        many: false,
        required: &["url"],
        streaming_only: true,
        description: "Receives the messages of a WebSocket.",
    },
    Component {
        kind: "stream.http_poll",
        label: "HTTP polling",
        category: Category::Stream,
        inputs: NONE,
        many: false,
        required: &["url"],
        streaming_only: true,
        description: "Calls a URL every few seconds.",
    },
    Component {
        kind: "stream.generator",
        label: "Event generator",
        category: Category::Stream,
        inputs: NONE,
        many: false,
        required: &["columns"],
        streaming_only: true,
        description: "Synthetic events (an IoT simulator).",
    },
    Component {
        kind: "stream.window",
        label: "Time window",
        category: Category::Transform,
        inputs: IN,
        many: false,
        required: &["timeColumn", "measures"],
        streaming_only: true,
        description: "Aggregates the events of tumbling time windows.",
    },
];

pub fn component(kind: &str) -> Option<&'static Component> {
    COMPONENTS.iter().find(|c| c.kind == kind)
}

/// The output ports of `node`: `out`, none for a destination, the branches
/// and `default` for a split.
pub fn outputs(node: &Node) -> Vec<String> {
    match component(&node.kind).map(|c| c.category) {
        Some(Category::Destination | Category::Control | Category::Notify) | None => Vec::new(),
        _ if node.kind == "transform.split" => {
            let mut ports: Vec<String> = node.config["branches"]
                .as_array()
                .map(|b| {
                    b.iter()
                        .filter_map(|b| b["name"].as_str())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            ports.push("default".into());
            ports
        }
        _ => vec!["out".into()],
    }
}

/// A problem of a definition: the node (or edge) it is about, if any.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge: Option<String>,
    pub message: String,
    /// `error` stops a run; `warning` does not.
    pub level: &'static str,
}

fn error(node: Option<&str>, message: impl Into<String>) -> Problem {
    Problem {
        node: node.map(str::to_string),
        edge: None,
        message: message.into(),
        level: "error",
    }
}

fn warning(node: Option<&str>, message: impl Into<String>) -> Problem {
    Problem {
        node: node.map(str::to_string),
        edge: None,
        message: message.into(),
        level: "warning",
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

impl Definition {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The edges of rows into `node` (links of order left out).
    pub fn inputs_of<'a>(&'a self, node: &'a str) -> impl Iterator<Item = &'a Edge> + 'a {
        self.edges.iter().filter(move |e| e.to == node && !e.is_control())
    }

    /// The edges of rows out of `node` (links of order left out).
    pub fn outputs_of<'a>(&'a self, node: &'a str) -> impl Iterator<Item = &'a Edge> + 'a {
        self.edges.iter().filter(move |e| e.from == node && !e.is_control())
    }

    /// The nodes a link of order to or from `id` stands for: a container
    /// with everything in it (containers inside included), else the node.
    pub fn members<'a>(&'a self, id: &'a str) -> Vec<&'a str> {
        let mut out = vec![id];
        if self.node(id).is_some_and(|n| n.kind == CONTAINER) {
            for n in &self.nodes {
                let mut at = n.parent.as_deref();
                let mut hops = 0;
                while let Some(p) = at {
                    if p == id {
                        out.push(n.id.as_str());
                        break;
                    }
                    hops += 1;
                    if hops > self.nodes.len() {
                        break;
                    }
                    at = self.node(p).and_then(|x| x.parent.as_deref());
                }
            }
        }
        out
    }

    /// Every "a runs before b" the links make: the links of rows, and each
    /// link of order spread over the containers' nodes.
    pub fn precedences(&self) -> Vec<(&str, &str)> {
        let mut out: Vec<(&str, &str)> = Vec::new();
        let mut seen = BTreeSet::new();
        for e in &self.edges {
            if !e.is_control() {
                if seen.insert((e.from.as_str(), e.to.as_str())) {
                    out.push((e.from.as_str(), e.to.as_str()));
                }
                continue;
            }
            for a in self.members(&e.from) {
                for b in self.members(&e.to) {
                    if a != b && seen.insert((a, b)) {
                        out.push((a, b));
                    }
                }
            }
        }
        out
    }

    /// Every problem; an empty list when the pipeline can run.
    pub fn validate(&self) -> Vec<Problem> {
        self.problems(false)
    }

    /// The problems of a custom component's definition: its inputs and
    /// outputs count as its sources and destinations.
    pub fn validate_component(&self) -> Vec<Problem> {
        let mut problems = self.problems(true);
        if let Err(message) = super::custom::check_component(self) {
            problems.push(error(None, message));
        }
        problems
    }

    fn partition_problems(&self, p: &Partition) -> Vec<Problem> {
        let mut problems = Vec::new();
        if self.mode == Mode::Streaming {
            problems.push(error(None, "A streaming pipeline is not partitioned: remove the partitions (Settings)"));
        }
        match self.node(&p.source) {
            Some(n) if super::engine::is_file_source(&n.kind) => {}
            _ => problems.push(error(None, "Partition by the files of a File (Storage) or Azure Storage source (Settings)")),
        }
        if p.files_per_partition == 0 || p.files_per_partition as usize > super::engine::MAX_FILES_PER_READ {
            problems.push(error(None, format!("Files per partition: 1 to {}", super::engine::MAX_FILES_PER_READ)));
        }
        if p.parallel == 0 || p.parallel > MAX_PARALLEL {
            problems.push(error(None, format!("Partitions at the same time: 1 to {MAX_PARALLEL}")));
        }
        problems
    }

    fn problems(&self, component_def: bool) -> Vec<Problem> {
        let mut problems = Vec::new();
        if self.version != VERSION {
            problems.push(error(None, format!("Definition version {} is not supported (use {VERSION})", self.version)));
        }
        if self.nodes.is_empty() {
            problems.push(error(None, "Add a source and a destination"));
            return problems;
        }
        if self.nodes.len() > MAX_NODES {
            problems.push(error(None, format!("A pipeline holds at most {MAX_NODES} components")));
        }
        let mut ids = BTreeSet::new();
        for node in &self.nodes {
            if node.id.trim().is_empty() || !node.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                problems.push(error(Some(&node.id), "A component id is letters, digits, - and _"));
            }
            if !ids.insert(node.id.as_str()) {
                problems.push(error(Some(&node.id), format!("Two components have the id {}", node.id)));
            }
            if node.kind.starts_with(super::custom::PREFIX) {
                problems.push(error(Some(&node.id), format!("{}: its custom component was not expanded", display(node))));
                continue;
            }
            let Some(component) = component(&node.kind) else {
                problems.push(error(Some(&node.id), format!("Unknown component type {}", node.kind)));
                continue;
            };
            if !component_def && (node.kind == super::custom::INPUT || node.kind == super::custom::OUTPUT) {
                problems.push(error(Some(&node.id), format!("{} belongs inside a custom component", component.label)));
            }
            if component.streaming_only && self.mode != Mode::Streaming {
                problems.push(error(Some(&node.id), format!("{} runs in streaming pipelines only", component.label)));
            }
            if !node.config.is_object() {
                problems.push(error(Some(&node.id), "The configuration must be an object"));
                continue;
            }
            for key in component.required {
                if is_empty(&node.config[*key]) {
                    problems.push(error(Some(&node.id), format!("{}: set {key}", display(node))));
                }
            }
            problems.extend(check_config(node));
        }
        // edges: known nodes and ports, one edge per input port (but union's)
        let mut taken: HashMap<(&str, &str), usize> = HashMap::new();
        for edge in &self.edges {
            let (Some(from), Some(to)) = (self.node(&edge.from), self.node(&edge.to)) else {
                problems.push(Problem {
                    node: None,
                    edge: Some(edge.id.clone()),
                    message: "A link joins a component that is not in the pipeline".into(),
                    level: "error",
                });
                continue;
            };
            if edge.is_control() {
                if edge.from_port != DONE_PORT {
                    problems.push(error(Some(&from.id), format!("{}: a link of order starts from done", display(from))));
                }
                if edge.from == edge.to {
                    problems.push(error(Some(&from.id), "A component cannot run after itself"));
                }
                continue;
            }
            if edge.from_port == DONE_PORT {
                problems.push(error(Some(&to.id), format!("{}: a link of order ends on after", display(to))));
                continue;
            }
            if !outputs(from).contains(&edge.from_port) {
                problems.push(error(Some(&from.id), format!("{} has no output {}", display(from), edge.from_port)));
            }
            match component(&to.kind) {
                Some(c) if c.inputs.contains(&edge.to_port.as_str()) => {
                    let count = taken.entry((to.id.as_str(), edge.to_port.as_str())).or_default();
                    *count += 1;
                    if *count > 1 && !c.many {
                        problems.push(error(Some(&to.id), format!("{}: only one link into {}", display(to), edge.to_port)));
                    }
                }
                Some(_) => problems.push(error(Some(&to.id), format!("{} has no input {}", display(to), edge.to_port))),
                None => {}
            }
            if edge.from == edge.to {
                problems.push(error(Some(&from.id), "A component cannot feed itself"));
            }
        }
        for node in &self.nodes {
            let Some(c) = component(&node.kind) else { continue };
            for port in c.inputs {
                if !self.edges.iter().any(|e| e.to == node.id && e.to_port == *port) {
                    problems.push(error(Some(&node.id), format!("{}: connect its input {port}", display(node))));
                }
            }
            if let Some(parent) = &node.parent {
                match self.node(parent) {
                    Some(p) if p.kind == CONTAINER && p.id != node.id => {}
                    _ => problems.push(error(Some(&node.id), format!("{}: its container {parent} is not in the pipeline", display(node)))),
                }
            }
            if matches!(c.category, Category::Source | Category::Transform | Category::Stream) && self.outputs_of(&node.id).next().is_none() {
                problems.push(warning(Some(&node.id), format!("{}: its rows go nowhere", display(node))));
            }
        }
        if self.order().is_err() {
            problems.push(error(None, "The links make a cycle"));
        }
        if let Some(p) = &self.settings.partition {
            problems.extend(self.partition_problems(p));
        }
        let kinds = |cat: Category| self.nodes.iter().filter(|n| component(&n.kind).map(|c| c.category) == Some(cat)).count();
        if kinds(Category::Source) + kinds(Category::Stream) == 0 {
            problems.push(error(None, "Add a source"));
        }
        if kinds(Category::Destination) == 0 {
            problems.push(error(None, "Add a destination"));
        }
        if self.mode == Mode::Streaming && kinds(Category::Stream) == 0 {
            problems.push(error(None, "A streaming pipeline needs a streaming source"));
        }
        if self.mode == Mode::Streaming && self.streaming.window_seconds == 0 {
            problems.push(error(None, "The window is at least 1 second"));
        }
        let mut names = BTreeSet::new();
        for p in &self.parameters {
            if !valid_parameter(&p.name) {
                problems.push(error(None, format!("Parameter {} : use letters, digits and _", p.name)));
            }
            if !names.insert(p.name.as_str()) {
                problems.push(error(None, format!("Two parameters are named {}", p.name)));
            }
        }
        problems
    }

    /// The nodes in an order where each comes after its inputs (Kahn, ties
    /// by position in `nodes`); `Err` on a cycle.
    pub fn order(&self) -> Result<Vec<&Node>, ()> {
        let index: HashMap<&str, usize> = self.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
        let mut indegree = vec![0usize; self.nodes.len()];
        let mut next: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        for (from, to) in self.precedences() {
            if let (Some(&a), Some(&b)) = (index.get(from), index.get(to)) {
                indegree[b] += 1;
                next[a].push(b);
            }
        }
        let mut ready: std::collections::BTreeSet<usize> = (0..self.nodes.len()).filter(|i| indegree[*i] == 0).collect();
        let mut out = Vec::with_capacity(self.nodes.len());
        while let Some(&i) = ready.iter().next() {
            ready.remove(&i);
            out.push(&self.nodes[i]);
            for &j in &next[i] {
                indegree[j] -= 1;
                if indegree[j] == 0 {
                    ready.insert(j);
                }
            }
        }
        if out.len() == self.nodes.len() {
            Ok(out)
        } else {
            Err(())
        }
    }

    /// `node` and every node it reads from, in run order: what a preview runs.
    pub fn upstream(&self, node: &str) -> Vec<&Node> {
        let mut keep = BTreeSet::new();
        let mut stack = vec![node.to_string()];
        while let Some(id) = stack.pop() {
            if keep.insert(id.clone()) {
                stack.extend(self.inputs_of(&id).map(|e| e.from.clone()));
            }
        }
        self.order()
            .unwrap_or_default()
            .into_iter()
            .filter(|n| keep.contains(&n.id))
            .collect()
    }

    /// The definition with `${name}` in every string of every config
    /// replaced: `values` first, then the parameters' defaults. An unknown
    /// name is left as written.
    pub fn with_parameters(&self, values: &BTreeMap<String, String>) -> Definition {
        let mut all: BTreeMap<String, String> = self.parameters.iter().map(|p| (p.name.clone(), p.default.clone())).collect();
        for (k, v) in values {
            all.insert(k.clone(), v.clone());
        }
        let mut out = self.clone();
        if all.is_empty() {
            return out;
        }
        for node in &mut out.nodes {
            substitute(&mut node.config, &all);
        }
        out
    }
}

/// A component's name for messages: its name, else its type's label.
pub fn display(node: &Node) -> String {
    if node.name.trim().is_empty() {
        component(&node.kind).map(|c| c.label.to_string()).unwrap_or_else(|| node.kind.clone())
    } else {
        node.name.clone()
    }
}

pub fn valid_parameter(name: &str) -> bool {
    !name.is_empty()
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn substitute(value: &mut Value, params: &BTreeMap<String, String>) {
    match value {
        Value::String(s) if s.contains("${") => {
            let mut out = String::with_capacity(s.len());
            let mut rest = s.as_str();
            while let Some(start) = rest.find("${") {
                out.push_str(&rest[..start]);
                let after = &rest[start + 2..];
                match after.find('}') {
                    Some(end) if params.contains_key(&after[..end]) => {
                        out.push_str(&params[&after[..end]]);
                        rest = &after[end + 1..];
                    }
                    _ => {
                        out.push_str("${");
                        rest = after;
                    }
                }
            }
            out.push_str(rest);
            *s = out;
        }
        Value::Array(items) => items.iter_mut().for_each(|v| substitute(v, params)),
        Value::Object(map) => map.values_mut().for_each(|v| substitute(v, params)),
        _ => {}
    }
}

/// Checks of a node's config beyond the required keys.
fn check_config(node: &Node) -> Vec<Problem> {
    let c = &node.config;
    let mut problems = Vec::new();
    let one_of = |key: &str, allowed: &[&str], problems: &mut Vec<Problem>| {
        if let Some(v) = c[key].as_str() {
            if !v.is_empty() && !allowed.contains(&v) {
                problems.push(error(Some(&node.id), format!("{}: {key} is one of {}", display(node), allowed.join(", "))));
            }
        }
    };
    match node.kind.as_str() {
        "source.azure" => {
            one_of("read", &["files", "headers"], &mut problems);
            if c["read"] != "headers" {
                one_of("format", super::formats::INPUTS, &mut problems);
            }
        }
        "source.storage" => one_of("format", super::formats::INPUTS, &mut problems),
        "sink.storage" => {
            one_of("format", super::formats::OUTPUTS, &mut problems);
            one_of("mode", &["overwrite", "new"], &mut problems);
            one_of("compression", &["zstd", "snappy", "gzip", "none"], &mut problems);
        }
        "sink.connection" => {
            one_of("mode", &["append", "replace", "truncate", "create", "upsert"], &mut problems);
            if c["partitionBy"].as_str().is_some_and(|p| p.contains(';')) {
                problems.push(error(Some(&node.id), format!("{}: the partition key is one expression, without ;", display(node))));
            }
            if c["mode"] == "upsert" && is_empty(&c["keys"]) {
                problems.push(error(Some(&node.id), format!("{}: an upsert needs its key columns", display(node))));
            }
        }
        "source.connection" => {
            one_of("mode", &["table", "sql"], &mut problems);
            if c["mode"] == "sql" && is_empty(&c["sql"]) {
                problems.push(error(Some(&node.id), format!("{}: write the SELECT", display(node))));
            } else if c["mode"] != "sql" && is_empty(&c["table"]) {
                problems.push(error(Some(&node.id), format!("{}: pick a table", display(node))));
            }
        }
        "transform.filter" => {
            one_of("mode", &["rules", "sql"], &mut problems);
            if c["mode"] == "sql" && is_empty(&c["condition"]) {
                problems.push(error(Some(&node.id), format!("{}: write the condition", display(node))));
            }
        }
        "transform.join" => one_of("kind", &["inner", "left", "right", "full", "semi", "anti"], &mut problems),
        "transform.quality" => one_of("action", &["fail", "drop", "flag"], &mut problems),
        "transform.split" => {
            let mut names = BTreeSet::new();
            for b in c["branches"].as_array().into_iter().flatten() {
                let name = b["name"].as_str().unwrap_or("");
                if name.is_empty() || name == "default" || !names.insert(name.to_string()) {
                    problems.push(error(Some(&node.id), format!("{}: each branch has its own name (not default)", display(node))));
                }
                if is_empty(&b["condition"]) {
                    problems.push(error(Some(&node.id), format!("{}: branch {name} needs a condition", display(node))));
                }
            }
        }
        _ => {}
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn def(value: Value) -> Definition {
        serde_json::from_value(value).unwrap()
    }

    fn simple() -> Definition {
        def(json!({
            "nodes": [
                { "id": "a", "type": "source.inline", "config": { "text": "x\n1" } },
                { "id": "b", "type": "transform.filter", "config": { "mode": "sql", "condition": "x > 0" } },
                { "id": "c", "type": "sink.storage", "config": { "folder": "public", "format": "parquet" } }
            ],
            "edges": [
                { "from": "a", "to": "b" },
                { "from": "b", "to": "c" }
            ]
        }))
    }

    fn azure(config: Value) -> Definition {
        def(json!({
            "nodes": [
                { "id": "a", "type": "source.azure", "config": config },
                { "id": "c", "type": "sink.storage", "config": { "folder": "public", "format": "parquet" } }
            ],
            "edges": [{ "from": "a", "to": "c" }]
        }))
    }

    #[test]
    fn read_is_files_or_headers() {
        let d = azure(json!({ "connection": "az", "container": "data", "read": "x" }));
        assert!(d.validate().iter().any(|p| p.message == "Azure Storage: read is one of files, headers"), "{:?}", d.validate());
        let d = azure(json!({ "connection": "az", "container": "data", "read": "files", "format": "csv" }));
        assert_eq!(d.validate(), vec![]);
    }

    #[test]
    fn partition_by_is_one_expression() {
        let d = def(json!({
            "nodes": [
                { "id": "a", "type": "source.inline", "config": { "text": "x\n1" } },
                { "id": "c", "type": "sink.connection", "config": { "connection": "w", "table": "t", "mode": "replace", "partitionBy": "x; DROP TABLE y" } }
            ],
            "edges": [{ "from": "a", "to": "c" }]
        }));
        assert!(d.validate().iter().any(|p| p.message == "Database table: the partition key is one expression, without ;"), "{:?}", d.validate());
    }

    #[test]
    fn headers_read_needs_no_format() {
        let d = azure(json!({ "connection": "az", "container": "data", "read": "headers", "format": "nope" }));
        assert_eq!(d.validate(), vec![]);
    }

    #[test]
    fn a_source_to_a_destination_is_valid_and_runs_in_order() {
        let d = simple();
        assert_eq!(d.validate(), vec![]);
        let order: Vec<&str> = d.order().unwrap().iter().map(|n| n.id.as_str()).collect();
        assert_eq!(order, ["a", "b", "c"]);
        assert_eq!(d.settings.max_source_rows, 5_000_000);
        assert_eq!(d.mode, Mode::Batch);
    }

    #[test]
    fn problems_name_the_component() {
        let mut d = simple();
        d.nodes[1].config = json!({ "mode": "sql" });
        d.edges.pop();
        let problems = d.validate();
        let messages: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
        assert!(messages.contains(&"Filter: write the condition"), "{messages:?}");
        assert!(messages.contains(&"File (Storage): connect its input in"), "{messages:?}");
        assert!(problems.iter().any(|p| p.level == "warning" && p.node.as_deref() == Some("b")));
    }

    #[test]
    fn a_cycle_unknown_types_and_ports_are_refused() {
        let mut d = simple();
        d.edges.push(Edge { id: "x".into(), from: "b".into(), from_port: "out".into(), to: "b".into(), to_port: "in".into() });
        d.nodes.push(Node { id: "z".into(), kind: "transform.magic".into(), name: String::new(), position: Position::default(), config: json!({}), parent: None });
        let messages: Vec<String> = d.validate().into_iter().map(|p| p.message).collect();
        assert!(messages.iter().any(|m| m == "The links make a cycle"));
        assert!(messages.iter().any(|m| m == "Unknown component type transform.magic"));
        assert!(messages.iter().any(|m| m.contains("only one link into in")));
    }

    #[test]
    fn split_ports_are_its_branches_and_default() {
        let n = Node {
            id: "s".into(),
            kind: "transform.split".into(),
            name: String::new(),
            position: Position::default(),
            config: json!({ "branches": [{ "name": "high", "condition": "x > 1" }] }),
            parent: None,
        };
        assert_eq!(outputs(&n), ["high", "default"]);
    }

    #[test]
    fn streaming_components_need_a_streaming_pipeline() {
        let d = def(json!({
            "nodes": [
                { "id": "k", "type": "stream.generator", "config": { "columns": [{ "name": "v", "kind": "random_int" }] } },
                { "id": "c", "type": "sink.storage", "config": { "folder": "public", "format": "parquet" } }
            ],
            "edges": [{ "from": "k", "to": "c" }]
        }));
        assert!(d.validate().iter().any(|p| p.message == "Event generator runs in streaming pipelines only"));
        let mut s = d.clone();
        s.mode = Mode::Streaming;
        assert_eq!(s.validate(), vec![]);
    }

    #[test]
    fn parameters_replace_placeholders_in_every_string() {
        let mut d = simple();
        d.parameters.push(Parameter { name: "day".into(), default: "2026-01-01".into(), description: None });
        d.nodes[1].config = json!({ "mode": "sql", "condition": "d = '${day}' AND k = '${missing}'", "list": ["${day}"] });
        let mut values = BTreeMap::new();
        let out = d.with_parameters(&values);
        assert_eq!(out.nodes[1].config["condition"], "d = '2026-01-01' AND k = '${missing}'");
        values.insert("day".into(), "2026-12-21".into());
        let out = d.with_parameters(&values);
        assert_eq!(out.nodes[1].config["list"][0], "2026-12-21");
    }

    #[test]
    fn upstream_is_what_a_preview_runs() {
        let d = simple();
        let ids: Vec<&str> = d.upstream("b").iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
    }
}
