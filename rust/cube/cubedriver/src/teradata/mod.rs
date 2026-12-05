//! Teradata (`CUBEJS_DB_TYPE=teradata`) through the Teradata Query Service,
//! its REST API (`POST /systems/<system>/queries`), planned in the
//! `teradata` dialect. Teradata's own wire protocol has no open
//! specification; the Query Service ships with Vantage and VantageCloud.
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_HOST` | | the Query Service host (or its `https://` URL) |
//! | `CUBEJS_DB_PORT` | `1443` | |
//! | `CUBEJS_DB_TERADATA_SYSTEM` | the first of `GET /systems` | the system's name in the Query Service |
//! | `CUBEJS_DB_USER` / `CUBEJS_DB_PASS` | | a database user (basic authentication) |
//! | `CUBEJS_DB_NAME` | the user's | the default database (`DATABASE`) |
//! | `CUBEJS_DB_TERADATA_INSECURE` | `false` | `true` accepts a self-signed certificate |
//!
//! Parameters are written into the statement as literals; numbers are
//! answered as text, timestamps as `YYYY-MM-DDTHH:MM:SS.mmm`.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::config::{DriverConfig, EnvSource};
use crate::driver::Driver;
use crate::error::{DriverError, Result};
use crate::types::{Column, DatabaseStructure, GenericType, QueryOptions, QueryResult, SchemaColumn};

/// Columns of user tables and views (system databases left out).
pub const SCHEMA_SQL: &str = "SELECT TRIM(DatabaseName) AS table_schema, TRIM(TableName) AS table_name, TRIM(ColumnName) AS column_name, TRIM(ColumnType) AS data_type \
FROM DBC.ColumnsV WHERE DatabaseName NOT IN ('All', 'Crashdumps', 'DBC', 'dbcmngr', 'Default', 'External_AP', 'EXTUSER', 'LockLogShredder', 'PUBLIC', 'SQLJ', 'Sys_Calendar', 'SysAdmin', 'SYSBAR', 'SYSJDBC', 'SYSLIB', 'SYSSPATIAL', 'SystemFe', 'SYSUDTLIB', 'SYSUIF', 'TD_SERVER_DB', 'TD_SYSFNLIB', 'TD_SYSGPL', 'TD_SYSXML', 'TDMaps', 'TDPUSER', 'TDQCD', 'TDStats', 'tdwm', 'TD_ANALYTICS_DB', 'val')";

#[derive(Clone)]
pub struct TeradataConfig {
    pub driver: DriverConfig,
    pub base_url: String,
    pub system: Option<String>,
    pub user: String,
    pub password: String,
    pub database: Option<String>,
    pub insecure: bool,
}

impl std::fmt::Debug for TeradataConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TeradataConfig")
            .field("base_url", &self.base_url)
            .field("system", &self.system)
            .field("user", &self.user)
            .field("database", &self.database)
            .finish_non_exhaustive()
    }
}

impl TeradataConfig {
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let declared = crate::config::data_sources(env);
        let ds = driver.data_source.data_source.clone();
        let pre_aggs = driver.data_source.pre_aggregations;
        let read = |origin: &str| -> Result<Option<String>> {
            let key = crate::config::env_key(origin, &declared, Some(&ds), pre_aggs)?;
            Ok(env.get(&key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
        };
        let source = &driver.data_source;
        let host = source.host.clone().filter(|h| !h.trim().is_empty()).ok_or_else(|| DriverError::Config("Teradata needs CUBEJS_DB_HOST (the Query Service host)".to_string()))?;
        let host = host.trim().trim_end_matches('/');
        let base_url = if host.starts_with("http://") || host.starts_with("https://") {
            host.to_string()
        } else {
            format!("https://{host}:{}", source.port.unwrap_or(1443))
        };
        let user = source.user.clone().filter(|u| !u.is_empty()).ok_or_else(|| DriverError::Config("Teradata needs CUBEJS_DB_USER".to_string()))?;
        let database = source.database.clone().filter(|d| !d.trim().is_empty());
        if let Some(db) = &database {
            if !db.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '#') {
                return Err(DriverError::Config(format!("{db} is not a Teradata database name")));
            }
        }
        Ok(Self {
            base_url,
            system: read("CUBEJS_DB_TERADATA_SYSTEM")?,
            password: source.password.clone().unwrap_or_default(),
            insecure: read("CUBEJS_DB_TERADATA_INSECURE")?.is_some_and(|v| v.eq_ignore_ascii_case("true")),
            user,
            database,
            driver,
        })
    }
}

