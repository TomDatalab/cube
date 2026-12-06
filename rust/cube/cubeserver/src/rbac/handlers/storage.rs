//! The STORAGE's files: `/v1/folders/{id}/files[/{name}]`, in the workspace's
//! `storage` folders (see [`crate::rbac::storage`]).
//!
//! Reading a folder's files takes `read_files` on it, changing them
//! `write_files`; a folder the caller cannot read answers 404, like the
//! folder routes. The folders themselves are made, renamed, moved, restricted
//! and deleted through `/v1/workspaces/{id}/folders?kind=storage` and
//! `/v1/folders/{id}`; who reaches them, through the organization's roles and
//! the rules of the workspace or of the folder.

use axum::body::{Body, Bytes};
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use super::folders::{body_folder_id, visible_folder};
use super::{body, caller, resource_id, store_error};
use crate::app::AppState;
use crate::error::ApiError;
use crate::rbac::storage::{self, FileStore};
use crate::rbac::store::Folder;
use crate::rbac::{authz_error, Rbac};
use crate::services::RequestContext;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FilePatch {
    name: Option<String>,
    folder_id: Option<String>,
}

/// 503 while `CUBE_STORAGE_ENDPOINT` is unset.
pub(crate) fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "Storage is not configured (CUBE_STORAGE_ENDPOINT)",
    )
}

/// An object store failure: 502, logged with its cause.
pub(crate) fn failed(e: String) -> ApiError {
    tracing::error!("{e}");
    ApiError::new(StatusCode::BAD_GATEWAY, "The storage did not answer; try again")
}

#[derive(Deserialize)]
pub struct Since {
    since: Option<u64>,
}

/// `GET /v1/storage/monitor[?since=<ms>]` → `{refreshSeconds, samples,
/// datanodes}`: the embedded Ozone's health, capacity and load over the
/// last hour (only the samples after `since`, given it), for platform
/// admins. 503 while the monitor is off (`CUBE_STORAGE_RECON_URL`).
pub async fn monitor(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    axum::extract::Query(q): axum::extract::Query<Since>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    rbac.require(&crate::rbac::platform(), "manage", user).await?;
    let monitor = rbac.storage_monitor.get().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The storage monitor is off (CUBE_STORAGE_RECON_URL)",
        )
    })?;
    let (samples, datanodes) = monitor.snapshot(q.since);
    Ok(Json(json!({
        "refreshSeconds": monitor.every().as_secs(),
        "samples": samples,
        "datanodes": datanodes,
    })))
}

#[derive(Deserialize)]
pub struct OverviewQuery {
    q: Option<String>,
}

/// How many files a search returns at most.
const MATCHES: usize = 100;

/// `GET /v1/storage/overview[?q=]` → `{workspaces: [{id, folders, files,
/// bytes, modified, rootId}], matches: [{workspaceId, folderId, path, name,
/// size, modified}]}`: per workspace the caller views, what its storage
/// folders they read hold (`rootId`: the folder to open it at, its public one
/// when they read it). With `q`, the files whose name holds it (at most 100,
/// by name), from those folders only.
pub async fn overview(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    axum::extract::Query(query): axum::extract::Query<OverviewQuery>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let store = files(rbac)?;
    let term = query.q.as_deref().map(str::trim).filter(|q| !q.is_empty()).map(str::to_lowercase);
    let (workspaces, readable) = futures::try_join!(
        rbac.authz.lookup_resources("workspace", "view", user),
        rbac.authz.lookup_resources("folder", "read_files", user),
    )
    .map_err(authz_error)?;
    let readable: std::collections::HashSet<String> = readable.into_iter().collect();
    let ids: Vec<uuid::Uuid> = workspaces.iter().filter_map(|id| id.parse().ok()).collect();
    let workspaces = rbac
        .store
        .workspaces_by_ids(&ids)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let mut out = Vec::new();
    let mut matches = Vec::new();
    for ws in workspaces {
        let folders: Vec<Folder> = rbac
            .store
            .folders_of_workspace(ws.id)
            .await
            .map_err(|e| store_error(e, "Conflict"))?
            .into_iter()
            .filter(|f| f.kind == storage::KIND && readable.contains(&f.id.to_string()))
            .collect();
        if folders.is_empty() {
            continue;
        }
        let by_id: std::collections::HashMap<String, &Folder> =
            folders.iter().map(|f| (f.id.to_string(), f)).collect();
        let entries = store.walk(&format!("{}/", ws.id)).await.map_err(failed)?;
        let (mut count, mut bytes, mut modified) = (0u64, 0u64, None);
        for (rest, entry) in entries {
            // `<folder>/<name>`: a file of a folder the caller reads.
            let Some((folder_id, name)) = rest.split_once('/') else { continue };
            let Some(folder) = by_id.get(folder_id) else { continue };
            if name.contains('/') {
                continue;
            }
            count += 1;
            bytes += entry.size;
            modified = modified.max(entry.modified);
            if term.as_ref().is_some_and(|t| entry.name.to_lowercase().contains(t)) {
                matches.push(json!({
                    "workspaceId": ws.id,
                    "folderId": folder.id,
                    "path": folder_path(&folders, folder),
                    "name": entry.name,
                    "size": entry.size,
                    "modified": entry.modified.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
                }));
            }
        }
        let root = folders
            .iter()
            .find(|f| storage::is_root(f) && f.name == storage::PUBLIC)
            .or_else(|| folders.iter().find(|f| storage::is_root(f)))
            .or_else(|| folders.first());
        out.push(json!({
            "id": ws.id,
            "folders": folders.len(),
            "files": count,
            "bytes": bytes,
            "modified": modified.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
            "rootId": root.map(|f| f.id),
        }));
    }
    matches.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    matches.truncate(MATCHES);
    Ok(Json(json!({ "workspaces": out, "matches": matches })))
}

