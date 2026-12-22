use std::sync::Arc;

use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, get_service};
use axum::Router;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;

use crate::config::ServerConfig;
use crate::error::ApiError;
use crate::handlers;
use crate::services::{
    AuthServiceRef, HealthServiceRef, MetaServiceRef, PreAggregationServiceRef, QueryServiceRef,
    RequestContext, SqlConversionServiceRef,
};

#[derive(Clone, Debug)]
pub struct AppState {
    pub config: Arc<ServerConfig>,
    /// Limits and defaults applied while normalizing queries.
    pub query_config: Arc<cubequery::QueryConfig>,
    pub auth: AuthServiceRef,
    pub meta: MetaServiceRef,
    pub health: HealthServiceRef,
    pub query: QueryServiceRef,
    pub pre_aggregations: PreAggregationServiceRef,
    pub sql_conversion: SqlConversionServiceRef,
    /// WebSocket transport state (subscriptions and connections).
    pub ws: crate::ws::WsState,
    /// The cached GraphQL schema, rebuilt when the data model changes.
    pub graphql: Arc<crate::graphql_adapter::GraphQLSchemaCache>,
    /// Per-tenant runtimes. When absent the fields above answer every request,
    /// which is the single-tenant deployment.
    pub tenants: Option<Arc<crate::tenants::TenantRegistry>>,
    /// RBAC (`CUBE_RBAC=spicedb`). When absent no RBAC route is mounted and
    /// every request is authorized as before.
    pub rbac: Option<Arc<crate::rbac::Rbac>>,
    /// The model's cubes and files by owner, for the Playground's tree.
    pub model_index: Arc<crate::model_index::ModelIndexCache>,
    /// With RBAC, the model served from the database through `live`.
    pub model_runtime: Option<Arc<crate::rbac::model_runtime::ModelRuntime>>,
    /// With RBAC, the single path of every model write.
    pub model_writer: Option<Arc<crate::rbac::model_writer::ModelWriter>>,
}

impl AppState {
    /// The runtime serving this request, or `None` in a single-tenant
    /// deployment.
    pub async fn runtime_for(
        &self,
        ctx: &RequestContext,
    ) -> Result<Option<Arc<crate::tenants::TenantRuntime>>, ApiError> {
        let Some(registry) = &self.tenants else {
            return Ok(None);
        };
        // With RBAC every request reads the model of its scope only.
        if let (Some(_), Some(_)) = (&self.rbac, &self.model_runtime) {
            let scope = self.scope_for(ctx).await?;
            return self.runtime_of_scope(ctx, &scope).await;
        }
        registry.resolve(&ctx.security_context).await.map(Some)
    }

    /// The runtime of `scope` (RBAC, model served from the database), or
    /// `None` when the deployment does not serve scopes.
    pub async fn runtime_of_scope(
        &self,
        ctx: &RequestContext,
        scope: &crate::rbac::scope::ModelScope,
    ) -> Result<Option<Arc<crate::tenants::TenantRuntime>>, ApiError> {
        let (Some(registry), Some(_), Some(model)) = (&self.tenants, &self.rbac, &self.model_runtime)
        else {
            return Ok(None);
        };
        let path = model.scope_path(scope).await.map_err(|e| {
            tracing::error!(scope = scope.key(), error = %e, "cannot write the model scope");
            crate::rbac::unavailable()
        })?;
        registry
            .resolve_scoped(&ctx.security_context, scope, path)
            .await
            .map(Some)
    }

