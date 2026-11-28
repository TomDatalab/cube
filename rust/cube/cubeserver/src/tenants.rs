//! Per-tenant runtimes and runtime model reload.
//!
//! `cube.js` let a deployment decide, per request, which model to compile and
//! which database to talk to (`contextToAppId`, `repositoryFactory`,
//! `driverFactory`). With JavaScript configuration gone, `cubeconfig` resolves
//! the same thing declaratively from the security context, and this registry
//! turns a resolved tenant into the services that answer its requests.
//!
//! A deployment with no `tenants:` block resolves to one tenant, so the
//! single-tenant path is the multi-tenant path with one entry.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cubeconfig::{CubeConfig, ResolvedTenant};
use cubeplanner::Dialect;
use serde_json::Value;
use tokio::sync::RwLock;

use crate::error::ApiError;
use crate::graphql_adapter::GraphQLSchemaCache;
use crate::meta_adapter::ModelMetaService;
use crate::model_index::{model_stamp, ModelStamp};
use crate::orchestrator_adapter::{
    declared_db_type, declared_federated_names, orchestrator, OrchestratedQueryService,
};
use crate::planner_adapter::PlannerQueryService;
use crate::rbac::federation::FEDERATED_DB_TYPE;
use crate::rbac::model_runtime::ModelRuntime;
use crate::rbac::scope::ModelScope;
use crate::services::{MetaServiceRef, QueryServiceRef};

/// Everything that answers one tenant's requests, compiled from its model.
///
/// A reload builds a new value and swaps it in, so a request that already
/// holds one keeps serving from the model it started with.
pub struct TenantRuntime {
    pub tenant: ResolvedTenant,
    pub meta: MetaServiceRef,
    pub query: QueryServiceRef,
    pub graphql: Arc<GraphQLSchemaCache>,
    /// Incremented on every reload, so a caller can tell versions apart.
    pub generation: u64,
    /// The model directory's stamp (newest mtime and file set) when this
    /// runtime was compiled; `None` forces a reload.
    model_stamp: Option<ModelStamp>,
    /// With RBAC, the scope this runtime compiles.
    scope: Option<ModelScope>,
    /// A newer scope folder that did not compile: this runtime keeps serving
    /// instead, and is not compiled again for that folder until a reload.
    failed_path: Option<std::path::PathBuf>,
}

impl TenantRuntime {
    /// The same runtime with `model_stamp` and `failed_path` set.
    fn marked(&self, model_stamp: Option<ModelStamp>, failed_path: Option<std::path::PathBuf>) -> Self {
        Self {
            tenant: self.tenant.clone(),
            meta: self.meta.clone(),
            query: self.query.clone(),
            graphql: self.graphql.clone(),
            generation: self.generation,
            model_stamp,
            scope: self.scope.clone(),
            failed_path,
        }
    }
}

/// `tenant` as it serves `scope` from `path`: its app id and orchestrator id
/// carry the scope's key, so two scopes never share a cache.
fn scoped_tenant(mut tenant: ResolvedTenant, scope: &ModelScope, path: std::path::PathBuf) -> ResolvedTenant {
    let key = scope.key();
    tenant.app_id = format!("{}@{key}", tenant.app_id);
    tenant.orchestrator_id = format!("{}@{key}", tenant.orchestrator_id);
    // Pre-aggregation tables are not yet separated per scope (deferred).
    tenant.model_path = path;
    tenant
}

impl std::fmt::Debug for TenantRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TenantRuntime")
            .field("app_id", &self.tenant.app_id)
            .field("model_path", &self.tenant.model_path)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

/// The dialect each configured data source is planned in, by data source
/// name, and the data sources whose type has no dialect, with the reason.
///
/// A data source without a type is left out of both: it is planned in the
/// deployment's default dialect. The federated data sources the orchestrator
/// declares (not in `cube.yml`) are planned in theirs, Postgres.
pub fn data_source_dialects(
    config: &CubeConfig,
) -> (HashMap<String, Dialect>, Vec<(String, String)>) {
    data_source_dialects_with(config, &declared_federated_names())
}

/// [`data_source_dialects`] with the declared federated data sources given.
fn data_source_dialects_with(
    config: &CubeConfig,
    federated: &[String],
) -> (HashMap<String, Dialect>, Vec<(String, String)>) {
    let mut dialects = HashMap::new();
    let mut unplannable = Vec::new();
    for (name, data_source) in &config.data_sources {
        if data_source.db_type.trim().is_empty() {
            continue;
        }
        match Dialect::for_db_type(&data_source.db_type) {
            Ok(dialect) => {
                dialects.insert(name.clone(), dialect);
            }
            Err(err) => unplannable.push((name.clone(), err.message())),
        }
    }
    for name in federated {
        // A real data source keeps its name, as the orchestrator does.
        if config.data_sources.contains_key(name) {
            continue;
        }
        match Dialect::for_db_type(FEDERATED_DB_TYPE) {
            Ok(dialect) => {
                dialects.insert(name.clone(), dialect);
            }
            Err(err) => unplannable.push((name.clone(), err.message())),
        }
    }
    (dialects, unplannable)
}

