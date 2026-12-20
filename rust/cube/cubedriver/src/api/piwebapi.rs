//! AVEVA PI through PI Web API (`CUBEJS_DB_TYPE=piwebapi`): the tags of a PI
//! Data Archive and their values, as tables of the `pi` schema.
//!
//! | Table | Columns |
//! |---|---|
//! | `points` | tag, web_id, path, descriptor, point_class, point_type, engineering_units, step, future, data_server |
//! | `snapshot` | tag, timestamp, value, value_text, units, good, questionable, substituted, annotated |
//! | `recorded` | tag, timestamp, value, value_text, good, questionable, substituted, annotated |
//! | `interpolated` | tag, timestamp, value, value_text, good |
//!
//! Times are UTC. `value` is the number (a digital state's code, 1 or 0 for
//! a boolean); `value_text` the text of a string tag or a digital state's
//! name (`Shutdown`, `No Data`).
//!
//! The tags are those the name filters of `CUBEJS_DB_PI_TAGS` match
//! (`SINUSOID, BA:*.1`; every tag by default), [`MAX_POINTS`] at most. The
//! first refresh reads the last `CUBEJS_DB_PI_DAYS` days (7); later ones each
//! tag from its newest stored value: `recorded` [`RECORDED_PAGE`] values a
//! call, `interpolated` [`INTERPOLATED_PAGE`] intervals a call. Refreshed
//! every 15 minutes.
//!
//! # Configuration
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_PI_URL` | | `https://host/piwebapi` |
//! | `CUBEJS_DB_PI_AUTH` | `basic` with a user, else `bearer` with a token | `basic`, `bearer` or `kerberos` |
//! | `CUBEJS_DB_USER`, `CUBEJS_DB_PASS` | | basic: `DOMAIN\user` and password |
//! | `CUBEJS_DB_PI_TOKEN` | | bearer: the access token |
//! | `CUBEJS_DB_PI_KEYTAB` | | kerberos: a keytab on the server's machine |
//! | `CUBEJS_DB_PI_DATA_SERVER` | the first | the Data Archive's name |
//! | `CUBEJS_DB_PI_TAGS` | `*` | tag names or name filters, comma-separated |
//! | `CUBEJS_DB_PI_DAYS` | `7` | days read the first time (1 to 3650) |
//! | `CUBEJS_DB_PI_INTERVAL` | `1h` | the interpolation interval (`30s`, `15m`, `1h`, `1d`) |
//! | `CUBEJS_DB_PI_VERIFY_TLS` | `true` | `false` accepts a self-signed certificate |
//!
//! Kerberos runs each call with `curl --negotiate` (the machine's curl must
//! have GSS-API), with the keytab as the client keytab
//! (`KRB5_CLIENT_KTNAME`) and the realm of the system's `krb5.conf`: the
//! keytab's first principal logs in.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::http::{ApiHttp, Auth, HttpPolicy};
use super::{cache_root, connection_cache_dir, ApiSource, TableStore};
use crate::config::{data_sources, env_key, DriverConfig, EnvSource};
use crate::error::{DriverError, Result};

/// Tags read at most.
pub const MAX_POINTS: usize = 500;
/// Points asked for per call when listing.
pub const POINTS_PAGE: usize = 1000;
/// Recorded values asked for per call.
pub const RECORDED_PAGE: usize = 10_000;
/// Interpolated intervals asked for per call.
pub const INTERPOLATED_PAGE: i64 = 5_000;
/// Snapshot values asked for per call (one `webId` parameter each).
pub const SNAPSHOT_BATCH: usize = 100;
/// Rows held before they are stored.
pub const FLUSH_ROWS: usize = 200_000;
pub const DEFAULT_DAYS: u32 = 7;
pub const MAX_DAYS: u32 = 3650;
pub const DEFAULT_INTERVAL: &str = "1h";
pub const REFRESH_TTL: Duration = Duration::from_secs(15 * 60);
/// Seconds a Kerberos call (curl) may take.
const CURL_TIMEOUT_S: u64 = 120;

const POLICY: HttpPolicy = HttpPolicy::new("PI Web API", "piwebapi").body_error(pi_errors);

const TABLES: &[&str] = &["points", "snapshot", "recorded", "interpolated"];

