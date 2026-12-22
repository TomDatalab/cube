//! Workspaces and their members: `/v1/organizations/{id}/workspaces` and
//! `/v1/workspaces`.
//!
//! A member holds exactly one of the roles `owner`, `editor` and `viewer`.
//! Any role also makes the user an `organization#member`, which is removed
//! when they hold no role in any workspace of that organization.

use std::collections::{HashMap, HashSet};

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::organizations::{organization_ref, user_ref, visible_organization};
use super::{body, caller, existing_user, resource_id, resource_name, store_error, SearchParams};
use crate::app::AppState;
use crate::error::ApiError;
use crate::rbac::store::{Workspace, WorkspaceListing};
use crate::rbac::{authz_error, ObjectRef, Rbac, Relationship, RelationshipFilter, Update};
use crate::services::RequestContext;

/// The workspace roles, i.e. the relations a member can hold.
pub const ROLES: [&str; 3] = ["owner", "editor", "viewer"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceName {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizationFilter {
    organization_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetMember {
    role: String,
}

pub(crate) fn workspace_ref(id: Uuid) -> ObjectRef {
    ObjectRef::new("workspace", id.to_string())
}

fn view(ws: &Workspace) -> Value {
    json!({
        "id": ws.id,
        "organizationId": ws.organization_id,
        "name": ws.name,
        "createdAt": ws.created_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "createdBy": ws.created_by,
    })
}

/// `view` plus the name of the organization.
fn listing_view(listing: &WorkspaceListing) -> Value {
    let mut view = view(&listing.workspace);
    view["organizationName"] = json!(listing.organization_name);
    view
}

fn not_found() -> ApiError {
    ApiError::not_found("workspace not found")
}

/// The workspace in the path, after `permission` is checked (404 when the
/// caller cannot view it, 403 when they lack `permission`).
pub(crate) async fn visible_workspace(
    rbac: &Rbac,
    id: &str,
    permission: &str,
    user: &str,
) -> Result<Workspace, ApiError> {
    let id = resource_id(id, "workspace")?;
    rbac.require_visible(&workspace_ref(id), "view", permission, user)
        .await?;
    rbac.store
        .workspace(id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .ok_or_else(not_found)
}

fn role_relationships(ws: Uuid, user: &str) -> Vec<Relationship> {
    ROLES
        .iter()
        .map(|role| Relationship {
            resource: workspace_ref(ws),
            relation: role,
            subject: user_ref(user),
        })
        .collect()
}

fn membership(org: Uuid, user: &str) -> Relationship {
    Relationship {
        resource: organization_ref(org),
        relation: "member",
        subject: user_ref(user),
    }
}

/// Removes `organization#member` from `user` unless they still hold a role
/// in a workspace of `org` other than `except`.
async fn drop_membership_if_roleless(
    rbac: &Rbac,
    org: Uuid,
    except: Uuid,
    user: &str,
) -> Result<(), ApiError> {
    let workspaces: HashSet<String> = rbac
        .store
        .workspaces_of_organization(org)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .iter()
        .filter(|w| w.id != except)
        .map(|w| w.id.to_string())
        .collect();
    let roles = rbac
        .authz
        .read(&RelationshipFilter {
            kind: "workspace",
            id: None,
            relation: None,
            subject: Some(user_ref(user)),
        })
        .await
        .map_err(authz_error)?;
    let has_role = roles
        .iter()
        .any(|r| ROLES.contains(&r.relation) && workspaces.contains(&r.resource.id));
    if !has_role {
        rbac.authz
            .delete(&[membership(org, user)])
            .await
            .map_err(authz_error)?;
    }
    Ok(())
}

/// `{name}` → 201: `organization#admin`.
pub async fn create(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(org): Path<String>,
    request: Result<Json<WorkspaceName>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let org = visible_organization(rbac, &org, "admin", user).await?;
    let name = resource_name(&body(request)?.name)?;

    let ws = create_in(rbac, org.id, &name, super::actor(&ctx)?).await?;
    Ok((StatusCode::CREATED, Json(view(&ws))))
}

/// A new workspace of `org`, with its STORAGE's folders.
pub(crate) async fn create_in(
    rbac: &Rbac,
    org: Uuid,
    name: &str,
    actor: &str,
) -> Result<Workspace, ApiError> {
    let conflict = "A workspace with this name already exists in the organization";
    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, conflict))?;
    let ws = tx
        .create_workspace(org, name, actor)
        .await
        .map_err(|e| store_error(e, conflict))?;
    // With its STORAGE's public and private folders.
    let mut grants = vec![Relationship {
        resource: workspace_ref(ws.id),
        relation: "organization",
        subject: organization_ref(org),
    }];
    grants.extend(
        crate::rbac::storage::root_folders(&tx, ws.id, org)
            .await
            .map_err(|e| store_error(e, conflict))?,
    );
    rbac.authz
        .touch(&grants)
        .await
        // Dropping `tx` rolls the row back.
        .map_err(authz_error)?;
    tx.commit().await.map_err(|e| store_error(e, conflict))?;
    Ok(ws)
}

/// → `{workspaces: [...]}`: those of the organization the caller can view.
pub async fn list(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(org): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let org = visible_organization(rbac, &org, "view", user).await?;
    let ids: Vec<Uuid> = rbac
        .authz
        .lookup_resources("workspace", "view", user)
        .await
        .map_err(authz_error)?
        .iter()
        .filter_map(|id| id.parse().ok())
        .collect();
    let workspaces = rbac
        .store
        .workspaces_by_ids(&ids)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let workspaces: Vec<Value> = workspaces
        .iter()
        .filter(|w| w.organization_id == org.id)
        .map(view)
        .collect();
    Ok(Json(json!({ "workspaces": workspaces })))
}

/// `?q&organizationId&limit&offset` → `{workspaces: [...], total}`: the
/// workspaces of every organization the caller can view, each with its
/// `organizationName`. Platform admins see all of them.
pub(crate) async fn list_all(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(params): Query<SearchParams>,
    Query(filter): Query<OrganizationFilter>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let search = params.search()?;
    let organization = filter
        .organization_id
        .as_deref()
        .map(|id| {
            id.parse::<Uuid>()
                .map_err(|_| ApiError::bad_request("organizationId must be a UUID"))
        })
        .transpose()?;
    let visible = if ctx.platform_admin {
        None
    } else {
        let ids: Vec<Uuid> = rbac
            .authz
            .lookup_resources("workspace", "view", user)
            .await
            .map_err(authz_error)?
            .iter()
            .filter_map(|id| id.parse().ok())
            .collect();
        Some(ids)
    };
    let page = rbac
        .store
        .search_workspaces(visible.as_deref(), organization, &search)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let workspaces: Vec<Value> = page.items.iter().map(listing_view).collect();
    Ok(Json(
        json!({ "workspaces": workspaces, "total": page.total }),
    ))
}

/// `view`.
pub async fn get(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "view", user).await?;
    Ok(Json(view(&ws)))
}

/// `{name}`: `manage`.
pub async fn update(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    request: Result<Json<WorkspaceName>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "manage", user).await?;
    let name = resource_name(&body(request)?.name)?;
    let ws = rbac
        .store
        .update_workspace(ws.id, &name)
        .await
        .map_err(|e| {
            store_error(
                e,
                "A workspace with this name already exists in the organization",
            )
        })?
        .ok_or_else(not_found)?;
    Ok(Json(view(&ws)))
}