/// Builds tenant runtimes on demand and keeps them until a reload.
pub struct TenantRegistry {
    config: Arc<CubeConfig>,
    /// The dialect of a data source that does not declare its own type.
    dialect: Dialect,
    /// Why the default dialect cannot be used, when the deployment's
    /// `CUBEJS_DB_TYPE` has none: a tenant that falls back to it is refused
    /// rather than planned in a dialect its database does not speak.
    default_dialect_error: Option<String>,
    db_type: Option<String>,
    planner_workers: usize,
    dev_mode: bool,
    runtimes: RwLock<HashMap<String, Arc<TenantRuntime>>>,
    generation: AtomicU64,
    /// With RBAC, where each scope's folder of the current version is, so a
    /// reload compiles a scope runtime on the newest one.
    scope_paths: Option<Arc<ModelRuntime>>,
}

impl std::fmt::Debug for TenantRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TenantRegistry")
            .field("dialect", &self.dialect)
            .field("planner_workers", &self.planner_workers)
            .finish_non_exhaustive()
    }
}

impl TenantRegistry {
    pub fn new(
        config: Arc<CubeConfig>,
        dialect: Dialect,
        db_type: Option<String>,
        planner_workers: usize,
        dev_mode: bool,
    ) -> Self {
        Self {
            config,
            dialect,
            default_dialect_error: None,
            db_type,
            planner_workers,
            dev_mode,
            runtimes: RwLock::new(HashMap::new()),
            generation: AtomicU64::new(0),
            scope_paths: None,
        }
    }

    /// Reloads scope runtimes ([`Self::resolve_scoped`]) on `runtime`'s
    /// current folders.
    pub fn with_scope_paths(mut self, runtime: Arc<ModelRuntime>) -> Self {
        self.scope_paths = Some(runtime);
        self
    }

    /// The tenant of `security_context`, without compiling its model.
    pub fn tenant_for(&self, security_context: &Value) -> Result<ResolvedTenant, ApiError> {
        self.config
            .for_security_context(security_context)
            .map_err(|e| ApiError::forbidden(e.to_string()))
    }

    /// Refuses to plan for a tenant whose data source falls back to the
    /// default dialect, because the deployment's database type has none.
    pub fn with_unplannable_default(mut self, reason: impl Into<String>) -> Self {
        self.default_dialect_error = Some(reason.into());
        self
    }

    /// The dialect and database type a data source is planned in: its own
    /// `type` when `cube.yml` declares one, the one the orchestrator declares
    /// for a data source `cube.yml` lacks (a federated one), the deployment's
    /// otherwise. A type without a dialect is an error, never a silent
    /// fallback.
    fn plan_target(&self, data_source: &str) -> Result<(Dialect, Option<String>), String> {
        let declared = if self.config.data_sources.contains_key(data_source) {
            None
        } else {
            declared_db_type(data_source)
        };
        self.plan_target_with(data_source, declared)
    }

    /// [`Self::plan_target`] with the orchestrator's declared type given.
    fn plan_target_with(
        &self,
        data_source: &str,
        declared: Option<String>,
    ) -> Result<(Dialect, Option<String>), String> {
        let own = match self.config.data_sources.get(data_source) {
            Some(source) => Some(source.db_type.clone()),
            None => declared,
        };
        match own.filter(|db_type| !db_type.trim().is_empty()) {
            Some(db_type) => Dialect::for_db_type(&db_type)
                .map(|dialect| (dialect, Some(db_type)))
                .map_err(|e| e.message()),
            None => match &self.default_dialect_error {
                Some(reason) => Err(reason.clone()),
                None => Ok((self.dialect, self.db_type.clone())),
            },
        }
    }

    /// The runtime for `security_context`, compiling it on first use.
    pub async fn resolve(&self, security_context: &Value) -> Result<Arc<TenantRuntime>, ApiError> {
        let tenant = self.tenant_for(security_context)?;

        if let Some(runtime) = self.runtimes.read().await.get(&tenant.app_id) {
            return Ok(runtime.clone());
        }

        // Compile outside the write lock so a slow model does not block other
        // tenants, then insert only if nobody else got there first.
        let compiled = Arc::new(self.compile(tenant, None).await?);

        let mut runtimes = self.runtimes.write().await;
        Ok(runtimes
            .entry(compiled.tenant.app_id.clone())
            .or_insert(compiled)
            .clone())
    }