const POINT_COLUMNS: &[(&str, &str)] = &[
    ("tag", "VARCHAR"),
    ("web_id", "VARCHAR"),
    ("path", "VARCHAR"),
    ("descriptor", "VARCHAR"),
    ("point_class", "VARCHAR"),
    ("point_type", "VARCHAR"),
    ("engineering_units", "VARCHAR"),
    ("step", "BOOLEAN"),
    ("future", "BOOLEAN"),
    ("data_server", "VARCHAR"),
];
const SNAPSHOT_COLUMNS: &[(&str, &str)] = &[
    ("tag", "VARCHAR"),
    ("timestamp", "TIMESTAMP"),
    ("value", "DOUBLE"),
    ("value_text", "VARCHAR"),
    ("units", "VARCHAR"),
    ("good", "BOOLEAN"),
    ("questionable", "BOOLEAN"),
    ("substituted", "BOOLEAN"),
    ("annotated", "BOOLEAN"),
];
const RECORDED_COLUMNS: &[(&str, &str)] = &[
    ("tag", "VARCHAR"),
    ("timestamp", "TIMESTAMP"),
    ("value", "DOUBLE"),
    ("value_text", "VARCHAR"),
    ("good", "BOOLEAN"),
    ("questionable", "BOOLEAN"),
    ("substituted", "BOOLEAN"),
    ("annotated", "BOOLEAN"),
];
const INTERPOLATED_COLUMNS: &[(&str, &str)] = &[
    ("tag", "VARCHAR"),
    ("timestamp", "TIMESTAMP"),
    ("value", "DOUBLE"),
    ("value_text", "VARCHAR"),
    ("good", "BOOLEAN"),
];

/// PI Web API answers an error with `{"Errors": ["…"]}`.
fn pi_errors(body: &Value) -> Option<String> {
    let errors = body.get("Errors")?.as_array()?;
    let text: Vec<&str> = errors.iter().filter_map(Value::as_str).collect();
    (!text.is_empty()).then(|| text.join("; "))
}

/// How the connector logs in.
#[derive(Clone, PartialEq, Eq)]
pub enum PiAuth {
    Basic { user: String, password: String },
    Bearer(String),
    Kerberos { keytab: PathBuf },
}

impl std::fmt::Debug for PiAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PiAuth::Basic { user, .. } => write!(f, "Basic({user})"),
            PiAuth::Bearer(_) => f.write_str("Bearer(..)"),
            PiAuth::Kerberos { keytab } => write!(f, "Kerberos({})", keytab.display()),
        }
    }
}

/// Configuration of the `piwebapi` connector. `Debug` shows no secret.
#[derive(Clone)]
pub struct PiConfig {
    pub driver: DriverConfig,
    /// The API's base URL (`https://host/piwebapi`), without a trailing `/`.
    pub url: String,
    pub auth: PiAuth,
    /// The Data Archive; the first the API lists when `None`.
    pub data_server: Option<String>,
    /// Name filters.
    pub tags: Vec<String>,
    pub days: u32,
    /// As PI writes it (`1h`).
    pub interval: String,
    pub interval_s: i64,
    pub verify_tls: bool,
    /// Recorded values asked for per call ([`RECORDED_PAGE`]; tests page with less).
    pub recorded_page: usize,
    pub cache_dir: PathBuf,
}

impl std::fmt::Debug for PiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PiConfig")
            .field("url", &self.url)
            .field("auth", &self.auth)
            .field("data_server", &self.data_server)
            .field("tags", &self.tags)
            .field("days", &self.days)
            .field("interval", &self.interval)
            .field("verify_tls", &self.verify_tls)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

/// Seconds of a PI interval of one unit (`30s`, `15m`, `1h`, `1d`).
pub fn interval_seconds(text: &str) -> Option<i64> {
    let text = text.trim();
    let (number, unit) = text.split_at(text.find(|c: char| !c.is_ascii_digit())?);
    let n: i64 = number.parse().ok().filter(|n| *n > 0)?;
    let unit_s = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return None,
    };
    Some(n * unit_s)
}

