//! `POST /v1/connections/:name/sql` and `GET /v1/connections/:name/sql-tables`:
//! the SQL runner of the connections, with the caller's RBAC applied to the
//! rows and columns of every table a statement reads
//! ([`crate::rbac::sql_runner`]).
//!
//! With RBAC on, anyone but a platform admin names a workspace
//! (`X-Cube-Workspace`), needs `workspace#query` on it, and reads any
//! connection of its organization, released to the workspace or not, through
//! the model of that organization and with the rules of the workspace.
//! `GET /v1/sql-connections` lists the connections the caller may run on.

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
                        "No connection named {name} in the organization of this workspace"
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

/// `GET /v1/sql-connections` — the connections the caller may run a
/// statement on (`{ connections: [{ name, type }], restricted }`): every one
/// for a platform admin, otherwise those of the workspace's organization.
pub async fn connections(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Value>, ApiError> {
    let handler = async {
        assert_api_scope(&state, &ctx, "data").await?;
        let types = crate::handlers::data_sources::data_source_types(&state).await?;
        let allowed = match &state.rbac {
            None => None,
            Some(rbac) => crate::rbac::enforce::sql_runner_access(rbac, &ctx)
                .await?
                .map(|(allowed, _)| allowed),
        };
        let names: Vec<String> = match &allowed {
            Some(allowed) => allowed.iter().cloned().collect(),
            None => types.keys().cloned().collect(),
        };
        let connections: Vec<Value> = names
            .into_iter()
            .map(|name| json!({ "type": types.get(&name), "name": name }))
            .collect();
        Ok(json!({ "connections": connections, "restricted": allowed.is_some() }))
    };
    handler
        .await
        .map(Json)
        .map_err(|e: ApiError| e.for_context(&state, &ctx))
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

/// A table name as written in the model or read from the database, to tell
/// whether two name the same table: no quotes, lower case.
fn table_key(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '`' | '"' | '[' | ']'))
        .collect::<String>()
        .to_lowercase()
}

/// `GET /v1/connections/:name/sql-tables` — the tables of the connection and,
/// for each, the columns the caller may read or why none. A restricted caller
/// gets the modeled tables only (any other is refused, and its name is not
/// theirs to see); an unrestricted one also every table the database lists
/// (`modeled: false`), and `schemaError` should it not answer.
pub async fn tables(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let prepared = prepare(&state, &ctx, &name)
        .await
        .map_err(|e| e.for_context(&state, &ctx))?;
    let views = prepared.views(&name);
    let modeled: std::collections::BTreeSet<String> =
        views.iter().map(|view| table_key(&view.sql_table)).collect();
    let mut tables: Vec<Value> = views
        .into_iter()
        .map(|view| match view.access {
            Ok(exposed) => json!({
                "table": view.sql_table,
                "cubes": view.cubes,
                "columns": exposed.columns,
                "rowFiltered": !exposed.filters.is_empty(),
                "modeled": true,
            }),
            Err(reason) => json!({
                "table": view.sql_table,
                "cubes": view.cubes,
                "columns": [],
                "unavailable": reason,
                "modeled": true,
            }),
        })
        .collect();
    let mut schema_error = Value::Null;
    if prepared.effective.is_none() {
        match crate::handlers::playground::data_source_schema(&name).await {
            Ok(structure) => {
                for (schema, schema_tables) in structure {
                    for (table, columns) in schema_tables {
                        let full = if schema.is_empty() {
                            table
                        } else {
                            format!("{schema}.{table}")
                        };
                        if modeled.contains(&table_key(&full)) {
                            continue;
                        }
                        tables.push(json!({
                            "table": full,
                            "cubes": [],
                            "columns": columns.into_iter().map(|c| c.name).collect::<Vec<_>>(),
                            "modeled": false,
                        }));
                    }
                }
            }
            Err(e) => schema_error = Value::String(e.body.error),
        }
    }
    Ok(Json(json!({
        "connection": name,
        "dialect": prepared.dialect.as_str(),
        "restricted": prepared.effective.is_some(),
        "tables": tables,
        "schemaError": schema_error,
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
