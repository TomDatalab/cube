//! [`QueryService::load`] backed by the `cubeorch` crate: the query is planned
//! by `cubeplanner`, then executed through the orchestrator's cache and queue.
//!
//! This is the Rust replacement for `ApiGateway.load` →
//! `OrchestratorApi.executeQuery`.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use cubeconfig::data_source::key_by_data_source;
use cubeconfig::CubeConfig;
use cubedriver::{Driver, DriverConfig, DriverFactory as DriverBuilder, EnvSource, ProcessEnv};
use cubeorch::api::{LoadOutcome, LoadService, OrchestratorApi, QueryCompilerFn};
use cubeorch::types::QueryBody;
use cubeorch::{OrchError, QueryOrchestrator, QueryOrchestratorOptions};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

use crate::error::ApiError;
use crate::rbac::federation::{
    federation_env, is_federated_name, FEDERATED_DB_TYPE, FEDERATION_SOURCES_VAR,
};
use crate::planner_adapter::PlannerQueryService;
use crate::services::{NormalizedRequest, QueryService, RequestContext};

/// The data sources `cube.yml` declares, as the `CUBEJS_*` variables a driver
/// reads, and each one's database type. Set once at start-up.
struct DeclaredDataSources {
    env: HashMap<String, String>,
    db_types: HashMap<String, String>,
    /// From RBAC, which is the only source of data source settings: what it
    /// declares wins over the process environment (a `.env` line left from
    /// before the import, say).
    authoritative: bool,
}

static DECLARED: OnceLock<DeclaredDataSources> = OnceLock::new();

/// Makes the data sources of `cube.yml` reachable by name.
///
/// A driver is configured from `CUBEJS_*` variables, so a data source only
/// `cube.yml` declares (`CUBEJS_DS_<NAME>_*` unset) would otherwise have no
/// host, type or credentials. Each declared field is offered under the
/// variable it stands for; a variable that is set still wins, as it does in
/// `cube.yml` itself.
pub fn declare_data_sources(config: &CubeConfig) {
    let declared = declared(config, HashMap::new(), &BTreeMap::new(), false);
    // A second call (a test, say) keeps the first; the file is read once.
    let _ = DECLARED.set(declared);
}

/// Like [`declare_data_sources`] for the data sources RBAC holds: `extra` is
/// every stored setting as the variable a driver reads (driver-specific ones
/// included), and the declared values win over the process environment.
/// `federated` is each organization's federated data source with its
/// connections ([`crate::rbac::federation::federated_sources`]): declared
/// too, though neither `cube.yml` nor RBAC's tables hold them.
pub fn declare_data_sources_from_rbac(
    config: &CubeConfig,
    extra: HashMap<String, String>,
    federated: &BTreeMap<String, Vec<String>>,
) {
    let _ = DECLARED.set(declared(config, extra, federated, true));
}

fn declared(
    config: &CubeConfig,
    extra: HashMap<String, String>,
    federated: &BTreeMap<String, Vec<String>>,
    authoritative: bool,
) -> DeclaredDataSources {
    let mut env = extra;
    let mut db_types = HashMap::new();

    // A real data source keeps its name: a federated one never shadows it.
    let federated: BTreeMap<String, Vec<String>> = federated
        .iter()
        .filter(|(name, _)| !config.data_sources.contains_key(*name))
        .map(|(name, sources)| (name.clone(), sources.clone()))
        .collect();
    let names: Vec<&str> = config
        .data_sources
        .keys()
        .chain(federated.keys())
        .map(String::as_str)
        .collect();
    env.insert("CUBEJS_DATASOURCES".to_string(), names.join(","));
    env.extend(federation_env(&federated));
    for name in federated.keys() {
        db_types.insert(name.clone(), FEDERATED_DB_TYPE.to_string());
    }

    for (name, source) in &config.data_sources {
        let mut set = |var: &str, value: Option<String>| {
            if let Some(value) = value {
                env.insert(key_by_data_source(var, name), value);
            }
        };
        set("CUBEJS_DB_TYPE", Some(source.db_type.clone()));
        set("CUBEJS_DB_URL", source.url.clone());
        set("CUBEJS_DB_HOST", source.host.clone());
        set("CUBEJS_DB_PORT", source.port.map(|port| port.to_string()));
        set("CUBEJS_DB_NAME", source.database.clone());
        set("CUBEJS_DB_SCHEMA", source.schema.clone());
        set("CUBEJS_DB_USER", source.user.clone());
        set("CUBEJS_DB_PASS", source.password.clone());
        set("CUBEJS_DB_SSL", source.ssl.then(|| "true".to_string()));
        set("CUBEJS_DB_MAX_POOL", source.max_pool.map(|n| n.to_string()));
        set("CUBEJS_DB_EXPORT_BUCKET", source.export_bucket.clone());
        set(
            "CUBEJS_DB_EXPORT_BUCKET_TYPE",
            source.export_bucket_type.clone(),
        );

        if !source.db_type.trim().is_empty() {
            db_types.insert(name.clone(), source.db_type.clone());
        }
    }

    DeclaredDataSources {
        env,
        db_types,
        authoritative,
    }
}

