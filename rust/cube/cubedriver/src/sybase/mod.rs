//! SAP ASE, formerly Sybase ASE (`CUBEJS_DB_TYPE=sybase`), and SAP IQ,
//! formerly Sybase IQ (`sybaseiq`), over TDS 5.0 ([`tds`], pure Rust),
//! planned in the `sybase` dialect.
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `CUBEJS_DB_HOST` | | |
//! | `CUBEJS_DB_PORT` | `5000` (ASE), `2638` (IQ) | |
//! | `CUBEJS_DB_USER` / `CUBEJS_DB_PASS` | | |
//! | `CUBEJS_DB_NAME` | the login's default | the database (`use`) |
//! | `CUBEJS_DB_SYBASE_SERVER` | | the server name, for servers that check it |
//! | `CUBEJS_DB_SYBASE_CHARSET` | `utf8` | the client character set |
//!
//! Each session runs `set quoted_identifier on`, so `"name"` quotes a name.
//! Parameters are written into the statement as literals (TDS 5.0 language
//! commands take none). Numbers are answered as text, timestamps as
//! `YYYY-MM-DDTHH:MM:SS.mmm`. No TLS.

pub mod tds;

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::config::{DriverConfig, EnvSource};
use crate::driver::Driver;
use crate::error::{DriverError, Result};
use crate::types::{Column, DatabaseStructure, GenericType, QueryOptions, QueryResult, SchemaColumn};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Ase,
    Iq,
}

/// ASE: user tables and views of the database, from its catalog.
pub const ASE_SCHEMA_SQL: &str = "SELECT user_name(o.uid) AS table_schema, o.name AS table_name, c.name AS column_name, t.name AS data_type \
FROM sysobjects o JOIN syscolumns c ON c.id = o.id JOIN systypes t ON t.usertype = c.usertype \
WHERE o.type IN ('U', 'V') ORDER BY 1, 2, c.colid";

/// IQ: tables and views of users other than the system's.
pub const IQ_SCHEMA_SQL: &str = "SELECT u.user_name AS table_schema, t.table_name AS table_name, c.column_name AS column_name, d.domain_name AS data_type \
FROM SYS.SYSTAB t JOIN SYS.SYSUSER u ON u.user_id = t.creator JOIN SYS.SYSTABCOL c ON c.table_id = t.table_id \
JOIN SYS.SYSDOMAIN d ON d.domain_id = c.domain_id \
WHERE u.user_name NOT IN ('SYS', 'dbo', 'rs_systabgroup', 'SA_DEBUG', 'diagnostics', 'PUBLIC', 'EXTENV_MAIN', 'EXTENV_WORKER', 'SYS_SPATIAL_ADMIN_ROLE') \
ORDER BY 1, 2, c.column_id";

#[derive(Clone)]
pub struct SybaseConfig {
    pub driver: DriverConfig,
    pub flavor: Flavor,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub database: Option<String>,
    pub server: String,
    pub charset: String,
}

impl std::fmt::Debug for SybaseConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SybaseConfig")
            .field("flavor", &self.flavor)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("database", &self.database)
            .finish_non_exhaustive()
    }
}

impl SybaseConfig {
    pub fn from_env_source(driver: DriverConfig, env: &dyn EnvSource, flavor: Flavor) -> Result<Self> {
        let declared = crate::config::data_sources(env);
        let ds = driver.data_source.data_source.clone();
        let pre_aggs = driver.data_source.pre_aggregations;
        let read = |origin: &str| -> Result<Option<String>> {
            let key = crate::config::env_key(origin, &declared, Some(&ds), pre_aggs)?;
            Ok(env.get(&key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
        };
        let label = if flavor == Flavor::Ase { "SAP ASE" } else { "SAP IQ" };
        let source = &driver.data_source;
        let host = source.host.clone().filter(|h| !h.trim().is_empty()).ok_or_else(|| DriverError::Config(format!("{label} needs CUBEJS_DB_HOST")))?;
        let user = source.user.clone().filter(|u| !u.is_empty()).ok_or_else(|| DriverError::Config(format!("{label} needs CUBEJS_DB_USER")))?;
        let database = source.database.clone().filter(|d| !d.trim().is_empty());
        if let Some(db) = &database {
            if !db.chars().all(|c| c.is_alphanumeric() || c == '_') {
                return Err(DriverError::Config(format!("{db} is not a database name")));
            }
        }
        Ok(Self {
            port: source.port.unwrap_or(if flavor == Flavor::Ase { 5000 } else { 2638 }),
            password: source.password.clone().unwrap_or_default(),
            server: read("CUBEJS_DB_SYBASE_SERVER")?.unwrap_or_default(),
            charset: read("CUBEJS_DB_SYBASE_CHARSET")?.unwrap_or_else(|| "utf8".to_string()),
            host: host.trim().to_string(),
            user,
            database,
            flavor,
            driver,
        })
    }
}

/// `value` as an SQL literal.
pub fn literal(value: &Value) -> String {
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
            (None, '?') => {
                let v = next.next().ok_or_else(|| DriverError::Query("more ? than parameters".to_string()))?;
                out.push_str(&literal(v));
            }
            (None, c) => out.push(c),
        }
    }
    Ok(out)
}