impl PiConfig {
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let declared = data_sources(env);
        let ds = driver.data_source.data_source.clone();
        let pre_aggs = driver.data_source.pre_aggregations;
        let read = |origin: &str| -> Result<Option<String>> {
            let key = env_key(origin, &declared, Some(&ds), pre_aggs)?;
            Ok(env.get(&key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
        };
        let config = |m: &str| DriverError::Config(m.to_string());
        let url = read("CUBEJS_DB_PI_URL")?
            .ok_or_else(|| config("AVEVA PI needs CUBEJS_DB_PI_URL (https://host/piwebapi)"))?
            .trim_end_matches('/')
            .to_string();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(config("CUBEJS_DB_PI_URL must be the PI Web API's URL: https://host/piwebapi"));
        }
        let user = read("CUBEJS_DB_USER")?;
        let password = read("CUBEJS_DB_PASS")?;
        let token = read("CUBEJS_DB_PI_TOKEN")?;
        let keytab = read("CUBEJS_DB_PI_KEYTAB")?;
        let mode = read("CUBEJS_DB_PI_AUTH")?.map(|m| m.to_ascii_lowercase()).unwrap_or_else(|| {
            if user.is_some() {
                "basic".into()
            } else if token.is_some() {
                "bearer".into()
            } else if keytab.is_some() {
                "kerberos".into()
            } else {
                "basic".into()
            }
        });
        let auth = match mode.as_str() {
            "basic" => match (user, password) {
                (Some(user), Some(password)) => PiAuth::Basic { user, password },
                _ => return Err(config("AVEVA PI with basic authentication needs CUBEJS_DB_USER and CUBEJS_DB_PASS")),
            },
            "bearer" => PiAuth::Bearer(
                token.ok_or_else(|| config("AVEVA PI with bearer authentication needs CUBEJS_DB_PI_TOKEN"))?,
            ),
            "kerberos" => PiAuth::Kerberos {
                keytab: PathBuf::from(
                    keytab.ok_or_else(|| config("AVEVA PI with kerberos authentication needs CUBEJS_DB_PI_KEYTAB"))?,
                ),
            },
            other => {
                return Err(DriverError::Config(format!(
                    "CUBEJS_DB_PI_AUTH must be basic, bearer or kerberos, not {other}"
                )))
            }
        };
        let tags: Vec<String> = read("CUBEJS_DB_PI_TAGS")?
            .unwrap_or_else(|| "*".into())
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let days = match read("CUBEJS_DB_PI_DAYS")? {
            None => DEFAULT_DAYS,
            Some(v) => v.parse::<u32>().ok().filter(|d| (1..=MAX_DAYS).contains(d)).ok_or_else(|| {
                DriverError::Config(format!("CUBEJS_DB_PI_DAYS must be a whole number of days from 1 to {MAX_DAYS}, not {v}"))
            })?,
        };
        let interval = read("CUBEJS_DB_PI_INTERVAL")?.unwrap_or_else(|| DEFAULT_INTERVAL.into());
        let interval_s = interval_seconds(&interval).ok_or_else(|| {
            DriverError::Config(format!("CUBEJS_DB_PI_INTERVAL must be a number and a unit (30s, 15m, 1h, 1d), not {interval}"))
        })?;
        let verify_tls = !matches!(
            read("CUBEJS_DB_PI_VERIFY_TLS")?.map(|v| v.to_ascii_lowercase()).as_deref(),
            Some("false" | "0" | "no")
        );
        let data_server = read("CUBEJS_DB_PI_DATA_SERVER")?;
        let cache_dir = connection_cache_dir(
            &cache_root(env),
            &format!("piwebapi\0{url}\0{}\0{}", data_server.clone().unwrap_or_default(), fingerprint(&auth)),
        );
        Ok(Self {
            driver,
            url,
            auth,
            data_server,
            tags,
            days,
            interval,
            interval_s,
            verify_tls,
            recorded_page: RECORDED_PAGE,
            cache_dir,
        })
    }
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// What identifies the credential: the user or the keytab in clear, the
/// secrets as SHA-256.
fn fingerprint(auth: &PiAuth) -> String {
    match auth {
        PiAuth::Basic { user, password } => format!("basic:{user}:{}", sha256_hex(password)),
        PiAuth::Bearer(token) => format!("bearer:{}", sha256_hex(token)),
        PiAuth::Kerberos { keytab } => {
            let bytes = std::fs::read(keytab).unwrap_or_default();
            format!("kerberos:{}:{}", keytab.display(), sha256_hex(&String::from_utf8_lossy(&bytes)))
        }
    }
}

/// A PI time, in UTC, to the microsecond as it is stored: PI writes 100 ns
/// (seven decimals), and a newer-looking copy of a stored value would be
/// taken again.
pub fn timestamp(text: &str) -> Option<DateTime<Utc>> {
    let t = DateTime::parse_from_rfc3339(text.trim()).ok()?;
    DateTime::from_timestamp_micros(t.timestamp_micros())
}

fn stored(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%d %H:%M:%S%.6f").to_string()
}

/// A stored timestamp (as DuckDB writes one as text) back.
fn from_stored(text: &str) -> Option<DateTime<Utc>> {
    let t = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f").ok()?;
    Some(t.and_utc())
}

fn iso(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
}

/// A PI value as (number, text): a number as is; a boolean as 1 or 0; a
/// string as text; a digital state (`{"Name", "Value"}`) as its code and
/// name.
pub fn value_of(v: &Value) -> (Value, Value) {
    match v {
        Value::Number(n) => (json!(n.as_f64()), Value::Null),
        Value::Bool(b) => (json!(if *b { 1.0 } else { 0.0 }), json!(b.to_string())),
        Value::String(s) => (Value::Null, json!(s)),
        Value::Object(o) => (
            o.get("Value").and_then(Value::as_f64).map(|n| json!(n)).unwrap_or(Value::Null),
            o.get("Name").cloned().unwrap_or(Value::Null),
        ),
        _ => (Value::Null, Value::Null),
    }
}

fn flag(item: &Value, name: &str) -> Value {
    item.get(name).and_then(Value::as_bool).map(Value::Bool).unwrap_or(Value::Null)
}

/// One tag the filters matched.
#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub web_id: String,
    pub name: String,
    pub row: Vec<Value>,
}