/// The database type `cube.yml` declares for `data_source`.
pub(crate) fn declared_db_type(data_source: &str) -> Option<String> {
    DECLARED.get()?.db_types.get(data_source).cloned()
}

/// The federated data sources declared ([`declare_data_sources_from_rbac`]),
/// sorted; none before a declaration.
pub(crate) fn declared_federated_names() -> Vec<String> {
    let Some(declared) = DECLARED.get() else {
        return Vec::new();
    };
    let mut names: Vec<String> = declared
        .db_types
        .iter()
        .filter(|(_, db_type)| db_type.as_str() == FEDERATED_DB_TYPE)
        .map(|(name, _)| name.clone())
        .collect();
    names.sort();
    names
}

/// The process environment, falling back to what `cube.yml` declares.
struct DeclaredEnv;

impl EnvSource for DeclaredEnv {
    fn get(&self, key: &str) -> Option<String> {
        declared_lookup(DECLARED.get(), key, |k| ProcessEnv.get(k))
    }
}

/// The settings of a data source the Data Source form edits, as `default`
/// names them.
pub const MANAGED_FIELDS: &[&str] = &[
    "CUBEJS_DB_TYPE",
    "CUBEJS_DB_URL",
    "CUBEJS_DB_HOST",
    "CUBEJS_DB_PORT",
    "CUBEJS_DB_NAME",
    "CUBEJS_DB_SCHEMA",
    "CUBEJS_DB_USER",
    "CUBEJS_DB_PASS",
    "CUBEJS_DB_SSL",
];

fn managed(d: &DeclaredDataSources, key: &str) -> bool {
    d.db_types.keys().any(|name| {
        MANAGED_FIELDS
            .iter()
            .any(|field| key_by_data_source(field, name) == key)
    })
}

fn declared_lookup(
    declared: Option<&DeclaredDataSources>,
    key: &str,
    process: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let value = declared.and_then(|d| d.env.get(key).cloned());
    // The declared list is already the union of the file and
    // `CUBEJS_DATASOURCES`, so it wins over the variable alone; with RBAC
    // every declared value does.
    let wins = key == "CUBEJS_DATASOURCES" || declared.is_some_and(|d| d.authoritative);
    if wins && value.is_some() {
        return value;
    }
    // A setting the Data Source page manages is RBAC's alone: one it
    // cleared must not come back from a `.env` line.
    if declared.is_some_and(|d| d.authoritative && managed(d, key)) {
        return None;
    }
    process(key).or(value)
}

/// Builds a driver per data source name, as `driverFactory` did in `cube.js`.
///
/// A `federated` data source is built here, not by `cubedriver`'s factory:
/// a `FederatedDriver` over the connections its
/// `CUBEJS_DS_<NAME>_FEDERATION_SOURCES` lists, each child made by this same
/// factory.
pub fn driver_factory() -> cubeorch::DriverFactory {
    driver_factory_over(Arc::new(DeclaredEnv))
}

fn driver_factory_over(env: Arc<dyn EnvSource>) -> cubeorch::DriverFactory {
    Arc::new(move |data_source: String| {
        let env = env.clone();
        Box::pin(async move { make_driver(env, &data_source) })
    })
}

