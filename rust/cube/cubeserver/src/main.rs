use std::sync::Arc;

use cubeauth::AuthConfig;
use cubeserver::auth_adapter::CubeAuthService;
use cubeserver::health_adapter::DriverHealthService;
use cubeserver::meta_adapter::ModelMetaService;
use cubeserver::planner_adapter::PlannerQueryService;
use cubeserver::rbac::scope::ModelScope;
use cubeserver::services::{
    AlwaysHealthy, HealthServiceRef, MetaServiceRef, QueryServiceRef, UnimplementedQueryService,
};
use cubeserver::{build_app, AppState, ServerConfig};
use tracing_subscriber::EnvFilter;

mod bootstrap;

/// Worker stack size.
///
/// The SQL API's planner (DataFusion plus the e-graph rewriter) recurses
/// deeply enough to overflow tokio's 2 MiB default while planning an ordinary
/// grouped query. cubesql's own harness runs at 8 MiB
/// (`cubesql/src/compile/test/mod.rs:1460`), so the server matches it, and
/// `CUBEJS_WORKER_STACK_SIZE` raises it for a model that needs more.
const DEFAULT_WORKER_STACK_SIZE: usize = 8 * 1024 * 1024;

fn worker_stack_size() -> usize {
    std::env::var("CUBEJS_WORKER_STACK_SIZE")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|size| *size >= DEFAULT_WORKER_STACK_SIZE)
        .unwrap_or(DEFAULT_WORKER_STACK_SIZE)
}

const USAGE: &str = "\
Usage: cube-server [--version | --help]

