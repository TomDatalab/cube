//! Forms: objects of type `form` (stored through the objects API, see
//! [`super::objects`]) whose elements read and write a connection's tables.
//!
//! - `GET /v1/workspaces/{id}/form-connections`: the connections of the
//!   workspace's organization (as the Data Model lists them), `view`.
//! - `GET /v1/workspaces/{id}/connections/{name}/tables`: a connection of the
//!   workspace's organization: its schema → table → columns, for the form
//!   designer (`query` on the workspace).
//! - `POST /v1/forms/{id}/run`: runs one element of the saved form. The
//!   statement is built here from the form as stored (its connection, the
//!   element's table, columns and key); the request carries only values,
//!   which are bound as parameters. Reading (`select`, `options`) needs
//!   `query` on the form's workspace, writing (`insert`, `update`, `delete`)
//!   `write_data`; both need `read` on the form and a connection of the
//!   form's organization.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::workspaces::{visible_workspace, workspace_ref};
use super::{body, caller, resource_id};
use crate::app::AppState;
use crate::error::ApiError;
use crate::handlers::data_sources::{data_source_types, stored_connection_driver};
use crate::rbac::Rbac;
use crate::rbac::ObjectRef;
use crate::services::RequestContext;

/// The object type of a form.
pub const FORM_TYPE: &str = "form";

/// The most rows a `select` or `options` answers.
pub const MAX_ROWS: usize = 500;

/// How long a statement (or reading a schema) may take.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Connection types a form may write to: their drivers bind parameters (or,
/// SAP ASE/IQ and Teradata, write them as escaped literals). The others
/// (files, object stores, APIs, engines that ignore parameters) only read.
pub const WRITABLE_TYPES: &[&str] = &[
    "postgres",
    "redshift",
    "mysql",
    "mysqlauroraserverless",
    "mssql",
    "oracle",
    "clickhouse",
    "sofiadb",
    "sqlite",
    "duckdb",
    "hana",
    "sybase",
    "sybaseiq",
    "teradata",
];

/// Input elements: each may map to a column (`column`).
const INPUT_KINDS: &[&str] = &[
    "text", "textarea", "number", "email", "phone", "url", "password", "date", "datetime", "time",
    "checkbox", "toggle", "select", "multiselect", "radio", "rating", "slider", "color", "hidden",
];