/// `value` as a Teradata literal.
fn literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        Value::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        other => format!("'{}'", other.to_string().replace('\'', "''")),
    }
}

/// `sql` with each `?` outside quotes replaced by the next parameter.
pub fn inline_params(sql: &str, params: &[Value]) -> Result<String> {
    if params.is_empty() {
        return Ok(sql.to_string());
    }
    let mut out = String::with_capacity(sql.len() + params.len() * 8);
    let mut next = params.iter();
    let mut quote: Option<char> = None;
    for c in sql.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => {
                quote = None;
                out.push(c);
            }
            (Some(_), c) => out.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                out.push(c);
            }
            (None, '?') => out.push_str(&literal(next.next().ok_or_else(|| DriverError::Query("more ? than parameters".to_string()))?)),
            (None, c) => out.push(c),
        }
    }
    Ok(out)
}

/// The generic type of a Teradata type name or `DBC.ColumnsV.ColumnType` code.
pub fn generic_of(type_name: &str) -> GenericType {
    match type_name.trim().to_ascii_uppercase().as_str() {
        "I1" | "I2" | "I" | "BYTEINT" | "SMALLINT" | "INTEGER" => GenericType::Int,
        "I8" | "BIGINT" => GenericType::Bigint,
        "D" | "N" | "DECIMAL" | "NUMBER" | "NUMERIC" => GenericType::Decimal(None),
        "F" | "FLOAT" | "REAL" | "DOUBLE PRECISION" => GenericType::Double,
        "DA" | "DATE" => GenericType::Date,
        "TS" | "SZ" | "TIMESTAMP" | "TIMESTAMP WITH TIME ZONE" => GenericType::Timestamp,
        "CF" | "CV" | "CHAR" | "VARCHAR" | "CHARACTER" => GenericType::String,
        _ => GenericType::Text,
    }
}

/// `2026-12-05 10:20:30.123456` (or with `T`) → `2026-12-05T10:20:30.123`.
fn iso(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let looks = b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && (b[10] == b' ' || b[10] == b'T') && b[13] == b':' && b[16] == b':';
    if !looks {
        return None;
    }
    let frac: String = text.get(20..).unwrap_or("").chars().take_while(|c| c.is_ascii_digit()).chain("000".chars()).take(3).collect();
    Some(format!("{}T{}.{frac}", &text[..10], &text[11..19]))
}

fn cell(v: &Value) -> Value {
    match v {
        Value::Number(n) => Value::String(n.to_string()),
        Value::String(s) => match iso(s) {
            Some(t) => Value::String(t),
            None => Value::String(s.clone()),
        },
        other => other.clone(),
    }
}

pub struct TeradataDriver {
    config: TeradataConfig,
    http: reqwest::Client,
    system: Mutex<Option<String>>,
}

impl std::fmt::Debug for TeradataDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TeradataDriver").field("config", &self.config).finish_non_exhaustive()
    }
}

fn connect_error(message: impl std::fmt::Display) -> DriverError {
    DriverError::Connection { pool_name: "teradata".to_string(), message: message.to_string() }
}