    /// The model scope of a request with RBAC on: the organization of its
    /// workspace; for a platform admin without one the organization named by
    /// `X-Cube-Organization`, or the Platform; for anyone else the one
    /// organization their workspaces are in (400 when there are several).
    /// `X-Cube-Organization` from anyone but a platform admin must name the
    /// scope they get (403 otherwise).
    pub async fn scope_for(
        &self,
        ctx: &RequestContext,
    ) -> Result<crate::rbac::scope::ModelScope, ApiError> {
        use crate::rbac::enforce::WORKSPACE_REQUIRED;
        use crate::rbac::scope::ModelScope;
        let Some(rbac) = &self.rbac else {
            return Ok(ModelScope::All);
        };
        let store_error = |e: crate::rbac::store::StoreError| {
            tracing::error!("RBAC store failed: {e}");
            crate::rbac::unavailable()
        };
        let slug_of = |org: uuid::Uuid| async move {
            let organization = rbac.store.organization(org).await.map_err(store_error)?;
            organization
                .map(|o| o.slug)
                .ok_or_else(|| ApiError::not_found("organization not found"))
        };

        let user = ctx.user.as_deref().ok_or_else(crate::rbac::unauthenticated)?;
        let scope = match ctx.workspace.as_deref() {
            Some(workspace) => {
                // Anyone but a platform admin is checked here, before a model
                // is compiled for an organization that is not theirs.
                let denied = || {
                    ApiError::forbidden(format!(
                        "Permission denied: query on workspace {workspace}"
                    ))
                };
                let id = workspace.parse::<uuid::Uuid>().map_err(|_| denied())?;
                if !ctx.platform_admin {
                    rbac.require(&crate::rbac::handlers::workspaces::workspace_ref(id), "query", user)
                        .await?;
                }
                let row = rbac.store.workspace(id).await.map_err(store_error)?;
                let row = match row {
                    Some(row) => row,
                    None if ctx.platform_admin => {
                        return Err(ApiError::not_found("workspace not found"))
                    }
                    None => return Err(denied()),
                };
                ModelScope::Organization(slug_of(row.organization_id).await?)
            }
            None if ctx.platform_admin => {
                return match ctx.organization.as_deref() {
                    None => Ok(ModelScope::Platform),
                    Some(slug) if slug == ModelScope::Platform.key() => Ok(ModelScope::Platform),
                    Some(slug) => match rbac.store.organization_by_slug(slug).await {
                        Ok(Some(_)) => Ok(ModelScope::Organization(slug.to_string())),
                        Ok(None) => Err(ApiError::not_found("organization not found")),
                        Err(e) => Err(store_error(e)),
                    },
                };
            }
            None => {
                let ids: Vec<uuid::Uuid> = rbac
                    .authz
                    .lookup_resources("workspace", "view", user)
                    .await
                    .map_err(crate::rbac::authz_error)?
                    .iter()
                    .filter_map(|id| id.parse().ok())
                    .collect();
                let organizations: std::collections::BTreeSet<uuid::Uuid> = rbac
                    .store
                    .workspaces_by_ids(&ids)
                    .await
                    .map_err(store_error)?
                    .into_iter()
                    .map(|w| w.organization_id)
                    .collect();
                let mut organizations = organizations.into_iter();
                match (organizations.next(), organizations.next()) {
                    (Some(org), None) => ModelScope::Organization(slug_of(org).await?),
                    _ => return Err(ApiError::bad_request(WORKSPACE_REQUIRED)),
                }
            }
        };
        if !ctx.platform_admin {
            if let Some(asked) = ctx.organization.as_deref() {
                if asked != scope.key() {
                    return Err(ApiError::forbidden(
                        "Permission denied: X-Cube-Organization is not the organization of this request",
                    ));
                }
            }
        }
        Ok(scope)
    }

    /// The data model this request reads.
    ///
    /// With RBAC on it shows only the cubes and views the request may read
    /// ([`crate::rbac::enforce::RbacMetaService`]).
    pub async fn meta_for(&self, ctx: &RequestContext) -> Result<MetaServiceRef, ApiError> {
        // The meta and the planner of the same runtime, so the cubes shown
        // are placed with the snapshot their queries are checked and run with.
        let (meta, query) = match self.runtime_for(ctx).await? {
            Some(runtime) => (runtime.meta.clone(), runtime.query.clone()),
            None => (self.meta.clone(), self.query.clone()),
        };
        Ok(match &self.rbac {
            Some(rbac) => Arc::new(crate::rbac::enforce::RbacMetaService::new(
                meta,
                rbac.clone(),
                query.data_sources(),
            )),
            None => meta,
        })
    }