/// The Azure Storage account of the connection `data_source`, to list and
/// download its files (pipelines); an error when it is not one.
#[cfg(feature = "all-drivers")]
pub(crate) fn azure_storage(data_source: &str) -> Result<cubedriver::azure_storage::AzureStorageDriver, String> {
    use cubedriver::azure_storage::{AzureStorageConfig, AzureStorageDriver};
    let env: Arc<dyn EnvSource> = Arc::new(DeclaredEnv);
    let config = DriverConfig::from_env_source(env.as_ref(), Some(data_source), false).map_err(|e| e.to_string())?;
    if config.data_source.db_type.as_deref() != Some("azurestorage") {
        return Err(format!("{data_source} is not an Azure Storage connection"));
    }
    let azure = AzureStorageConfig::from_env_source(config, env.as_ref()).map_err(|e| e.to_string())?;
    AzureStorageDriver::new(azure).map_err(|e| e.to_string())
}

fn make_driver(env: Arc<dyn EnvSource>, data_source: &str) -> Result<Arc<dyn Driver>, OrchError> {
    let source = if data_source == "default" {
        None
    } else {
        Some(data_source)
    };

    // `from_env_source` sets `data_source.db_type`, which a federated
    // driver needs of each child (its pushdown depends on it).
    let config = DriverConfig::from_env_source(env.as_ref(), source, false)
        .map_err(|e| OrchError::Driver(e.to_string()))?;
    let db_type = config.data_source.db_type.clone().ok_or_else(|| {
        OrchError::Driver(format!(
            "CUBEJS_DB_TYPE is not set for the {data_source} data source"
        ))
    })?;

    #[cfg(feature = "federation")]
    if db_type == FEDERATED_DB_TYPE {
        return Ok(federated_driver(env, data_source, config));
    }

    // An Azure Storage account runs its statements on another connection
    // (`CUBEJS_DS_<NAME>_AZURE_QUERY_CONNECTION`), made here as any other.
    #[cfg(feature = "all-drivers")]
    if db_type == "azurestorage" {
        use cubedriver::azure_storage::{AzureStorageConfig, AzureStorageDriver, EngineFactory};
        let azure = AzureStorageConfig::from_env_source(config, env.as_ref())
            .map_err(|e| OrchError::Driver(e.to_string()))?;
        let own = data_source.to_string();
        let engine: EngineFactory = Arc::new(move |connection: String| {
            let env = env.clone();
            let own = own.clone();
            Box::pin(async move {
                if connection == own {
                    return Err(cubedriver::DriverError::Config(
                        "An Azure Storage connection cannot run its statements on itself".to_string(),
                    ));
                }
                make_driver(env, &connection)
                    .map_err(|e| cubedriver::DriverError::Config(e.to_string()))
            })
        });
        let driver = AzureStorageDriver::new(azure)
            .map_err(|e| OrchError::Driver(e.to_string()))?
            .with_engine(engine);
        return Ok(Arc::new(driver));
    }

    // The connector's own settings come from what RBAC declares too (the
    // process environment no longer holds them), falling back to the process.
    let driver: Arc<dyn Driver> = DriverBuilder::create_with_env(&db_type, config, env.as_ref())
        .map_err(|e| OrchError::Driver(e.to_string()))?;

    Ok(driver)
}

/// The connections `CUBEJS_DS_<NAME>_FEDERATION_SOURCES` lists for the
/// federated data source `name`. A federated data source listed there is
/// left out: one never reads another (nor itself).
#[cfg_attr(not(feature = "federation"), allow(dead_code))]
fn federation_sources_of(env: &dyn EnvSource, name: &str) -> Vec<String> {
    let listed = env
        .get(&key_by_data_source(FEDERATION_SOURCES_VAR, name))
        .unwrap_or_default();
    let mut sources: Vec<String> = listed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| {
            !is_federated_name(s)
                && env.get(&key_by_data_source("CUBEJS_DB_TYPE", s)).as_deref()
                    != Some(FEDERATED_DB_TYPE)
        })
        .map(str::to_string)
        .collect();
    sources.sort();
    sources.dedup();
    sources
}

#[cfg(feature = "federation")]
fn federated_driver(env: Arc<dyn EnvSource>, name: &str, config: DriverConfig) -> Arc<dyn Driver> {
    use cubedriver::federation::{
        max_rows_from_env, memory_mb_from_env, ChildFactory, FederatedDriver,
    };

    let sources = federation_sources_of(env.as_ref(), name);
    let children: ChildFactory = Arc::new(move |connection: String| {
        let env = env.clone();
        Box::pin(async move {
            make_driver(env, &connection).map_err(|e| cubedriver::DriverError::Config(e.to_string()))
        })
    });
    Arc::new(FederatedDriver::new(
        config,
        sources,
        children,
        memory_mb_from_env(),
        max_rows_from_env(),
    ))
}