/// PI Web API as an [`ApiSource`].
pub struct PiSource {
    config: PiConfig,
    http: ApiHttp,
    /// The points of this refresh (listed once, by the first table).
    points: tokio::sync::Mutex<Option<Vec<Point>>>,
    /// The Data Archive's WebId and name.
    server: Mutex<Option<(String, String)>>,
}

impl std::fmt::Debug for PiSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PiSource").field("config", &self.config).finish_non_exhaustive()
    }
}

impl PiSource {
    pub fn new(config: PiConfig) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .danger_accept_invalid_certs(!config.verify_tls)
            .build()
            .unwrap_or_default();
        let http = ApiHttp::with_client(POLICY, &config.cache_dir, client);
        Self { config, http, points: tokio::sync::Mutex::new(None), server: Mutex::new(None) }
    }

    pub fn pi_config(&self) -> &PiConfig {
        &self.config
    }

    /// `GET {url}{path}?query` → JSON, with the configured login.
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let url = format!("{}{path}", self.config.url);
        match &self.config.auth {
            PiAuth::Basic { user, password } => {
                let basic = format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
                );
                Ok(self.http.get_json(&url, query, Auth::Header("Authorization", &basic)).await?)
            }
            PiAuth::Bearer(token) => Ok(self.http.get_json(&url, query, Auth::Bearer(token)).await?),
            PiAuth::Kerberos { keytab } => {
                let full = url::Url::parse_with_params(&url, query)
                    .map_err(|e| DriverError::Config(format!("CUBEJS_DB_PI_URL: {e}")))?
                    .to_string();
                let (keytab, cache, verify) =
                    (keytab.clone(), self.config.cache_dir.join("krb5cc"), self.config.verify_tls);
                tokio::task::spawn_blocking(move || curl_negotiate(&full, &keytab, &cache, verify))
                    .await
                    .map_err(|e| DriverError::Query(format!("PI Web API: {e}")))?
            }
        }
    }

    /// The Data Archive: the configured one, else the first listed.
    async fn data_server(&self) -> Result<(String, String)> {
        if let Some(found) = self.server.lock().unwrap().clone() {
            return Ok(found);
        }
        let answer = self.get("/dataservers", &[("selectedFields", "Items.WebId;Items.Name")]).await?;
        let items = answer["Items"].as_array().cloned().unwrap_or_default();
        let pick = items.iter().find(|i| match &self.config.data_server {
            Some(name) => i["Name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)),
            None => true,
        });
        let found = match pick {
            Some(i) => (
                i["WebId"].as_str().unwrap_or_default().to_string(),
                i["Name"].as_str().unwrap_or_default().to_string(),
            ),
            None => {
                let names: Vec<&str> = items.iter().filter_map(|i| i["Name"].as_str()).collect();
                return Err(DriverError::Query(match &self.config.data_server {
                    Some(name) => format!("PI Web API has no Data Archive {name} (it has: {})", names.join(", ")),
                    None => "PI Web API lists no Data Archive".to_string(),
                }));
            }
        };
        *self.server.lock().unwrap() = Some(found.clone());
        Ok(found)
    }

    /// The tags the filters match, [`MAX_POINTS`] at most, each once.
    pub async fn points(&self) -> Result<Vec<Point>> {
        let mut cached = self.points.lock().await;
        if let Some(points) = cached.as_ref() {
            return Ok(points.clone());
        }
        let (server_id, server_name) = self.data_server().await?;
        let mut out: Vec<Point> = Vec::new();
        let page = POINTS_PAGE.to_string();
        'filters: for filter in &self.config.tags {
            let mut start = 0usize;
            loop {
                let start_text = start.to_string();
                let answer = self
                    .get(
                        &format!("/dataservers/{server_id}/points"),
                        &[
                            ("nameFilter", filter.as_str()),
                            ("startIndex", start_text.as_str()),
                            ("maxCount", page.as_str()),
                            (
                                "selectedFields",
                                "Items.WebId;Items.Name;Items.Path;Items.Descriptor;Items.PointClass;\
                                 Items.PointType;Items.EngineeringUnits;Items.Step;Items.Future",
                            ),
                        ],
                    )
                    .await?;
                let items = answer["Items"].as_array().cloned().unwrap_or_default();
                for i in &items {
                    let (Some(web_id), Some(name)) = (i["WebId"].as_str(), i["Name"].as_str()) else { continue };
                    if out.iter().any(|p| p.web_id == web_id) {
                        continue;
                    }
                    if out.len() >= MAX_POINTS {
                        break 'filters;
                    }
                    let text = |k: &str| i.get(k).and_then(Value::as_str).map(|s| json!(s)).unwrap_or(Value::Null);
                    out.push(Point {
                        web_id: web_id.to_string(),
                        name: name.to_string(),
                        row: vec![
                            json!(name),
                            json!(web_id),
                            text("Path"),
                            text("Descriptor"),
                            text("PointClass"),
                            text("PointType"),
                            text("EngineeringUnits"),
                            flag(i, "Step"),
                            flag(i, "Future"),
                            json!(server_name),
                        ],
                    });
                }
                start += items.len();
                if items.len() < POINTS_PAGE {
                    break;
                }
            }
        }
        *cached = Some(out.clone());
        Ok(out)
    }

    async fn fetch_snapshot(&self, store: &TableStore) -> Result<()> {
        let points = self.points().await?;
        let mut rows = Vec::new();
        for batch in points.chunks(SNAPSHOT_BATCH) {
            let mut query: Vec<(&str, &str)> = batch.iter().map(|p| ("webId", p.web_id.as_str())).collect();
            query.push((
                "selectedFields",
                "Items.WebId;Items.Value.Timestamp;Items.Value.Value;Items.Value.UnitsAbbreviation;\
                 Items.Value.Good;Items.Value.Questionable;Items.Value.Substituted;Items.Value.Annotated",
            ));
            let answer = self.get("/streamsets/value", &query).await?;
            for item in answer["Items"].as_array().cloned().unwrap_or_default() {
                let Some(point) = batch.iter().find(|p| Some(p.web_id.as_str()) == item["WebId"].as_str()) else {
                    continue;
                };
                let v = &item["Value"];
                let (value, text) = value_of(&v["Value"]);
                rows.push(vec![
                    json!(point.name),
                    v["Timestamp"].as_str().and_then(timestamp).map(|t| json!(stored(t))).unwrap_or(Value::Null),
                    value,
                    text,
                    v.get("UnitsAbbreviation").and_then(Value::as_str).filter(|u| !u.is_empty()).map(|u| json!(u)).unwrap_or(Value::Null),
                    flag(v, "Good"),
                    flag(v, "Questionable"),
                    flag(v, "Substituted"),
                    flag(v, "Annotated"),
                ]);
            }
        }
        store.write("snapshot", SNAPSHOT_COLUMNS, rows).await
    }

    /// Where a tag's history starts: after its newest stored value, else
    /// `days` back.
    fn resume(&self, newest: Option<&String>) -> DateTime<Utc> {
        newest
            .and_then(|t| from_stored(t))
            .unwrap_or_else(|| Utc::now() - chrono::Duration::days(i64::from(self.config.days)))
    }

    async fn fetch_recorded(&self, store: &TableStore) -> Result<()> {
        let points = self.points().await?;
        let newest = store.max_text_by("recorded", "timestamp", "tag").await?;
        let page = self.config.recorded_page.to_string();
        let mut rows: Vec<Vec<Value>> = Vec::new();
        for point in &points {
            // The newest value stored or taken: a page starts at the last
            // value of the one before (the start is inclusive), which is
            // skipped, as is a value of before.
            let mut seen = newest.get(&point.name).and_then(|t| from_stored(t));
            let mut start = self.resume(newest.get(&point.name));
            loop {
                let start_text = iso(start);
                let answer = self
                    .get(
                        &format!("/streams/{}/recorded", point.web_id),
                        &[
                            ("startTime", start_text.as_str()),
                            ("endTime", "*"),
                            ("maxCount", page.as_str()),
                            (
                                "selectedFields",
                                "Items.Timestamp;Items.Value;Items.Good;Items.Questionable;Items.Substituted;Items.Annotated",
                            ),
                        ],
                    )
                    .await?;
                let items = answer["Items"].as_array().cloned().unwrap_or_default();
                let mut last = None;
                for item in &items {
                    let Some(t) = item["Timestamp"].as_str().and_then(timestamp) else { continue };
                    last = Some(t);
                    if seen.is_some_and(|a| t <= a) {
                        continue;
                    }
                    seen = Some(t);
                    let (value, text) = value_of(&item["Value"]);
                    rows.push(vec![
                        json!(point.name),
                        json!(stored(t)),
                        value,
                        text,
                        flag(item, "Good"),
                        flag(item, "Questionable"),
                        flag(item, "Substituted"),
                        flag(item, "Annotated"),
                    ]);
                }
                if rows.len() >= FLUSH_ROWS {
                    store.merge_by_keys("recorded", &["tag", "timestamp"], RECORDED_COLUMNS, std::mem::take(&mut rows)).await?;
                }
                // A full page goes on from its last value; one that would
                // start where it started (as many values at one time as a
                // page holds) stops.
                match last {
                    Some(t) if items.len() >= self.config.recorded_page && t > start => start = t,
                    _ => break,
                }
            }
        }
        if !rows.is_empty() || !store.has("recorded") {
            store.merge_by_keys("recorded", &["tag", "timestamp"], RECORDED_COLUMNS, rows).await?;
        }
        Ok(())
    }

    async fn fetch_interpolated(&self, store: &TableStore) -> Result<()> {
        let points = self.points().await?;
        let newest = store.max_text_by("interpolated", "timestamp", "tag").await?;
        let step = self.config.interval_s;
        let now = Utc::now();
        let mut rows: Vec<Vec<Value>> = Vec::new();
        for point in &points {
            let mut from = match newest.get(&point.name).and_then(|t| from_stored(t)) {
                Some(t) => t + chrono::Duration::seconds(step),
                None => {
                    // Aligned to the interval, so later refreshes land on the same grid.
                    let back = (now - chrono::Duration::days(i64::from(self.config.days))).timestamp();
                    DateTime::from_timestamp(back - back.rem_euclid(step), 0).unwrap_or(now)
                }
            };
            while from <= now {
                let to = (from + chrono::Duration::seconds(step * (INTERPOLATED_PAGE - 1))).min(now);
                let (from_text, to_text) = (iso(from), iso(to));
                let answer = self
                    .get(
                        &format!("/streams/{}/interpolated", point.web_id),
                        &[
                            ("startTime", from_text.as_str()),
                            ("endTime", to_text.as_str()),
                            ("interval", self.config.interval.as_str()),
                            ("selectedFields", "Items.Timestamp;Items.Value;Items.Good"),
                        ],
                    )
                    .await?;
                for item in answer["Items"].as_array().cloned().unwrap_or_default() {
                    let Some(t) = item["Timestamp"].as_str().and_then(timestamp) else { continue };
                    let (value, text) = value_of(&item["Value"]);
                    rows.push(vec![json!(point.name), json!(stored(t)), value, text, flag(&item, "Good")]);
                }
                if rows.len() >= FLUSH_ROWS {
                    store
                        .merge_by_keys("interpolated", &["tag", "timestamp"], INTERPOLATED_COLUMNS, std::mem::take(&mut rows))
                        .await?;
                }
                from = to + chrono::Duration::seconds(step);
            }
        }
        if !rows.is_empty() || !store.has("interpolated") {
            store.merge_by_keys("interpolated", &["tag", "timestamp"], INTERPOLATED_COLUMNS, rows).await?;
        }
        Ok(())
    }
}