/// `public/Reports/2026`: the folder's names from its root, among `folders`.
fn folder_path(folders: &[Folder], folder: &Folder) -> String {
    let mut names = vec![folder.name.clone()];
    let mut parent = folder.parent_id;
    while let Some(id) = parent {
        let Some(f) = folders.iter().find(|f| f.id == id) else { break };
        if names.len() > folders.len() {
            break;
        }
        names.push(f.name.clone());
        parent = f.parent_id;
    }
    names.reverse();
    names.join("/")
}

fn files(rbac: &Rbac) -> Result<&dyn FileStore, ApiError> {
    rbac.storage.get().map(|s| s.as_ref()).ok_or_else(unavailable)
}

/// The storage folder in the path after `permission` on it.
async fn storage_folder(
    rbac: &Rbac,
    id: &str,
    permission: &'static str,
    user: &str,
) -> Result<Folder, ApiError> {
    let folder = visible_folder(rbac, resource_id(id, "folder")?, permission, user).await?;
    if folder.kind != storage::KIND {
        return Err(ApiError::bad_request("The folder is not a storage folder"));
    }
    Ok(folder)
}

fn name_of(name: &str) -> Result<String, ApiError> {
    storage::file_name(name).map_err(ApiError::bad_request)
}

fn file_not_found() -> ApiError {
    ApiError::not_found("file not found")
}

/// `GET /v1/folders/{id}/files` → `{files: [{name, size, modified}]}`:
/// `read_files` on the folder.
pub async fn list(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let folder = storage_folder(rbac, &id, "read", user).await?;
    let entries = files(rbac)?
        .list(&storage::folder_prefix(folder.workspace_id, folder.id))
        .await
        .map_err(failed)?;
    let files: Vec<Value> = entries
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "size": f.size,
                "modified": f.modified.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
            })
        })
        .collect();
    Ok(Json(json!({ "files": files })))
}

/// `PUT /v1/folders/{id}/files/{name}` (the bytes as the body) → 201, 200
/// when it replaced a file: `write_files` on the folder. The body is at
/// most `CUBE_STORAGE_MAX_UPLOAD_MB`.
pub async fn put(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, name)): Path<(String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let folder = storage_folder(rbac, &id, "write", user).await?;
    let name = name_of(&name)?;
    let store = files(rbac)?;
    let key = storage::key(folder.workspace_id, folder.id, &name);
    let existed = store.exists(&key).await.map_err(failed)?;
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty());
    let size = bytes.len();
    store.put(&key, bytes, content_type).await.map_err(failed)?;
    let status = if existed { StatusCode::OK } else { StatusCode::CREATED };
    Ok((status, Json(json!({ "name": name, "size": size }))))
}

/// `GET /v1/folders/{id}/files/{name}` → the file, as an attachment:
/// `read_files` on the folder.
pub async fn get(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let folder = storage_folder(rbac, &id, "read", user).await?;
    let name = name_of(&name)?;
    let file = files(rbac)?
        .get(&storage::key(folder.workspace_id, folder.id, &name))
        .await
        .map_err(failed)?
        .ok_or_else(file_not_found)?;
    let content_type = file
        .content_type
        .as_deref()
        .and_then(|t| HeaderValue::from_str(t).ok())
        .unwrap_or_else(|| HeaderValue::from_static("application/octet-stream"));
    let ascii: String = name
        .chars()
        .map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' { c } else { '_' })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    let disposition = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}");
    let mut response = Body::from(file.bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Ok(response)
}

/// `PATCH /v1/folders/{id}/files/{name}` `{name?, folderId?}` → the file:
/// renames it and/or moves it to another storage folder of the same
/// workspace; `write_files` on both. 409 when the target name is taken.
pub async fn update(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, name)): Path<(String, String)>,
    request: Result<Json<FilePatch>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let from = storage_folder(rbac, &id, "write", user).await?;
    let name = name_of(&name)?;
    let patch = body(request)?;
    let new_name = patch.name.as_deref().map(name_of).transpose()?.unwrap_or_else(|| name.clone());
    let to = match patch.folder_id.as_deref() {
        Some(target) => {
            let target = body_folder_id(target, "folderId")?;
            let to = storage_folder(rbac, &target.to_string(), "write", user).await?;
            if to.workspace_id != from.workspace_id {
                return Err(ApiError::bad_request("The folder belongs to another workspace"));
            }
            to
        }
        None => from.clone(),
    };
    let store = files(rbac)?;
    let old_key = storage::key(from.workspace_id, from.id, &name);
    let new_key = storage::key(to.workspace_id, to.id, &new_name);
    if !store.exists(&old_key).await.map_err(failed)? {
        return Err(file_not_found());
    }
    if new_key != old_key {
        if store.exists(&new_key).await.map_err(failed)? {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "A file with this name already exists in the folder",
            ));
        }
        store.copy(&old_key, &new_key).await.map_err(failed)?;
        store.delete(&old_key).await.map_err(failed)?;
    }
    Ok(Json(json!({ "name": new_name, "folderId": to.id })))
}

/// `DELETE /v1/folders/{id}/files/{name}` → 204: `write_files` on the
/// folder.
pub async fn delete(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let folder = storage_folder(rbac, &id, "write", user).await?;
    let name = name_of(&name)?;
    let store = files(rbac)?;
    let key = storage::key(folder.workspace_id, folder.id, &name);
    if !store.exists(&key).await.map_err(failed)? {
        return Err(file_not_found());
    }
    store.delete(&key).await.map_err(failed)?;
    Ok(StatusCode::NO_CONTENT)
}
