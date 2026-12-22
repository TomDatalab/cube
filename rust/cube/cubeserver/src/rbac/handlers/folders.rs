//! Folders of a workspace's objects: `/v1/workspaces/{id}/folders` and
//! `/v1/folders/{id}`.
//!
//! The row lives in Postgres; in SpiceDB a folder is always
//! `folder:<id>#workspace@workspace:<ws>` (whoever manages the workspace
//! manages the folder). An open folder also inherits: at the root
//! `folder#inherit_workspace@workspace` (the workspace's `read_objects` and
//! `write_objects`), inside another `folder#inherit_folder@folder` (the
//! parent's `read`, `write` and `manage`). A restricted folder inherits
//! nothing: only the rules scoped to it (`folder#rule@rule`, see
//! [`super::rules`]) and the workspace's managers reach it. An object in a
//! folder is `object#folder@folder` instead of `object#workspace`.
//!
//! A folder the caller cannot read answers 404, like an object.

use std::collections::HashSet;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::objects::object_type;
use super::workspaces::{visible_workspace, workspace_ref};
use super::{body, caller, resource_id, resource_name, store_error};
use crate::app::AppState;
use crate::error::ApiError;
use crate::rbac::storage;
use crate::rbac::store::{Folder, StoreError, StoreTx};
use crate::rbac::{authz_error, ObjectRef, Rbac, Relationship, RelationshipFilter, Update};
use crate::services::RequestContext;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NewFolder {
    name: String,
    parent_id: Option<String>,
    restricted: Option<bool>,
    /// The type of the objects it holds; `dashboard` when left out.
    kind: Option<String>,
}

