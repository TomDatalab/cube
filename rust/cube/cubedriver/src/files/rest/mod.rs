//! REST APIs as tables, from a catalog (`connectors.json`): each table of
//! a connector is read, page after page, into one NDJSON file that the
//! [`super::FilesDriver`] gives DuckDB, as Salesforce's objects are.
//!
//! A connector of the catalog says where its API is, how it logs in
//! ([`catalog::AuthSpec`]), how its pages follow one another
//! ([`catalog::Paging`]) and what its tables are. Its settings are
//! `CUBEJS_DB_<ID>_<KEY>`, plus, for every connector:
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_<ID>_MAX_ROWS` | `100000` | rows read per table |
//! | `CUBEJS_DB_<ID>_REFRESH_MINUTES` | `60` | how often the tables are read again |
//! | `CUBEJS_DB_<ID>_DAYS` | `30` | the window of logs and events (`${since}`) |
//!
//! Nothing is written to a source: the calls read (a `POST` only searches
//! or reports), and the queues are read without being consumed
//! ([`special`]). A nested object becomes columns joined by `_` (three
//! levels; deeper ones and lists are JSON text).

pub mod auth;
pub mod catalog;
pub mod special;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value};

use self::auth::{sha_hex, Auth};
use self::catalog::{Connector, Paging, Table};
use super::{reader_of, table_name, Remote, RemoteFile};
use crate::config::{DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

pub use self::catalog::{catalog, connector, env_var, ids};

/// Pages read per table at most.
pub const MAX_PAGES: usize = 10_000;
/// Parent records read at most for a table read per parent.
/// The largest answer read (512 MiB): a bigger one fails.
pub const MAX_BODY: usize = 512 * 1024 * 1024;
pub const MAX_PARENTS: usize = 200;

/// What a template may use: the connection's settings and the values of
/// the call ([`catalog::BUILTINS`]).
#[derive(Clone, Debug)]
pub struct Vars {
    values: HashMap<String, String>,
    now: chrono::DateTime<chrono::Utc>,
    days: i64,
    max_rows: usize,
}

impl Vars {
    pub fn new(values: HashMap<String, String>, days: i64, max_rows: usize) -> Self {
        Self { values, now: chrono::Utc::now(), days, max_rows }
    }

    pub fn get(&self, name: &str) -> Option<String> {
        let name = catalog::bare(name);
        let since = self.now - chrono::Duration::days(self.days);
        Some(match name {
            "since" => since.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            "since_date" => since.format("%Y-%m-%d").to_string(),
            "since_epoch" => since.timestamp().to_string(),
            "since_ms" => since.timestamp_millis().to_string(),
            "since_compact" => since.format("%Y%m%dT%H").to_string(),
            "now" => self.now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            "now_date" => self.now.format("%Y-%m-%d").to_string(),
            "now_epoch" => self.now.timestamp().to_string(),
            "now_ms" => self.now.timestamp_millis().to_string(),
            "now_compact" => self.now.format("%Y%m%dT%H").to_string(),
            "yesterday" => (self.now - chrono::Duration::minutes(24 * 60 - 5)).format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            "recent_epoch" => (self.now - chrono::Duration::hours(11)).timestamp().to_string(),
            "days" => self.days.to_string(),
            "max_rows" => self.max_rows.to_string(),
            _ => return self.values.get(name).cloned(),
        })
    }

    /// These values with `name` set.
    pub fn with(&self, name: &str, value: &str) -> Self {
        let mut next = self.clone();
        next.values.insert(name.to_string(), value.to_string());
        next
    }

    fn fill(&self, text: &str, encode: bool) -> Result<String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let Some(end) = after.find('}') else {
                out.push_str(&rest[start..]);
                return Ok(out);
            };
            let name = &after[..end];
            let value = self.get(name).ok_or_else(|| DriverError::Config(format!("no value for ${{{name}}}")))?;
            if encode && !name.starts_with("raw:") {
                out.push_str(&path_encode(&value));
            } else {
                out.push_str(&value);
            }
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }

    /// `text` with its `${...}` filled in.
    pub fn render(&self, text: &str) -> Result<String> {
        self.fill(text, false)
    }

    /// A URL path with its `${...}` filled in, each value encoded as a
    /// path segment (a RabbitMQ vhost `/` is `%2F`).
    pub fn render_path(&self, text: &str) -> Result<String> {
        self.fill(text, true)
    }

    /// Every text of a JSON value filled in.
    pub fn render_value(&self, value: &Value) -> Result<Value> {
        Ok(match value {
            Value::String(s) if s.starts_with("${num:") && s.ends_with('}') && s.matches("${").count() == 1 => {
                let text = self.render(s)?;
                text.parse::<i64>()
                    .map(Value::from)
                    .or_else(|_| text.parse::<f64>().map(Value::from))
                    .unwrap_or(Value::String(text))
            }
            Value::String(s) => Value::String(self.render(s)?),
            Value::Array(a) => Value::Array(a.iter().map(|v| self.render_value(v)).collect::<Result<_>>()?),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, v)| Ok((k.clone(), self.render_value(v)?))).collect::<Result<_>>()?)
            }
            other => other.clone(),
        })
    }
}

pub(crate) fn path_encode(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':' | b'@' | b'$' | b'!' | b'*' | b'+' | b',' | b';' | b'=') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A call before its credential is added.
#[derive(Clone, Debug)]
pub struct Call {
    /// `get` or `post`.
    pub method: String,
    pub url: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl Call {
    pub fn get(url: impl Into<String>) -> Self {
        Self { method: "get".into(), url: url.into(), query: Vec::new(), headers: Vec::new(), body: None }
    }

    pub fn json(mut self, body: &Value) -> Self {
        self.method = "post".into();
        self.headers.push(("Content-Type".into(), "application/json".into()));
        self.body = Some(body.to_string().into_bytes());
        self
    }
}

/// An answer.
pub struct Answer {
    pub status: u16,
    pub link: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// `url` with its scheme, host and port made `redirect`'s (tests).
pub(crate) fn redirected(url: &str, redirect: &Option<String>) -> String {
    let Some(to) = redirect else {
        return url.to_string();
    };
    match url::Url::parse(url) {
        Ok(u) => {
            let rest = match u.query() {
                Some(q) => format!("{}?{q}", u.path()),
                None => u.path().to_string(),
            };
            format!("{}{rest}", to.trim_end_matches('/'))
        }
        Err(_) => url.to_string(),
    }
}

/// A connection's settings.
#[derive(Clone)]
pub struct RestConfig {
    pub connector: &'static Connector,
    pub values: HashMap<String, String>,
    pub max_rows: usize,
    pub refresh_minutes: u64,
    pub days: i64,
    pub cache_root: PathBuf,
}

impl std::fmt::Debug for RestConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestConfig").field("connector", &self.connector.id).finish_non_exhaustive()
    }
}

fn number(read: &impl Fn(&str) -> Result<Option<String>>, var: &str, default: u64) -> Result<u64> {
    match read(var)? {
        None => Ok(default),
        Some(v) => v
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| DriverError::Config(format!("{var} must be a positive whole number, not {v}"))),
    }
}

impl RestConfig {
    pub fn from_env_source(id: &str, driver: &DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let connector = connector(id).ok_or_else(|| DriverError::Config(format!("{id} is no REST connector")))?;
        let read = reader_of(driver, env);
        let mut values = HashMap::new();
        for s in &connector.settings {
            let var = env_var(id, &s.key);
            match read(&var)?.or_else(|| s.default.clone()) {
                Some(v) => {
                    values.insert(s.key.clone(), v);
                }
                None if s.optional => {
                    values.insert(s.key.clone(), String::new());
                }
                None => return Err(DriverError::Config(format!("{} needs {var} ({})", connector.title, s.title))),
            }
        }
        Ok(Self {
            connector,
            values,
            max_rows: number(&read, &env_var(id, "max_rows"), 100_000)? as usize,
            refresh_minutes: number(&read, &env_var(id, "refresh_minutes"), 60)?,
            days: number(&read, &env_var(id, "days"), 30)? as i64,
            cache_root: crate::api::cache_root(env).join("rest"),
        })
    }

    /// What names a kept (rotated) refresh token: the client and the token
    /// configured, nothing else, so another rows limit keeps it.
    fn refresh_key(&self) -> String {
        let vars = Vars::new(self.values.clone(), self.days, self.max_rows);
        let client = match &self.connector.auth {
            catalog::AuthSpec::OauthRefresh { client_id, .. } => vars.render(client_id).unwrap_or_default(),
            _ => String::new(),
        };
        format!("refresh\0{}\0{client}", self.connector.id)
    }

    /// The settings' values that are not secret, and a hash of the others.
    fn identity(&self) -> String {
        let mut open = Vec::new();
        let mut secret = String::new();
        for s in &self.connector.settings {
            let v = self.values.get(&s.key).cloned().unwrap_or_default();
            if s.secret {
                secret.push_str(&v);
                secret.push('\0');
            } else {
                open.push(format!("{}={v}", s.key));
            }
        }
        format!("rest\0{}\0{}\0{}\0{}", self.connector.id, open.join("\0"), self.max_rows, sha_hex(secret.as_bytes()))
    }
}

/// A REST connector's tables, for [`super::FilesDriver`].
pub struct RestRemote {
    pub config: RestConfig,
    pub http: reqwest::Client,
    auth: Auth,
    pub(crate) redirect: Option<String>,
    /// The largest answer read, in bytes.
    pub max_body: usize,
}

/// What a listed file stands for.
#[derive(serde::Serialize, serde::Deserialize)]
struct Handle {
    table: usize,
    #[serde(default)]
    item: Option<String>,
}

/// Whether an error is an answer that refuses one table (403, 404), not
/// the connection.
fn refused(error: &DriverError) -> bool {
    let text = error.to_string();
    text.contains("(403)") || text.contains("(404)")
}

/// A record as columns: nested objects joined by `_` (three levels), lists
/// and deeper objects as JSON text.
pub fn flatten(record: &Value) -> Map<String, Value> {
    fn walk(prefix: &str, value: &Value, depth: usize, out: &mut Map<String, Value>) {
        match value {
            Value::Object(o) if depth < 3 && !o.is_empty() => {
                for (k, v) in o {
                    let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}_{k}") };
                    walk(&key, v, depth + 1, out);
                }
            }
            Value::Object(_) | Value::Array(_) => {
                out.insert(prefix.to_string(), Value::String(value.to_string()));
            }
            other => {
                out.insert(prefix.to_string(), other.clone());
            }
        }
    }
    let mut out = Map::new();
    match record {
        Value::Object(_) => walk("", record, 0, &mut out),
        other => {
            out.insert("value".into(), other.clone());
        }
    }
    out
}

/// The records of a page: what `pointer` points at (a list, or one
/// record), none when nothing is there.
pub fn records_at(doc: &Value, pointer: &str) -> Vec<Value> {
    if let Some(parent) = pointer.strip_suffix("/*") {
        return match doc.pointer(parent) {
            Some(Value::Object(o)) => o
                .iter()
                .map(|(k, v)| match v {
                    Value::Object(fields) => {
                        let mut row = fields.clone();
                        row.entry("_key").or_insert_with(|| Value::String(k.clone()));
                        Value::Object(row)
                    }
                    other => serde_json::json!({"_key": k, "value": other}),
                })
                .collect(),
            Some(Value::Array(a)) => a.clone(),
            _ => Vec::new(),
        };
    }
    match doc.pointer(pointer) {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(one) => vec![one.clone()],
    }
}

/// The `rel="next"` URL of a `Link` header.
pub fn next_link(header: &str) -> Option<String> {
    header.split(',').find_map(|part| {
        let (url, params) = part.split_once(';')?;
        params
            .split(';')
            .any(|p| {
                let p = p.trim().replace(' ', "");
                p == "rel=\"next\"" || p == "rel=next"
            })
            .then(|| url.trim().trim_start_matches('<').trim_end_matches('>').to_string())
    })
}

fn cursor_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Whether a `more` flag says there is another page (true without one).
fn says_more(doc: &Value, more: &Option<String>) -> bool {
    match more {
        None => true,
        Some(p) => match doc.pointer(p) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Null) | None => false,
            Some(Value::String(s)) => !s.is_empty() && s != "false",
            Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f > 0.0),
            Some(_) => true,
        },
    }
}

impl RestRemote {
    pub fn new(config: RestConfig) -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(120)).build().unwrap_or_default();
        let rotated = config.cache_root.join(format!("{}-{}.refresh", config.connector.id, &sha_hex(config.refresh_key().as_bytes())[..16]));
        let auth = Auth::new(&config.connector.auth, config.connector.title.as_str(), http.clone(), rotated);
        Self { config, http, auth, redirect: None, max_body: MAX_BODY }
    }

    /// Tests: every call goes to `endpoint` instead (path and query kept).
    pub fn with_redirect(mut self, endpoint: &str) -> Self {
        self.redirect = Some(endpoint.to_string());
        self.auth.redirect = Some(endpoint.to_string());
        self
    }

    pub fn label(&self) -> &'static str {
        self.config.connector.title.as_str()
    }

    pub fn error(&self, message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: self.config.connector.id.clone(), message: format!("{}: {message}", self.label()) }
    }

    pub fn vars(&self) -> Vars {
        Vars::new(self.config.values.clone(), self.config.days, self.config.max_rows)
    }

    /// Sends `call` with the credential: an answer that asks to slow down
    /// (429, 503) is asked again after a wait, a 401 once with a new token.
    pub async fn send(&self, call: &Call, vars: &Vars, what: &str) -> Result<Answer> {
        let mut renewed = false;
        let mut fresh = false;
        let mut attempt = 0u32;
        loop {
            let mut c = call.clone();
            self.auth.apply(&mut c, vars, fresh).await?;
            // Only the turn right after a 401 asks for a new token.
            fresh = false;
            let method = if c.method == "post" { reqwest::Method::POST } else { reqwest::Method::GET };
            let mut request = self.http.request(method, redirected(&c.url, &self.redirect));
            if !c.query.is_empty() {
                request = request.query(&c.query);
            }
            for (k, v) in &c.headers {
                request = request.header(k.as_str(), v.as_str());
            }
            if let Some(body) = c.body.clone() {
                request = request.body(body);
            }
            let response = request.send().await.map_err(|e| self.error(format!("{what}: {}", e.without_url())))?;
            let status = response.status().as_u16();
            if (status == 429 || status == 503) && attempt < 5 {
                let wait = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(1 << attempt)
                    .min(60);
                attempt += 1;
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
            if status == 401 && !renewed && self.auth.renews() {
                renewed = true;
                fresh = true;
                continue;
            }
            let link = response.headers().get("link").and_then(|v| v.to_str().ok()).map(str::to_string);
            let headers: Vec<(String, String)> = response
                .headers()
                .iter()
                .filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), v.to_string())))
                .collect();
            let mut response = response;
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|e| self.error(format!("{what}: {}", e.without_url())))? {
                if body.len() + chunk.len() > self.max_body {
                    return Err(self.error(format!("{what}: the answer is larger than {} MiB", self.max_body / (1024 * 1024))));
                }
                body.extend_from_slice(&chunk);
            }
            if !(200..300).contains(&status) {
                let text = String::from_utf8_lossy(&body);
                return Err(self.error(format!("{what} ({status}) {}", crate::api::http::error_message(&text))));
            }
            if let Some(success) = &self.config.connector.success {
                let doc: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                if doc.pointer(&success.pointer) != Some(&success.equals) {
                    if attempt < 5 && doc.pointer(&success.pointer).is_some_and(|c| success.retry.contains(c)) {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                        continue;
                    }
                    let code = doc.pointer(&success.pointer).map(|v| v.to_string()).unwrap_or_else(|| "no code".into());
                    let message = success.message.as_deref().and_then(|p| doc.pointer(p)).and_then(Value::as_str).unwrap_or_default();
                    return Err(self.error(format!("{what} ({code}) {message}")));
                }
            }
            return Ok(Answer { status, link, headers, body });
        }
    }

    /// The API's root: what the login gave, else the catalog's.
    async fn base(&self, vars: &Vars) -> Result<String> {
        match self.auth.base(vars, false).await? {
            Some(b) => Ok(b),
            None => Ok(vars.render(&self.config.connector.base)?.trim_end_matches('/').to_string()),
        }
    }

    /// The URL of a path: a full URL, or the base and the path.
    async fn url(&self, path: &str, vars: &Vars) -> Result<String> {
        // A path that is one value (a URL a parent gave, a setting) is not encoded.
        let rendered = if path.starts_with("${") && path.ends_with('}') && path.matches("${").count() == 1 {
            vars.render(path)?
        } else {
            vars.render_path(path)?
        };
        if rendered.starts_with("http://") || rendered.starts_with("https://") {
            Ok(rendered)
        } else {
            Ok(format!("{}{rendered}", self.base(vars).await?))
        }
    }

    /// The tables a connection reads, with their item.
    fn tables(&self) -> Vec<(usize, Option<String>, String)> {
        let vars = self.vars();
        let mut out = Vec::new();
        for (i, t) in self.config.connector.tables.iter().enumerate() {
            if t.hidden {
                continue;
            }
            if let Some(need) = &t.needs {
                if vars.get(need).unwrap_or_default().trim().is_empty() {
                    continue;
                }
            }
            match &t.items {
                Some(setting) => {
                    for item in vars.get(setting).unwrap_or_default().split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if let Ok(name) = vars.with("item", item).render(&t.name) {
                            out.push((i, Some(item.to_string()), name));
                        }
                    }
                }
                None => out.push((i, None, t.name.clone())),
            }
        }
        out
    }

    fn paging(&self, table: &Table) -> Paging {
        table.pagination.clone().or_else(|| self.config.connector.pagination.clone()).unwrap_or(Paging::None)
    }

    async fn call_of(&self, table: &Table, vars: &Vars, paging: &Paging, cursor: Option<&str>, number: u64, first: bool) -> Result<Call> {
        let vars = match cursor {
            Some(c) => vars.with("cursor", c),
            None => vars.clone(),
        };
        let vars = vars.with("offset", &number.to_string()).with("page", &number.to_string());
        let mut call = Call::get(self.url(&table.path, &vars).await?);
        call.method = table.method.clone();
        for (k, v) in self.config.connector.headers.iter().chain(table.headers.iter()) {
            let v = vars.render(v)?;
            if !v.is_empty() {
                call.headers.push((k.clone(), v));
            }
        }
        for (k, v) in &table.query {
            let v = vars.render(v)?;
            if !v.is_empty() {
                call.query.push((k.clone(), v));
            }
        }
        match paging {
            Paging::Cursor { param, .. } => {
                if let Some(c) = cursor {
                    call.query.retain(|(k, _)| k != param);
                    call.query.push((param.clone(), c.to_string()));
                }
            }
            Paging::Page { param, size_param, size, .. } | Paging::Offset { param, size_param, size, .. } => {
                if !param.is_empty() {
                    call.query.push((param.clone(), number.to_string()));
                }
                if let Some(sp) = size_param {
                    call.query.push((sp.clone(), size.to_string()));
                }
            }
            _ => {}
        }
        let body = match paging {
            Paging::BodyCursor { next_body: Some(next), .. } if !first => Some(next.clone()),
            _ => table.body.clone(),
        };
        if let Some(body) = body {
            let omit = matches!(paging, Paging::BodyCursor { omit_first: true, .. });
            let body = fill_cursor(&body, cursor, omit);
            let body = vars.render_value(&body)?;
            call.headers.push(("Content-Type".into(), "application/json".into()));
            call.body = Some(body.to_string().into_bytes());
        } else if let Some(form) = &table.form {
            let fields: Vec<(String, String)> = form.iter().map(|(k, v)| Ok((k.clone(), vars.render(v)?))).collect::<Result<_>>()?;
            let text = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
            call.headers.push(("Content-Type".into(), "application/x-www-form-urlencoded".into()));
            call.body = Some(text.into_bytes());
        }
        Ok(call)
    }

    /// The records of a table (one call per page), `limit` at most.
    pub async fn fetch_records(&self, table: &Table, vars: &Vars, limit: usize) -> Result<Vec<Value>> {
        let connector = self.config.connector;
        let paging = self.paging(table);
        let mut pointer = vars.render(&table.records.clone().or_else(|| connector.records.clone()).unwrap_or_default())?;
        let mut last_page: Option<u64> = None;
        let ndjson = table.format.as_deref() == Some("ndjson");
        let mut out = Vec::new();
        let (mut number, mut cursor, mut next_url): (u64, Option<String>, Option<String>) = match &paging {
            Paging::Page { start, .. } | Paging::Offset { start, .. } => (*start, None, None),
            _ => (0, None, None),
        };
        let mut first = true;
        for _ in 0..MAX_PAGES {
            let call = match next_url.take() {
                Some(u) => {
                    let mut c = Call::get(u);
                    for (k, v) in connector.headers.iter().chain(table.headers.iter()) {
                        let v = vars.render(v)?;
                        if !v.is_empty() {
                            c.headers.push((k.clone(), v));
                        }
                    }
                    c
                }
                None => self.call_of(table, vars, &paging, cursor.as_deref(), number, first).await?,
            };
            let answer = self.send(&call, vars, &table.name).await?;
            let (records, doc) = if ndjson {
                let text = String::from_utf8_lossy(&answer.body);
                let rows: Vec<Value> = text
                    .lines()
                    .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                    .filter(|v| v.is_object() && (pointer.is_empty() || v.pointer(&pointer).is_some()))
                    .collect();
                (rows, Value::Null)
            } else if answer.body.iter().all(u8::is_ascii_whitespace) {
                (Vec::new(), Value::Null)
            } else {
                let doc: Value = serde_json::from_slice(&answer.body).map_err(|_| self.error(format!("{}: the answer is not JSON", table.name)))?;
                (records_at(&doc, &pointer), doc)
            };
            let n = records.len();
            // The same page again (an API that repeats its last page): the end.
            let digest = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                Value::Array(records.clone()).to_string().hash(&mut h);
                h.finish()
            };
            if n > 0 && last_page == Some(digest) {
                break;
            }
            last_page = Some(digest);
            out.extend(records.into_iter().take(limit.saturating_sub(out.len())));
            if out.len() >= limit {
                break;
            }
            let previous = cursor.clone();
            match &paging {
                Paging::None => break,
                Paging::NextUrl { from } => match doc.pointer(from).and_then(Value::as_str).filter(|u| !u.is_empty() && n > 0) {
                    Some(u) => next_url = Some(self.absolute(u, vars).await?),
                    None => break,
                },
                Paging::LinkHeader => match answer.link.as_deref().and_then(next_link).filter(|_| n > 0) {
                    Some(u) => next_url = Some(self.absolute(&u, vars).await?),
                    None => break,
                },
                Paging::Cursor { from, more, .. } => {
                    cursor = cursor_text(doc.pointer(from));
                    if cursor.is_none() || cursor == previous || !says_more(&doc, more) || n == 0 {
                        break;
                    }
                }
                Paging::BodyCursor { from, more, next_from, next_records, .. } => {
                    let at = if first { from } else { next_from.as_ref().unwrap_or(from) };
                    cursor = cursor_text(doc.pointer(at));
                    if cursor.is_none() || cursor == previous || !says_more(&doc, more) || n == 0 {
                        break;
                    }
                    if let Some(r) = next_records {
                        pointer = r.clone();
                    }
                }
                Paging::Page { size_param, size, more, .. } => {
                    if n == 0 || !says_more(&doc, more) || (size_param.is_some() && (n as u64) < *size) {
                        break;
                    }
                    number += 1;
                }
                Paging::Offset { size_param, size, more, .. } => {
                    if n == 0 || !says_more(&doc, more) || (size_param.is_some() && (n as u64) < *size) {
                        break;
                    }
                    number += n as u64;
                }
            }
            first = false;
            if connector.pause_ms > 0 {
                tokio::time::sleep(Duration::from_millis(connector.pause_ms)).await;
            }
        }
        Ok(out)
    }

    /// A next-page URL as a full URL (a path is under the base's host).
    async fn absolute(&self, next: &str, vars: &Vars) -> Result<String> {
        if next.starts_with("http://") || next.starts_with("https://") {
            return Ok(next.to_string());
        }
        let base = self.base(vars).await?;
        let parsed = url::Url::parse(&base).map_err(|e| self.error(format!("{base}: {e}")))?;
        parsed.join(next).map(|u| u.to_string()).map_err(|e| self.error(format!("{next}: {e}")))
    }

    /// A table's records with the parent each was read for (one call, or
    /// one per parent record, the parents read the same way).
    fn collect<'a>(
        &'a self,
        table: &'a Table,
        vars: &'a Vars,
        limit: usize,
        depth: usize,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<(Option<String>, Value)>>> + Send + 'a>> {
        Box::pin(async move {
            let Some(each) = &table.each else {
                return Ok(self.fetch_records(table, vars, limit).await?.into_iter().map(|r| (None, r)).collect());
            };
            if depth > 3 {
                return Err(self.error(format!("{}: parents nested too deep", table.name)));
            }
            let max = each.max.unwrap_or(MAX_PARENTS);
            let parents: Vec<String> = match (&each.setting, &each.table, &each.field) {
                (Some(s), _, _) => {
                    vars.get(s).unwrap_or_default().split(',').map(str::trim).filter(|v| !v.is_empty()).map(str::to_string).collect()
                }
                (None, Some(parent), Some(field)) => {
                    let parent = self
                        .config
                        .connector
                        .tables
                        .iter()
                        .find(|t| &t.name == parent)
                        .ok_or_else(|| self.error(format!("{}: no table {parent}", table.name)))?;
                    self.collect(parent, vars, max, depth + 1)
                        .await?
                        .iter()
                        .filter_map(|(_, r)| cursor_text(r.pointer(field)))
                        .collect()
                }
                _ => Vec::new(),
            };
            let mut out = Vec::new();
            for p in parents.into_iter().take(max) {
                if out.len() >= limit {
                    break;
                }
                match self.fetch_records(table, &vars.with("each", &p), limit - out.len()).await {
                    Ok(records) => out.extend(records.into_iter().map(|r| (Some(p.clone()), r))),
                    Err(e) if refused(&e) || e.to_string().contains("(400)") => {
                        log::warn!("{}: {} of {p}: {e}", self.label(), table.name)
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(out)
        })
    }

    /// A table's rows as columns; `_parent` is the parent's id.
    pub async fn rows(&self, table: &Table, vars: &Vars) -> Result<Vec<Map<String, Value>>> {
        Ok(self
            .collect(table, vars, self.config.max_rows, 0)
            .await?
            .iter()
            .map(|(parent, r)| {
                let mut row = flatten(r);
                if let Some(p) = parent {
                    row.insert("_parent".into(), Value::String(p.clone()));
                }
                row
            })
            .collect())
    }

    /// Logs in (or reads the first page) so a wrong setting fails the
    /// connection's test.
    pub async fn check(&self) -> Result<()> {
        let vars = self.vars();
        if self.auth.renews() {
            self.auth.base(&vars, true).await?;
            return Ok(());
        }
        if let Some((i, item, _)) = self.tables().into_iter().find(|(i, _, _)| self.config.connector.tables[*i].each.is_none()) {
            let table = &self.config.connector.tables[i];
            let vars = match &item {
                Some(it) => vars.with("item", it),
                None => vars,
            };
            let paging = self.paging(table);
            let start = match &paging {
                Paging::Page { start, .. } | Paging::Offset { start, .. } => *start,
                _ => 0,
            };
            let call = self.call_of(table, &vars, &paging, None, start, true).await?;
            match self.send(&call, &vars, &table.name).await {
                Ok(_) => {}
                Err(e) if refused(&e) && !e.to_string().contains("(401)") => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// `body` with `"${cursor}"` made the cursor, or null (or left out) on the
/// first call.
fn fill_cursor(body: &Value, cursor: Option<&str>, omit: bool) -> Value {
    match body {
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, v) in o {
                if v.as_str() == Some("${cursor}") {
                    match cursor {
                        Some(c) => {
                            out.insert(k.clone(), Value::String(c.to_string()));
                        }
                        None if omit => {}
                        None => {
                            out.insert(k.clone(), Value::Null);
                        }
                    }
                } else {
                    out.insert(k.clone(), fill_cursor(v, cursor, omit));
                }
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|v| fill_cursor(v, cursor, omit)).collect()),
        Value::String(s) if s.contains("${cursor}") && cursor.is_none() => Value::String(s.replace("${cursor}", "")),
        other => other.clone(),
    }
}

/// Rows as NDJSON.
pub fn ndjson(rows: &[Map<String, Value>]) -> Vec<u8> {
    let mut out = String::new();
    for r in rows {
        out.push_str(&Value::Object(r.clone()).to_string());
        out.push('\n');
    }
    out.into_bytes()
}

#[async_trait]
impl Remote for RestRemote {
    fn label(&self) -> &'static str {
        RestRemote::label(self)
    }

    fn identity(&self) -> String {
        self.config.identity()
    }

    async fn list(&self) -> Result<Vec<RemoteFile>> {
        match special::check(self).await {
            Some(checked) => checked?,
            None => self.check().await?,
        }
        let period = {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            (now / (self.config.refresh_minutes.max(1) * 60)).to_string()
        };
        Ok(self
            .tables()
            .into_iter()
            .map(|(table, item, name)| RemoteFile {
                path: format!("{}.ndjson", table_name(&name)),
                size: None,
                modified: Some(period.clone()),
                handle: serde_json::to_string(&Handle { table, item }).unwrap_or_default(),
            })
            .collect())
    }

    async fn download(&self, file: &RemoteFile) -> Result<Vec<u8>> {
        let handle: Handle = serde_json::from_str(&file.handle).map_err(|_| self.error(format!("{}: not a table", file.path)))?;
        let table = self
            .config
            .connector
            .tables
            .get(handle.table)
            .ok_or_else(|| self.error(format!("{}: not a table", file.path)))?;
        let vars = match &handle.item {
            Some(item) => self.vars().with("item", item),
            None => self.vars(),
        };
        let rows = match special::rows(self, table, &vars).await {
            Some(rows) => rows,
            None => self.rows(table, &vars).await,
        };
        match rows {
            Ok(rows) => Ok(ndjson(&rows)),
            Err(e) if refused(&e) && !e.to_string().contains("(401)") => {
                log::warn!("{}: {} is not read: {e}", self.label(), table.name);
                Ok(Vec::new())
            }
            Err(e) => Err(e),
        }
    }
}