/// Serves `/v1/load` (orchestrated) and delegates `/v1/sql` and
/// `/v1/dry-run` to the planner, which needs no orchestrator.
pub struct OrchestratedQueryService {
    planner: Arc<PlannerQueryService>,
    data_source: String,
    load: LoadService,
}

impl std::fmt::Debug for OrchestratedQueryService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OrchestratedQueryService")
            .finish_non_exhaustive()
    }
}

impl OrchestratedQueryService {
    /// The orchestrator entry point, shared with the SQL API so both run
    /// through one cache and one queue.
    pub fn api(&self) -> &Arc<cubeorch::api::OrchestratorApi> {
        self.load.api()
    }

    pub fn planner(&self) -> &Arc<PlannerQueryService> {
        &self.planner
    }

    pub fn new(
        planner: Arc<PlannerQueryService>,
        orchestrator: Arc<QueryOrchestrator>,
        data_source: String,
        db_type: Option<String>,
        dev_mode: bool,
    ) -> Self {
        let data_source_for_compiler = data_source.clone();
        // `dbType` is per data source, `extDbType` is the external store.
        let own_data_source = data_source.clone();
        let db_type_fn: Option<cubeorch::api::DbTypeFn> = Some(Arc::new(move |name: &str| {
            if name == own_data_source {
                db_type.clone().or_else(|| declared_db_type(name))
            } else {
                declared_db_type(name)
            }
        }));
        let api = OrchestratorApi::new(orchestrator).with_db_types(db_type_fn, None);
        // `LoadService`'s own compiler is only used by callers that do not
        // hold a plan already; `load` below plans once and runs the body
        // directly, so the query is never planned twice per request.
        let compiler = Self::compiler(planner.clone(), data_source_for_compiler);

        Self {
            planner,
            data_source,
            load: LoadService::new(api, compiler, dev_mode),
        }
    }

    /// Builds the orchestrator's `QueryBody` by planning the normalized query.
    ///
    /// Refresh-key queries and pre-aggregation descriptions are not produced
    /// yet: `cubeplanner::plan` returns the statement and its parameters, so
    /// a result is cached by its SQL rather than invalidated by a refresh key.
    fn compiler(planner: Arc<PlannerQueryService>, data_source: String) -> QueryCompilerFn {
        Arc::new(move |normalized_query: Value, security_context: Value| {
            let planner = planner.clone();
            let data_source = data_source.clone();

            Box::pin(async move {
                let statement = planner
                    .plan_value(&normalized_query, &security_context)
                    .await
                    .map_err(|failure| {
                        if failure.user_error {
                            OrchError::Execution(failure.message)
                        } else {
                            OrchError::Orchestration(failure.message)
                        }
                    })?;

                Ok(QueryBody {
                    query: Some(statement.sql),
                    // A `NULL` parameter is sent as an empty string, like the
                    // driver layer does for a bound `null`.
                    values: Some(
                        statement
                            .params
                            .into_iter()
                            .map(Option::unwrap_or_default)
                            .collect(),
                    ),
                    data_source: Some(statement.data_source.unwrap_or(data_source)),
                    ..QueryBody::default()
                })
            })
        })
    }
}

impl OrchestratedQueryService {
    /// One statement on `data_source` through the orchestrator, so it shares
    /// the queue and the connection pools with `/v1/load`; `fresh`: past the
    /// cache (the SQL runner's statements). Its rows come back as they are,
    /// under the `data` key.
    async fn run_statement(
        &self,
        ctx: &RequestContext,
        data_source: &str,
        sql: String,
        fresh: bool,
    ) -> Result<Value, ApiError> {
        let body = QueryBody {
            query: Some(sql),
            values: Some(Vec::new()),
            data_source: Some(data_source.to_string()),
            request_id: Some(ctx.request_id.clone()),
            force_no_cache: fresh,
            ..QueryBody::default()
        };
        // The orchestrator answers "continue wait" after its timeout; the
        // runner has no polling contract, so it asks again a few times.
        for _ in 0..6 {
            match self.load.api().execute_query(&body).await.map_err(orch_error)? {
                LoadOutcome::Result(fetched) => return Ok(json!({ "data": fetched.data })),
                LoadOutcome::ContinueWait { .. } => continue,
                _ => return Err(ApiError::internal()),
            }
        }
        Err(ApiError::new(
            axum::http::StatusCode::GATEWAY_TIMEOUT,
            "The query is still running, try again",
        ))
    }
}