/// `organization#admin`. The row (which takes the objects with it) and the
/// relationships of the workspace, its objects and its connection releases
/// go together: the row delete is committed only after SpiceDB's.
pub async fn delete(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "view", user).await?;
    rbac.require(&organization_ref(ws.organization_id), "admin", user)
        .await?;

    let members = read_members(rbac, ws.id).await?;
    let rules = rbac
        .store
        .rules_of_workspace(ws.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let folders = rbac
        .store
        .folders_of_workspace(ws.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    // The row (and its objects) go in a transaction committed only once
    // SpiceDB forgot the workspace; a SpiceDB failure rolls it back. The
    // workspace's own relationships go last, so a failure midway leaves it
    // reachable, and its delete can be retried.
    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    tx.delete_workspace(ws.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let subject = Some(workspace_ref(ws.id));
    // Its folders, and the objects in them, go before the workspace.
    let mut filters: Vec<RelationshipFilter> = Vec::new();
    for folder in &folders {
        filters.push(RelationshipFilter {
            kind: "object",
            id: None,
            relation: Some("folder"),
            subject: Some(super::folders::folder_ref(folder.id)),
        });
        filters.push(RelationshipFilter {
            kind: "folder",
            id: Some(folder.id.to_string()),
            relation: None,
            subject: None,
        });
    }
    filters.extend([
        RelationshipFilter {
            kind: "object",
            id: None,
            relation: Some("workspace"),
            subject: subject.clone(),
        },
        RelationshipFilter {
            kind: "connection",
            id: None,
            relation: Some("workspace"),
            subject,
        },
        RelationshipFilter {
            kind: "workspace",
            id: Some(ws.id.to_string()),
            relation: None,
            subject: None,
        },
    ]);
    // Its rules (the rows go with the workspace's) lose their members and
    // their place in the organization.
    for rule in &rules {
        super::rules::forget(rbac, rule, &ws).await?;
    }
    for filter in &filters {
        rbac.authz
            .delete_matching(filter)
            .await
            // Dropping `tx` rolls the row delete back.
            .map_err(authz_error)?;
    }
    tx.commit().await.map_err(|e| store_error(e, "Conflict"))?;
    // Its STORAGE files go with it (best effort: they are unreachable now).
    if let Some(files) = rbac.storage.get() {
        if let Err(e) = files.delete_under(&format!("{}/", ws.id)).await {
            tracing::warn!("Cannot delete the files of deleted workspace {}: {e}", ws.id);
        }
    }
    // Only after the commit: a member's organization membership is dropped
    // when this workspace gave their last role in it.
    for (member, _) in &members {
        drop_membership_if_roleless(rbac, ws.organization_id, ws.id, member).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `(user, role)` pairs, sorted by user.
async fn read_members(rbac: &Rbac, ws: Uuid) -> Result<Vec<(String, &'static str)>, ApiError> {
    let rels = rbac
        .authz
        .read(&RelationshipFilter {
            kind: "workspace",
            id: Some(ws.to_string()),
            relation: None,
            subject: None,
        })
        .await
        .map_err(authz_error)?;
    let mut members: Vec<(String, &'static str)> = rels
        .into_iter()
        .filter(|r| ROLES.contains(&r.relation) && r.subject.kind == "user")
        .map(|r| (r.subject.id, r.relation))
        .collect();
    members.sort();
    Ok(members)
}

/// → `{members: [{user, username, role}]}`, `user` the UUID: `view`.
pub async fn members(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "view", user).await?;
    let members = read_members(rbac, ws.id).await?;
    let names = usernames(rbac, members.iter().map(|(user, _)| user)).await?;
    let members: Vec<Value> = members
        .into_iter()
        .map(|(user, role)| json!({ "user": user, "username": names.get(&user), "role": role }))
        .collect();
    Ok(Json(json!({ "members": members })))
}

/// The username of each of these user ids; an id no user has is left out.
pub(crate) async fn usernames<'a>(
    rbac: &Rbac,
    ids: impl IntoIterator<Item = &'a String>,
) -> Result<HashMap<String, String>, ApiError> {
    let ids: Vec<String> = ids.into_iter().cloned().collect();
    Ok(rbac
        .store
        .users_by_ids(&ids)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .into_iter()
        .map(|u| (u.id, u.username))
        .collect())
}

/// `{role}`: `manage`. Replaces the user's previous role in the workspace.
pub async fn set_member(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, member)): Path<(String, String)>,
    request: Result<Json<SetMember>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "manage", user).await?;
    let request = body(request)?;
    let role = ROLES
        .iter()
        .copied()
        .find(|r| *r == request.role)
        .ok_or_else(|| ApiError::bad_request("The role must be owner, editor or viewer"))?;
    let member = existing_user(rbac, &member).await?;
    put_member(rbac, &ws, &member.id, role).await?;
    Ok(Json(
        json!({ "user": member.id, "username": member.username, "role": role }),
    ))
}