#[derive(Deserialize)]
pub struct ListParams {
    kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FolderPatch {
    name: Option<String>,
    /// Absent: kept; `null`: the workspace's root; an id: that folder.
    #[serde(default, deserialize_with = "super::present")]
    parent_id: Option<Option<String>>,
    restricted: Option<bool>,
}

/// The folder permission `permission` (`read`, `write`, `manage`) is for a
/// folder of `kind`: a storage folder's are `read_files` and `write_files`.
pub(crate) fn permission_of(kind: &str, permission: &'static str) -> &'static str {
    match (kind == storage::KIND, permission) {
        (true, "read") => "read_files",
        (true, "write") => "write_files",
        _ => permission,
    }
}

pub(crate) fn folder_ref(id: Uuid) -> ObjectRef {
    ObjectRef::new("folder", id.to_string())
}

fn not_found() -> ApiError {
    ApiError::not_found("folder not found")
}

/// A folder id from a request body: 400 unless it is a UUID.
pub(crate) fn body_folder_id(id: &str, field: &str) -> Result<Uuid, ApiError> {
    id.parse()
        .map_err(|_| ApiError::bad_request(format!("{field} must be a UUID")))
}

/// Every relationship that places `folder`: in its workspace, and, open,
/// inheriting from the workspace (at the root) or from its parent.
pub(crate) fn placement(folder: &Folder) -> Vec<Relationship> {
    let mut rels = vec![Relationship {
        resource: folder_ref(folder.id),
        relation: "workspace",
        subject: workspace_ref(folder.workspace_id),
    }];
    if !folder.restricted {
        rels.push(match folder.parent_id {
            None => Relationship {
                resource: folder_ref(folder.id),
                // A storage folder inherits the workspace's files, not its objects.
                relation: if folder.kind == storage::KIND {
                    "inherit_workspace_files"
                } else {
                    "inherit_workspace"
                },
                subject: workspace_ref(folder.workspace_id),
            },
            Some(parent) => Relationship {
                resource: folder_ref(folder.id),
                relation: "inherit_folder",
                subject: folder_ref(parent),
            },
        });
    }
    rels
}

/// The updates turning `old` into `new`, for one atomic write: only what
/// changes (SpiceDB refuses the same relationship twice in a request).
pub(crate) fn changes(old: &[Relationship], new: &[Relationship]) -> Vec<Update> {
    let mut updates: Vec<Update> = old
        .iter()
        .filter(|r| !new.contains(r))
        .cloned()
        .map(Update::Delete)
        .collect();
    updates.extend(
        new.iter()
            .filter(|r| !old.contains(r))
            .cloned()
            .map(Update::Touch),
    );
    updates
}

/// The folder after `permission` on it is checked: 404 when the caller
/// cannot read it (or it does not exist), 403 when they lack `permission`.
pub(crate) async fn visible_folder(
    rbac: &Rbac,
    id: Uuid,
    permission: &'static str,
    user: &str,
) -> Result<Folder, ApiError> {
    let folder = rbac
        .store
        .folder(id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .ok_or_else(not_found)?;
    rbac.require_visible(
        &folder_ref(id),
        permission_of(&folder.kind, "read"),
        permission_of(&folder.kind, permission),
        user,
    )
    .await?;
    Ok(folder)
}

/// The folder a request body names (`field`) as a place in workspace `ws`:
/// `permission` on it (404 when the caller cannot read it, 403 without
/// `permission`), 400 for a malformed id or a folder of another workspace.
pub(crate) async fn folder_in(
    rbac: &Rbac,
    id: &str,
    field: &str,
    ws: Uuid,
    permission: &'static str,
    user: &str,
) -> Result<Folder, ApiError> {
    let folder = visible_folder(rbac, body_folder_id(id, field)?, permission, user).await?;
    if folder.workspace_id != ws {
        return Err(ApiError::bad_request(
            "The folder belongs to another workspace",
        ));
    }
    Ok(folder)
}

fn view(folder: &Folder, can_write: bool, can_manage: bool) -> Value {
    json!({
        "id": folder.id,
        "workspaceId": folder.workspace_id,
        "parentId": folder.parent_id,
        "name": folder.name,
        "restricted": folder.restricted,
        "kind": folder.kind,
        "canWrite": can_write,
        "canManage": can_manage,
        "createdAt": folder
            .created_at
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "createdBy": folder.created_by,
    })
}

/// The folder as the caller sees it, with what they may do in it.
async fn checked_view(rbac: &Rbac, folder: &Folder, user: &str) -> Result<Value, ApiError> {
    let folder_ref = folder_ref(folder.id);
    let (can_write, can_manage) = futures::try_join!(
        rbac.authz.check(&folder_ref, permission_of(&folder.kind, "write"), user),
        rbac.authz.check(&folder_ref, "manage", user),
    )
    .map_err(authz_error)?;
    Ok(view(folder, can_write, can_manage))
}

/// The ids of the folders on which `user` has `permission`.
async fn lookup(rbac: &Rbac, permission: &str, user: &str) -> Result<HashSet<String>, ApiError> {
    Ok(rbac
        .authz
        .lookup_resources("folder", permission, user)
        .await
        .map_err(authz_error)?
        .into_iter()
        .collect())
}

/// `GET /v1/workspaces/{id}/folders[?kind=]` → `{folders: [...]}`: `view`
/// on the workspace. Only the folders the caller reads (of `kind`, given
/// one; without it, all but the STORAGE's); one whose parent they do not
/// read keeps its `parentId`.
pub async fn list(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    Query(params): Query<ListParams>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "view", user).await?;
    let mut folders = rbac
        .store
        .folders_of_workspace(ws.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    match params.kind.as_deref() {
        Some(kind) => {
            let kind = object_type(kind)?;
            folders.retain(|f| f.kind == kind);
        }
        // The STORAGE's folders only when asked for (`?kind=storage`).
        None => folders.retain(|f| f.kind != storage::KIND),
    }
    if folders.is_empty() {
        return Ok(Json(json!({ "folders": [] })));
    }
    let files = folders.iter().any(|f| f.kind == storage::KIND);
    let objects = folders.iter().any(|f| f.kind != storage::KIND);
    let some = |wanted: bool, permission: &'static str| async move {
        if wanted {
            lookup(rbac, permission, user).await
        } else {
            Ok(HashSet::new())
        }
    };
    let (read, write, read_files, write_files, manage) = futures::try_join!(
        some(objects, "read"),
        some(objects, "write"),
        some(files, "read_files"),
        some(files, "write_files"),
        lookup(rbac, "manage", user),
    )?;
    let folders: Vec<Value> = folders
        .iter()
        .filter_map(|f| {
            let id = f.id.to_string();
            let (read, write) = if f.kind == storage::KIND {
                (&read_files, &write_files)
            } else {
                (&read, &write)
            };
            read.contains(&id)
                .then(|| view(f, write.contains(&id), manage.contains(&id)))
        })
        .collect();
    Ok(Json(json!({ "folders": folders })))
}

/// How deep folders nest: a folder at the root is at depth 1. SpiceDB
/// resolves a folder's permissions through its parents, so the chain stays
/// well within its dispatch depth.
pub(crate) const MAX_DEPTH: usize = 8;

fn too_deep() -> ApiError {
    ApiError::bad_request(format!("Folders nest at most {MAX_DEPTH} levels"))
}

/// The depth of `folder` (1 at the root), among the folders of its
/// workspace; a broken chain stops counting where it breaks.
fn depth(folders: &[Folder], folder: Uuid) -> usize {
    let mut at = Some(folder);
    let mut depth = 0;
    while let Some(id) = at {
        if depth > folders.len() {
            break;
        }
        depth += 1;
        at = folders.iter().find(|f| f.id == id).and_then(|f| f.parent_id);
    }
    depth
}

/// The levels of `folder`'s subtree, itself included (1 without
/// subfolders).
fn height(folders: &[Folder], folder: Uuid) -> usize {
    folders
        .iter()
        .filter(|f| within(folders, folder, f.id))
        .map(|f| depth(folders, f.id))
        .max()
        .map_or(1, |deepest| deepest + 1 - depth(folders, folder))
}

/// Opens a transaction holding `ws`'s lock (see `Store::lock_workspace`),
/// so the folder rows it then reads stay as read until it ends. 404 when
/// the workspace is gone.
pub(crate) async fn locked(rbac: &Rbac, ws: Uuid) -> Result<StoreTx<'_>, ApiError> {
    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    if !tx
        .lock_workspace(ws)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
    {
        return Err(not_found());
    }
    Ok(tx)
}

/// The folder in `folders` (read under the lock), 404 when it is gone;
/// 400 when it is a folder the caller sees in another workspace.
async fn locked_folder<'a>(
    tx: &StoreTx<'_>,
    folders: &'a [Folder],
    id: Uuid,
) -> Result<&'a Folder, ApiError> {
    if let Some(folder) = folders.iter().find(|f| f.id == id) {
        return Ok(folder);
    }
    match tx.folder(id).await.map_err(|e| store_error(e, "Conflict"))? {
        Some(_) => Err(ApiError::bad_request(
            "The folder belongs to another workspace",
        )),
        None => Err(not_found()),
    }
}

