//! The pipelines API (`/v1/pipelines`, `/v1/pipeline-runs`), the same calls
//! the Data Ingestion / Pipeline pages make. Every call names a workspace
//! (`X-Cube-Workspace`): reading takes `view` on it, saving
//! `write_objects`, running and previewing `execute`. A run reads and writes
//! as the user who starts it: the SQL runner's RBAC on connections,
//! `sql_write` to write into one, folder permissions on the Storage.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{OriginalUri, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::definition::{component, outputs, Category, Definition, Mode, COMPONENTS};
use super::engine::{self, Executor, Names};
use super::io::ServerIo;
use super::store::{self, NewPipeline, PipelineRow, RunFilter};
use super::{runner, xml};
use crate::app::AppState;
use crate::error::ApiError;
use crate::handlers::auth::assert_api_scope;
use crate::rbac::enforce::workspace_permission;
use crate::rbac::handlers::store_error;
use crate::rbac::store::StoreError;
use crate::rbac::Rbac;
use crate::services::RequestContext;

/// The largest definition or import, in bytes.
pub const MAX_DEFINITION_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_NAME_CHARS: usize = 200;
/// Rows a preview answers at most.
pub const MAX_PREVIEW_ROWS: u64 = 1_000;
/// How long `wait: true` holds the request at most.
pub const MAX_WAIT_SECONDS: u64 = 300;

pub fn routes(base: &str) -> Router<AppState> {
    Router::new()
        .route(&format!("{base}/v1/pipelines"), get(list).post(create))
        .route(&format!("{base}/v1/pipelines/components"), get(components))
        .route(&format!("{base}/v1/pipelines/validate"), post(validate))
        .route(&format!("{base}/v1/pipelines/preview"), post(preview))
        .route(&format!("{base}/v1/pipelines/import"), post(import))
        .route(&format!("{base}/v1/pipelines/:id"), get(read).put(update).delete(remove))
        .route(&format!("{base}/v1/pipelines/:id/duplicate"), post(duplicate))
        .route(&format!("{base}/v1/pipelines/:id/export"), get(export))
        .route(&format!("{base}/v1/pipelines/:id/schedule"), put(set_schedule).delete(delete_schedule))
        .route(&format!("{base}/v1/pipelines/:id/runs"), post(start_run).get(pipeline_runs))
        .route(&format!("{base}/v1/pipeline-components"), get(custom_components))
        .route(&format!("{base}/v1/pipeline-runs"), get(runs))
        .route(&format!("{base}/v1/pipeline-runs/stats"), get(stats))
        .route(&format!("{base}/v1/pipeline-runs/:runId"), get(run))
        .route(&format!("{base}/v1/pipeline-runs/:runId/cancel"), post(cancel))
}

// ---- helpers ----------------------------------------------------------------------

/// The RBAC and the workspace once `permission` on it is held.
async fn scope<'a>(state: &'a AppState, ctx: &RequestContext, permission: &str) -> Result<(&'a Rbac, Uuid), ApiError> {
    assert_api_scope(state, ctx, "data").await?;
    let rbac = state.rbac.as_deref().ok_or_else(|| ApiError::new(StatusCode::NOT_IMPLEMENTED, "Pipelines need RBAC (CUBE_RBAC_DATABASE_URL)"))?;
    let workspace = workspace_permission(rbac, ctx, permission).await?;
    Ok((rbac, workspace))
}

fn failed(e: StoreError) -> ApiError {
    store_error(e, "Conflict")
}

fn not_found() -> ApiError {
    ApiError::not_found("pipeline not found")
}

fn run_not_found() -> ApiError {
    ApiError::not_found("run not found")
}

/// The pipeline of the path, in `workspace`.
async fn pipeline_in(rbac: &Rbac, id: &str, workspace: Uuid) -> Result<PipelineRow, ApiError> {
    let id: Uuid = id.parse().map_err(|_| not_found())?;
    store::get(&rbac.store, id).await.map_err(failed)?.filter(|p| p.workspace_id == workspace).ok_or_else(not_found)
}