/// The generic type of an ASE or IQ column type.
pub fn generic_of(type_name: &str) -> GenericType {
    match type_name.to_ascii_lowercase().trim() {
        "tinyint" | "smallint" | "int" | "integer" | "intn" | "unsigned smallint" | "unsigned tinyint" => GenericType::Int,
        "bigint" | "unsigned int" | "unsigned bigint" => GenericType::Bigint,
        "numeric" | "decimal" | "numericn" | "decimaln" | "money" | "smallmoney" | "moneyn" => GenericType::Decimal(None),
        "real" => GenericType::Float,
        "float" | "double" | "floatn" => GenericType::Double,
        "bit" => GenericType::Boolean,
        "date" | "daten" => GenericType::Date,
        "datetime" | "smalldatetime" | "datetimn" | "bigdatetime" | "bigdatetimen" | "timestamp" => GenericType::Timestamp,
        "char" | "varchar" | "nchar" | "nvarchar" | "unichar" | "univarchar" | "sysname" | "longsysname" => GenericType::String,
        _ => GenericType::Text,
    }
}

fn column_type(col: &tds::ColumnFormat) -> GenericType {
    match col.type_id {
        48 | 52 | 56 | 176 | 64 | 65 => GenericType::Int,
        38 => if col.size == 8 { GenericType::Bigint } else { GenericType::Int },
        191 | 66 | 67 | 68 => GenericType::Bigint,
        106 | 108 | 60 | 122 | 110 => GenericType::Decimal(None),
        59 => GenericType::Float,
        62 | 109 => GenericType::Double,
        50 | 104 => GenericType::Boolean,
        49 | 123 => GenericType::Date,
        61 | 58 | 111 | 187 => GenericType::Timestamp,
        47 | 39 | 175 => GenericType::String,
        _ => GenericType::Text,
    }
}

pub struct SybaseDriver {
    config: SybaseConfig,
    conn: Mutex<Option<tds::Connection>>,
}

impl std::fmt::Debug for SybaseDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SybaseDriver").field("config", &self.config).finish_non_exhaustive()
    }
}

impl SybaseDriver {
    pub fn new(config: SybaseConfig) -> Result<Self> {
        Ok(Self { config, conn: Mutex::new(None) })
    }

    async fn connect(&self) -> Result<tds::Connection> {
        let c = &self.config;
        let mut conn = tds::Connection::connect(&c.host, c.port, &c.user, &c.password, &c.server, &c.charset).await?;
        if c.flavor == Flavor::Ase {
            conn.execute("set quoted_identifier on").await?;
        }
        if let Some(db) = &c.database {
            conn.execute(&format!("use {db}")).await?;
        }
        Ok(conn)
    }

    async fn run(&self, sql: &str, params: &[Value]) -> Result<QueryResult> {
        let sql = inline_params(sql, params)?;
        let mut guard = self.conn.lock().await;
        if guard.is_none() {
            *guard = Some(self.connect().await?);
        }
        let result = guard.as_mut().expect("just set").execute(&sql).await;
        let answers = match result {
            Ok(a) => a,
            Err(e) => {
                if matches!(e, DriverError::Connection { .. }) {
                    *guard = None;
                }
                return Err(e);
            }
        };
        // The last result set is the statement's.
        let Some(answer) = answers.into_iter().last() else {
            return Ok(QueryResult::new(Vec::new(), Vec::new()));
        };
        let columns = answer.columns.iter().map(|c| Column::new(c.name.clone(), column_type(c))).collect();
        Ok(QueryResult::new(columns, answer.rows))
    }
}

/// schema → table → columns from a catalog query's rows.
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
impl Driver for SybaseDriver {
    fn config(&self) -> &DriverConfig {
        &self.config.driver
    }

    async fn test_connection(&self) -> Result<()> {
        self.run("SELECT 1", &[]).await.map(drop)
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
        format!("SELECT TOP {limit} * FROM ({query}) t")
    }

    fn information_schema_query(&self) -> String {
        match self.config.flavor {
            Flavor::Ase => ASE_SCHEMA_SQL,
            Flavor::Iq => IQ_SCHEMA_SQL,
        }
        .to_string()
    }

    async fn tables_schema(&self) -> Result<DatabaseStructure> {
        let data = self.run(&self.information_schema_query(), &[]).await?;
        Ok(tables_schema_from_rows(&data))
    }

    async fn release(&self) -> Result<()> {
        *self.conn.lock().await = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