// ---------------------------------------------------------------------------
// The form as stored
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormDefinition {
    #[serde(default)]
    pub connection: Option<String>,
    #[serde(default)]
    pub items: Vec<FormItem>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormItem {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub column: Option<String>,
    /// Inputs: the table the column belongs to (`None`: any action's).
    /// Tables: the table shown.
    #[serde(default)]
    pub table: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub key: Vec<String>,
    #[serde(default)]
    pub search_columns: Vec<String>,
    #[serde(default)]
    pub allow_delete: bool,
    #[serde(default)]
    pub action: Option<FormAction>,
    #[serde(default)]
    pub options_from: Option<OptionsFrom>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormAction {
    pub kind: String,
    #[serde(default)]
    pub table: Option<String>,
    #[serde(default)]
    pub key: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionsFrom {
    pub table: String,
    pub column: String,
    #[serde(default)]
    pub label_column: Option<String>,
}

// ---------------------------------------------------------------------------
// The request
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunRequest {
    /// The id of the element (a button, a table, a select with options).
    pub element: String,
    /// `insert`, `update`, `delete`, `select` or `options`; a button's is
    /// its action's (and may be left out).
    #[serde(default)]
    pub operation: Option<String>,
    /// Column → value: the fields (insert, update; a button's delete key).
    #[serde(default)]
    pub values: Map<String, Value>,
    /// Column → value: the row to update or delete.
    #[serde(default)]
    pub key: Map<String, Value>,
    /// A table's search text.
    #[serde(default)]
    pub search: Option<String>,
}

/// What a run comes down to, before it meets a driver.
#[derive(Debug, PartialEq)]
pub enum Plan {
    Insert {
        table: String,
        values: Vec<(String, Value)>,
    },
    Update {
        table: String,
        set: Vec<(String, Value)>,
        key: Vec<(String, Value)>,
    },
    Delete {
        table: String,
        key: Vec<(String, Value)>,
    },
    Select {
        table: String,
        columns: Vec<String>,
        search: Option<(Vec<String>, String)>,
    },
    Options {
        table: String,
        column: String,
        label: Option<String>,
    },
}

impl Plan {
    pub fn writes(&self) -> bool {
        matches!(self, Plan::Insert { .. } | Plan::Update { .. } | Plan::Delete { .. })
    }

    pub fn operation(&self) -> &'static str {
        match self {
            Plan::Insert { .. } => "insert",
            Plan::Update { .. } => "update",
            Plan::Delete { .. } => "delete",
            Plan::Select { .. } => "select",
            Plan::Options { .. } => "options",
        }
    }

    pub fn table(&self) -> &str {
        match self {
            Plan::Insert { table, .. }
            | Plan::Update { table, .. }
            | Plan::Delete { table, .. }
            | Plan::Select { table, .. }
            | Plan::Options { table, .. } => table,
        }
    }
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::bad_request(message.into())
}

/// An identifier (a column, or one part of a table name): no quotes,
/// brackets, statement separators or control characters.
pub fn identifier(value: &str, what: &str) -> Result<String, ApiError> {
    let v = value.trim();
    let invalid = v.is_empty()
        || v.chars().count() > 128
        || v.chars().any(|c| c.is_control() || "\"'`[];\\".contains(c));
    if invalid {
        return Err(bad(format!("Invalid {what} name: {value:?}")));
    }
    Ok(v.to_string())
}

/// A table name, `table` or `schema.table`.
pub fn table_name(value: &str) -> Result<String, ApiError> {
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() > 3 {
        return Err(bad(format!("Invalid table name: {value:?}")));
    }
    let parts = parts
        .iter()
        .map(|p| identifier(p, "table"))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(parts.join("."))
}

fn columns_of(names: &[String], what: &str) -> Result<Vec<String>, ApiError> {
    names.iter().map(|c| identifier(c, what)).collect()
}

/// The values of the key columns `key`, from `from` (then `fallback`): each
/// present and not null.
fn key_values(
    key: &[String],
    from: &Map<String, Value>,
    fallback: &Map<String, Value>,
) -> Result<Vec<(String, Value)>, ApiError> {
    if key.is_empty() {
        return Err(bad("The element names no key columns to find the row by"));
    }
    key.iter()
        .map(|column| {
            let value = from
                .get(column)
                .or_else(|| fallback.get(column))
                .filter(|v| !v.is_null())
                .ok_or_else(|| bad(format!("The key column {column} has no value")))?;
            Ok((identifier(column, "column")?, value.clone()))
        })
        .collect()
}

fn blank(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

/// A multi-value input (multiselect) is stored as its values joined by `,`.
fn scalar(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::String(
            items
                .iter()
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join(","),
        ),
        Value::Object(_) => Value::String(value.to_string()),
        other => other.clone(),
    }
}

/// Resolves the request against the stored form: which statement, on which
/// table and columns, with which values. Nothing in the request names a
/// table or a column the form does not.
pub fn plan(form: &FormDefinition, request: &RunRequest) -> Result<Plan, ApiError> {
    let item = form
        .items
        .iter()
        .find(|i| i.id == request.element)
        .ok_or_else(|| bad(format!("The form has no element {}", request.element)))?;
    let asked = request.operation.as_deref();

    match item.kind.as_str() {
        "button" => {
            let action = item
                .action
                .as_ref()
                .ok_or_else(|| bad("The button has no action"))?;
            let kind = action.kind.as_str();
            if !matches!(kind, "insert" | "update" | "delete") {
                return Err(bad(format!(
                    "The button's action ({kind}) runs in the browser, not on the server"
                )));
            }
            if let Some(op) = asked {
                if op != kind {
                    return Err(bad(format!("The button's action is {kind}, not {op}")));
                }
            }
            let table = table_name(
                action
                    .table
                    .as_deref()
                    .ok_or_else(|| bad("The button's action names no table"))?,
            )?;
            // The fields of this table: inputs mapped to a column, of this
            // table or of no table in particular.
            let fields: Vec<&FormItem> = form
                .items
                .iter()
                .filter(|i| INPUT_KINDS.contains(&i.kind.as_str()))
                .filter(|i| i.column.as_deref().is_some_and(|c| !c.trim().is_empty()))
                .filter(|i| {
                    i.table
                        .as_deref()
                        .map_or(true, |t| table_name(t).ok().as_deref() == Some(table.as_str()))
                })
                .collect();
            let mapped: BTreeSet<&str> = fields
                .iter()
                .filter_map(|i| i.column.as_deref().map(str::trim))
                .collect();
            if let Some(unknown) = request.values.keys().find(|k| !mapped.contains(k.as_str())) {
                return Err(bad(format!("{unknown} is not a field of this form")));
            }
            let values: Vec<(String, Value)> = request
                .values
                .iter()
                .map(|(c, v)| Ok((identifier(c, "column")?, scalar(v))))
                .collect::<Result<_, ApiError>>()?;
            match kind {
                "insert" => {
                    for field in fields.iter().filter(|f| f.required) {
                        let column = field.column.as_deref().unwrap_or_default().trim();
                        if request.values.get(column).map_or(true, blank) {
                            return Err(bad(format!("{column} is required")));
                        }
                    }
                    if values.is_empty() {
                        return Err(bad("Nothing to send: the form has no filled fields"));
                    }
                    Ok(Plan::Insert { table, values })
                }
                "update" => {
                    let key = key_values(&action.key, &request.key, &request.values)?;
                    let set: Vec<(String, Value)> = values
                        .into_iter()
                        .filter(|(c, _)| !action.key.iter().any(|k| k.trim() == c))
                        .collect();
                    if set.is_empty() {
                        return Err(bad("Nothing to update: no field besides the key"));
                    }
                    Ok(Plan::Update { table, set, key })
                }
                _ => Ok(Plan::Delete {
                    table,
                    key: key_values(&action.key, &request.key, &request.values)?,
                }),
            }
        }
        "table" => {
            let table = table_name(
                item.table
                    .as_deref()
                    .ok_or_else(|| bad("The table element names no table"))?,
            )?;
            match asked.unwrap_or("select") {
                "select" => {
                    let columns = columns_of(&item.columns, "column")?;
                    if columns.is_empty() {
                        return Err(bad("The table element shows no columns"));
                    }
                    let text = request.search.as_deref().map(str::trim).unwrap_or("");
                    let search = if text.is_empty() || item.search_columns.is_empty() {
                        None
                    } else {
                        Some((columns_of(&item.search_columns, "column")?, text.to_string()))
                    };
                    Ok(Plan::Select { table, columns, search })
                }
                "delete" => {
                    if !item.allow_delete {
                        return Err(bad("This table does not allow deleting rows"));
                    }
                    if let Some(unknown) = request.key.keys().find(|k| !item.key.contains(k)) {
                        return Err(bad(format!("{unknown} is not a key column of this table")));
                    }
                    Ok(Plan::Delete {
                        table,
                        key: key_values(&item.key, &request.key, &Map::new())?,
                    })
                }
                op => Err(bad(format!("A table element runs select or delete, not {op}"))),
            }
        }
        _ => {
            let source = item.options_from.as_ref().ok_or_else(|| {
                bad(format!("The element {} runs nothing on the server", item.id))
            })?;
            if asked.is_some_and(|op| op != "options") {
                return Err(bad("This element only reads its options"));
            }
            Ok(Plan::Options {
                table: table_name(&source.table)?,
                column: identifier(&source.column, "column")?,
                label: source
                    .label_column
                    .as_deref()
                    .filter(|c| !c.trim().is_empty())
                    .map(|c| identifier(c, "column"))
                    .transpose()?,
            })
        }
    }
}

/// How a dialect caps a `SELECT` at [`MAX_ROWS`].
enum Cap {
    Limit,
    Top,
    FetchFirst,
}

fn cap_of(db_type: &str) -> Cap {
    match db_type {
        "mssql" | "sybase" | "sybaseiq" | "teradata" => Cap::Top,
        "oracle" => Cap::FetchFirst,
        _ => Cap::Limit,
    }
}

/// The statement and its parameters, with identifiers quoted by `quote` and
/// placeholders from `param` (0-based).
pub fn render(
    plan: &Plan,
    db_type: &str,
    quote: &dyn Fn(&str) -> String,
    param: &dyn Fn(usize) -> String,
) -> (String, Vec<Value>) {
    let table = |t: &str| t.split('.').map(quote).collect::<Vec<_>>().join(".");
    let mut params: Vec<Value> = Vec::new();
    let bind = |v: &Value, params: &mut Vec<Value>| {
        params.push(v.clone());
        param(params.len() - 1)
    };
    let select = |columns: String, rest: String| match cap_of(db_type) {
        Cap::Top => format!("SELECT TOP {MAX_ROWS} {columns}{rest}"),
        Cap::FetchFirst => format!("SELECT {columns}{rest} FETCH FIRST {MAX_ROWS} ROWS ONLY"),
        Cap::Limit => format!("SELECT {columns}{rest} LIMIT {MAX_ROWS}"),
    };
    let sql = match plan {
        Plan::Insert { table: t, values } => {
            let columns: Vec<String> = values.iter().map(|(c, _)| quote(c)).collect();
            let marks: Vec<String> = values.iter().map(|(_, v)| bind(v, &mut params)).collect();
            format!(
                "INSERT INTO {} ({}) VALUES ({})",
                table(t),
                columns.join(", "),
                marks.join(", ")
            )
        }
        Plan::Update { table: t, set, key } => {
            let set: Vec<String> = set
                .iter()
                .map(|(c, v)| format!("{} = {}", quote(c), bind(v, &mut params)))
                .collect();
            let wh: Vec<String> = key
                .iter()
                .map(|(c, v)| format!("{} = {}", quote(c), bind(v, &mut params)))
                .collect();
            format!("UPDATE {} SET {} WHERE {}", table(t), set.join(", "), wh.join(" AND "))
        }
        Plan::Delete { table: t, key } => {
            let wh: Vec<String> = key
                .iter()
                .map(|(c, v)| format!("{} = {}", quote(c), bind(v, &mut params)))
                .collect();
            format!("DELETE FROM {} WHERE {}", table(t), wh.join(" AND "))
        }
        Plan::Select { table: t, columns, search } => {
            let cols: Vec<String> = columns.iter().map(|c| quote(c)).collect();
            let mut rest = format!(" FROM {}", table(t));
            if let Some((on, text)) = search {
                let pattern = Value::String(format!("%{text}%"));
                let ors: Vec<String> = on
                    .iter()
                    .map(|c| format!("{} LIKE {}", quote(c), bind(&pattern, &mut params)))
                    .collect();
                rest.push_str(&format!(" WHERE ({})", ors.join(" OR ")));
            }
            select(cols.join(", "), rest)
        }
        Plan::Options { table: t, column, label } => {
            let cols = match label {
                Some(l) if l != column => format!("{}, {}", quote(column), quote(l)),
                _ => quote(column),
            };
            let rest = format!(
                " FROM {} WHERE {} IS NOT NULL ORDER BY {}",
                table(t),
                quote(column),
                quote(column)
            );
            select(format!("DISTINCT {cols}"), rest)
        }
    };
    (sql, params)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// The connections of the organization a workspace belongs to.
async fn organization_connections(rbac: &Rbac, organization: uuid::Uuid) -> Result<BTreeSet<String>, ApiError> {
    Ok(rbac
        .store
        .connections_of_organization(organization)
        .await
        .map_err(|e| {
            tracing::error!("Cannot read the organization's connections: {e}");
            ApiError::internal()
        })?
        .into_iter()
        .map(|c| c.name)
        .collect())
}

/// `GET /v1/workspaces/{id}/form-connections`: `view` on the workspace. The
/// connections of its organization (names and types, no settings).
pub async fn connections(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "view", user).await?;
    let types = data_source_types(&state).await?;
    let connections: Vec<Value> = organization_connections(rbac, ws.organization_id)
        .await?
        .into_iter()
        .map(|name| json!({ "type": types.get(&name), "name": name }))
        .collect();
    Ok(Json(json!({ "connections": connections })))
}

/// `GET /v1/workspaces/{id}/connections/{name}/tables`: `query` on the
/// workspace, a connection of its organization.
pub async fn tables(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "query", user).await?;
    if !organization_connections(rbac, ws.organization_id)
        .await?
        .contains(&name)
    {
        return Err(ApiError::not_found(format!(
            "The workspace's organization has no connection {name}"
        )));
    }
    let (db_type, driver) = stored_connection_driver(&state, &name).await?;
    let result = tokio::time::timeout(TIMEOUT, driver.tables_schema()).await;
    let _ = driver.release().await;
    let structure = match result {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Err(bad(format!("{name}: {e}"))),
        Err(_) => return Err(bad(format!("{name}: no answer in {}s", TIMEOUT.as_secs()))),
    };
    Ok(Json(json!({
        "connection": name,
        "type": db_type,
        "writable": WRITABLE_TYPES.contains(&db_type.as_str()),
        "tables": structure,
    })))
}

/// `POST /v1/forms/{id}/run`: `read` on the form; `query` (reading) or
/// `write_data` (writing) on its workspace; a connection of its organization.
pub async fn run(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    request: Result<Json<RunRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let request = body(request)?;
    let (rbac, user) = caller(&state, &ctx)?;
    let object_id = resource_id(&id, "form")?;
    let object_ref = ObjectRef::new("object", object_id.to_string());
    rbac.require_visible(&object_ref, "read", "read", user).await?;
    let object = rbac
        .store
        .object(object_id)
        .await
        .map_err(|e| { tracing::error!("Cannot read form: {e}"); ApiError::internal() })?
        .ok_or_else(|| ApiError::not_found("No such form"))?;
    if object.r#type != FORM_TYPE {
        return Err(ApiError::not_found("No such form"));
    }
    let form: FormDefinition = serde_json::from_slice(&object.content)
        .map_err(|e| bad(format!("The form cannot be read: {e}")))?;
    let plan = plan(&form, &request)?;

    let permission = if plan.writes() { "write_data" } else { "query" };
    rbac.require(&workspace_ref(object.workspace_id), permission, user)
        .await?;
    let connection = form
        .connection
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| bad("The form names no connection"))?;
    let workspace = rbac
        .store
        .workspace(object.workspace_id)
        .await
        .map_err(|e| {
            tracing::error!("Cannot read the form's workspace: {e}");
            ApiError::internal()
        })?
        .ok_or_else(|| ApiError::not_found("No such form"))?;
    if !organization_connections(rbac, workspace.organization_id)
        .await?
        .contains(connection)
    {
        return Err(ApiError::forbidden(format!(
            "Permission denied: connection {connection} is not a connection of the form's organization"
        )));
    }

    let (db_type, driver) = stored_connection_driver(&state, connection).await?;
    if plan.writes() && !WRITABLE_TYPES.contains(&db_type.as_str()) {
        let _ = driver.release().await;
        return Err(bad(format!(
            "Forms do not write to {db_type} connections: {connection} only reads"
        )));
    }
    let (sql, params) = render(
        &plan,
        &db_type,
        &|i| driver.quote_identifier(i),
        &|i| driver.param(i),
    );
    tracing::info!(
        form = %object.id,
        user = %user,
        connection = %connection,
        operation = plan.operation(),
        table = plan.table(),
        "running a form element"
    );
    let result = tokio::time::timeout(
        TIMEOUT,
        driver.query(&sql, &params, &cubedriver::QueryOptions::default()),
    )
    .await;
    let _ = driver.release().await;
    let result = match result {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => return Err(bad(e.to_string())),
        Err(_) => {
            return Err(bad(format!(
                "The statement did not finish in {}s",
                TIMEOUT.as_secs()
            )))
        }
    };
    if plan.writes() {
        return Ok(Json(json!({ "operation": plan.operation(), "ok": true })));
    }
    let columns: Vec<&str> = result.columns.iter().map(|c| c.name.as_str()).collect();
    let rows: Vec<&Vec<Value>> = result.rows.iter().take(MAX_ROWS).collect();
    let mut body = json!({
        "operation": plan.operation(),
        "columns": columns,
        "rows": rows,
        "truncated": result.rows.len() > MAX_ROWS,
    });
    if let Plan::Options { .. } = plan {
        let options: Vec<Value> = result
            .rows
            .iter()
            .take(MAX_ROWS)
            .map(|r| {
                let value = r.first().cloned().unwrap_or(Value::Null);
                let label = r.get(1).cloned().unwrap_or_else(|| value.clone());
                json!({ "value": value, "label": label })
            })
            .collect();
        body["options"] = Value::Array(options);
    }
    Ok(Json(body))
}