Serves the REST, GraphQL, WebSocket and SQL APIs and the Playground.
Configuration comes from CUBEJS_* environment variables and an optional
cube.yml in the working directory; the data model is read from
CUBEJS_SCHEMA_PATH (default: model).";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The server takes no arguments; anything else is a mistake worth
    // stopping on rather than silently starting a server.
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "--version" | "-V" => println!("cube-server {}", env!("CARGO_PKG_VERSION")),
            "--help" | "-h" => println!("{USAGE}"),
            other => {
                eprintln!("cube-server: unknown argument `{other}`\n\n{USAGE}");
                std::process::exit(2);
            }
        }
        return Ok(());
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(worker_stack_size())
        .build()?;

    runtime.block_on(run())
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    // RBAC (`CUBE_RBAC=spicedb`): when asked for, it starts or the server
    // does not. Falling back to no RBAC would open everything up.
    let rbac_config = match cubeserver::rbac::RbacConfig::from_env() {
        Ok(config) => config,
        Err(message) => {
            eprintln!("RBAC error: {message}");
            std::process::exit(1);
        }
    };

    // `cube.yml` replaces `cube.js`; a missing file means environment-only
    // configuration, which is what a single data source needs. With RBAC the
    // data sources come from its database, so the file implies none.
    let env = cubeconfig::Env::from_process();
    let loaded = if rbac_config.is_some() {
        cubeconfig::CubeConfig::load_declared(".", &env)
    } else {
        cubeconfig::CubeConfig::load_or_env(".", &env)
    };
    let mut cube_config = match loaded {
        Ok(config) => config,
        Err(err) => {
            // Print the message, not the debug form: it names the file and key.
            eprintln!("Configuration error: {err}");
            std::process::exit(1);
        }
    };

    // Drivers read `CUBEJS_*` variables; this lets them find a data source
    // only `cube.yml` (or RBAC) declares.
    match &rbac_config {
        Some(rbac_config) => {
            match cubeserver::rbac::bootstrap::load_at_startup(rbac_config, &mut cube_config).await {
                Ok(report) => {
                    let imported = if report.imported.is_empty() {
                        String::new()
                    } else {
                        format!(" (imported from the files: {})", report.imported.join(", "))
                    };
                    println!("🔑 {} data source(s) from RBAC{imported}", report.loaded);
                    // A password RBAC now holds must not stay readable in
                    // this process's environment (`/proc/<pid>/environ`):
                    // start again without those variables. They are gone
                    // the second time, so this happens once.
                    let names: Vec<String> = cube_config.data_sources.keys().cloned().collect();
                    let superseded = cubeserver::rbac::bootstrap::superseded_env(&report, &names, |key| {
                        std::env::var_os(key).is_some()
                    });
                    if !superseded.is_empty() {
                        println!(
                            "🔑 starting again without {} connection variable(s) RBAC now holds",
                            superseded.len()
                        );
                        let (program, error) =
                            cubeserver::handlers::data_sources::exec_self(Vec::new(), superseded);
                        eprintln!(
                            "⚠️  cannot start again from {} ({error}); the connection variables stay in this process's environment",
                            program.display()
                        );
                    }
                    cubeserver::orchestrator_adapter::declare_data_sources_from_rbac(
                        &cube_config,
                        report.env,
                        &report.federated,
                    );
                }
                Err(message) => {
                    eprintln!("RBAC error: {message}");
                    std::process::exit(1);
                }
            }
        }
        None => cubeserver::orchestrator_adapter::declare_data_sources(&cube_config),
    }

    // The environment wins over the file, so it is applied last.
    let mut config = ServerConfig::default()
        .with_cube_config(&cube_config)
        .overlay_env()?;
    // A data source added from the Playground takes effect on a restart.
    config.restart_on_config_change = true;

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(config.log_level.clone())),
        )
        .init();

    let auth_config = AuthConfig::from_env()?;
    let enforce_security_checks = auth_config.enforce_security_checks;
    let auth = CubeAuthService::new(auth_config);
    auth.prefetch_jwks().await;

    // RBAC (`CUBE_RBAC=spicedb`): when asked for, it starts or the server
    // does not. Falling back to no RBAC would open everything up.
    let rbac = match start_rbac(&cube_config, &auth).await {
        Ok(rbac) => rbac,
        Err(message) => {
            eprintln!("RBAC error: {message}");
            std::process::exit(1);
        }
    };

    // The folder decides which organization owns a cube. The policy goes in
    // before the first load of the model (meta, planner and SQL API each load
    // it), so all of them see the same owners. If it cannot be built the
    // server does not start: without it every folder would be unowned.
    if let Some(rbac) = &rbac {
        rbac.set_data_source_names(cube_config.data_sources.keys().cloned().collect());
        match cubeserver::rbac::ownership::build_policy(&rbac.store, &rbac.data_source_names())
            .await
        {
            Ok(policy) => {
                cubemodel::ownership::set_policy(Some(Arc::new(policy)));
                rbac.enable_ownership();
            }
            Err(e) => {
                eprintln!("RBAC error: cannot build the folder ownership policy: {e}");
                std::process::exit(1);
            }
        }
    }

    // With RBAC the model lives in the database. The folder is imported once
    // (only into an empty model), then everything reads the private `live`
    // folder that the runtime rewrites per model version.
    let mut model_runtime = None;
    if let Some(rbac) = &rbac {
        let today = chrono::Local::now().format("%Y%m%d").to_string();
        let report = match cubeserver::rbac::model_import::import_if_empty(
            &rbac.store,
            &cube_config.model_path,
            &today,
        )
        .await
        {
            Ok(report) => report,
            Err(e) => {
                eprintln!("RBAC error: cannot import the data model: {e}");
                std::process::exit(1);
            }
        };
        for path in &report.unowned {
            tracing::warn!(
                "model file {path} has no owner: imported as _unowned/{path}, where the ownership rule rejects it"
            );
        }
        if report.imported > 0 {
            tracing::info!(
                imported = report.imported,
                renamed_to = ?report.renamed_to,
                "imported the model folder into the RBAC database"
            );
        }
        let cache_dir = cubeserver::rbac::model_snapshot::cache_dir_from_env(config.port);
        let runtime =
            match cubeserver::rbac::model_runtime::ModelRuntime::start(rbac.store.clone(), cache_dir)
                .await
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    eprintln!("RBAC error: {e}");
                    std::process::exit(1);
                }
            };
        let live = runtime.live_path().to_path_buf();
        config.schema_path = live.to_string_lossy().into_owned();
        cube_config.model_path = live.clone();
        println!(
            "🗄️  Data model from the RBAC database (version {}), served from {}",
            runtime.version(),
            live.display()
        );
        model_runtime = Some(runtime);
    }

    // Without RBAC the Playground bootstraps by fetching a token from an
    // unauthenticated route, so mounting it where authentication is enforced
    // would hand the API away to anyone who can reach the port. Node.js has
    // the same property and only runs its dev server outside production.
    // With RBAC it hands out no token (users log in), so it is mounted.
    if config.playground_path.is_some() && enforce_security_checks && rbac.is_none() {
        eprintln!(
            "⚠️  The Playground is not mounted: NODE_ENV=production enforces \
             authentication, and the Playground hands out a token without one."
        );
        config.playground_path = None;
    }

    // With RBAC a cube name is unique per organization, so the whole model
    // (`schema_path`, kept for the model index) may not compile: the boot
    // meta and planner compile the Platform scope instead.
    let boot_path = match cubeserver::rbac::model_runtime::boot_model_path(
        model_runtime.as_deref(),
        &config.schema_path,
        &ModelScope::Platform,
    )
    .await
    {
        Ok(path) => path,
        Err(e) => {
            eprintln!("RBAC error: cannot write the Platform model scope: {e}");
            std::process::exit(1);
        }
    };

    // A model that does not compile must not take the server down silently:
    // the error is reported and `/v1/meta` answers 503 until it is fixed.
    let meta: MetaServiceRef = match ModelMetaService::load(&boot_path, config.dev_mode) {
        Ok(service) => {
            println!("📦 Data model loaded from {boot_path}");
            Arc::new(service)
        }
        Err(err) => {
            eprintln!("Failed to compile the data model in {boot_path}:\n{err}");
            Arc::new(bootstrap::NotConfiguredMeta)
        }
    };

    let mut sql_api: Option<Arc<cubesqlbridge::SqlApi>> = None;
    // Kept so `/readyz` and `/livez` can test the orchestrator's store, the
    // way `testOrchestratorConnections` does in Node.js.
    let mut health_orchestrator: Option<Arc<cubeorch::QueryOrchestrator>> = None;

    // `/v1/sql` and `/v1/dry-run` only need the planner; `/v1/load` also goes
    // through the orchestrator, and the SQL API shares it.
    // The dialect comes from the default data source, or `CUBEJS_DB_TYPE`;
    // Postgres only when neither names a type. A type the planner has no
    // dialect for refuses to start the planner: planning it as Postgres would
    // send the database SQL it does not speak.
    let db_type = cube_config
        .data_sources
        .get("default")
        .map(|ds| ds.db_type.clone())
        .filter(|db_type| !db_type.trim().is_empty())
        .or_else(|| {
            std::env::var("CUBEJS_DB_TYPE")
                .ok()
                .filter(|db_type| !db_type.trim().is_empty())
        });
    let default_dialect = match db_type.as_deref() {
        None => Ok(cubeplanner::Dialect::default()),
        Some(db_type) => cubeplanner::Dialect::for_db_type(db_type).map_err(|e| e.message()),
    };
    // Every other data source is planned in its own type's dialect.
    let (data_source_dialects, unplannable) =
        cubeserver::tenants::data_source_dialects(&cube_config);
    for (data_source, reason) in &unplannable {
        eprintln!("The {data_source} data source cannot be planned: {reason}");
    }
    let dialect = default_dialect.clone().unwrap_or_default();
    let planner_workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    let planner = match &default_dialect {
        Ok(dialect) => PlannerQueryService::load_with_dialects(
            &boot_path,
            *dialect,
            data_source_dialects.clone(),
            planner_workers,
            cubemodel::TemplateContext::default(),
        )
        .map_err(|err| err.message()),
        Err(reason) => Err(reason.clone()),
    };
    let query: QueryServiceRef = match planner {
        Ok(service) => {
            println!("🧮 SQL planner ready ({dialect:?}, {planner_workers} workers)");

            // `/v1/load` goes through the orchestrator's cache and queue;
            // `/v1/sql` and `/v1/dry-run` only need the planner.
            let orchestrator = cubeserver::orchestrator_adapter::orchestrator(&cube_config.app_id);
            health_orchestrator = Some(orchestrator.clone());
            println!(
                "🗃️  Query orchestrator ready (cache prefix {})",
                cube_config.app_id
            );

            let planner = Arc::new(service);
            let orchestrated = Arc::new(
                cubeserver::orchestrator_adapter::OrchestratedQueryService::new(
                    planner.clone(),
                    orchestrator,
                    "default".to_string(),
                    db_type.clone(),
                    config.dev_mode,
                ),
            );

            // A data source the SQL API cannot render for would fall back
            // to the default dialect, so the SQL API does not start.
            if !unplannable.is_empty() {
                eprintln!(
                    "The SQL API did not start: {} data source(s) have no SQL dialect",
                    unplannable.len()
                );
            } else if cubeserver::sql_api::enabled() {
                // With RBAC the SQL API serves one scope, `CUBE_SQL_API_SCOPE`
                // (the Platform by default); an unknown organization leaves
                // it stopped and the rest of the server serving.
                let sql_scope = cubeserver::sql_api::sql_api_scope(&env);
                match cubeserver::rbac::model_runtime::boot_model_path(
                    model_runtime.as_deref(),
                    &config.schema_path,
                    &sql_scope,
                )
                .await
                {
                    Err(err) => eprintln!("The SQL API did not start: {err}"),
                    // Its executor plans on the same folder cubesql compiles.
                    Ok(sql_path) => match cubeserver::sql_api::sql_api_planner(
                        &planner,
                        &boot_path,
                        &sql_path,
                        dialect,
                        data_source_dialects.clone(),
                        planner_workers,
                    ) {
                        Err(err) => eprintln!("The SQL API did not start: {err}"),
                        Ok(sql_planner) => {
                            // The SQL API shares the orchestrator, so a statement
                            // sent over the Postgres protocol hits the same cache
                            // and queue as the REST API.
                            let executor =
                                Arc::new(cubeserver::sql_api::OrchestratedExecutor::new(
                                    sql_planner,
                                    orchestrated.api().clone(),
                                    "default".to_string(),
                                ));
                            match cubeserver::sql_api::start(
                                &sql_path,
                                dialect,
                                data_source_dialects.clone(),
                                planner_workers,
                                executor,
                            )
                            .await
                            {
                                Ok(Some(api)) => {
                                    println!("🐘 SQL API is listening on the Postgres protocol");
                                    if model_runtime.is_some() {
                                        println!("🐘 SQL API serves {}", sql_scope.key());
                                    }
                                    sql_api = Some(Arc::new(api));
                                }
                                Ok(None) => {}
                                Err(err) => eprintln!("The SQL API did not start: {err}"),
                            }
                        }
                    },
                }
            }

            orchestrated
        }
        Err(reason) => {
            eprintln!("SQL planning is unavailable: {reason}");
            Arc::new(UnimplementedQueryService)
        }
    };

    // Multi-tenancy: when `cube.yml` declares tenants, each security context
    // resolves to its own model, data source and cache prefix. A deployment
    // with no `tenants:` block resolves to one tenant, so the registry serves
    // both cases and a reload swaps the model, the planner and the GraphQL
    // schema together. Reloading only some of them would leave `/v1/meta`
    // describing members that queries cannot resolve.
    let cube_config = Arc::new(cube_config);
    let mut registry = cubeserver::tenants::TenantRegistry::new(
        cube_config.clone(),
        dialect,
        db_type.clone(),
        planner_workers,
        config.dev_mode,
    );
    if let Err(reason) = &default_dialect {
        registry = registry.with_unplannable_default(reason.clone());
    }
    // With RBAC each organization is compiled from its own folder.
    if let Some(runtime) = &model_runtime {
        registry = registry.with_scope_paths(runtime.clone());
    }
    let tenants = Arc::new(registry);
    if cube_config.has_tenants() {
        println!("🏘️  Multi-tenant mode: a model is compiled per tenant on first use");
    }

    // Runtime model reload: recompile after the files change. A model that
    // stops compiling keeps the previous one serving.
    if let Some(interval) = model_reload_interval(config.dev_mode) {
        tenants.spawn_reload_loop(interval);
        println!(
            "👀 Watching the data model, reloading at most every {}s",
            interval.as_secs()
        );
    }

    if let Some(runtime) = &model_runtime {
        let interval =
            model_reload_interval(config.dev_mode).unwrap_or(std::time::Duration::from_secs(5));
        runtime.spawn_loop(interval, tenants.clone());
    }

    // `/readyz` and `/livez` test the configured data sources and the
    // orchestrator's store. With no planner there is no orchestrator and no
    // query path to speak of, so the probes only report the process is up.
    let health: HealthServiceRef = match &health_orchestrator {
        Some(orchestrator) => {
            let names: Vec<String> = cube_config.data_sources.keys().cloned().collect();
            println!(
                "🩺 Health probes test {} data source(s) and the orchestrator store",
                names.len().max(1)
            );
            Arc::new(DriverHealthService::new(
                names,
                cubeserver::orchestrator_adapter::driver_factory(),
                Some(orchestrator.clone()),
                // This server owns the orchestrator; there is no API-only
                // split yet, so readiness always probes.
                true,
            ))
        }
        None => Arc::new(AlwaysHealthy),
    };

    let ws_state = cubeserver::ws::WsState::default();

    // Writes validate against the default tenant's compile context, like the
    // model that is served.
    let model_writer = match (&rbac, &model_runtime) {
        (Some(rbac), Some(runtime)) => {
            let compile_context = cube_config
                .for_security_context(&serde_json::json!({}))
                .map(|t| t.compile_context)
                .unwrap_or_else(|e| {
                    eprintln!("RBAC error: cannot resolve the default tenant's compile context: {e}");
                    std::process::exit(1);
                });
            Some(Arc::new(cubeserver::rbac::model_writer::ModelWriter::new(
                rbac.store.clone(),
                runtime.clone(),
                tenants.clone(),
                cubemodel::TemplateContext {
                    compile_context,
                    variables: serde_json::Value::Object(Default::default()),
                },
            )))
        }
        _ => None,
    };

    let state = AppState {
        tenants: Some(tenants.clone()),
        config: Arc::new(config.clone()),
        query_config: Arc::new(cubequery::QueryConfig::from_env()?),
        auth: Arc::new(auth),
        meta,
        health: health.clone(),
        query,
        pre_aggregations: Arc::new(cubeserver::services::UnimplementedPreAggregationService),
        // `/v1/convert-query` and `/v1/cubesql` (platform admins only with
        // RBAC) convert against the SQL API's scope.
        sql_conversion: match &sql_api {
            Some(api) => Arc::new(cubeserver::sql_api::SqlApiConversionService::new(
                api.clone(),
            )),
            None => Arc::new(cubeserver::services::UnimplementedSqlConversionService),
        },
        graphql: Default::default(),
        model_index: Default::default(),
        model_runtime: model_runtime.clone(),
        model_writer,
        ws: ws_state.clone(),
        rbac,
    };

    // Re-runs live WebSocket subscriptions, like `processSubscriptions` in
    // the Node.js server.
    ws_state.spawn_subscription_loop(
        state.clone(),
        cubeserver::ws::handler::SUBSCRIPTION_INTERVAL,
    );

    // The Dashboard's numbers: one sample every 5 s, the last hour kept.
    tokio::spawn(cubeserver::metrics::run_sampler());

    // Data pipelines: open runs of a stopped server fail; schedules run.
    if state.rbac.is_some() {
        cubeserver::pipelines::runner::spawn_background(state.clone());
    }

    let listener = tokio::net::TcpListener::bind(config.listen_address()).await?;
    println!(
        "🚀 Cube API server (Rust) is listening on {}",
        config.listen_address()
    );
    if let Some(path) = &config.playground_path {
        println!(
            "🎛️  Playground served at http://{}/ from {path}",
            config.listen_address()
        );
    }

    axum::serve(listener, build_app(state)).await?;

    Ok(())
}