    /// The query service this request runs on.
    ///
    /// With RBAC on every query is checked against the request's workspace
    /// first ([`crate::rbac::enforce::RbacQueryService`]). REST, GraphQL and
    /// the WebSocket transport all come through here.
    pub async fn query_for(&self, ctx: &RequestContext) -> Result<QueryServiceRef, ApiError> {
        let query = match self.runtime_for(ctx).await? {
            Some(runtime) => runtime.query.clone(),
            None => self.query.clone(),
        };
        Ok(match &self.rbac {
            Some(rbac) => Arc::new(crate::rbac::enforce::RbacQueryService::new(
                query,
                rbac.clone(),
            )),
            None => query,
        })
    }

    /// The GraphQL schema cache of this request's model.
    pub async fn graphql_for(
        &self,
        ctx: &RequestContext,
    ) -> Result<Arc<crate::graphql_adapter::GraphQLSchemaCache>, ApiError> {
        // With RBAC on the schema is built from the request's filtered meta,
        // which differs between users and workspaces: a shared cache could
        // hand one request a schema built for another.
        if self.rbac.is_some() {
            return Ok(Default::default());
        }
        Ok(match self.runtime_for(ctx).await? {
            Some(runtime) => runtime.graphql.clone(),
            None => self.graphql.clone(),
        })
    }

    /// The API scopes granted to this request.
    ///
    /// A tenant rule may narrow them (`api_scopes` in `cube.yml`); otherwise
    /// the auth service decides, as in Node.js.
    pub async fn api_scopes_for(&self, ctx: &RequestContext) -> Result<Vec<String>, ApiError> {
        // With RBAC they do not depend on the scope, so no model is compiled
        // (and no workspace is needed) to know them.
        if let (Some(_), Some(registry)) = (&self.rbac, &self.tenants) {
            return Ok(registry
                .tenant_for(&ctx.security_context)?
                .api_scopes
                .iter()
                .map(|scope| scope.as_str().to_string())
                .collect());
        }
        if let Some(runtime) = self.runtime_for(ctx).await? {
            return Ok(runtime
                .tenant
                .api_scopes
                .iter()
                .map(|scope| scope.as_str().to_string())
                .collect());
        }

        self.auth.api_scopes(&ctx.security_context).await
    }
}

