//! `FederatedDriver`: runs the planner's Postgres SQL in DataFusion over the
//! tables of several connections, each read through its own driver.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use datafusion::arrow::datatypes::DataType;
use datafusion::catalog::{
    CatalogProvider, MemoryCatalogProvider, MemorySchemaProvider, SchemaProvider,
};
use datafusion::common::{ParamValues, ScalarValue, TableReference};
use datafusion::config::Dialect;
use datafusion::error::DataFusionError;
use datafusion::execution::disk_manager::{DiskManagerBuilder, DiskManagerMode};
use datafusion::execution::memory_pool::GreedyMemoryPool;
use datafusion::execution::runtime_env::RuntimeEnvBuilder;
use datafusion::execution::SessionStateBuilder;
use datafusion::prelude::{SQLOptions, SessionConfig, SessionContext};
use futures::future::BoxFuture;
use serde_json::Value;
use tokio::sync::Mutex;

use super::source::SourceTable;
use crate::config::DriverConfig;
use crate::driver::Driver;
use crate::error::{DriverError, Result};
use crate::types::{Column, DatabaseStructure, GenericType, QueryOptions, QueryResult};

/// Builds the driver of a source connection by name.
pub type ChildFactory =
    Arc<dyn Fn(String) -> BoxFuture<'static, Result<Arc<dyn Driver>>> + Send + Sync>;

/// `CUBEJS_FEDERATION_MEMORY_MB` default.
pub const DEFAULT_MEMORY_MB: usize = 1024;