#[async_trait]
impl QueryService for OrchestratedQueryService {
    fn data_sources(&self) -> Option<Arc<crate::planner_adapter::DataSources>> {
        Some(self.planner.data_sources())
    }

    async fn load(
        &self,
        ctx: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        let normalized = request
            .queries
            .first()
            .ok_or_else(|| ApiError::bad_request("Query param is required"))?;
        let query = serde_json::to_value(normalized).map_err(|_| ApiError::internal())?;

        // One plan gives both the statement to run and the alias map the
        // response needs, like a single `getSql` call in Node.js. It is the
        // plan the request's join check runs on.
        let statement = self.planner.plan_query(ctx, &request, 0).await?;

        let body = QueryBody {
            query: Some(statement.sql),
            // A `NULL` parameter is sent as an empty string, like the driver
            // layer does for a bound `null`.
            values: Some(
                statement
                    .params
                    .into_iter()
                    .map(Option::unwrap_or_default)
                    .collect(),
            ),
            data_source: Some(
                statement
                    .data_source
                    .clone()
                    .unwrap_or_else(|| self.data_source.clone()),
            ),
            request_id: Some(ctx.request_id.clone()),
            ..QueryBody::default()
        };

        let outcome = self
            .load
            .api()
            .execute_query(&body)
            .await
            .map_err(orch_error)?;

        let mut result = cubeorch::api::LoadResult { query, outcome };
        rename_result_keys(&mut result, &statement.alias_name_to_member);

        // `Continue wait` is a 200 with an error body, which is how clients
        // know to poll (`gateway.ts:2577-2586`).
        if let LoadOutcome::ContinueWait { .. } = result.outcome {
            return Ok(self.load.prepare_result_transform_data(
                &result,
                Value::Null,
                Some(&ctx.request_id),
            ));
        }

        Ok(self.load.prepare_result_transform_data(
            &result,
            json!({ "measures": {}, "dimensions": {}, "segments": {}, "timeDimensions": {} }),
            Some(&ctx.request_id),
        ))
    }

    /// One statement on `data_source` through the orchestrator, so it shares
    /// the queue, the connection pools and the cache with `/v1/load`. Its rows
    /// come back as they are, under the `data` key.
    async fn execute_sql(
        &self,
        ctx: &RequestContext,
        data_source: &str,
        sql: String,
    ) -> Result<Value, ApiError> {
        self.run_statement(ctx, data_source, sql, false).await
    }

    async fn execute_sql_fresh(
        &self,
        ctx: &RequestContext,
        data_source: &str,
        sql: String,
    ) -> Result<Value, ApiError> {
        self.run_statement(ctx, data_source, sql, true).await
    }

    /// `load` plans through [`PlannerQueryService::plan_query`]; `sql` and
    /// `dry_run` are the planner's.
    fn checks_joins(&self) -> bool {
        true
    }

    async fn sql(
        &self,
        ctx: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        self.planner.sql(ctx, request).await
    }

    async fn dry_run(
        &self,
        ctx: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        self.planner.dry_run(ctx, request).await
    }
}

fn orch_error(err: OrchError) -> ApiError {
    match err {
        OrchError::Execution(message) => ApiError::bad_request(message),
        OrchError::NotImplemented(message) => ApiError::not_implemented(message),
        other => ApiError::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            other.to_string(),
        ),
    }
}

/// Builds the orchestrator from the environment.
pub fn orchestrator(cache_prefix: &str) -> Arc<QueryOrchestrator> {
    QueryOrchestrator::new(
        cache_prefix,
        driver_factory(),
        None,
        Arc::new(|event: &str, payload: Value| {
            tracing::info!(event, %payload, "orchestrator");
        }),
        QueryOrchestratorOptions::default(),
    )
}