/// Builds the axum application with the route table of
/// `ApiGateway.initApp` (`packages/cubejs-api-gateway/src/gateway.ts`).
pub fn build_app(state: AppState) -> Router {
    let base = state.config.base_path.trim_end_matches('/').to_string();
    let max_request_size = state.config.max_request_size;

    let rbac_routes = state.rbac.is_some().then(|| {
        (
            crate::rbac::handlers::public_routes(&base),
            crate::rbac::handlers::authenticated_routes(&base),
        )
    });

    // Managing the connections and running statements on them: behind the
    // auth middleware like the rest of `/v1`, but outside the CORS layer
    // below, so no other site's page can call them from a browser.
    let managing = Router::new()
        .route(
            &format!("{base}/v1/data-sources"),
            get(handlers::data_sources::v1_list).post(handlers::data_sources::v1_create),
        )
        .route(
            &format!("{base}/v1/data-sources/test"),
            axum::routing::post(handlers::data_sources::v1_test),
        )
        .route(
            &format!("{base}/v1/data-sources/:name"),
            get(handlers::data_sources::v1_get)
                .put(handlers::data_sources::v1_update)
                .delete(handlers::data_sources::v1_delete),
        )
        .route(
            &format!("{base}/v1/execute"),
            axum::routing::post(handlers::data_sources::v1_execute),
        )
        // A SELECT on a connection with the caller's RBAC on its rows and columns.
        .route(
            &format!("{base}/v1/connections/:name/sql"),
            axum::routing::post(handlers::sql_runner::run),
        )
        .route(
            &format!("{base}/v1/connections/:name/sql-tables"),
            get(handlers::sql_runner::tables),
        )
        .route(
            &format!("{base}/v1/sql-connections"),
            get(handlers::sql_runner::connections),
        )
        // Data Ingestion / Pipelines: they read and write connections and
        // the Storage as the caller.
        .merge(crate::pipelines::handlers::routes(&base))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            handlers::auth::auth_middleware,
        ));

    let mut authenticated = Router::new()
        .route(&format!("{base}/v1/meta"), get(handlers::meta::meta))
        .route(
            &format!("{base}/v1/meta/groups"),
            get(handlers::meta_groups::groups),
        )
        .route(
            &format!("{base}/v1/connectors"),
            get(handlers::connectors::list),
        )
        // A tile of a public map layer whose server a browser cannot read (no CORS).
        .route(
            &format!("{base}/v1/map-layers/:key"),
            get(handlers::map_layers::tile),
        )
        .route(
            &format!("{base}/v1/load"),
            get(handlers::query::load_get).post(handlers::query::load_post),
        )
        .route(
            &format!("{base}/v1/sql"),
            get(handlers::query::sql_get).post(handlers::query::sql_post),
        )
        .route(
            &format!("{base}/v1/dry-run"),
            get(handlers::query::dry_run_get).post(handlers::query::dry_run_post),
        )
        // `/v1/subscribe` is `/v1/load` under another path, as in Node.js.
        .route(
            &format!("{base}/v1/subscribe"),
            get(handlers::query::load_get).post(handlers::query::load_post),
        )
        .route(
            &format!("{base}/v1/running-query/{{requestId}}"),
            axum::routing::delete(handlers::query::cancel_running_query),
        )
        .route(
            &format!("{base}/v1/graphql-to-json"),
            axum::routing::post(handlers::graphql::graphql_to_json),
        )
        .route(
            &format!("{base}/graphql"),
            get(handlers::graphql::graphiql).post(handlers::graphql::graphql),
        );
    // With RBAC on these run SQL or build data without the cube checks, so
    // only platform admins reach them.
    let admin_only = Router::new()
        .route(
            &format!("{base}/v1/convert-query"),
            axum::routing::post(handlers::sql_convert::convert_query),
        )
        .route(
            &format!("{base}/v1/cubesql"),
            axum::routing::post(handlers::sql_convert::cubesql),
        )
        .route(
            &format!("{base}/v1/pre-aggregations/can-use"),
            axum::routing::post(handlers::preaggs::can_use),
        )
        .route(
            &format!("{base}/v1/pre-aggregations/jobs"),
            axum::routing::post(handlers::preaggs::jobs),
        )
        .route("/cube-system/v1/context", get(handlers::system::context))
        .route(handlers::metrics::PATH, get(handlers::metrics::snapshot))
        // System routes: reachable only with a playground-signed token.
        .route(
            "/cube-system/v1/pre-aggregations",
            get(handlers::preaggs::list),
        )
        .route(
            "/cube-system/v1/pre-aggregations/security-contexts",
            get(handlers::preaggs::security_contexts),
        )
        .route(
            "/cube-system/v1/pre-aggregations/timezones",
            get(handlers::preaggs::timezones),
        )
        .route(
            "/cube-system/v1/pre-aggregations/partitions",
            axum::routing::post(handlers::preaggs::partitions),
        )
        .route(
            "/cube-system/v1/pre-aggregations/preview",
            axum::routing::post(handlers::preaggs::preview),
        )
        .route(
            "/cube-system/v1/pre-aggregations/build",
            axum::routing::post(handlers::preaggs::build),
        )
        .route(
            "/cube-system/v1/pre-aggregations/queue",
            axum::routing::post(handlers::preaggs::queue),
        )
        .route(
            "/cube-system/v1/pre-aggregations/cancel",
            axum::routing::post(handlers::preaggs::cancel),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::rbac::enforce::platform_admin_only,
        ));
    authenticated = authenticated.merge(admin_only);
    if let Some((_, rbac_authenticated)) = &rbac_routes {
        authenticated = authenticated.merge(rbac_authenticated.clone());
    }
    let authenticated = authenticated.layer(axum::middleware::from_fn_with_state(
        state.clone(),
        handlers::auth::auth_middleware,
    ));

    let mut methods = vec![
        Method::GET,
        Method::POST,
        Method::PUT,
        Method::DELETE,
        Method::OPTIONS,
    ];
    // Same list as `@cubejs-backend/server` (`server.ts`).
    let mut headers = vec![
        header::AUTHORIZATION,
        header::CONTENT_TYPE,
        header::HeaderName::from_static("x-request-id"),
    ];
    if rbac_routes.is_some() {
        // The management routes edit with PATCH, and data requests name
        // their workspace (or, for a platform admin, their organization).
        methods.push(Method::PATCH);
        headers.push(header::HeaderName::from_static(
            handlers::auth::WORKSPACE_HEADER,
        ));
        headers.push(header::HeaderName::from_static(
            handlers::auth::ORGANIZATION_HEADER,
        ));
    }
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(methods)
        .allow_headers(headers);

    // The Playground, when its assets are configured. It is served at `/`
    // because the bundle fetches its helper API relatively and derives the
    // REST API address from the page's own URL; see `crate::playground`.
    let playground = state
        .config
        .playground_path
        .as_deref()
        .and_then(crate::playground::PlaygroundAssets::open);

    let router = Router::new()
        // No scope: probes.
        .route("/readyz", get(handlers::health::readiness))
        .route("/livez", get(handlers::health::liveness))
        // The WebSocket transport authenticates with its own `authorization`
        // message, so it is not behind the HTTP auth middleware.
        .route(&format!("{base}/ws"), get(crate::ws::ws_handler))
        .merge(authenticated);
    // Login is public: it is how a token is obtained.
    let router = match rbac_routes {
        Some((public, _)) => router.merge(public),
        None => router,
    };
    // Cross-origin callers are the API's (RBAC's management routes and login
    // included). The Playground's helper API and the connection-managing
    // routes, merged below, are not: another site gets no CORS answer from
    // them, so it can neither read the key `/playground/context` hands out nor
    // send the JSON the routes take.
    let router = router.layer(cors).merge(managing);

    let router = match playground {
        Some(assets) => router
            .merge(handlers::playground::routes(state.clone()))
            .route_service("/", get_service(assets.index()))
            // Assets live at the root too (`/assets/...`, `/antd.min.css`).
            // A path with no file behind it must still get the API's JSON
            // 404, so this falls through rather than returning the app.
            .fallback(move |request: Request| {
                let assets = assets.clone();
                // Kept because serving consumes the request, and the JSON
                // 404 names the method and path.
                let method = request.method().clone();
                let path = request.uri().path().to_string();

                async move {
                    let response = assets.serve(request).await;
                    if response.status() == StatusCode::NOT_FOUND {
                        ApiError::not_found(format!("Cannot {method} {path}")).into_response()
                    } else {
                        response
                    }
                }
            }),
        None => router.fallback(not_found),
    };

    router
        .layer(axum::middleware::from_fn_with_state(
            (max_request_size, crate::rbac::storage::max_upload()),
            body_limit,
        ))
        .layer(axum::middleware::from_fn(handlers::metrics::record))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Caps a request's body at `max_request_size`, or at the STORAGE's upload
/// limit for a file upload (`PUT …/v1/folders/{id}/files/{name}`): 413 when
/// its `Content-Length` is larger, and a body read past the limit fails.
async fn body_limit(
    axum::extract::State((max, upload)): axum::extract::State<(usize, usize)>,
    request: Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let limit = if request.method() == axum::http::Method::PUT
        && crate::rbac::storage::is_file_path(request.uri().path())
    {
        upload
    } else {
        max
    };
    let declared = request
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > limit as u64) {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let (parts, body) = request.into_parts();
    let body = axum::body::Body::new(http_body_util::Limited::new(body, limit));
    next.run(Request::from_parts(parts, body)).await
}

async fn not_found(req: Request) -> ApiError {
    ApiError::not_found(format!("Cannot {} {}", req.method(), req.uri().path()))
}
