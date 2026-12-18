//! `POST /v1/connections/:name/sql` and `GET /v1/connections/:name/sql-tables`:
//! the SQL runner of the connections, with the caller's RBAC applied to the
//! rows and columns of every table a statement reads
//! ([`crate::rbac::sql_runner`]).
//!
//! With RBAC on, anyone but a platform admin names a workspace
//! (`X-Cube-Workspace`), needs `workspace#query` on it, and reads only a
//! connection released to it, through the model of its organization.

use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::app::AppState;
use crate::error::ApiError;
use crate::handlers::auth::{assert_api_scope, ForContext};
use crate::planner_adapter::DataSources;
use cubeplanner::Dialect;
use crate::rbac::restrictions::Effective;
use crate::rbac::sql_runner::{rewrite, table_views, TableView, DEFAULT_LIMIT, MAX_LIMIT};
use crate::services::{QueryServiceRef, RequestContext};

#[derive(Debug, Deserialize)]
pub struct RunRequest {
    #[serde(default)]
    sql: String,
    /// Rows at most; [`DEFAULT_LIMIT`] without it, never above [`MAX_LIMIT`].
    #[serde(default)]
    limit: Option<u64>,
}

/// Everything a statement on `name` runs with.
struct Prepared {
    query: QueryServiceRef,
    sources: Arc<DataSources>,
    /// The connection's dialect.
    dialect: Dialect,
    /// `None`: unrestricted (a platform admin, or RBAC off).
    effective: Option<Effective>,
}

impl Prepared {
    fn views(&self, name: &str) -> Vec<TableView> {
        table_views(
            &self.sources.tables_of(name),
            self.dialect,
            self.effective.as_ref(),
            self.sources.graph(),
        )
    }
}

async fn prepare(state: &AppState, ctx: &RequestContext, name: &str) -> Result<Prepared, ApiError> {
    assert_api_scope(state, ctx, "data").await?;
    let effective = match &state.rbac {
        None => None,
        Some(rbac) => match crate::rbac::enforce::sql_runner_access(rbac, ctx).await? {
            None => None,
            Some((allowed, effective)) => {
                if !allowed.contains(name) {
                    return Err(ApiError::not_found(format!(
                        "No connection named {name} is released to this workspace"
                    )));
                }
                Some(effective)
            }
        },
    };
    let query = match state.runtime_for(ctx).await? {
        Some(runtime) => runtime.query.clone(),
        None => state.query.clone(),
    };
    let sources = query
        .data_sources()
        .ok_or_else(|| ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "The data model is not available"))?;
    let dialect = dialect_of(state, &sources, name).await;
    Ok(Prepared {
        query,
        sources,
        dialect,
        effective,
    })
}

/// The dialect of the connection: the model's, else that of its type as
/// RBAC registered it (data sources kept there are not in `cube.yml`).
async fn dialect_of(state: &AppState, sources: &DataSources, name: &str) -> Dialect {
    if let Some(dialect) = sources.known_dialect(name) {
        return dialect;
    }
    if let Some(rbac) = &state.rbac {
        if let Ok(Some(row)) = rbac.store.data_source(name).await {
            if let Ok(dialect) = Dialect::for_db_type(&row.db_type) {
                return dialect;
            }
        }
    }
    sources.dialect_of(name)
}

/// `GET /v1/connections/:name/sql-tables` — the modeled tables of the
/// connection and, for each, the columns the caller may read or why none.
pub async fn tables(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let prepared = prepare(&state, &ctx, &name)
        .await
        .map_err(|e| e.for_context(&state, &ctx))?;
    let tables: Vec<Value> = prepared
        .views(&name)
        .into_iter()
        .map(|view| match view.access {
            Ok(exposed) => json!({
                "table": view.sql_table,
                "cubes": view.cubes,
                "columns": exposed.columns,
                "rowFiltered": !exposed.filters.is_empty(),
            }),
            Err(reason) => json!({
                "table": view.sql_table,
                "cubes": view.cubes,
                "columns": [],
                "unavailable": reason,
            }),
        })
        .collect();
    Ok(Json(json!({
        "connection": name,
        "dialect": prepared.dialect.as_str(),
        "restricted": prepared.effective.is_some(),
        "tables": tables,
    })))
}

/// `POST /v1/connections/:name/sql` — runs one `SELECT` on the connection
/// with the caller's RBAC: `{ columns, rows, tables, restricted, truncated }`.
/// The statement that ran is returned to unrestricted callers only.
pub async fn run(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(name): Path<String>,
    Json(request): Json<RunRequest>,
) -> Result<Json<Value>, ApiError> {
    let handler = async {
        if request.sql.trim().is_empty() {
            return Err(ApiError::bad_request("The query is empty"));
        }
        let prepared = prepare(&state, &ctx, &name).await?;
        let limit = request.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let dialect = prepared.dialect;
        let views = prepared.effective.as_ref().map(|_| prepared.views(&name));
        let rewritten = rewrite(&request.sql, dialect, views.as_deref(), limit)?;

        let started = Instant::now();
        let result = prepared
            .query
            .execute_sql(&ctx, &name, rewritten.sql.clone())
            .await?;
        let elapsed = started.elapsed().as_millis() as u64;

        let rows = result
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let columns: Vec<String> = rows
            .first()
            .and_then(Value::as_object)
            .map(|row| row.keys().cloned().collect())
            .unwrap_or_default();
        let empty = Map::new();
        let rows: Vec<Value> = rows
            .iter()
            .map(|row| {
                let row = row.as_object().unwrap_or(&empty);
                Value::Array(
                    columns
                        .iter()
                        .map(|c| row.get(c).cloned().unwrap_or(Value::Null))
                        .collect(),
                )
            })
            .collect();
        let restricted = prepared.effective.is_some();
        tracing::info!(
            connection = %name,
            user = ctx.user.as_deref().unwrap_or(""),
            restricted,
            tables = ?rewritten.tables,
            rows = rows.len(),
            "SQL runner statement"
        );
        Ok(json!({
            "connection": name,
            "columns": columns,
            "truncated": rows.len() as u64 >= limit,
            "rows": rows,
            "tables": rewritten.tables,
            "restricted": restricted,
            "limit": limit,
            "elapsedMs": elapsed,
            "sql": if restricted { Value::Null } else { Value::String(rewritten.sql) },
        }))
    };
    handler
        .await
        .map(Json)
        .map_err(|e| e.for_context(&state, &ctx))
}