impl TeradataDriver {
    pub fn new(config: TeradataConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .danger_accept_invalid_certs(config.insecure)
            .build()
            .map_err(|e| DriverError::Config(e.to_string()))?;
        Ok(Self { config, http, system: Mutex::new(None) })
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        let response = request
            .basic_auth(&self.config.user, Some(&self.config.password))
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| connect_error(format!("Teradata Query Service: {}", e.without_url())))?;
        let status = response.status();
        let body = response.text().await.map_err(connect_error)?;
        let parsed: Option<Value> = serde_json::from_str(&body).ok();
        if !status.is_success() {
            let message = parsed
                .as_ref()
                .and_then(|v| v.get("message").or_else(|| v.get("error")).and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| body.chars().take(300).collect());
            return Err(if status.as_u16() == 401 || status.as_u16() == 403 {
                connect_error(format!("Teradata ({}): {message}", status.as_u16()))
            } else {
                DriverError::Database { message: format!("Teradata: {message}"), code: None }
            });
        }
        parsed.ok_or_else(|| connect_error("Teradata Query Service: the answer is not JSON"))
    }

    async fn system(&self) -> Result<String> {
        if let Some(s) = &self.config.system {
            return Ok(s.clone());
        }
        let mut cached = self.system.lock().await;
        if let Some(s) = cached.as_ref() {
            return Ok(s.clone());
        }
        let systems = self.send(self.http.get(format!("{}/systems", self.config.base_url))).await?;
        let list = systems.as_array().cloned().or_else(|| systems.get("systems").and_then(Value::as_array).cloned()).unwrap_or_default();
        let name = list
            .iter()
            .find_map(|s| s.get("name").and_then(Value::as_str).map(str::to_string))
            .ok_or_else(|| connect_error("Teradata Query Service lists no system; set CUBEJS_DB_TERADATA_SYSTEM"))?;
        *cached = Some(name.clone());
        Ok(name)
    }

    async fn run(&self, sql: &str, params: &[Value]) -> Result<QueryResult> {
        let mut statement = inline_params(sql, params)?;
        if let Some(db) = &self.config.database {
            statement = format!("DATABASE {db};\n{statement}");
        }
        let system = self.system().await?;
        let url = format!("{}/systems/{}/queries", self.config.base_url, url::form_urlencoded::byte_serialize(system.as_bytes()).collect::<String>());
        let answer = self
            .send(self.http.post(url).json(&json!({ "query": statement, "format": "array", "includeColumns": true })))
            .await?;
        let results = answer.get("results").and_then(Value::as_array).cloned().unwrap_or_default();
        // The last result set is the statement's.
        let Some(last) = results.iter().rev().find(|r| r.get("resultSet").and_then(Value::as_bool).unwrap_or(true) && r.get("columns").is_some()) else {
            return Ok(QueryResult::new(Vec::new(), Vec::new()));
        };
        let columns: Vec<Column> = last["columns"]
            .as_array()
            .map(|cols| {
                cols.iter()
                    .map(|c| Column::new(c["name"].as_str().unwrap_or("").to_string(), generic_of(c["type"].as_str().unwrap_or(""))))
                    .collect()
            })
            .unwrap_or_default();
        let rows = last["data"]
            .as_array()
            .map(|rows| rows.iter().map(|r| r.as_array().map(|cells| cells.iter().map(cell).collect()).unwrap_or_default()).collect())
            .unwrap_or_default();
        Ok(QueryResult::new(columns, rows))
    }
}

/// schema → table → columns from [`SCHEMA_SQL`]'s rows.
pub fn tables_schema_from_rows(data: &QueryResult) -> DatabaseStructure {
    let mut result: DatabaseStructure = BTreeMap::new();
    for i in 0..data.len() {
        let (Some(schema), Some(table), Some(column)) =
            (data.get_string(i, "table_schema"), data.get_string(i, "table_name"), data.get_string(i, "column_name"))
        else {
            continue;
        };
        result.entry(schema).or_default().entry(table).or_default().push(SchemaColumn {
            name: column,
            type_: data.get_string(i, "data_type").unwrap_or_default(),
            attributes: Vec::new(),
            foreign_keys: Vec::new(),
        });
    }
    result
}

#[async_trait]
impl Driver for TeradataDriver {
    fn config(&self) -> &DriverConfig {
        &self.config.driver
    }

    async fn test_connection(&self) -> Result<()> {
        self.run("SELECT 1 AS ok", &[]).await.map(drop)
    }

    async fn query(&self, sql: &str, params: &[Value], _options: &QueryOptions) -> Result<QueryResult> {
        self.run(sql, params).await
    }

    fn quote_identifier(&self, identifier: &str) -> String {
        format!("\"{}\"", identifier.replace('"', "\"\""))
    }

    fn to_generic_type(&self, db_type: &str, _precision: Option<i64>, _scale: Option<i64>) -> GenericType {
        generic_of(db_type)
    }

    fn wrap_query_with_limit(&self, query: &str, limit: u64) -> String {
        format!("SELECT TOP {limit} * FROM ({query}) AS t")
    }

    fn information_schema_query(&self) -> String {
        match &self.config.database {
            Some(db) => format!("{SCHEMA_SQL} AND DatabaseName = '{db}'"),
            None => SCHEMA_SQL.to_string(),
        }
    }