/// Makes `member` (a UUID) hold `role` (one of [`ROLES`]) in `ws`, and only
/// that role.
pub(crate) async fn put_member(
    rbac: &Rbac,
    ws: &Workspace,
    member: &str,
    role: &'static str,
) -> Result<(), ApiError> {
    // One atomic write, so concurrent changes cannot leave two roles.
    // SpiceDB refuses the same relationship twice in a request: delete only
    // the other roles.
    let mut updates: Vec<Update> = role_relationships(ws.id, member)
        .into_iter()
        .filter(|r| r.relation != role)
        .map(Update::Delete)
        .collect();
    updates.push(Update::Touch(Relationship {
        resource: workspace_ref(ws.id),
        relation: role,
        subject: user_ref(member),
    }));
    updates.push(Update::Touch(membership(ws.organization_id, member)));
    rbac.authz.write(&updates, &[]).await.map_err(authz_error)?;
    Ok(())
}

/// `manage`. Removes the user's role, and their organization membership when
/// it was their last role there.
pub async fn remove_member(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, member)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "manage", user).await?;
    let member =
        super::member_subject(rbac, &member, "workspace", ws.id.to_string(), &ROLES).await?;
    rbac.authz
        .delete(&role_relationships(ws.id, &member))
        .await
        .map_err(authz_error)?;
    drop_membership_if_roleless(rbac, ws.organization_id, ws.id, &member).await?;
    Ok(StatusCode::NO_CONTENT)
}