/// The curl command line of a Kerberos call (the URL last).
pub fn curl_args(url: &str, verify_tls: bool) -> Vec<String> {
    let mut args: Vec<String> = [
        "--silent",
        "--show-error",
        "--negotiate",
        "--user",
        ":",
        "--max-time",
        &CURL_TIMEOUT_S.to_string(),
        "--header",
        "Accept: application/json",
        "--write-out",
        "\n%{http_code}",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if !verify_tls {
        args.push("--insecure".into());
    }
    args.push(url.to_string());
    args
}

/// The status and JSON of curl's output (`body` then the status alone on
/// the last line).
pub fn curl_answer(output: &str) -> Result<Value> {
    let (body, status) = output.rsplit_once('\n').unwrap_or(("", output));
    let status: u16 = status.trim().parse().unwrap_or(0);
    let json: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        return Ok(json);
    }
    let detail = pi_errors(&json).unwrap_or_else(|| body.chars().take(300).collect());
    Err(DriverError::Query(format!("PI Web API ({status}): {detail}")))
}

fn curl_negotiate(url: &str, keytab: &Path, cache: &Path, verify_tls: bool) -> Result<Value> {
    if let Some(dir) = cache.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let output = std::process::Command::new("curl")
        .args(curl_args(url, verify_tls))
        .env("KRB5_CLIENT_KTNAME", keytab)
        .env("KRB5CCNAME", format!("FILE:{}", cache.display()))
        .output()
        .map_err(|e| DriverError::Query(format!("PI Web API: kerberos runs curl, which did not start: {e}")))?;
    if !output.status.success() {
        return Err(DriverError::Query(format!(
            "PI Web API: curl --negotiate failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    curl_answer(&String::from_utf8_lossy(&output.stdout))
}

#[async_trait]
impl ApiSource for PiSource {
    fn schema(&self) -> &'static str {
        "pi"
    }

    fn service_name(&self) -> &'static str {
        "PI Web API"
    }

    fn refresh_ttl(&self) -> Duration {
        REFRESH_TTL
    }

    fn tables(&self) -> &'static [&'static str] {
        TABLES
    }

    fn columns(&self, table: &str) -> Vec<(&'static str, &'static str)> {
        match table {
            "points" => POINT_COLUMNS,
            "snapshot" => SNAPSHOT_COLUMNS,
            "recorded" => RECORDED_COLUMNS,
            "interpolated" => INTERPOLATED_COLUMNS,
            _ => &[],
        }
        .to_vec()
    }

    async fn fetch(&self, table: &str, store: &TableStore) -> Result<()> {
        match table {
            "points" => {
                let rows = self.points().await?.into_iter().map(|p| p.row).collect();
                store.write("points", POINT_COLUMNS, rows).await
            }
            "snapshot" => self.fetch_snapshot(store).await,
            "recorded" => self.fetch_recorded(store).await,
            "interpolated" => self.fetch_interpolated(store).await,
            other => Err(DriverError::Config(format!("PI Web API has no table {other}"))),
        }
    }

    /// The Data Archive is listed and found.
    async fn probe(&self) -> Result<()> {
        *self.server.lock().unwrap() = None;
        self.data_server().await.map(drop)
    }

    fn driver_config(&self) -> &DriverConfig {
        &self.config.driver
    }

    fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// The Data Archive by name (`default`: the first listed).
    fn entities(&self) -> Vec<String> {
        vec![self.config.data_server.clone().unwrap_or_else(|| "default".to_string())]
    }

    async fn verify_entity(&self, _server: &str) -> Result<()> {
        self.probe().await
    }

    fn credential_fingerprint(&self, _server: &str) -> String {
        fingerprint(&self.config.auth)
    }

    fn entity_scope(&self, _server: &str) -> String {
        self.config.url.clone()
    }

    fn begin_refresh(&self) {
        if let Ok(mut points) = self.points.try_lock() {
            *points = None;
        }
        *self.server.lock().unwrap() = None;
    }
}

#[cfg(test)]
#[path = "piwebapi_tests.rs"]
mod tests;