/// Column → value pairs as an object (for tests and logs).
pub fn pairs(values: &[(String, Value)]) -> BTreeMap<String, Value> {
    values.iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(items: Value) -> FormDefinition {
        serde_json::from_value(json!({ "connection": "db", "items": items })).unwrap()
    }

    fn request(v: Value) -> RunRequest {
        serde_json::from_value(v).unwrap()
    }

    fn pg(plan: &Plan) -> (String, Vec<Value>) {
        render(plan, "postgres", &|i| format!("\"{i}\""), &|i| format!("${}", i + 1))
    }

    fn sample() -> FormDefinition {
        form(json!([
            { "id": "name", "kind": "text", "column": "name", "required": true },
            { "id": "age", "kind": "number", "column": "age" },
            { "id": "id", "kind": "hidden", "column": "id" },
            { "id": "other", "kind": "text", "column": "x", "table": "other" },
            { "id": "save", "kind": "button", "action": { "kind": "insert", "table": "public.people" } },
            { "id": "upd", "kind": "button", "action": { "kind": "update", "table": "public.people", "key": ["id"] } },
            { "id": "del", "kind": "button", "action": { "kind": "delete", "table": "public.people", "key": ["id"] } },
            { "id": "clear", "kind": "button", "action": { "kind": "clear" } },
            { "id": "grid", "kind": "table", "table": "public.people", "columns": ["id", "name"],
              "key": ["id"], "searchColumns": ["name"], "allowDelete": true },
            { "id": "ro", "kind": "table", "table": "people", "columns": ["id"], "key": ["id"] },
            { "id": "pick", "kind": "select", "column": "city",
              "optionsFrom": { "table": "cities", "column": "code", "labelColumn": "name" } }
        ]))
    }

    #[test]
    fn insert_binds_the_mapped_fields() {
        let p = plan(&sample(), &request(json!({ "element": "save", "values": { "name": "Ana", "age": 30 } }))).unwrap();
        let (sql, params) = pg(&p);
        // In the order the request gives them.
        assert_eq!(sql, "INSERT INTO \"public\".\"people\" (\"name\", \"age\") VALUES ($1, $2)");
        assert_eq!(params, vec![json!("Ana"), json!(30)]);
    }

    #[test]
    fn insert_refuses_a_column_the_form_does_not_map() {
        let err = plan(&sample(), &request(json!({ "element": "save", "values": { "name": "a", "salary": 1 } }))).unwrap_err();
        assert!(err.to_string().contains("salary is not a field"), "{err}");
        // A field of another table is not this action's.
        let err = plan(&sample(), &request(json!({ "element": "save", "values": { "name": "a", "x": 1 } }))).unwrap_err();
        assert!(err.to_string().contains("x is not a field"), "{err}");
    }

    #[test]
    fn insert_needs_the_required_fields() {
        let err = plan(&sample(), &request(json!({ "element": "save", "values": { "name": "  ", "age": 1 } }))).unwrap_err();
        assert!(err.to_string().contains("name is required"), "{err}");
    }

    #[test]
    fn update_sets_the_fields_but_the_key() {
        let p = plan(&sample(), &request(json!({ "element": "upd", "values": { "id": 7, "name": "B" } }))).unwrap();
        let (sql, params) = pg(&p);
        assert_eq!(sql, "UPDATE \"public\".\"people\" SET \"name\" = $1 WHERE \"id\" = $2");
        assert_eq!(params, vec![json!("B"), json!(7)]);
        let err = plan(&sample(), &request(json!({ "element": "upd", "values": { "name": "B" } }))).unwrap_err();
        assert!(err.to_string().contains("key column id has no value"), "{err}");
    }

    #[test]
    fn a_button_runs_only_its_own_action() {
        let err = plan(&sample(), &request(json!({ "element": "save", "operation": "delete" }))).unwrap_err();
        assert!(err.to_string().contains("action is insert, not delete"), "{err}");
        let err = plan(&sample(), &request(json!({ "element": "clear" }))).unwrap_err();
        assert!(err.to_string().contains("runs in the browser"), "{err}");
        let err = plan(&sample(), &request(json!({ "element": "nope" }))).unwrap_err();
        assert!(err.to_string().contains("no element nope"), "{err}");
    }

    #[test]
    fn button_delete_takes_the_key_from_the_fields() {
        let p = plan(&sample(), &request(json!({ "element": "del", "values": { "id": 3 } }))).unwrap();
        assert_eq!(pg(&p).0, "DELETE FROM \"public\".\"people\" WHERE \"id\" = $1");
    }

    #[test]
    fn a_table_lists_its_columns_with_search_and_a_cap() {
        let p = plan(&sample(), &request(json!({ "element": "grid", "search": "an" }))).unwrap();
        let (sql, params) = pg(&p);
        assert_eq!(sql, "SELECT \"id\", \"name\" FROM \"public\".\"people\" WHERE (\"name\" LIKE $1) LIMIT 500");
        assert_eq!(params, vec![json!("%an%")]);
        let (sql, _) = render(&p, "mssql", &|i| format!("[{i}]"), &|i| format!("@_{}", i + 1));
        assert!(sql.starts_with("SELECT TOP 500 [id], [name] FROM [public].[people]"), "{sql}");
        let (sql, _) = render(&p, "oracle", &|i| format!("\"{i}\""), &|i| format!(":{}", i + 1));
        assert!(sql.ends_with("FETCH FIRST 500 ROWS ONLY"), "{sql}");
    }

    #[test]
    fn a_table_deletes_a_row_only_when_allowed() {
        let p = plan(&sample(), &request(json!({ "element": "grid", "operation": "delete", "key": { "id": 9 } }))).unwrap();
        assert_eq!(pg(&p), ("DELETE FROM \"public\".\"people\" WHERE \"id\" = $1".into(), vec![json!(9)]));
        let err = plan(&sample(), &request(json!({ "element": "ro", "operation": "delete", "key": { "id": 9 } }))).unwrap_err();
        assert!(err.to_string().contains("does not allow deleting"), "{err}");
        let err = plan(&sample(), &request(json!({ "element": "grid", "operation": "delete", "key": { "name": "x" } }))).unwrap_err();
        assert!(err.to_string().contains("not a key column"), "{err}");
    }

    #[test]
    fn options_read_distinct_values_with_labels() {
        let p = plan(&sample(), &request(json!({ "element": "pick" }))).unwrap();
        assert_eq!(
            pg(&p).0,
            "SELECT DISTINCT \"code\", \"name\" FROM \"cities\" WHERE \"code\" IS NOT NULL ORDER BY \"code\" LIMIT 500"
        );
    }

    #[test]
    fn identifiers_with_quotes_or_separators_are_refused() {
        for bad_name in ["a\"b", "a;drop", "a`b", "x]", "a\nb", "", "a'b"] {
            assert!(identifier(bad_name, "column").is_err(), "{bad_name:?}");
        }
        assert!(table_name("a.b.c.d").is_err());
        assert_eq!(table_name("public.people").unwrap(), "public.people");
        let f = form(json!([
            { "id": "f", "kind": "text", "column": "a\"; DROP TABLE x; --" },
            { "id": "b", "kind": "button", "action": { "kind": "insert", "table": "t" } }
        ]));
        let err = plan(&f, &request(json!({ "element": "b", "values": { "a\"; DROP TABLE x; --": 1 } }))).unwrap_err();
        assert!(err.to_string().contains("Invalid column name"), "{err}");
    }

    #[test]
    fn multiselect_values_are_joined() {
        let f = form(json!([
            { "id": "tags", "kind": "multiselect", "column": "tags" },
            { "id": "b", "kind": "button", "action": { "kind": "insert", "table": "t" } }
        ]));
        let p = plan(&f, &request(json!({ "element": "b", "values": { "tags": ["a", "b"] } }))).unwrap();
        assert_eq!(pg(&p).1, vec![json!("a,b")]);
    }
}