/// `POST /v1/workspaces/{id}/folders` `{name, parentId?, restricted?}` →
/// 201: `write_objects` on the workspace at its root, `write` on the parent
/// inside one; a restricted folder takes `manage` on the workspace or the
/// parent. Sibling folders may share a name. 400 beyond [`MAX_DEPTH`]
/// levels.
pub async fn create(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    request: Result<Json<NewFolder>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "view", user).await?;
    let request = body(request)?;
    let name = resource_name(&request.name)?;
    let kind = object_type(request.kind.as_deref().unwrap_or("dashboard"))?;
    let restricted = request.restricted.unwrap_or(false);
    let parent = request
        .parent_id
        .as_deref()
        .map(|p| body_folder_id(p, "parentId"))
        .transpose()?;
    let over = match parent {
        Some(parent) => {
            rbac.require_visible(
                &folder_ref(parent),
                permission_of(&kind, "read"),
                permission_of(&kind, "write"),
                user,
            )
            .await?;
            folder_ref(parent)
        }
        None if kind == storage::KIND => {
            return Err(ApiError::bad_request(
                "A storage folder goes inside the workspace's public or private folder",
            ));
        }
        None => {
            rbac.require(&workspace_ref(ws.id), "write_objects", user)
                .await?;
            workspace_ref(ws.id)
        }
    };
    if restricted {
        rbac.require(&over, "manage", user).await?;
    }

    // The row and its placement together, under the workspace's lock: the
    // parent is still there, at the depth read. The transaction rolls back
    // unless SpiceDB took the relationships.
    let tx = locked(rbac, ws.id).await?;
    if let Some(parent) = parent {
        let folders = tx
            .folders_of_workspace(ws.id)
            .await
            .map_err(|e| store_error(e, "Conflict"))?;
        let above = locked_folder(&tx, &folders, parent).await?;
        if above.kind != kind {
            return Err(ApiError::bad_request(format!(
                "A {kind} folder cannot go inside a {} folder",
                above.kind
            )));
        }
        if depth(&folders, parent) + 1 > MAX_DEPTH {
            return Err(too_deep());
        }
    }
    let folder = tx
        .create_folder(ws.id, parent, &name, restricted, super::actor(&ctx)?, &kind)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let grants = placement(&folder);
    rbac.authz.touch(&grants).await.map_err(authz_error)?;
    if let Err(e) = tx.commit().await {
        // The grants name a folder that does not exist; drop them.
        if let Err(cleanup) = rbac.authz.delete(&grants).await {
            tracing::warn!("Cannot remove the grants of an uncommitted folder: {cleanup}");
        }
        return Err(store_error(e, "Conflict"));
    }
    Ok((StatusCode::CREATED, Json(checked_view(rbac, &folder, user).await?)))
}