/// Reads the RBAC settings and, when RBAC is on, connects to SpiceDB and the
/// RBAC database. `Ok(None)` when `CUBE_RBAC` is unset.
async fn start_rbac(
    cube_config: &cubeconfig::CubeConfig,
    auth: &CubeAuthService,
) -> Result<Option<Arc<cubeserver::rbac::Rbac>>, String> {
    let Some(rbac_config) = cubeserver::rbac::RbacConfig::from_env()? else {
        return Ok(None);
    };
    cubeserver::rbac::config::check_rbac_compatible(cube_config)?;
    // Logins are tokens this server signs; without a secret none would work.
    let mut probe = serde_json::Map::new();
    probe.insert("sub".into(), serde_json::Value::from("probe"));
    cubeserver::services::AuthService::issue_token(auth, probe)
        .await
        .map_err(|e| format!("cannot sign login tokens (set CUBEJS_API_SECRET): {e}"))?;

    let rbac = cubeserver::rbac::Rbac::start(rbac_config).await?;
    // Sign up, password reset, OAuth: a typo in their settings stops the start.
    let accounts = cubeserver::rbac::accounts::Accounts::from_env()?;
    if format!("{:?}", accounts.mailer).starts_with("LogMailer") {
        tracing::warn!(
            "CUBE_SMTP_HOST is not set: sign-up and password-reset codes are only written to this log"
        );
    }
    tracing::info!(
        signup = ?accounts.config.signup,
        providers = ?accounts.config.providers.iter().map(|p| p.id).collect::<Vec<_>>(),
        "Accounts"
    );
    let _ = rbac.accounts.set(Arc::new(accounts));
    if let Some(storage) = cubeserver::rbac::storage::S3Config::from_env()? {
        let endpoint = storage.endpoint.clone();
        let bucket = storage.bucket.clone();
        let store: Arc<dyn cubeserver::rbac::storage::FileStore> =
            Arc::new(cubeserver::rbac::storage::S3FileStore::connect(storage).await?);
        let _ = rbac.storage.set(store.clone());
        println!("🗄️  Storage on: bucket {bucket} at {endpoint}");
        if let Some(config) = cubeserver::rbac::storage_monitor::MonitorConfig::from_env(&bucket) {
            let monitor = Arc::new(cubeserver::rbac::storage_monitor::Monitor::new(config));
            println!(
                "📈 Storage monitor: sampling Ozone every {}s",
                monitor.every().as_secs()
            );
            let _ = rbac.storage_monitor.set(monitor.clone());
            tokio::spawn(monitor.run(Some(store)));
        }
    }
    println!(
        "🔐 RBAC on (SpiceDB), {} platform admin(s) from CUBE_RBAC_ADMINS",
        rbac.config.admins.len()
    );
    Ok(Some(Arc::new(rbac)))
}