    /// The runtime of `scope` for `security_context`, compiled from `path`
    /// (the scope's folder of the current model version). One compiled on an
    /// older folder is compiled again; if that fails it keeps serving.
    pub async fn resolve_scoped(
        &self,
        security_context: &Value,
        scope: &ModelScope,
        path: std::path::PathBuf,
    ) -> Result<Arc<TenantRuntime>, ApiError> {
        let tenant = scoped_tenant(self.tenant_for(security_context)?, scope, path.clone());
        let previous = self.runtimes.read().await.get(&tenant.app_id).cloned();
        if let Some(runtime) = &previous {
            if runtime.tenant.model_path == path || runtime.failed_path.as_ref() == Some(&path) {
                return Ok(runtime.clone());
            }
        }

        let app_id = tenant.app_id.clone();
        match self.compile(tenant, Some(scope.clone())).await {
            Ok(compiled) => {
                let mut runtimes = self.runtimes.write().await;
                // Another request may have compiled the same folder first.
                if let Some(current) = runtimes.get(&app_id) {
                    if current.tenant.model_path == path {
                        return Ok(current.clone());
                    }
                }
                let compiled = Arc::new(compiled);
                runtimes.insert(app_id, compiled.clone());
                Ok(compiled)
            }
            Err(err) => match previous {
                Some(runtime) => {
                    tracing::error!(
                        tenant = %app_id,
                        error = %err.body.error,
                        "the data model did not reload; keeping the previous one"
                    );
                    let kept = Arc::new(runtime.marked(runtime.model_stamp.clone(), Some(path)));
                    self.runtimes.write().await.insert(app_id, kept.clone());
                    Ok(kept)
                }
                None => Err(err),
            },
        }
    }

    /// Compiles a tenant's model and builds its services.
    async fn compile(
        &self,
        tenant: ResolvedTenant,
        scope: Option<ModelScope>,
    ) -> Result<TenantRuntime, ApiError> {
        let model_path = tenant.model_path.clone();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst);

        // The tenant's `COMPILE_CONTEXT`, so its templates render the same way
        // for `/v1/meta` and for planning.
        let context = cubemodel::TemplateContext {
            compile_context: tenant.compile_context.clone(),
            variables: serde_json::Value::Object(Default::default()),
        };

        let meta = ModelMetaService::load_with_context(&model_path, self.dev_mode, context.clone())
            .map_err(|e| {
                ApiError::new(
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    format!(
                        "The data model of tenant {} did not compile: {}",
                        tenant.app_id, e
                    ),
                )
            })?;

        let (dialect, db_type) = self.plan_target(&tenant.data_source).map_err(|reason| {
            ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                format!(
                    "The data source {} of tenant {} cannot be planned: {}",
                    tenant.data_source, tenant.app_id, reason
                ),
            )
        })?;

        // A cube that declares its own data source is planned in that one's
        // dialect; the rest in the tenant's.
        let (by_data_source, _) = data_source_dialects(&self.config);
        let planner = Arc::new(
            PlannerQueryService::load_with_dialects(
                &model_path,
                dialect,
                by_data_source,
                self.planner_workers,
                context,
            )
            .map_err(|e| {
                ApiError::new(
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    format!(
                        "The data model of tenant {} cannot be planned: {}",
                        tenant.app_id,
                        e.message()
                    ),
                )
            })?,
        );

        // The cache prefix is the orchestrator id, so two tenants never share
        // a cached result even when they share a model.
        let query = Arc::new(OrchestratedQueryService::new(
            planner,
            orchestrator(&tenant.orchestrator_id),
            tenant.data_source.clone(),
            db_type,
            self.dev_mode,
        ));

        Ok(TenantRuntime {
            model_stamp: Some(model_stamp(&model_path)),
            tenant,
            meta: Arc::new(meta),
            query,
            graphql: Arc::new(GraphQLSchemaCache::default()),
            generation,
            scope,
            failed_path: None,
        })
    }

    /// Recompiles every live tenant whose model changed on disk.
    ///
    /// A tenant whose model no longer compiles keeps serving the previous one
    /// and the error is reported, because dropping a working model over a
    /// typo would take the deployment down.
    pub async fn reload_changed(&self) -> Vec<(String, ApiError)> {
        let live: Vec<Arc<TenantRuntime>> = self.runtimes.read().await.values().cloned().collect();

        let mut failures = Vec::new();
        for runtime in live {
            // The same key as the tree's index: a file moved between folders
            // keeps its mtime but changes the file set.
            let current = model_stamp(&runtime.tenant.model_path);
            if runtime.model_stamp == Some(current) {
                continue;
            }

            // A scope runtime compiles its scope's newest folder.
            let mut tenant = runtime.tenant.clone();
            if let (Some(scope), Some(paths)) = (&runtime.scope, &self.scope_paths) {
                match paths.scope_path(scope).await {
                    Ok(path) => tenant.model_path = path,
                    Err(e) => {
                        tracing::error!(tenant = %tenant.app_id, error = %e, "the model scope could not be written");
                        failures.push((tenant.app_id.clone(), crate::rbac::unavailable()));
                        continue;
                    }
                }
            }

            match self.compile(tenant, runtime.scope.clone()).await {
                Ok(compiled) => {
                    let app_id = compiled.tenant.app_id.clone();
                    self.runtimes
                        .write()
                        .await
                        .insert(app_id.clone(), Arc::new(compiled));
                    tracing::info!(tenant = %app_id, "reloaded the data model");
                }
                Err(err) => {
                    tracing::error!(
                        tenant = %runtime.tenant.app_id,
                        error = %err.body.error,
                        "the data model did not reload; keeping the previous one"
                    );
                    failures.push((runtime.tenant.app_id.clone(), err));
                }
            }
        }

        failures
    }

    /// Recompiles every live tenant, whether or not the files changed.
    pub async fn reload_all(&self) -> Vec<(String, ApiError)> {
        // Clearing the recorded stamp makes `reload_changed` see each as stale.
        {
            let mut runtimes = self.runtimes.write().await;
            for runtime in runtimes.values_mut() {
                *runtime = Arc::new(runtime.marked(None, None));
            }
        }

        self.reload_changed().await
    }

    /// How many tenants are compiled right now.
    pub async fn len(&self) -> usize {
        self.runtimes.read().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.len().await == 0
    }

    /// Starts the loop that reloads a model after its files change.
    pub fn spawn_reload_loop(self: &Arc<Self>, interval: Duration) {
        let registry = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                registry.reload_changed().await;
            }
        });
    }
}