fn checked_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("The name cannot be empty"));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::bad_request(format!("The name is longer than {MAX_NAME_CHARS} characters")));
    }
    Ok(name.to_string())
}

/// A definition as it is saved: parsed (defaults filled in), its mode
/// from `mode` when given, and not too large.
fn checked_definition(value: Value, mode: Option<&str>) -> Result<Definition, ApiError> {
    let mut def: Definition = serde_json::from_value(value).map_err(|e| ApiError::bad_request(format!("The definition is invalid: {e}")))?;
    if let Some(m) = mode.filter(|m| !m.is_empty()) {
        def.mode = Mode::parse(m).ok_or_else(|| ApiError::bad_request(format!("Unknown mode {m}: batch or streaming")))?;
    }
    if def.version != super::definition::VERSION {
        return Err(ApiError::bad_request(format!("Definition version {} is not supported", def.version)));
    }
    if def.nodes.len() > super::definition::MAX_NODES {
        return Err(ApiError::bad_request(format!("A pipeline has at most {} components", super::definition::MAX_NODES)));
    }
    let size = serde_json::to_vec(&def).map(|v| v.len()).unwrap_or(0);
    if size > MAX_DEFINITION_BYTES {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, format!("The definition is larger than {} MiB", MAX_DEFINITION_BYTES / 1024 / 1024)));
    }
    Ok(def)
}

fn to_json(p: &PipelineRow) -> Value {
    let mut v = serde_json::to_value(p).unwrap_or_default();
    super::secrets::mask_field(&mut v);
    v
}

fn json_body<T: serde::de::DeserializeOwned>(bytes: &Bytes) -> Result<T, ApiError> {
    if bytes.len() > MAX_DEFINITION_BYTES + 64 * 1024 {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large"));
    }
    serde_json::from_slice(bytes).map_err(|e| ApiError::bad_request(format!("Invalid JSON: {e}")))
}

// ---- pipelines -----------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ListQuery {
    kind: Option<String>,
}

/// `pipeline` (the default) or `component`.
fn checked_kind(kind: Option<&str>) -> Result<&'static str, ApiError> {
    match kind.unwrap_or("pipeline") {
        "" | "pipeline" => Ok("pipeline"),
        "component" => Ok("component"),
        other => Err(ApiError::bad_request(format!("Unknown kind {other}: pipeline or component"))),
    }
}

/// `GET /v1/pipelines[?kind=component]` → `{pipelines}`, each with its last
/// 10 runs; the custom components with `kind=component`.
pub async fn list(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Query(q): Query<ListQuery>) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "view").await?;
    let kind = checked_kind(q.kind.as_deref())?;
    let rows = store::list(&rbac.store, workspace, kind).await.map_err(failed)?;
    Ok(Json(json!({ "pipelines": rows.iter().map(to_json).collect::<Vec<_>>() })))
}

/// `GET /v1/pipelines/components` → `{components}`: every component type.
pub async fn components(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>) -> Result<Json<Value>, ApiError> {
    scope(&state, &ctx, "view").await?;
    let list: Vec<Value> = COMPONENTS
        .iter()
        .map(|c| {
            let category = match c.category {
                Category::Source => "source",
                Category::Transform => "transform",
                Category::Destination => "destination",
                Category::Stream => "streaming",
                Category::Control => "control",
                Category::Notify => "notify",
            };
            let outs: Vec<&str> = match (c.category, c.kind) {
                (Category::Destination | Category::Control | Category::Notify, _) => vec![],
                (_, "transform.split") => vec!["<branch>", "default"],
                _ => vec!["out"],
            };
            json!({
                "type": c.kind,
                "label": c.label,
                "category": category,
                "inputs": c.inputs,
                "manyInputs": c.many,
                "outputs": outs,
                "required": c.required,
                "streamingOnly": c.streaming_only,
                "description": c.description,
            })
        })
        .collect();
    Ok(Json(json!({ "components": list, "inputFormats": super::formats::INPUTS, "outputFormats": super::formats::OUTPUTS })))
}