/// `CUBEJS_FEDERATION_MEMORY_MB` from the process environment (default
/// 1024; an unreadable or zero value is the default too).
pub fn memory_mb_from_env() -> usize {
    std::env::var("CUBEJS_FEDERATION_MEMORY_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_MEMORY_MB)
}

/// A driver over the connections `sources`, which joins their tables in
/// DataFusion.
///
/// - Tables are named `"connection"."schema"."table"`; a connection outside
///   `sources` is refused.
/// - Each child driver is made once by `children` and kept until
///   [`Driver::release`]. A child must carry its `CUBEJS_DB_TYPE` in
///   `config().data_source.db_type` (`DriverFactory::create` leaves it
///   empty): the filters sent to it depend on it (SQLite compares dates as
///   text).
/// - Every query runs in a fresh `SessionContext` whose memory pool holds
///   `memory_mb` MB, with no spilling to disk; the rows read from the sources
///   count against it.
/// - A scan reads at most `max_rows` rows of a table: more fails the query.
pub struct FederatedDriver {
    config: DriverConfig,
    sources: Vec<String>,
    children: ChildFactory,
    memory_mb: usize,
    max_rows: usize,
    made: Mutex<HashMap<String, Arc<dyn Driver>>>,
}

impl FederatedDriver {
    pub fn new(
        config: DriverConfig,
        sources: Vec<String>,
        children: ChildFactory,
        memory_mb: usize,
        max_rows: usize,
    ) -> Self {
        Self {
            config,
            sources,
            children,
            memory_mb,
            max_rows,
            made: Mutex::new(HashMap::new()),
        }
    }

    /// The connections this driver reads.
    pub fn sources(&self) -> &[String] {
        &self.sources
    }

    /// The child driver of `connection`, made on first use.
    async fn child(&self, connection: &str) -> Result<Arc<dyn Driver>> {
        if let Some(driver) = self.made.lock().await.get(connection) {
            return Ok(driver.clone());
        }
        // Built without the lock: a slow source does not hold up the others.
        let driver = (self.children)(connection.to_string()).await?;
        // The pushdown depends on the source's type (SQLite compares dates
        // as text), so a child without it is refused, never cached.
        if driver.config().data_source.db_type.is_none() {
            let _ = driver.release().await;
            return Err(DriverError::Config(format!(
                "Federação: a conexão {connection} não informa o tipo do banco (CUBEJS_DB_TYPE)"
            )));
        }
        let mut made = self.made.lock().await;
        if let Some(existing) = made.get(connection) {
            // Another query built it meanwhile: keep the first one.
            let existing = existing.clone();
            drop(made);
            let _ = driver.release().await;
            return Ok(existing);
        }
        made.insert(connection.to_string(), driver.clone());
        Ok(driver)
    }

    fn memory_error(&self) -> DriverError {
        DriverError::Query(format!(
            "Federação: a consulta passou do limite de memória de {} MB (CUBEJS_FEDERATION_MEMORY_MB)",
            self.memory_mb
        ))
    }

    /// The driver error of a DataFusion error: the memory message, a source
    /// failure as it is, or `Federação: {erro}`.
    fn failure(&self, e: DataFusionError) -> DriverError {
        let root = e.find_root();
        match root {
            DataFusionError::ResourcesExhausted(_) => return self.memory_error(),
            DataFusionError::External(inner) => {
                let text = inner.to_string();
                if text.starts_with("Federação: ") {
                    return DriverError::Query(text);
                }
                return DriverError::Query(format!("Federação: {text}"));
            }
            _ => {}
        }
        let text = e.to_string();
        if text.contains("Resources exhausted") {
            return self.memory_error();
        }
        DriverError::Query(format!("Federação: {}", root))
    }

    fn session(&self) -> std::result::Result<SessionContext, DataFusionError> {
        let pool = GreedyMemoryPool::new(self.memory_mb.saturating_mul(1024 * 1024));
        let runtime = RuntimeEnvBuilder::new()
            .with_memory_pool(Arc::new(pool))
            .with_disk_manager_builder(
                DiskManagerBuilder::default().with_mode(DiskManagerMode::Disabled),
            )
            .build_arc()?;
        let mut config = SessionConfig::new();
        let options = config.options_mut();
        options.sql_parser.dialect = Dialect::PostgreSQL;
        // `::timestamptz` reads text in UTC, the Postgres driver's session zone.
        options.execution.time_zone = Some("+00:00".to_string());
        let state = SessionStateBuilder::new()
            .with_config(config)
            .with_runtime_env(runtime)
            .with_default_features()
            .build();
        Ok(SessionContext::new_with_state(state))
    }

    /// The columns of `schema.table` on `connection`: `table_column_types`,
    /// or the table's entry in `tables_schema` where that does not answer
    /// (SQLite has no `information_schema`).
    async fn columns(
        &self,
        connection: &str,
        driver: &dyn Driver,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Column>> {
        let fail = |e: &dyn std::fmt::Display| {
            DriverError::Query(format!(
                "Federação: a conexão {connection} falhou ao ler {schema}.{table}: {e}"
            ))
        };
        let first = match driver
            .table_column_types(&format!("{schema}.{table}"))
            .await
        {
            Ok(columns) if !columns.is_empty() => return Ok(columns),
            Ok(_) => None,
            Err(e) => Some(e),
        };
        match driver.tables_schema().await {
            Ok(structure) => match structure.get(schema).and_then(|s| s.get(table)) {
                Some(columns) if !columns.is_empty() => Ok(columns
                    .iter()
                    .map(|c| {
                        Column::new(
                            c.name.clone(),
                            driver.to_generic_type(&c.type_.to_lowercase(), None, None),
                        )
                    })
                    .collect()),
                _ => Err(match first {
                    Some(e) => fail(&e),
                    None => fail(&"a tabela não existe"),
                }),
            },
            Err(e) => Err(fail(&first.unwrap_or(e))),
        }
    }

    async fn run(&self, sql: &str, params: &[Value]) -> Result<QueryResult> {
        let ctx = self.session().map_err(|e| self.failure(e))?;
        let state = ctx.state();
        let statement = state
            .sql_to_statement(sql, &Dialect::PostgreSQL)
            .map_err(|e| self.failure(e))?;
        let references = state
            .resolve_table_references(&statement)
            .map_err(|e| self.failure(e))?;

        let mut catalogs: BTreeMap<String, Arc<MemoryCatalogProvider>> = BTreeMap::new();
        for reference in references {
            let TableReference::Full {
                catalog,
                schema,
                table,
            } = &reference
            else {
                return Err(DriverError::Query(format!(
                    "Federação: a tabela {reference} precisa do nome completo \"conexão\".\"schema\".\"tabela\""
                )));
            };
            let (catalog, schema, table) = (catalog.as_ref(), schema.as_ref(), table.as_ref());
            if !self.sources.iter().any(|s| s == catalog) {
                return Err(DriverError::Query(format!(
                    "Federação: a conexão {catalog} não faz parte da organização"
                )));
            }
            let driver = self.child(catalog).await.map_err(|e| {
                own_message(e).unwrap_or_else(|e| {
                    DriverError::Query(format!(
                        "Federação: a conexão {catalog} falhou ao ler {schema}.{table}: {e}"
                    ))
                })
            })?;
            let columns = self
                .columns(catalog, driver.as_ref(), schema, table)
                .await?;
            let provider = catalogs
                .entry(catalog.to_string())
                .or_insert_with(|| Arc::new(MemoryCatalogProvider::new()));
            let schema_provider = match provider.schema(schema) {
                Some(s) => s,
                None => {
                    let s: Arc<dyn SchemaProvider> = Arc::new(MemorySchemaProvider::new());
                    provider
                        .register_schema(schema, s.clone())
                        .map_err(|e| self.failure(e))?;
                    s
                }
            };
            if !schema_provider.table_exist(table) {
                let source = SourceTable::new(catalog, schema, table, driver, columns)
                    .with_max_rows(self.max_rows);
                schema_provider
                    .register_table(table.to_string(), Arc::new(source))
                    .map_err(|e| self.failure(e))?;
            }
        }
        for (name, catalog) in catalogs {
            ctx.register_catalog(name, catalog);
        }

        let state = ctx.state();
        let plan = state
            .statement_to_plan(statement)
            .await
            .map_err(|e| self.failure(e))?;
        // Reads only: no DDL, DML or `SET`.
        SQLOptions::new()
            .with_allow_ddl(false)
            .with_allow_dml(false)
            .with_allow_statements(false)
            .verify_plan(&plan)
            .map_err(|e| self.failure(e))?;
        let values: Vec<ScalarValue> = params.iter().map(param).collect();
        let plan = plan
            .with_param_values(ParamValues::List(
                values.into_iter().map(Into::into).collect(),
            ))
            .map_err(|e| self.failure(e))?;
        let frame = ctx
            .execute_logical_plan(plan)
            .await
            .map_err(|e| self.failure(e))?;
        let schema = Arc::new(frame.schema().as_arrow().clone());
        let batches = frame.collect().await.map_err(|e| self.failure(e))?;
        let (columns, rows) = super::convert::result_rows(schema, &batches)?;
        Ok(QueryResult::new(columns, rows))
    }
}

/// `Ok(e)` for this driver's own configuration errors, which already name
/// the connection and pass as they are; `Err(e)` for anything to wrap.
fn own_message(e: DriverError) -> std::result::Result<DriverError, DriverError> {
    match e {
        DriverError::Config(m) if m.starts_with("Federação: ") => Ok(DriverError::Config(m)),
        other => Err(other),
    }
}

/// A parameter as Postgres receives it from the driver: text.
fn param(v: &Value) -> ScalarValue {
    ScalarValue::Utf8(match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    })
}

#[async_trait]
impl Driver for FederatedDriver {
    fn config(&self) -> &DriverConfig {
        &self.config
    }

    /// Tests every source; the first failure names its connection.
    async fn test_connection(&self) -> Result<()> {
        for connection in &self.sources {
            let result = match self.child(connection).await {
                Ok(driver) => driver.test_connection().await,
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                return Err(own_message(e).unwrap_or_else(|e| {
                    DriverError::Query(format!("Federação: a conexão {connection} falhou: {e}"))
                }));
            }
        }
        Ok(())
    }

    /// Every source's health check; the notes of the degraded ones, joined.
    async fn health_check(&self) -> Result<Option<String>> {
        let mut notes = Vec::new();
        for connection in &self.sources {
            let result = match self.child(connection).await {
                Ok(driver) => driver.health_check().await,
                Err(e) => Err(e),
            };
            match result {
                Ok(None) => {}
                Ok(Some(note)) => notes.push(format!("{connection}: {note}")),
                Err(e) => {
                    return Err(own_message(e).unwrap_or_else(|e| {
                        DriverError::Query(format!("Federação: a conexão {connection} falhou: {e}"))
                    }))
                }
            }
        }
        Ok((!notes.is_empty()).then(|| notes.join("; ")))
    }

    async fn query(
        &self,
        sql: &str,
        params: &[Value],
        _options: &QueryOptions,
    ) -> Result<QueryResult> {
        self.run(sql, params).await
    }

    fn quote_identifier(&self, identifier: &str) -> String {
        crate::sql::quote_identifier(identifier)
    }

    /// Arrow type names (`Int64`, `Utf8`, `Timestamp(µs, None)`, ...) map
    /// like the result columns; anything else as the base driver maps it.
    fn to_generic_type(
        &self,
        db_type: &str,
        precision: Option<i64>,
        scale: Option<i64>,
    ) -> GenericType {
        match db_type.parse::<DataType>() {
            Ok(dt) => super::convert::generic_type(&dt),
            Err(_) => crate::types::to_generic_type(
                db_type,
                precision,
                scale,
                self.config.precise_decimal_in_cubestore,
            ),
        }
    }

    fn read_only(&self) -> bool {
        true
    }

    /// The sources' schemas, keyed `"<conn>.<schema>"`.
    async fn tables_schema(&self) -> Result<DatabaseStructure> {
        let mut all = DatabaseStructure::new();
        for connection in &self.sources {
            let structure = match self.child(connection).await {
                Ok(driver) => driver.tables_schema().await,
                Err(e) => Err(e),
            }
            .map_err(|e| {
                own_message(e).unwrap_or_else(|e| {
                    DriverError::Query(format!("Federação: a conexão {connection} falhou: {e}"))
                })
            })?;
            for (schema, tables) in structure {
                all.insert(format!("{connection}.{schema}"), tables);
            }
        }
        Ok(all)
    }

    /// Releases the children this driver made.
    async fn release(&self) -> Result<()> {
        let made: Vec<_> = self.made.lock().await.drain().collect();
        let mut first = None;
        for (_, driver) in made {
            if let Err(e) = driver.release().await {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }
}