#[cfg(test)]
mod federated_dialect_tests {
    use super::*;
    use cubeconfig::Env;
    use serde_json::json;

    /// A MySQL deployment with a `warehouse` ClickHouse data source.
    fn mysql_config() -> CubeConfig {
        let env = Env::new()
            .with("CUBEJS_DB_TYPE", "mysql")
            .with("CUBEJS_DATASOURCES", "default,warehouse")
            .with("CUBEJS_DS_WAREHOUSE_DB_TYPE", "clickhouse");
        CubeConfig::from_env_with(&env).unwrap()
    }

    const FEDERATED: &str = "bossa__federado";

    #[test]
    fn a_federated_data_source_has_the_postgres_dialect() {
        let config = mysql_config();
        let (dialects, unplannable) = data_source_dialects_with(&config, &[FEDERATED.to_string()]);
        assert!(unplannable.is_empty(), "{unplannable:?}");
        assert_eq!(dialects.get(FEDERATED), Some(&Dialect::Postgres));
        assert_eq!(dialects.get("default"), Some(&Dialect::MySql));
        assert_eq!(dialects.get("warehouse"), Some(&Dialect::ClickHouse));

        let registry = TenantRegistry::new(
            Arc::new(config),
            Dialect::MySql,
            Some("mysql".to_string()),
            1,
            false,
        );
        assert_eq!(
            registry
                .plan_target_with(FEDERATED, Some("federated".to_string()))
                .unwrap(),
            (Dialect::Postgres, Some("federated".to_string()))
        );
        assert_eq!(
            registry.plan_target_with("warehouse", None).unwrap(),
            (Dialect::ClickHouse, Some("clickhouse".to_string()))
        );
        // Nothing declared: the deployment's own.
        assert_eq!(
            registry.plan_target_with("elsewhere", None).unwrap(),
            (Dialect::MySql, Some("mysql".to_string()))
        );
    }

    #[tokio::test]
    async fn a_federated_cube_is_planned_in_postgres_under_a_mysql_default() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("model.yml"),
            r#"
cubes:
  - name: deals
    data_source: bossa__federado
    sql_table: deals
    meta:
      federatedSources: [bossa, bossa_sfdb]
    dimensions:
      - name: stage
        sql: stage
        type: string
  - name: orders
    sql_table: orders
    dimensions:
      - name: status
        sql: status
        type: string
"#,
        )
        .unwrap();
        let (dialects, _) = data_source_dialects_with(&mysql_config(), &[FEDERATED.to_string()]);
        let service = PlannerQueryService::load_with_dialects(
            dir.path(),
            Dialect::MySql,
            dialects,
            1,
            cubemodel::TemplateContext::default(),
        )
        .unwrap();
        let sql = |member: &str| {
            let query = json!({ "dimensions": [member] });
            let service = &service;
            async move { service.plan_value(&query, &json!({})).await.unwrap().sql }
        };
        let federated = sql("deals.stage").await;
        assert!(federated.contains("\"deals\""), "{federated}");
        assert!(!federated.contains('`'), "{federated}");
        let plain = sql("orders.status").await;
        assert!(plain.contains("`orders`"), "{plain}");
    }
}
