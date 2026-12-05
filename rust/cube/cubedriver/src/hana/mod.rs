//! SAP HANA (`CUBEJS_DB_TYPE=hana`): HANA's own SQL protocol, in pure Rust
//! (`hdbconnect_async`), planned in the `hana` dialect.
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_HOST` | | the server (`<instance>.hana.<region>.hanacloud.ondemand.com` for HANA Cloud) |
//! | `CUBEJS_DB_PORT` | `443` with SSL, else `30015` | a tenant's SQL port (`3<nn>15`, HANA Express `39041`) |
//! | `CUBEJS_DB_USER` / `CUBEJS_DB_PASS` | | |
//! | `CUBEJS_DB_NAME` | | a tenant database, reached through the system database's port (`3<nn>13`) |
//! | `CUBEJS_DB_SSL` | `false` | `true`: TLS, the server's certificate checked against the usual roots (HANA Cloud needs it) |
//! | `CUBEJS_DB_HANA_SCHEMA` | the user's | the schema unqualified names are in (`SET SCHEMA`) |
//!
//! Numbers are answered as text, timestamps as `YYYY-MM-DDTHH:MM:SS.mmm`,
//! as the other SQL drivers do. HANA has no `information_schema`: the
//! structure is read from `SYS.TABLE_COLUMNS` and `SYS.VIEW_COLUMNS`, the
//! system schemas left out.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use hdbconnect_async::{Connection, ConnectParamsBuilder, HdbValue, ServerCerts, TypeId};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::config::{DriverConfig, EnvSource};
use crate::driver::Driver;
use crate::error::{DriverError, Result};
use crate::types::{Column, DatabaseStructure, GenericType, QueryOptions, QueryResult, SchemaColumn};

const POOL: &str = "hana";

/// Every user table and view column, with its key, out of system schemas.
pub const TABLES_SCHEMA_SQL: &str = r#"
SELECT c.SCHEMA_NAME AS "table_schema", c.TABLE_NAME AS "table_name", c.COLUMN_NAME AS "column_name",
       c.DATA_TYPE_NAME AS "data_type",
       CASE WHEN k.IS_PRIMARY_KEY = 'TRUE' THEN 'P' END AS "key_type"
FROM SYS.TABLE_COLUMNS c
LEFT JOIN SYS.CONSTRAINTS k
  ON k.SCHEMA_NAME = c.SCHEMA_NAME AND k.TABLE_NAME = c.TABLE_NAME AND k.COLUMN_NAME = c.COLUMN_NAME
  AND k.IS_PRIMARY_KEY = 'TRUE'
WHERE c.SCHEMA_NAME NOT LIKE '\_SYS%' ESCAPE '\'
  AND c.SCHEMA_NAME NOT IN ('SYS', 'SYSTEM', 'PUBLIC', 'UIS', 'HANA_XS_BASE', 'SAP_XS_LM', 'SAP_REST_API', 'SAP_PA_APL', 'BROKER_PO_USER')
  AND c.SCHEMA_NAME NOT LIKE 'SAP\_HANA%' ESCAPE '\'
UNION ALL
SELECT v.SCHEMA_NAME, v.VIEW_NAME, v.COLUMN_NAME, v.DATA_TYPE_NAME, NULL
FROM SYS.VIEW_COLUMNS v
WHERE v.SCHEMA_NAME NOT LIKE '\_SYS%' ESCAPE '\'
  AND v.SCHEMA_NAME NOT IN ('SYS', 'SYSTEM', 'PUBLIC', 'UIS', 'HANA_XS_BASE', 'SAP_XS_LM', 'SAP_REST_API', 'SAP_PA_APL', 'BROKER_PO_USER')
  AND v.SCHEMA_NAME NOT LIKE 'SAP\_HANA%' ESCAPE '\'
ORDER BY 1, 2
"#;

#[derive(Clone)]
pub struct HanaConfig {
    pub driver: DriverConfig,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub database: Option<String>,
    pub tls: bool,
    pub schema: Option<String>,
}

impl std::fmt::Debug for HanaConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HanaConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("database", &self.database)
            .field("tls", &self.tls)
            .field("schema", &self.schema)
            .finish_non_exhaustive()
    }
}

impl HanaConfig {
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource) -> Result<Self> {
        let declared = crate::config::data_sources(env);
        let ds = driver.data_source.data_source.clone();
        let pre_aggs = driver.data_source.pre_aggregations;
        let read = |origin: &str| -> Result<Option<String>> {
            let key = crate::config::env_key(origin, &declared, Some(&ds), pre_aggs)?;
            Ok(env.get(&key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
        };
        let source = &driver.data_source;
        let host = source
            .host
            .clone()
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .ok_or_else(|| DriverError::Config("SAP HANA needs CUBEJS_DB_HOST".to_string()))?;
        let user = source
            .user
            .clone()
            .filter(|u| !u.is_empty())
            .ok_or_else(|| DriverError::Config("SAP HANA needs CUBEJS_DB_USER".to_string()))?;
        let tls = source.ssl.is_some();
        Ok(Self {
            port: source.port.unwrap_or(if tls { 443 } else { 30015 }),
            password: source.password.clone().unwrap_or_default(),
            database: source.database.clone().filter(|d| !d.trim().is_empty()),
            schema: read("CUBEJS_DB_HANA_SCHEMA")?,
            host,
            user,
            tls,
            driver,
        })
    }
}

pub struct HanaDriver {
    config: HanaConfig,
    conn: Mutex<Option<Connection>>,
}

impl std::fmt::Debug for HanaDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HanaDriver").field("config", &self.config).finish_non_exhaustive()
    }
}

fn error(e: impl std::fmt::Display) -> DriverError {
    DriverError::Database { message: e.to_string(), code: None }
}

fn connect_error(e: impl std::fmt::Display) -> DriverError {
    DriverError::Connection { pool_name: POOL.to_string(), message: e.to_string() }
}

/// The generic type of a HANA column type.
pub fn generic_of(type_name: &str) -> GenericType {
    match type_name.to_ascii_uppercase().as_str() {
        "TINYINT" | "SMALLINT" | "INT" | "INTEGER" => GenericType::Int,
        "BIGINT" => GenericType::Bigint,
        "DECIMAL" | "SMALLDECIMAL" | "FIXED8" | "FIXED12" | "FIXED16" => GenericType::Decimal(None),
        "REAL" => GenericType::Float,
        "DOUBLE" | "FLOAT" => GenericType::Double,
        "BOOLEAN" => GenericType::Boolean,
        "DATE" | "DAYDATE" => GenericType::Date,
        "TIMESTAMP" | "LONGDATE" | "SECONDDATE" => GenericType::Timestamp,
        "CHAR" | "VARCHAR" | "NCHAR" | "NVARCHAR" | "ALPHANUM" | "SHORTTEXT" | "STRING" | "NSTRING" => GenericType::String,
        _ => GenericType::Text,
    }
}

/// A timestamp text of HANA's (`2026-12-05T10:20:30.1234567`) cut to milliseconds.
fn millis(text: String) -> String {
    match text.find('.') {
        Some(dot) => {
            let mut s = text[..dot].to_string();
            let frac: String = text[dot + 1..].chars().chain("000".chars()).take(3).collect();
            s.push('.');
            s.push_str(&frac);
            s
        }
        None if text.len() == 10 => format!("{text}T00:00:00.000"),
        None => format!("{text}.000"),
    }
}

/// A HANA value as the JSON the Node drivers answer.
async fn to_json(value: HdbValue<'static>) -> Result<Value> {
    Ok(match value {
        HdbValue::NULL => Value::Null,
        HdbValue::TINYINT(v) => Value::String(v.to_string()),
        HdbValue::SMALLINT(v) => Value::String(v.to_string()),
        HdbValue::INT(v) => Value::String(v.to_string()),
        HdbValue::BIGINT(v) => Value::String(v.to_string()),
        HdbValue::DECIMAL(v) => Value::String(v.normalized().to_string()),
        HdbValue::REAL(v) => Value::String(v.to_string()),
        HdbValue::DOUBLE(v) => Value::String(v.to_string()),
        HdbValue::BOOLEAN(v) => Value::Bool(v),
        HdbValue::STRING(s) => Value::String(s),
        HdbValue::STR(s) => Value::String(s.to_string()),
        HdbValue::DBSTRING(b) => Value::String(String::from_utf8_lossy(&b).into_owned()),
        HdbValue::LONGDATE(d) => Value::String(millis(d.to_string())),
        HdbValue::SECONDDATE(d) => Value::String(millis(d.to_string())),
        HdbValue::DAYDATE(d) => Value::String(millis(d.to_string())),
        HdbValue::SECONDTIME(t) => Value::String(t.to_string()),
        HdbValue::ASYNC_CLOB(c) => Value::String(c.into_string().await.map_err(error)?),
        HdbValue::ASYNC_NCLOB(c) => Value::String(c.into_string().await.map_err(error)?),
        HdbValue::ASYNC_BLOB(b) => {
            use base64::Engine;
            Value::String(base64::engine::general_purpose::STANDARD.encode(b.into_bytes().await.map_err(error)?))
        }
        HdbValue::BINARY(b) | HdbValue::GEOMETRY(b) | HdbValue::POINT(b) => {
            use base64::Engine;
            Value::String(base64::engine::general_purpose::STANDARD.encode(b))
        }
        other => Value::String(other.to_string()),
    })
}

/// A JSON parameter as a HANA value.
fn to_hdb(value: &Value) -> HdbValue<'static> {
    match value {
        Value::Null => HdbValue::NULL,
        Value::Bool(b) => HdbValue::BOOLEAN(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => HdbValue::BIGINT(i),
            None => HdbValue::DOUBLE(n.as_f64().unwrap_or_default()),
        },
        Value::String(s) => HdbValue::STRING(s.clone()),
        other => HdbValue::STRING(other.to_string()),
    }
}

fn type_name(t: TypeId) -> String {
    t.to_string()
}

impl HanaDriver {
    pub fn new(config: HanaConfig) -> Result<Self> {
        Ok(Self { config, conn: Mutex::new(None) })
    }

    async fn connect(&self) -> Result<Connection> {
        let mut builder = ConnectParamsBuilder::new();
        builder.hostname(&self.config.host).port(self.config.port).dbuser(&self.config.user).password(&self.config.password);
        if let Some(db) = &self.config.database {
            builder.dbname(db);
        }
        if self.config.tls {
            builder.tls_with(ServerCerts::RootCertificates);
        }
        let params = builder.build().map_err(connect_error)?;
        let conn = tokio::time::timeout(Duration::from_secs(30), Connection::new(params))
            .await
            .map_err(|_| connect_error(format!("{}:{}: no answer in 30s", self.config.host, self.config.port)))?
            .map_err(connect_error)?;
        if let Some(schema) = &self.config.schema {
            conn.exec(format!("SET SCHEMA \"{}\"", schema.replace('"', "\"\""))).await.map_err(error)?;
        }
        Ok(conn)
    }

    async fn connection(&self) -> Result<Connection> {
        let mut conn = self.conn.lock().await;
        if let Some(c) = conn.as_ref() {
            return Ok(c.clone());
        }
        let fresh = self.connect().await?;
        *conn = Some(fresh.clone());
        Ok(fresh)
    }

    async fn run(&self, sql: &str, params: &[Value]) -> Result<QueryResult> {
        let conn = self.connection().await?;
        let result = self.run_on(&conn, sql, params).await;
        if let Err(DriverError::Connection { .. }) = &result {
            // Not reused after a lost connection.
            *self.conn.lock().await = None;
        }
        result
    }

    async fn run_on(&self, conn: &Connection, sql: &str, params: &[Value]) -> Result<QueryResult> {
        let response = if params.is_empty() {
            conn.statement(sql).await.map_err(error)?
        } else {
            let mut stmt = conn.prepare(sql).await.map_err(error)?;
            stmt.execute_row(params.iter().map(to_hdb).collect()).await.map_err(error)?
        };
        let Ok(mut rs) = response.into_result_set() else {
            return Ok(QueryResult::new(Vec::new(), Vec::new()));
        };
        let meta = rs.metadata();
        let columns: Vec<Column> = meta
            .iter()
            .map(|f| Column::new(f.displayname().to_string(), generic_of(&type_name(f.type_id()))))
            .collect();
        let mut rows = Vec::new();
        while let Some(row) = rs.next_row().await.map_err(error)? {
            let mut out = Vec::with_capacity(columns.len());
            for value in row {
                out.push(to_json(value).await?);
            }
            rows.push(out);
        }
        Ok(QueryResult::new(columns, rows))
    }
}

/// schema → table → columns from [`TABLES_SCHEMA_SQL`]'s rows.
pub fn tables_schema_from_rows(data: &QueryResult) -> DatabaseStructure {
    let mut result: DatabaseStructure = BTreeMap::new();
    for i in 0..data.len() {
        let (Some(schema), Some(table), Some(column)) =
            (data.get_string(i, "table_schema"), data.get_string(i, "table_name"), data.get_string(i, "column_name"))
        else {
            continue;
        };
        let key = data.get_string(i, "key_type").as_deref() == Some("P");
        let columns = result.entry(schema).or_default().entry(table).or_default();
        if let Some(existing) = columns.iter_mut().find(|c| c.name == column) {
            if key && existing.attributes.is_empty() {
                existing.attributes = vec!["primaryKey".to_string()];
            }
            continue;
        }
        columns.push(SchemaColumn {
            name: column,
            type_: data.get_string(i, "data_type").unwrap_or_default(),
            attributes: if key { vec!["primaryKey".to_string()] } else { Vec::new() },
            foreign_keys: Vec::new(),
        });
    }
    result
}

#[async_trait]
impl Driver for HanaDriver {
    fn config(&self) -> &DriverConfig {
        &self.config.driver
    }

    async fn test_connection(&self) -> Result<()> {
        self.run("SELECT 1 FROM DUMMY", &[]).await.map(drop)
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
        format!("SELECT * FROM ({query}) AS t LIMIT {limit}")
    }

    fn information_schema_query(&self) -> String {
        TABLES_SCHEMA_SQL.to_string()
    }

    async fn tables_schema(&self) -> Result<DatabaseStructure> {
        let data = self.run(TABLES_SCHEMA_SQL, &[]).await?;
        Ok(tables_schema_from_rows(&data))
    }

    async fn release(&self) -> Result<()> {
        *self.conn.lock().await = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn config(pairs: &[(&str, &str)]) -> Result<HanaConfig> {
        let env: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        HanaConfig::from_env_source(DriverConfig::from_env_source(&env, None, false)?, &env)
    }

    #[test]
    fn reads_its_settings() {
        let c = config(&[("CUBEJS_DB_TYPE", "hana"), ("CUBEJS_DB_HOST", "h"), ("CUBEJS_DB_USER", "u"), ("CUBEJS_DB_PASS", "secret")]).unwrap();
        assert_eq!((c.port, c.tls), (30015, false));
        assert!(!format!("{c:?}").contains("secret"));
        let c = config(&[("CUBEJS_DB_TYPE", "hana"), ("CUBEJS_DB_HOST", "x.hanacloud.ondemand.com"), ("CUBEJS_DB_USER", "u"), ("CUBEJS_DB_SSL", "true"), ("CUBEJS_DB_HANA_SCHEMA", "VENDAS")]).unwrap();
        assert_eq!((c.port, c.tls, c.schema.as_deref()), (443, true, Some("VENDAS")));
        assert!(config(&[("CUBEJS_DB_TYPE", "hana"), ("CUBEJS_DB_USER", "u")]).is_err());
        assert!(config(&[("CUBEJS_DB_TYPE", "hana"), ("CUBEJS_DB_HOST", "h")]).is_err());
    }

    #[test]
    fn maps_types_and_times() {
        assert_eq!(generic_of("NVARCHAR"), GenericType::String);
        assert_eq!(generic_of("decimal"), GenericType::Decimal(None));
        assert_eq!(generic_of("BIGINT"), GenericType::Bigint);
        assert_eq!(generic_of("SECONDDATE"), GenericType::Timestamp);
        assert_eq!(generic_of("DATE"), GenericType::Date);
        assert_eq!(generic_of("ST_GEOMETRY"), GenericType::Text);
        assert_eq!(millis("2026-12-05T10:20:30.1234567".to_string()), "2026-12-05T10:20:30.123");
        assert_eq!(millis("2026-12-05T10:20:30".to_string()), "2026-12-05T10:20:30.000");
        assert_eq!(millis("2026-12-05".to_string()), "2026-12-05T00:00:00.000");
    }

    #[test]
    fn builds_the_schema_tree() {
        let data = QueryResult::new(
            vec![Column::new("table_schema", GenericType::Text), Column::new("table_name", GenericType::Text), Column::new("column_name", GenericType::Text), Column::new("data_type", GenericType::Text), Column::new("key_type", GenericType::Text)],
            vec![
                vec![Value::from("VENDAS"), Value::from("PEDIDOS"), Value::from("ID"), Value::from("INTEGER"), Value::from("P")],
                vec![Value::from("VENDAS"), Value::from("PEDIDOS"), Value::from("VALOR"), Value::from("DECIMAL"), Value::Null],
                vec![Value::from("VENDAS"), Value::from("V_TOTAL"), Value::from("TOTAL"), Value::from("DECIMAL"), Value::Null],
            ],
        );
        let tree = tables_schema_from_rows(&data);
        let pedidos = &tree["VENDAS"]["PEDIDOS"];
        assert_eq!(pedidos[0].attributes, ["primaryKey"]);
        assert_eq!(pedidos[1].type_, "DECIMAL");
        assert!(tree["VENDAS"].contains_key("V_TOTAL"));
    }

    #[test]
    fn parameters_become_hana_values() {
        assert!(matches!(to_hdb(&Value::from(3)), HdbValue::BIGINT(3)));
        assert!(matches!(to_hdb(&Value::from(1.5)), HdbValue::DOUBLE(_)));
        assert!(matches!(to_hdb(&Value::from("a")), HdbValue::STRING(_)));
        assert!(matches!(to_hdb(&Value::Null), HdbValue::NULL));
    }
}