/// Whether `candidate` is `folder` or one of its descendants, among the
/// folders of their workspace.
fn within(folders: &[Folder], folder: Uuid, candidate: Uuid) -> bool {
    let mut at = Some(candidate);
    // A parent chain is never longer than the workspace's folders.
    for _ in 0..=folders.len() {
        match at {
            Some(id) if id == folder => return true,
            Some(id) => at = folders.iter().find(|f| f.id == id).and_then(|f| f.parent_id),
            None => return false,
        }
    }
    false
}

/// `PATCH /v1/folders/{id}` `{name?, parentId?, restricted?}` → the
/// folder: `write` on it for `name`, `manage` for `restricted`; moving
/// (`parentId`, `null` for the root) takes `manage` on it and `write` on
/// the new parent (`write_objects` on the workspace for the root). 400 for
/// a move into itself or a folder inside it, or beyond [`MAX_DEPTH`]
/// levels. Only the fields given change, judged against the row as it is
/// under the workspace's lock.
pub async fn update(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    request: Result<Json<FolderPatch>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let seen = visible_folder(rbac, resource_id(&id, "folder")?, "read", user).await?;
    let patch = body(request)?;
    let new_name = patch.name.as_deref().map(resource_name).transpose()?;
    let new_parent = match &patch.parent_id {
        None => None,
        Some(None) => Some(None),
        Some(Some(parent)) => Some(Some(body_folder_id(parent, "parentId")?)),
    };
    let target = folder_ref(seen.id);

    let tx = locked(rbac, seen.workspace_id).await?;
    let folders = tx
        .folders_of_workspace(seen.workspace_id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let folder = folders
        .iter()
        .find(|f| f.id == seen.id)
        .cloned()
        .ok_or_else(not_found)?;
    let name = new_name.unwrap_or_else(|| folder.name.clone());
    let restricted = patch.restricted.unwrap_or(folder.restricted);
    let parent = new_parent.unwrap_or(folder.parent_id);
    let changes_anything =
        name != folder.name || restricted != folder.restricted || parent != folder.parent_id;
    if storage::is_root(&folder) && changes_anything {
        return Err(ApiError::bad_request(
            "The workspace's public and private folders cannot be renamed, moved or restricted",
        ));
    }
    if name != folder.name {
        rbac.require(&target, permission_of(&folder.kind, "write"), user).await?;
    }
    if restricted != folder.restricted {
        rbac.require(&target, "manage", user).await?;
    }
    if parent != folder.parent_id {
        rbac.require(&target, "manage", user).await?;
        let above = match parent {
            Some(parent) => {
                if within(&folders, folder.id, parent) {
                    return Err(ApiError::bad_request(
                        "A folder cannot move into itself or a folder inside it",
                    ));
                }
                rbac.require_visible(
                    &folder_ref(parent),
                    permission_of(&folder.kind, "read"),
                    permission_of(&folder.kind, "write"),
                    user,
                )
                .await?;
                let above = locked_folder(&tx, &folders, parent).await?;
                if above.kind != folder.kind {
                    return Err(ApiError::bad_request(format!(
                        "A {} folder cannot go inside a {} folder",
                        folder.kind, above.kind
                    )));
                }
                depth(&folders, parent)
            }
            None if folder.kind == storage::KIND => {
                return Err(ApiError::bad_request(
                    "A storage folder goes inside the workspace's public or private folder",
                ));
            }
            None => {
                rbac.require(&workspace_ref(folder.workspace_id), "write_objects", user)
                    .await?;
                0
            }
        };
        if above + height(&folders, folder.id) > MAX_DEPTH {
            return Err(too_deep());
        }
    }
    if name == folder.name && restricted == folder.restricted && parent == folder.parent_id {
        tx.rollback().await.map_err(|e| store_error(e, "Conflict"))?;
        return Ok(Json(checked_view(rbac, &folder, user).await?));
    }

    let changed = Folder {
        parent_id: parent,
        name: name.clone(),
        restricted,
        ..folder.clone()
    };
    let updates = changes(&placement(&folder), &placement(&changed));
    let updated = tx
        .update_folder(folder.id, parent, &name, restricted)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .ok_or_else(not_found)?;
    if !updates.is_empty() {
        rbac.authz
            .write(&updates, &[])
            .await
            // Dropping `tx` rolls the row back.
            .map_err(authz_error)?;
    }
    if let Err(e) = tx.commit().await {
        // Put the folder back where the row still has it.
        let undo = changes(&placement(&changed), &placement(&folder));
        if !undo.is_empty() {
            if let Err(cleanup) = rbac.authz.write(&undo, &[]).await {
                tracing::warn!(
                    "Cannot restore the placement of folder {}: {cleanup}",
                    folder.id
                );
            }
        }
        return Err(store_error(e, "Conflict"));
    }
    Ok(Json(checked_view(rbac, &updated, user).await?))
}

/// `DELETE /v1/folders/{id}` → 204: `manage` on it. Only an empty folder
/// (no subfolders, no objects, whether the caller sees them or not): 409
/// "The folder is not empty" otherwise. The rules scoped to it go with it,
/// rows and relationships.
pub async fn delete(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let folder = visible_folder(rbac, resource_id(&id, "folder")?, "manage", user).await?;
    if storage::is_root(&folder) {
        return Err(ApiError::bad_request(
            "The workspace's public and private folders cannot be deleted",
        ));
    }
    if folder.kind == storage::KIND {
        // Its files are in the object store, not in a table the delete sees.
        let files = rbac.storage.get().ok_or_else(super::storage::unavailable)?;
        let prefix = storage::folder_prefix(folder.workspace_id, folder.id);
        if files.any_under(&prefix).await.map_err(super::storage::failed)? {
            return Err(ApiError::new(StatusCode::CONFLICT, "The folder is not empty"));
        }
    }
    let ws = rbac
        .store
        .workspace(folder.workspace_id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .ok_or_else(not_found)?;
    let tx = locked(rbac, ws.id).await?;
    let rules = tx.delete_folder(folder.id).await.map_err(|e| match e {
        StoreError::Conflict(_) => ApiError::new(StatusCode::CONFLICT, "The folder is not empty"),
        StoreError::NotFound => not_found(),
        e => store_error(e, "Conflict"),
    })?;
    tx.commit().await.map_err(|e| store_error(e, "Conflict"))?;
    // The rows are gone; leftover relationships name ids that are never
    // reused: harmless.
    for rule in &rules {
        if let Err(e) = super::rules::forget(rbac, rule, &ws).await {
            tracing::warn!(
                "Cannot remove the relationships of rule {} of deleted folder {}: {}",
                rule.id,
                folder.id,
                e.body.error
            );
        }
    }
    if let Err(e) = rbac
        .authz
        .delete_matching(&RelationshipFilter {
            kind: "folder",
            id: Some(folder.id.to_string()),
            relation: None,
            subject: None,
        })
        .await
    {
        tracing::warn!(
            "Cannot remove the relationships of deleted folder {}: {e}",
            folder.id
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: u128, parent: Option<u128>, restricted: bool) -> Folder {
        Folder {
            id: Uuid::from_u128(id),
            workspace_id: Uuid::from_u128(100),
            parent_id: parent.map(Uuid::from_u128),
            name: format!("f{id}"),
            restricted,
            created_at: chrono::Utc::now(),
            created_by: "x".into(),
            kind: "dashboard".into(),
        }
    }

    #[test]
    fn within_finds_the_folder_and_its_descendants_only() {
        let folders = vec![
            folder(1, None, false),
            folder(2, Some(1), false),
            folder(3, Some(2), false),
            folder(4, None, false),
        ];
        let id = Uuid::from_u128;
        assert!(within(&folders, id(1), id(1)));
        assert!(within(&folders, id(1), id(2)));
        assert!(within(&folders, id(1), id(3)));
        assert!(!within(&folders, id(1), id(4)));
        assert!(!within(&folders, id(2), id(1)));
        // A folder of another workspace is not in the list.
        assert!(!within(&folders, id(1), id(9)));
    }

    #[test]
    fn depth_and_height_count_levels() {
        let folders = vec![
            folder(1, None, false),
            folder(2, Some(1), false),
            folder(3, Some(2), false),
            folder(4, Some(1), false),
            folder(5, None, false),
        ];
        let id = Uuid::from_u128;
        assert_eq!(depth(&folders, id(1)), 1);
        assert_eq!(depth(&folders, id(3)), 3);
        assert_eq!(height(&folders, id(1)), 3);
        assert_eq!(height(&folders, id(2)), 2);
        assert_eq!(height(&folders, id(5)), 1);
        // A cycle in broken data still ends.
        let looped = vec![folder(1, Some(2), false), folder(2, Some(1), false)];
        assert!(depth(&looped, id(1)) <= 3);
    }

    #[test]
    fn placement_follows_restriction_and_parent() {
        let rels = |f: &Folder| -> Vec<(&'static str, String)> {
            placement(f)
                .into_iter()
                .map(|r| (r.relation, r.subject.id))
                .collect()
        };
        let ws = Uuid::from_u128(100).to_string();
        assert_eq!(
            rels(&folder(1, None, false)),
            [("workspace", ws.clone()), ("inherit_workspace", ws.clone())]
        );
        assert_eq!(
            rels(&folder(2, Some(1), false)),
            [
                ("workspace", ws.clone()),
                ("inherit_folder", Uuid::from_u128(1).to_string())
            ]
        );
        assert_eq!(rels(&folder(3, Some(1), true)), [("workspace", ws)]);
    }

    #[test]
    fn changes_only_names_what_differs() {
        let open = placement(&folder(1, None, false));
        let closed = placement(&folder(1, None, true));
        let updates = changes(&open, &closed);
        assert_eq!(updates.len(), 1);
        assert!(matches!(&updates[0], Update::Delete(r) if r.relation == "inherit_workspace"));
        assert!(changes(&open, &open).is_empty());
    }
}