    async fn tables_schema(&self) -> Result<DatabaseStructure> {
        let data = self.run(&self.information_schema_query(), &[]).await?;
        Ok(tables_schema_from_rows(&data))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::aws_test_server::{MockResponse, MockServer};

    fn config(pairs: &[(&str, &str)]) -> Result<TeradataConfig> {
        let env: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        TeradataConfig::from_env_source(DriverConfig::from_env_source(&env, None, false)?, &env)
    }

    #[test]
    fn reads_settings_and_values() {
        let c = config(&[("CUBEJS_DB_TYPE", "teradata"), ("CUBEJS_DB_HOST", "td.example.com"), ("CUBEJS_DB_USER", "dbc"), ("CUBEJS_DB_PASS", "secret")]).unwrap();
        assert_eq!(c.base_url, "https://td.example.com:1443");
        assert!(!format!("{c:?}").contains("secret"));
        assert!(config(&[("CUBEJS_DB_TYPE", "teradata"), ("CUBEJS_DB_HOST", "h"), ("CUBEJS_DB_USER", "u"), ("CUBEJS_DB_NAME", "x;drop")]).is_err());
        assert_eq!(iso("2026-12-05 10:20:30.123456").as_deref(), Some("2026-12-05T10:20:30.123"));
        assert_eq!(iso("2026-12-05 10:20:30").as_deref(), Some("2026-12-05T10:20:30.000"));
        assert_eq!(iso("2026-12-05"), None);
        assert_eq!(generic_of("CV"), GenericType::String);
        assert_eq!(generic_of("D"), GenericType::Decimal(None));
        assert_eq!(generic_of("TS"), GenericType::Timestamp);
        assert_eq!(inline_params("SELECT * FROM t WHERE a = ? AND b = '?'", &[json!("it's")]).unwrap(), "SELECT * FROM t WHERE a = 'it''s' AND b = '?'");
    }

    #[tokio::test]
    async fn runs_queries_through_the_query_service() {
        let server = MockServer::start(|r| {
            if r.header("authorization") != Some("Basic ZGJjOnB3") {
                return MockResponse::json(401, "application/json", json!({"message": "Authentication failed"}));
            }
            match (r.method.as_str(), r.target.as_str()) {
                ("GET", "/systems") => MockResponse::json(200, "application/json", json!([{"name": "prod"}])),
                ("POST", "/systems/prod/queries") => {
                    let q = r.json()["query"].as_str().unwrap_or_default().to_string();
                    if q.contains("nada") {
                        return MockResponse::json(400, "application/json", json!({"message": "[Error 5628] Column nada not found in vendas."}));
                    }
                    assert!(q.starts_with("DATABASE vendas;\n"), "{q}");
                    assert!(q.contains("= 'shipped'"), "{q}");
                    MockResponse::json(200, "application/json", json!({"results": [
                        {"resultSet": false, "rowCount": 0},
                        {"resultSet": true, "columns": [{"name": "dia", "type": "TIMESTAMP"}, {"name": "total", "type": "DECIMAL"}], "data": [["2026-12-05 00:00:00.000000", 12.5]], "rowCount": 1},
                    ]}))
                }
                _ => MockResponse::json(404, "application/json", json!({"message": "not found"})),
            }
        })
        .await;
        let c = config(&[("CUBEJS_DB_TYPE", "teradata"), ("CUBEJS_DB_HOST", &server.endpoint), ("CUBEJS_DB_USER", "dbc"), ("CUBEJS_DB_PASS", "pw"), ("CUBEJS_DB_NAME", "vendas")]).unwrap();
        let driver = TeradataDriver::new(c).unwrap();
        let r = driver.query("SELECT dia, total FROM t WHERE status = ?", &[json!("shipped")], &QueryOptions::default()).await.unwrap();
        assert_eq!(r.rows, vec![vec![json!("2026-12-05T00:00:00.000"), json!("12.5")]]);
        assert_eq!(r.columns[1].type_, GenericType::Decimal(None));
        let err = driver.query("SELECT nada FROM t", &[], &QueryOptions::default()).await.unwrap_err().to_string();
        assert!(err.contains("Column nada not found"), "{err}");
    }
}