/// `GET /v1/pipeline-components` → `{components}`: the workspace's custom
/// components as the palette shows them: ports, parameters and category.
pub async fn custom_components(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "view").await?;
    let rows = store::list(&rbac.store, workspace, "component").await.map_err(failed)?;
    let list: Vec<Value> = rows
        .iter()
        .filter_map(|p| {
            let def: Definition = serde_json::from_value(p.definition.clone()).ok()?;
            let (inputs, outputs) = super::custom::ports(&def);
            Some(json!({
                "id": p.id,
                "type": format!("{}{}", super::custom::PREFIX, p.id),
                "name": p.name,
                "description": p.description,
                "mode": def.mode.as_str(),
                "category": super::custom::category(&def),
                "inputs": inputs,
                "outputs": outputs,
                "parameters": def.parameters,
                "nodes": def.nodes.iter().filter(|n| n.kind != super::custom::INPUT && n.kind != super::custom::OUTPUT).count(),
                "version": p.version,
                "updatedAt": p.updated_at,
                "updatedBy": p.updated_by,
            }))
        })
        .collect();
    Ok(Json(json!({ "components": list })))
}

#[derive(Deserialize)]
struct CreateBody {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    definition: Value,
    /// `component`: a custom component.
    #[serde(default)]
    kind: Option<String>,
}

/// `POST /v1/pipelines` `{name, description, mode, definition, kind?}` → 201.
pub async fn create(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, bytes: Bytes) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "write_objects").await?;
    let body: CreateBody = json_body(&bytes)?;
    let mut definition = if body.definition.is_null() { json!({}) } else { body.definition };
    super::secrets::restore(&mut definition, &json!({}));
    let def = checked_definition(definition, body.mode.as_deref())?;
    let kind = checked_kind(body.kind.as_deref())?;
    let row = insert(rbac, &ctx, workspace, &checked_name(&body.name)?, &body.description, &def, kind).await?;
    Ok((StatusCode::CREATED, Json(to_json(&row))))
}

async fn insert(rbac: &Rbac, ctx: &RequestContext, workspace: Uuid, name: &str, description: &str, def: &Definition, kind: &str) -> Result<PipelineRow, ApiError> {
    let definition = serde_json::to_value(def).unwrap_or_default();
    store::create(
        &rbac.store,
        NewPipeline { workspace, name, description: description.trim(), mode: def.mode.as_str(), definition: &definition, user: ctx.username.as_deref().unwrap_or(""), kind },
    )
    .await
    .map_err(failed)
}