/// Rewrites each row's keys from the SQL aliases to the member names, the way
/// `transformData` does in the Node.js gateway. An alias with no mapping is
/// left as it is rather than dropped.
fn rename_result_keys(result: &mut cubeorch::api::LoadResult, aliases: &HashMap<String, String>) {
    if aliases.is_empty() {
        return;
    }

    let LoadOutcome::Result(fetched) = &mut result.outcome else {
        return;
    };

    let Some(rows) = fetched.data.as_array_mut() else {
        return;
    };

    for row in rows {
        let Some(object) = row.as_object_mut() else {
            continue;
        };

        let renamed = object
            .iter()
            .map(|(alias, value)| {
                let member = aliases.get(alias).cloned().unwrap_or_else(|| alias.clone());
                (member, value.clone())
            })
            .collect();

        *object = renamed;
    }
}

#[cfg(test)]
mod declared_lookup_tests {
    use super::*;

    fn declared(authoritative: bool) -> DeclaredDataSources {
        DeclaredDataSources {
            env: [
                ("CUBEJS_DB_PASS".to_string(), "from-rbac".to_string()),
                ("CUBEJS_DATASOURCES".to_string(), "default".to_string()),
            ]
            .into(),
            db_types: [("default".to_string(), "postgres".to_string())].into(),
            authoritative,
        }
    }

    fn process(key: &str) -> Option<String> {
        match key {
            "CUBEJS_DB_PASS" => Some("from-dotenv".into()),
            "CUBEJS_DB_QUERY_TIMEOUT" => Some("30".into()),
            "CUBEJS_DATASOURCES" => Some("default,old".into()),
            "CUBEJS_DB_SCHEMA" => Some("left-in-dotenv".into()),
            _ => None,
        }
    }

    #[test]
    fn with_rbac_the_stored_value_wins_over_the_environment() {
        let d = declared(true);
        assert_eq!(declared_lookup(Some(&d), "CUBEJS_DB_PASS", process).as_deref(), Some("from-rbac"));
        // What RBAC does not hold still comes from the environment.
        assert_eq!(declared_lookup(Some(&d), "CUBEJS_DB_QUERY_TIMEOUT", process).as_deref(), Some("30"));
        assert_eq!(declared_lookup(Some(&d), "CUBEJS_DATASOURCES", process).as_deref(), Some("default"));
    }

    #[test]
    fn without_rbac_a_set_variable_wins_as_in_cube_yml() {
        let d = declared(false);
        assert_eq!(declared_lookup(Some(&d), "CUBEJS_DB_PASS", process).as_deref(), Some("from-dotenv"));
        assert_eq!(declared_lookup(Some(&d), "CUBEJS_DATASOURCES", process).as_deref(), Some("default"));
    }

    #[test]
    fn with_rbac_a_field_rbac_lacks_is_not_taken_from_the_environment() {
        // Cleared in the Playground: RBAC has no schema for `default`.
        let d = declared(true);
        assert_eq!(declared_lookup(Some(&d), "CUBEJS_DB_SCHEMA", process), None);
        // Without RBAC the environment still provides it.
        let d = declared(false);
        assert_eq!(declared_lookup(Some(&d), "CUBEJS_DB_SCHEMA", process).as_deref(), Some("left-in-dotenv"));
    }
}

#[cfg(test)]
mod federated_tests {
    use super::*;
    use cubeconfig::Env;
    use cubedriver::QueryOptions;

    /// What [`DeclaredEnv`] reads, over `declared` alone.
    struct Over(DeclaredDataSources);

    impl EnvSource for Over {
        fn get(&self, key: &str) -> Option<String> {
            declared_lookup(Some(&self.0), key, |_| None)
        }
    }

    /// `bossa` and `bossa_sfdb` (Postgres, nothing listening) and the
    /// organization's federated data source over both.
    fn declared_with_federation() -> DeclaredDataSources {
        let env = Env::new()
            .with("CUBEJS_DB_TYPE", "postgres")
            .with("CUBEJS_DB_HOST", "127.0.0.1")
            .with("CUBEJS_DB_PORT", "1");
        let mut config = CubeConfig::from_env_with(&env).unwrap();
        let default = config.data_sources.shift_remove("default").unwrap();
        for name in ["bossa", "bossa_sfdb"] {
            let mut ds = default.clone();
            ds.name = name.to_string();
            config.data_sources.insert(name.to_string(), ds);
        }
        let federated: BTreeMap<String, Vec<String>> = [(
            "bossa__federado".to_string(),
            vec!["bossa".to_string(), "bossa_sfdb".to_string()],
        )]
        .into();
        declared(&config, HashMap::new(), &federated, true)
    }

