//! The statements of the SQL runner saved for their user, as they are
//! written (the editor saves them by itself):
//!
//! - `GET /v1/sql-queries?connection=<name>`: the caller's, the most
//!   recently changed first;
//! - `POST /v1/sql-queries` `{ connection, name, sql }`;
//! - `PATCH /v1/sql-queries/{id}` `{ name?, sql? }`;
//! - `DELETE /v1/sql-queries/{id}`.
//!
//! Each user reads and changes only their own: another's answers 404. Saving
//! a statement grants nothing: running it still goes through the SQL runner
//! with the RBAC of whoever runs it.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{body, caller, resource_id, resource_name, store_error};
use crate::app::AppState;
use crate::error::ApiError;
use crate::rbac::store::SqlQuery;
use crate::services::RequestContext;

/// Saved statements a user may keep.
pub const MAX_QUERIES: i64 = 500;
/// The longest statement kept, in bytes.
pub const MAX_SQL_BYTES: usize = 256 * 1024;
/// The longest name, in characters.
pub const MAX_NAME_CHARS: usize = 200;

#[derive(Deserialize)]
pub struct ListParams {
    connection: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateQuery {
    connection: String,
    name: String,
    #[serde(default)]
    sql: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateQuery {
    name: Option<String>,
    sql: Option<String>,
}

fn to_json(query: &SqlQuery) -> Value {
    json!({
        "id": query.id,
        "connection": query.connection,
        "name": query.name,
        "sql": query.sql,
        "createdAt": query.created_at.to_rfc3339(),
        "updatedAt": query.updated_at.to_rfc3339(),
    })
}

fn checked_name(name: &str) -> Result<String, ApiError> {
    let name = resource_name(name)?;
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::bad_request(format!(
            "The name is longer than {MAX_NAME_CHARS} characters"
        )));
    }
    Ok(name)
}

fn checked_sql(sql: &str) -> Result<(), ApiError> {
    if sql.len() > MAX_SQL_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("The query is longer than {} KiB", MAX_SQL_BYTES / 1024),
        ));
    }
    Ok(())
}

fn not_found() -> ApiError {
    ApiError::not_found("query not found")
}

/// `GET /v1/sql-queries`: the caller's saved statements.
pub async fn list(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(params): Query<ListParams>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let queries = rbac
        .store
        .sql_queries(user, params.connection.as_deref())
        .await
        .map_err(|e| store_error(e, "conflict"))?;
    Ok(Json(json!({
        "queries": queries.iter().map(to_json).collect::<Vec<_>>(),
    })))
}

/// `POST /v1/sql-queries`: saves a new statement for the caller.
pub async fn create(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    request: Result<Json<CreateQuery>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let request = body(request)?;
    let connection = request.connection.trim();
    if connection.is_empty() {
        return Err(ApiError::bad_request("The connection cannot be empty"));
    }
    let name = checked_name(&request.name)?;
    checked_sql(&request.sql)?;
    let query = rbac
        .store
        .create_sql_query(user, connection, &name, &request.sql, MAX_QUERIES)
        .await
        .map_err(|e| store_error(e, "conflict"))?;
    Ok((StatusCode::CREATED, Json(to_json(&query))))
}

/// `PATCH /v1/sql-queries/{id}`: renames or rewrites one of the caller's.
pub async fn update(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    request: Result<Json<UpdateQuery>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let id = resource_id(&id, "query")?;
    let request = body(request)?;
    let name = request.name.as_deref().map(checked_name).transpose()?;
    if let Some(sql) = &request.sql {
        checked_sql(sql)?;
    }
    if name.is_none() && request.sql.is_none() {
        return Err(ApiError::bad_request("Nothing to change"));
    }
    rbac.store
        .update_sql_query(user, id, name.as_deref(), request.sql.as_deref())
        .await
        .map_err(|e| store_error(e, "conflict"))?
        .map(|query| Json(to_json(&query)))
        .ok_or_else(not_found)
}

/// `DELETE /v1/sql-queries/{id}`: deletes one of the caller's.
pub async fn delete(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let id = resource_id(&id, "query")?;
    if rbac
        .store
        .delete_sql_query(user, id)
        .await
        .map_err(|e| store_error(e, "conflict"))?
    {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(not_found())
    }
}