/// `GET /v1/pipelines/{id}`.
pub async fn read(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "view").await?;
    Ok(Json(to_json(&pipeline_in(rbac, &id, workspace).await?)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateBody {
    name: Option<String>,
    description: Option<String>,
    mode: Option<String>,
    definition: Option<Value>,
    expected_version: Option<i32>,
}

/// `PUT /v1/pipelines/{id}` `{name?, description?, definition?, expectedVersion?}`:
/// a new version; 409 (`problems.version`: the live one) when
/// `expectedVersion` is not the live version.
pub async fn update(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "write_objects").await?;
    let live = pipeline_in(rbac, &id, workspace).await?;
    let body: UpdateBody = json_body(&bytes)?;
    let name = match &body.name {
        Some(n) => checked_name(n)?,
        None => live.name.clone(),
    };
    let description = body.description.unwrap_or(live.description.clone());
    let mut sent = body.definition.unwrap_or(live.definition.clone());
    super::secrets::restore(&mut sent, &live.definition);
    let def = checked_definition(sent, body.mode.as_deref())?;
    let definition = serde_json::to_value(&def).unwrap_or_default();
    match store::update(&rbac.store, live.id, body.expected_version, &name, description.trim(), def.mode.as_str(), &definition, ctx.username.as_deref().unwrap_or("")).await {
        Ok(row) => Ok(Json(to_json(&row))),
        Err(StoreError::Conflict(version)) => Err(ApiError::new(StatusCode::CONFLICT, format!("Someone saved version {version} of this pipeline in the meantime"))
            .with_problems(json!({ "version": version.parse::<i64>().unwrap_or(0) }))),
        Err(StoreError::NotFound) => Err(not_found()),
        Err(e) => Err(failed(e)),
    }
}

/// `DELETE /v1/pipelines/{id}` → 204 (its runs go with it). 409 while it runs.
pub async fn remove(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "write_objects").await?;
    let p = pipeline_in(rbac, &id, workspace).await?;
    let open = store::list_runs(&rbac.store, workspace, &RunFilter { pipeline: Some(p.id), status: Some("running".into()), limit: 1, ..Default::default() }).await.map_err(failed)?;
    if !open.is_empty() {
        return Err(ApiError::new(StatusCode::CONFLICT, "The pipeline is running: cancel its run first"));
    }
    if p.kind == "component" {
        let users = store::users_of(&rbac.store, workspace, p.id).await.map_err(failed)?;
        if !users.is_empty() {
            return Err(ApiError::new(StatusCode::CONFLICT, format!("The component is used by {}: remove it from them first", users.join(", ")))
                .with_problems(json!({ "usedBy": users })));
        }
    }
    store::delete(&rbac.store, p.id).await.map_err(failed)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/pipelines/{id}/duplicate` → 201, "<name> (copy)" without schedule.
pub async fn duplicate(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "write_objects").await?;
    let p = pipeline_in(rbac, &id, workspace).await?;
    let def = checked_definition(p.definition.clone(), None)?;
    let name: String = format!("{} (copy)", p.name).chars().take(MAX_NAME_CHARS).collect();
    let row = insert(rbac, &ctx, workspace, &name, &p.description, &def, &p.kind).await?;
    Ok((StatusCode::CREATED, Json(to_json(&row))))
}

#[derive(Deserialize)]
pub struct ExportQuery {
    format: Option<String>,
}

fn header_of(p: &PipelineRow) -> xml::Header {
    let schedule = p.schedule.clone().map(|mut s| {
        if let Value::Object(m) = &mut s {
            m.remove("user");
            m.remove("nextRunAt");
        }
        s
    });
    xml::Header {
        id: Some(p.id.to_string()),
        name: p.name.clone(),
        description: p.description.clone(),
        version: Some(p.version as i64),
        schedule,
        kind: Some(p.kind.clone()),
    }
}

fn file_stem(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).collect();
    if s.is_empty() { "pipeline".into() } else { s }
}

/// `GET /v1/pipelines/{id}/export?format=xml|json`: a file to import here or
/// on another server.
pub async fn export(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>, Query(q): Query<ExportQuery>) -> Result<Response, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "view").await?;
    let p = pipeline_in(rbac, &id, workspace).await?;
    // an export carries no secret: they are entered again after an import
    let def = checked_definition(super::secrets::mask(&p.definition), None)?;
    let stem = file_stem(&p.name);
    let (body, content_type, ext) = match q.format.as_deref().unwrap_or("xml") {
        "xml" => (xml::to_xml(&header_of(&p), &def), "application/xml; charset=utf-8", "xml"),
        "json" => {
            let h = header_of(&p);
            let v = json!({
                "format": "cube.pipeline",
                "id": h.id,
                "name": h.name,
                "description": h.description,
                "version": h.version,
                "mode": def.mode.as_str(),
                "kind": p.kind,
                "definition": def,
                "schedule": h.schedule,
            });
            (serde_json::to_string_pretty(&v).unwrap_or_default(), "application/json", "json")
        }
        other => return Err(ApiError::bad_request(format!("Unknown format {other}: xml or json"))),
    };
    Ok((
        [(header::CONTENT_TYPE, content_type.to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{stem}.{ext}\""))],
        body,
    )
        .into_response())
}

/// `POST /v1/pipelines/import` (an export, XML or JSON) → 201: a new
/// pipeline (a new id; the schedule is not imported).
pub async fn import(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, headers: HeaderMap, bytes: Bytes) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "write_objects").await?;
    if bytes.len() > MAX_DEFINITION_BYTES {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "The file is too large"));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| ApiError::bad_request("The file is not UTF-8 text"))?;
    let xml_type = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.contains("xml"));
    let (name, description, def, kind) = if xml_type || text.trim_start().starts_with('<') {
        let (h, d) = xml::from_xml(text).map_err(ApiError::bad_request)?;
        let def = checked_definition(serde_json::to_value(&d).unwrap_or_default(), None)?;
        (h.name, h.description, def, checked_kind(h.kind.as_deref())?)
    } else {
        let v: Value = serde_json::from_str(text).map_err(|e| ApiError::bad_request(format!("Invalid JSON: {e}")))?;
        let (definition, mode) = match v.get("definition") {
            Some(d) => (d.clone(), v["mode"].as_str()),
            None if v.get("nodes").is_some() => (v.clone(), None),
            None => return Err(ApiError::bad_request("The JSON is neither a pipeline export nor a definition")),
        };
        let def = checked_definition(definition, mode)?;
        (v["name"].as_str().unwrap_or("").to_string(), v["description"].as_str().unwrap_or("").to_string(), def, checked_kind(v["kind"].as_str())?)
    };
    let name = if name.trim().is_empty() { "Imported pipeline".to_string() } else { checked_name(&name)? };
    let row = insert(rbac, &ctx, workspace, &name, &description, &def, kind).await?;
    Ok((StatusCode::CREATED, Json(to_json(&row))))
}

/// `PUT /v1/pipelines/{id}/schedule` `{kind, everyMinutes|at, days, timezone, enabled}`:
/// the runs run as the caller (`write_objects` + `execute`).
pub async fn set_schedule(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "write_objects").await?;
    workspace_permission(rbac, &ctx, "execute").await?;
    let p = pipeline_in(rbac, &id, workspace).await?;
    if p.kind == "component" {
        return Err(ApiError::bad_request("A custom component runs inside a pipeline: schedule the pipeline"));
    }
    let body: Value = json_body(&bytes)?;
    let schedule = runner::check_schedule(&body).map_err(ApiError::bad_request)?;
    let next = runner::next_run(&schedule, chrono::Utc::now());
    let row = store::set_schedule(&rbac.store, p.id, Some(&schedule), ctx.user.as_deref(), next).await.map_err(failed)?.ok_or_else(not_found)?;
    Ok(Json(to_json(&row)))
}

/// `DELETE /v1/pipelines/{id}/schedule` → 204.
pub async fn delete_schedule(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "write_objects").await?;
    let p = pipeline_in(rbac, &id, workspace).await?;
    store::set_schedule(&rbac.store, p.id, None, None, None).await.map_err(failed)?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- validate and preview ---------------------------------------------------------------

#[derive(Deserialize)]
struct ValidateBody {
    definition: Value,
    /// `component`: a custom component's own definition.
    #[serde(default)]
    kind: Option<String>,
}

/// `POST /v1/pipelines/validate` `{definition, kind?}` → `{problems, valid}`,
/// its custom components expanded.
pub async fn validate(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "view").await?;
    let body: ValidateBody = json_body(&bytes)?;
    let component_def = checked_kind(body.kind.as_deref())? == "component";
    let problems = match serde_json::from_value::<Definition>(body.definition) {
        Ok(def) => {
            let library = super::custom::library(&rbac.store, workspace, &def).await.map_err(ApiError::bad_request)?;
            match super::custom::expand(&def, &library) {
                Ok(x) if component_def => serde_json::to_value(x.definition.validate_component()).unwrap_or_default(),
                Ok(x) => serde_json::to_value(x.definition.validate()).unwrap_or_default(),
                Err(message) => json!([{ "message": message, "level": "error" }]),
            }
        }
        Err(e) => json!([{ "message": format!("The definition is invalid: {e}"), "level": "error" }]),
    };
    let valid = !problems.as_array().is_some_and(|p| p.iter().any(|x| x["level"] == "error"));
    Ok(Json(json!({ "problems": problems, "valid": valid })))
}

#[derive(Deserialize)]
struct PreviewBody {
    definition: Value,
    node: String,
    #[serde(default)]
    port: Option<String>,
    #[serde(default)]
    limit: Option<u64>,
    #[serde(default)]
    params: BTreeMap<String, Value>,
    /// `component`: a custom component's own definition, its inputs read
    /// from their sample rows.
    #[serde(default)]
    kind: Option<String>,
    /// The saved pipeline the definition is an edit of: its secrets fill
    /// the masked ones.
    #[serde(default)]
    pipeline: Option<String>,
}

fn previews() -> &'static Semaphore {
    static PREVIEWS: OnceLock<Semaphore> = OnceLock::new();
    PREVIEWS.get_or_init(|| Semaphore::new(8))
}

/// `POST /v1/pipelines/preview` `{definition, node, limit, params}` →
/// `{columns, rows, rowCount, elapsedMs, truncated}`: runs what `node`
/// reads (sources capped at 10 000 rows, nothing written) as the caller.
pub async fn preview(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "execute").await?;
    let mut body: PreviewBody = json_body(&bytes)?;
    let component_def = checked_kind(body.kind.as_deref())? == "component";
    let saved = match body.pipeline.as_deref() {
        Some(id) => pipeline_in(rbac, id, workspace).await.map(|p| p.definition).unwrap_or_default(),
        None => json!({}),
    };
    super::secrets::restore(&mut body.definition, &saved);
    let def = checked_definition(std::mem::take(&mut body.definition), None)?;
    let params = runner::parameters(&def, &body.params)?;
    let def = def.with_parameters(&params);
    // a custom node: what feeds its output inside it
    let custom_node = def.node(&body.node).is_some_and(|n| n.kind.starts_with(super::custom::PREFIX));
    let x = runner::expanded(&rbac.store, workspace, &def).await?;
    let def = if component_def { super::custom::standalone(&x.definition) } else { x.definition };
    let (node_id, port) = if custom_node {
        let port = body.port.clone().unwrap_or_else(|| "out".into());
        x.outputs
            .get(&(body.node.clone(), port.clone()))
            .cloned()
            .ok_or_else(|| ApiError::bad_request(format!("The component has no output {port} to preview")))?
    } else {
        (body.node.clone(), body.port.clone().unwrap_or_default())
    };
    if def.nodes.iter().any(|n| n.kind == super::custom::INPUT) {
        return Err(ApiError::bad_request("A Component input belongs inside a custom component"));
    }
    let node = def.node(&node_id).cloned().ok_or_else(|| ApiError::bad_request(format!("No component {}", body.node)))?;
    let body_port = if port.is_empty() { None } else { Some(port) };
    let sub = engine::upstream_definition(&def, &node.id);
    if sub.order().is_err() {
        return Err(ApiError::bad_request("The links make a cycle"));
    }
    if component(&node.kind).is_some_and(|c| c.category == Category::Stream) || sub.nodes.iter().any(|n| component(&n.kind).is_some_and(|c| c.category == Category::Stream)) {
        return Err(ApiError::bad_request("A stream is previewed by running the pipeline"));
    }
    let limit = body.limit.unwrap_or(100).clamp(1, MAX_PREVIEW_ROWS);
    let port = body_port.or_else(|| outputs(&node).into_iter().next()).unwrap_or_else(|| "out".into());
    let _slot = tokio::time::timeout(Duration::from_secs(30), previews().acquire())
        .await
        .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "Too many previews: try again"))?
        .map_err(|_| crate::rbac::unavailable())?;
    let started = Instant::now();
    let io = std::sync::Arc::new(ServerIo { state: state.clone(), ctx, workspace });
    let run = Uuid::new_v4();
    let names = Names { pipeline: "preview".into(), run: run.to_string(), started: chrono::Utc::now() };
    let dir = std::env::temp_dir().join("cube-pipelines").join(format!("preview-{run}"));
    let mut ex = Executor::new(io, sub, Default::default(), names, true, dir).map_err(ApiError::bad_request)?;
    let interrupt = ex.interrupter();
    let answer = tokio::time::timeout(Duration::from_secs(120), async {
        ex.run(None).await?;
        ex.sample(&node, &port, limit).await
    })
    .await;
    let mut sample = match answer {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Err(ApiError::bad_request(e)),
        Err(_) => {
            interrupt.interrupt();
            return Err(ApiError::new(StatusCode::GATEWAY_TIMEOUT, "The preview took longer than 120 s"));
        }
    };
    let total = sample["rowCount"].as_u64().unwrap_or(0);
    sample["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
    sample["truncated"] = json!(total > limit);
    Ok(Json(sample))
}

// ---- runs ------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
struct StartBody {
    #[serde(default)]
    params: BTreeMap<String, Value>,
    #[serde(default)]
    wait: bool,
    #[serde(default, rename = "waitSeconds")]
    wait_seconds: Option<u64>,
}

/// `POST /v1/pipelines/{id}/runs` `{params?, wait?}` → 202 `{runId, status,
/// statusUrl}`; with `wait: true`, 200 with the run once it ends (or still
/// running after `waitSeconds`, at most 300).
pub async fn start_run(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "execute").await?;
    let p = pipeline_in(rbac, &id, workspace).await?;
    let body: StartBody = if bytes.iter().all(u8::is_ascii_whitespace) { StartBody::default() } else { json_body(&bytes)? };
    let def: Definition = serde_json::from_value(p.definition.clone()).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let params = runner::parameters(&def, &body.params)?;
    let trigger = if is_ui(&headers) { "manual" } else { "api" };
    let run = runner::start(&state, ctx.clone(), &p, params, trigger).await?;
    let path = uri.path();
    let base = path.split("/v1/pipelines/").next().unwrap_or("");
    let status_url = format!("{base}/v1/pipeline-runs/{run}");
    if body.wait {
        let max = body.wait_seconds.unwrap_or(MAX_WAIT_SECONDS).clamp(1, MAX_WAIT_SECONDS);
        runner::wait(run, Duration::from_secs(max)).await;
        let mut saved = store::get_run(&rbac.store, run).await.map_err(failed)?.ok_or_else(run_not_found)?;
        runner::live(run, &mut saved);
        return Ok((StatusCode::OK, Json(json!({ "runId": run, "status": saved["status"], "statusUrl": status_url, "run": saved }))));
    }
    Ok((StatusCode::ACCEPTED, Json(json!({ "runId": run, "status": "queued", "statusUrl": status_url }))))
}

/// Whether the request came from the pages (they send `X-Cube-Client: ui`).
fn is_ui(headers: &HeaderMap) -> bool {
    headers.get("x-cube-client").and_then(|v| v.to_str().ok()) == Some("ui")
}

#[derive(Deserialize)]
pub struct RunsQuery {
    status: Option<String>,
    pipeline: Option<String>,
    trigger: Option<String>,
    limit: Option<i64>,
    before: Option<String>,
}

fn filter_of(q: RunsQuery) -> Result<RunFilter, ApiError> {
    let pipeline = q.pipeline.filter(|p| !p.is_empty()).map(|p| p.parse::<Uuid>().map_err(|_| ApiError::bad_request("pipeline is not an id"))).transpose()?;
    let before = q
        .before
        .filter(|b| !b.is_empty())
        .map(|b| b.parse::<chrono::DateTime<chrono::Utc>>().map_err(|_| ApiError::bad_request("before is not a time (RFC 3339)")))
        .transpose()?;
    let status = q.status.filter(|s| !s.is_empty());
    if let Some(s) = &status {
        if !["queued", "running", "succeeded", "failed", "cancelled"].contains(&s.as_str()) {
            return Err(ApiError::bad_request(format!("Unknown status {s}")));
        }
    }
    Ok(RunFilter { status, pipeline, trigger: q.trigger.filter(|t| !t.is_empty()), before, limit: q.limit.unwrap_or(50) })
}

fn with_live(mut runs: Vec<Value>) -> Vec<Value> {
    for r in &mut runs {
        if let Some(id) = r["id"].as_str().and_then(|i| i.parse::<Uuid>().ok()) {
            runner::live(id, r);
        }
    }
    runs
}

/// `GET /v1/pipelines/{id}/runs?limit` → `{runs}`, newest first.
pub async fn pipeline_runs(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>, Query(q): Query<RunsQuery>) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "view").await?;
    let p = pipeline_in(rbac, &id, workspace).await?;
    let mut f = filter_of(q)?;
    f.pipeline = Some(p.id);
    let runs = store::list_runs(&rbac.store, workspace, &f).await.map_err(failed)?;
    Ok(Json(json!({ "runs": with_live(runs) })))
}