    /// A connector's own settings (`CUBEJS_DB_GEM_*`), which RBAC holds and the
    /// process environment does not, reach its driver.
    #[test]
    fn a_connector_reads_its_own_settings_from_what_rbac_declares() {
        let env = Env::new().with("CUBEJS_DB_TYPE", "sqlite").with("CUBEJS_DB_NAME", ":memory:");
        let mut config = CubeConfig::from_env_with(&env).unwrap();
        let mut ds = config.data_sources.shift_remove("default").unwrap();
        ds.name = "gem_x".to_string();
        ds.db_type = "gem".to_string();
        config.data_sources.insert("gem_x".to_string(), ds);
        let use_case = "x".repeat(120);
        let extra: HashMap<String, String> = [
            ("CUBEJS_DB_GEM_NAME", "Ada"),
            ("CUBEJS_DB_GEM_EMAIL", "ada@example.org"),
            ("CUBEJS_DB_GEM_ORGANIZATION", "example"),
            ("CUBEJS_DB_GEM_SECTOR", "Other"),
            ("CUBEJS_DB_GEM_COUNTRY", "Brazil"),
            ("CUBEJS_DB_GEM_USE_CASE", use_case.as_str()),
        ]
        .into_iter()
        .map(|(k, v)| (key_by_data_source(k, "gem_x"), v.to_string()))
        .collect();
        let env: Arc<dyn EnvSource> = Arc::new(Over(declared(&config, extra, &BTreeMap::new(), true)));
        if let Err(e) = make_driver(env, "gem_x") {
            panic!("{e}");
        }
    }

    #[test]
    fn the_federated_data_source_is_declared_with_the_others() {
        let d = declared_with_federation();
        assert_eq!(d.env["CUBEJS_DATASOURCES"], "bossa,bossa_sfdb,bossa__federado");
        assert_eq!(d.db_types["bossa__federado"], "federated");
        assert_eq!(d.db_types["bossa"], "postgres");
        let env = Over(d);
        assert_eq!(
            env.get("CUBEJS_DS_BOSSA__FEDERADO_FEDERATION_SOURCES").as_deref(),
            Some("bossa,bossa_sfdb")
        );
    }

    #[test]
    fn a_federated_name_listed_as_a_source_is_ignored() {
        let mut d = declared_with_federation();
        d.env.insert(
            "CUBEJS_DS_BOSSA__FEDERADO_FEDERATION_SOURCES".to_string(),
            "bossa_sfdb,bossa__federado,bossa,outra__federado".to_string(),
        );
        assert_eq!(federation_sources_of(&Over(d), "bossa__federado"), ["bossa", "bossa_sfdb"]);
    }

    #[tokio::test]
    async fn a_child_carries_its_db_type() {
        let factory = driver_factory_over(Arc::new(Over(declared_with_federation())));
        let child = factory("bossa".to_string()).await.unwrap();
        assert_eq!(child.config().data_source.db_type.as_deref(), Some("postgres"));
    }

    #[cfg(feature = "federation")]
    #[tokio::test]
    async fn the_driver_factory_builds_a_federated_driver() {
        let factory = driver_factory_over(Arc::new(Over(declared_with_federation())));
        let driver = factory("bossa__federado".to_string()).await.unwrap();
        assert_eq!(driver.config().data_source.db_type.as_deref(), Some("federated"));

        let query = |sql: &'static str| {
            let driver = driver.clone();
            async move {
                driver
                    .query(sql, &[], &QueryOptions::default())
                    .await
                    .unwrap_err()
                    .to_string()
            }
        };
        // Only the organization's connections, never a federated one.
        assert_eq!(
            query(r#"SELECT * FROM "sofiadb"."public"."t""#).await,
            "Federação: a conexão sofiadb não faz parte da organização"
        );
        assert_eq!(
            query(r#"SELECT * FROM "bossa__federado"."public"."t""#).await,
            "Federação: a conexão bossa__federado não faz parte da organização"
        );
        // A listed connection is built by this factory (typed, so the
        // federated driver takes it) and read: nothing listens on port 1.
        let failure = query(r#"SELECT * FROM "bossa"."public"."t""#).await;
        assert!(
            failure.starts_with("Federação: a conexão bossa falhou ao ler public.t: "),
            "{failure}"
        );
    }
}