/// How often the data model is checked for changes, or `None` to never check.
///
/// `CUBEJS_MODEL_RELOAD_INTERVAL` is the number of seconds; `0` turns it off.
/// It defaults to five seconds in dev mode and off otherwise, so a production
/// deployment reloads only when it is asked to.
fn model_reload_interval(dev_mode: bool) -> Option<std::time::Duration> {
    let seconds = match std::env::var("CUBEJS_MODEL_RELOAD_INTERVAL") {
        Ok(value) => value.parse::<u64>().ok()?,
        Err(_) if dev_mode => 5,
        Err(_) => 0,
    };

    (seconds > 0).then(|| std::time::Duration::from_secs(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worker_stack_is_large_enough_for_the_sql_planner() {
        // A 2 MiB tokio default overflows while planning a grouped query, so
        // the floor is what cubesql's own harness uses.
        assert_eq!(DEFAULT_WORKER_STACK_SIZE, 8 * 1024 * 1024);

        temp_env::with_var("CUBEJS_WORKER_STACK_SIZE", None::<&str>, || {
            assert_eq!(worker_stack_size(), DEFAULT_WORKER_STACK_SIZE);
        });

        // A larger value is honoured.
        temp_env::with_var("CUBEJS_WORKER_STACK_SIZE", Some("33554432"), || {
            assert_eq!(worker_stack_size(), 32 * 1024 * 1024);
        });

        // A smaller one is not: it would reintroduce the overflow.
        temp_env::with_var("CUBEJS_WORKER_STACK_SIZE", Some("1024"), || {
            assert_eq!(worker_stack_size(), DEFAULT_WORKER_STACK_SIZE);
        });

        temp_env::with_var("CUBEJS_WORKER_STACK_SIZE", Some("not a number"), || {
            assert_eq!(worker_stack_size(), DEFAULT_WORKER_STACK_SIZE);
        });
    }
}