/// `GET /v1/pipeline-runs?status&pipeline&trigger&limit&before` → `{runs}`.
pub async fn runs(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Query(q): Query<RunsQuery>) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "view").await?;
    let runs = store::list_runs(&rbac.store, workspace, &filter_of(q)?).await.map_err(failed)?;
    Ok(Json(json!({ "runs": with_live(runs) })))
}

#[derive(Deserialize)]
pub struct StatsQuery {
    days: Option<i32>,
}

/// `GET /v1/pipeline-runs/stats?days=14`.
pub async fn stats(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Query(q): Query<StatsQuery>) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "view").await?;
    let mut s = store::stats(&rbac.store, workspace, q.days.unwrap_or(14)).await.map_err(failed)?;
    s["active"] = json!(runner::active_in(workspace));
    Ok(Json(s))
}

async fn run_in(rbac: &Rbac, id: &str, workspace: Uuid) -> Result<Uuid, ApiError> {
    let id: Uuid = id.parse().map_err(|_| run_not_found())?;
    match store::run_owner(&rbac.store, id).await.map_err(failed)? {
        Some((ws, _, _)) if ws == workspace => Ok(id),
        _ => Err(run_not_found()),
    }
}

/// `GET /v1/pipeline-runs/{runId}`: the status of a run, with its metrics
/// per component, logs and outputs (live while it runs).
pub async fn run(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "view").await?;
    let id = run_in(rbac, &id, workspace).await?;
    let mut saved = store::get_run(&rbac.store, id).await.map_err(failed)?.ok_or_else(run_not_found)?;
    runner::live(id, &mut saved);
    Ok(Json(saved))
}

/// `POST /v1/pipeline-runs/{runId}/cancel` → 202 `{status: "cancelling"}`;
/// a stream ends after its current window. 409 when it already ended.
pub async fn cancel(State(state): State<AppState>, Extension(ctx): Extension<RequestContext>, Path(id): Path<String>) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, workspace) = scope(&state, &ctx, "execute").await?;
    let id = run_in(rbac, &id, workspace).await?;
    let (_, _, status) = store::run_owner(&rbac.store, id).await.map_err(failed)?.ok_or_else(run_not_found)?;
    if runner::cancel(id) {
        return Ok((StatusCode::ACCEPTED, Json(json!({ "runId": id, "status": "cancelling" }))));
    }
    if matches!(status.as_str(), "queued" | "running") {
        // open in the store but not here: its server stopped
        store::close_run(&rbac.store, id, "cancelled", "Cancelled").await.map_err(failed)?;
        return Ok((StatusCode::OK, Json(json!({ "runId": id, "status": "cancelled" }))));
    }
    Err(ApiError::new(StatusCode::CONFLICT, format!("The run already ended ({status})")))
}
