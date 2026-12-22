//! Rules: `/v1/rules` and `/v1/workspaces/{id}/rules`.
//!
//! A rule is a named role in one workspace: a description, a type (any
//! label, e.g. `finance`) and what it grants, one of its organization's roles
//! (`roleId`, see [`super::roles`]). `role` (`owner`, `editor` or `viewer`)
//! names the organization's default role with that key, whatever its name.
//! In SpiceDB a rule is `workspace#rule@rule` plus `rule#role@role`; a row
//! not yet moved off a built-in role (`workspace#<role>_rule@rule`) is still
//! read and removed, never written. Its members (`rule#member@user`) hold those
//! permissions in the workspace and see its organization through
//! `organization#rule@rule`, as do the members of its groups
//! (`rule#group@group`, see [`super::groups`]). Managing a rule, or its members, takes `manage`
//! on its workspace; moving it to another workspace takes `manage` on both.
//!
//! A rule with a `folderId` is scoped to that folder of its workspace (see
//! [`super::folders`]): `folder#rule@rule` and `workspace#folder_rule@rule`
//! instead of `workspace#rule@rule`, so its role applies in the folder and
//! its members only see the workspace. Managing it takes `manage` on the
//! folder; it is visible only to those who read the folder.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::folders::{folder_in, folder_ref, visible_folder};
use super::organizations::{organization_ref, user_ref};
use super::roles::{builtin_permissions, role_ref};
use super::workspaces::{visible_workspace, workspace_ref, ROLES};
use super::{body, caller, existing_user, resource_id, store_error, SearchParams};
use crate::app::AppState;
use crate::error::ApiError;
use crate::rbac::store::{Folder, Rule, RuleListing, RuleRole, RuleRoleRow, Workspace};
use crate::rbac::{authz_error, ObjectRef, Rbac, Relationship, RelationshipFilter, Update};
use crate::services::RequestContext;

/// The longest description a rule takes.
const MAX_DESCRIPTION: usize = 500;
/// The longest type a rule takes.
const MAX_TYPE: usize = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NewRule {
    description: String,
    r#type: String,
    role: Option<String>,
    role_id: Option<String>,
    folder_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RulePatch {
    description: Option<String>,
    r#type: Option<String>,
    role: Option<String>,
    role_id: Option<String>,
    workspace_id: Option<String>,
    /// Absent: kept; `null`: the whole workspace; an id: that folder.
    #[serde(default, deserialize_with = "super::present")]
    folder_id: Option<Option<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleFilter {
    organization_id: Option<String>,
    workspace_id: Option<String>,
}

pub(crate) fn rule_ref(id: Uuid) -> ObjectRef {
    ObjectRef::new("rule", id.to_string())
}

/// The workspace relation that gave a rule not yet migrated its built-in
/// role.
fn builtin_relation(role: &str) -> &'static str {
    match role {
        "owner" => "owner_rule",
        "editor" => "editor_rule",
        _ => "viewer_rule",
    }
}

/// Every relationship that places `rule` in `ws` with `role`: in the whole
/// workspace, or only in `folder` (a folder of `ws`). A rule on a built-in
/// role is never scoped to a folder.
fn placement(
    rule: Uuid,
    ws: &Workspace,
    role: RuleRole<'_>,
    folder: Option<Uuid>,
) -> Vec<Relationship> {
    let mut rels = vec![Relationship {
        resource: organization_ref(ws.organization_id),
        relation: "rule",
        subject: rule_ref(rule),
    }];
    match role {
        RuleRole::Builtin(r) => rels.push(Relationship {
            resource: workspace_ref(ws.id),
            relation: builtin_relation(r),
            subject: rule_ref(rule),
        }),
        RuleRole::Custom(role) => {
            match folder {
                Some(folder) => {
                    rels.push(Relationship {
                        resource: folder_ref(folder),
                        relation: "rule",
                        subject: rule_ref(rule),
                    });
                    rels.push(Relationship {
                        resource: workspace_ref(ws.id),
                        relation: "folder_rule",
                        subject: rule_ref(rule),
                    });
                }
                None => rels.push(Relationship {
                    resource: workspace_ref(ws.id),
                    relation: "rule",
                    subject: rule_ref(rule),
                }),
            }
            rels.push(Relationship {
                resource: rule_ref(rule),
                relation: "role",
                subject: role_ref(role),
            });
        }
    }
    rels
}

/// The folder a request names for a rule of `ws`: one of its folders on
/// which the caller has `manage` (404 when they cannot read it, 403
/// without `manage`, 400 for a folder of another workspace).
async fn rule_folder(
    rbac: &Rbac,
    id: &str,
    ws: &Workspace,
    user: &str,
) -> Result<Folder, ApiError> {
    folder_in(rbac, id, "folderId", ws.id, "manage", user).await
}

fn membership(rule: Uuid, user: &str) -> Relationship {
    Relationship {
        resource: rule_ref(rule),
        relation: "member",
        subject: user_ref(user),
    }
}

fn not_found() -> ApiError {
    ApiError::not_found("rule not found")
}

/// A text field: trimmed, not empty, at most `max` characters.
fn text_field(text: &str, field: &str, max: usize) -> Result<String, ApiError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ApiError::bad_request(format!(
            "The {field} cannot be empty"
        )));
    }
    if text.chars().count() > max {
        return Err(ApiError::bad_request(format!(
            "The {field} takes at most {max} characters"
        )));
    }
    Ok(text.to_string())
}

fn description(text: &str) -> Result<String, ApiError> {
    text_field(text, "description", MAX_DESCRIPTION)
}

/// A type: any label.
fn rule_type(text: &str) -> Result<String, ApiError> {
    text_field(text, "type", MAX_TYPE)
}

/// A built-in role: one of the workspace roles.
fn builtin_role(text: &str) -> Result<&'static str, ApiError> {
    ROLES
        .iter()
        .copied()
        .find(|r| *r == text)
        .ok_or_else(|| ApiError::bad_request("The role must be owner, editor or viewer"))
}

/// The default role of `organization` with `key`: 400 when it was deleted.
async fn default_role(rbac: &Rbac, organization: Uuid, key: &str) -> Result<Uuid, ApiError> {
    rbac.store
        .default_role(organization, key)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .map(|r| r.id)
        .ok_or_else(|| ApiError::bad_request(format!("This organization has no {key} role")))
}

/// The role a request names (`role` or `roleId`, not both), `None` when it
/// names none. A `roleId` must be a role of `organization`; a `role` names
/// its default role with that key.
async fn requested_role(
    rbac: &Rbac,
    role: Option<&str>,
    role_id: Option<&str>,
    organization: Uuid,
) -> Result<Option<RuleRole<'static>>, ApiError> {
    match (role, role_id) {
        (Some(_), Some(_)) => Err(ApiError::bad_request("Give role or roleId, not both")),
        (Some(r), None) => {
            let key = builtin_role(r)?;
            Ok(Some(RuleRole::Custom(
                default_role(rbac, organization, key).await?,
            )))
        }
        (None, Some(id)) => {
            let id: Uuid = id
                .parse()
                .map_err(|_| ApiError::bad_request("roleId must be a UUID"))?;
            let role = rbac
                .store
                .role(id)
                .await
                .map_err(|e| store_error(e, "Conflict"))?
                .ok_or_else(|| ApiError::bad_request("Unknown role"))?;
            if role.organization_id != organization {
                return Err(ApiError::bad_request(
                    "The role belongs to another organization",
                ));
            }
            Ok(Some(RuleRole::Custom(id)))
        }
        (None, None) => Ok(None),
    }
}

fn optional_uuid(id: Option<&str>, name: &str) -> Result<Option<Uuid>, ApiError> {
    id.map(|id| {
        id.parse::<Uuid>()
            .map_err(|_| ApiError::bad_request(format!("{name} must be a UUID")))
    })
    .transpose()
}

pub(crate) fn rule_view(listing: &RuleListing) -> Value {
    let rule = &listing.rule;
    let (key, role_name, permissions): (Option<String>, String, Vec<String>) =
        match (&listing.role, &rule.role) {
            (Some(role), _) => (
                role.builtin.clone(),
                role.name.clone(),
                role.permissions.clone(),
            ),
            // Not yet migrated: the built-in role's fixed permissions.
            (None, Some(r)) => (
                Some(r.clone()),
                r.clone(),
                builtin_permissions(r)
                    .iter()
                    .map(|p| p.to_string())
                    .collect(),
            ),
            (None, None) => (None, String::new(), vec![]),
        };
    json!({
        "id": rule.id,
        "folderId": rule.folder_id,
        "folderName": listing.folder_name,
        "description": rule.description,
        "type": rule.r#type,
        "role": key,
        "roleId": rule.role_id,
        "roleName": role_name,
        "permissions": permissions,
        "workspaceId": rule.workspace_id,
        "workspaceName": listing.workspace_name,
        "organizationId": listing.organization_id,
        "organizationName": listing.organization_name,
        "createdAt": rule.created_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "createdBy": rule.created_by,
    })
}

/// `rule` with the names of its workspace, organization and role.
pub(crate) async fn rule_listing(rbac: &Rbac, rule: Rule, ws: &Workspace) -> Result<RuleListing, ApiError> {
    let org = rbac
        .store
        .organization(ws.organization_id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let role = match rule.role_id {
        Some(id) => rbac
            .store
            .role(id)
            .await
            .map_err(|e| store_error(e, "Conflict"))?
            .map(RuleRoleRow::from),
        None => None,
    };
    let folder_name = match rule.folder_id {
        Some(id) => rbac
            .store
            .folder(id)
            .await
            .map_err(|e| store_error(e, "Conflict"))?
            .map(|f| f.name),
        None => None,
    };
    Ok(RuleListing {
        rule,
        workspace_name: ws.name.clone(),
        organization_id: ws.organization_id,
        organization_name: org.map(|o| o.name).unwrap_or_default(),
        role,
        folder_name,
    })
}

/// The ids of the folders `user` reads: the folder rules they may see.
/// Storage folders are read through `read_files`.
pub(crate) async fn readable_folders(rbac: &Rbac, user: &str) -> Result<Vec<Uuid>, ApiError> {
    let (objects, files) = futures::try_join!(
        rbac.authz.lookup_resources("folder", "read", user),
        rbac.authz.lookup_resources("folder", "read_files", user),
    )
    .map_err(authz_error)?;
    let mut ids: Vec<Uuid> = objects
        .iter()
        .chain(files.iter())
        .filter_map(|id| id.parse().ok())
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// The rule in the path and its workspace, after `permission` is checked on
/// the workspace (404 when the caller cannot view it, 403 when they lack
/// `permission`). For a rule scoped to a folder, the folder is checked
/// instead: `read` for `view` (404 without it), `permission` otherwise.
pub(crate) async fn visible_rule(
    rbac: &Rbac,
    id: &str,
    permission: &'static str,
    user: &str,
) -> Result<(Rule, Workspace), ApiError> {
    let id = resource_id(id, "rule")?;
    let rule = rbac
        .store
        .rule(id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .ok_or_else(not_found)?;
    let hide = |e: ApiError| {
        if e.status == StatusCode::NOT_FOUND {
            not_found()
        } else {
            e
        }
    };
    let Some(folder) = rule.folder_id else {
        let ws = visible_workspace(rbac, &rule.workspace_id.to_string(), permission, user)
            .await
            .map_err(hide)?;
        return Ok((rule, ws));
    };
    let ws = visible_workspace(rbac, &rule.workspace_id.to_string(), "view", user)
        .await
        .map_err(hide)?;
    let permission = if permission == "view" {
        "read"
    } else {
        permission
    };
    visible_folder(rbac, folder, permission, user)
        .await
        .map_err(hide)?;
    Ok((rule, ws))
}

/// `{description, type, role | roleId, folderId?}` → 201: `manage` on the
/// workspace, or on the folder with `folderId`.
pub async fn create(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(ws): Path<String>,
    request: Result<Json<NewRule>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let request = body(request)?;
    let (ws, folder) = match &request.folder_id {
        Some(folder) => {
            let ws = visible_workspace(rbac, &ws, "view", user).await?;
            let folder = rule_folder(rbac, folder, &ws, user).await?;
            (ws, Some(folder.id))
        }
        None => (visible_workspace(rbac, &ws, "manage", user).await?, None),
    };
    let text = description(&request.description)?;
    let r#type = rule_type(&request.r#type)?;
    let role = requested_role(
        rbac,
        request.role.as_deref(),
        request.role_id.as_deref(),
        ws.organization_id,
    )
    .await?
    .ok_or_else(|| ApiError::bad_request("Give a role or a roleId"))?;

    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let rule = tx
        .create_rule(ws.id, &text, &r#type, role, folder, super::actor(&ctx)?)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    rbac.authz
        .touch(&placement(rule.id, &ws, role, folder))
        .await
        // Dropping `tx` rolls the row back.
        .map_err(authz_error)?;
    tx.commit().await.map_err(|e| store_error(e, "Conflict"))?;
    let listing = rule_listing(rbac, rule, &ws).await?;
    Ok((StatusCode::CREATED, Json(rule_view(&listing))))
}

/// `?q&organizationId&workspaceId&limit&offset` → `{rules: [...], total}`:
/// the rules of every workspace the caller can view. Platform admins see all
/// of them.
pub(crate) async fn list_all(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(params): Query<SearchParams>,
    Query(filter): Query<RuleFilter>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let search = params.search()?;
    let organization = optional_uuid(filter.organization_id.as_deref(), "organizationId")?;
    let workspace = optional_uuid(filter.workspace_id.as_deref(), "workspaceId")?;
    let (visible, folders) = if ctx.platform_admin {
        (None, None)
    } else {
        let ids: Vec<Uuid> = rbac
            .authz
            .lookup_resources("workspace", "view", user)
            .await
            .map_err(authz_error)?
            .iter()
            .filter_map(|id| id.parse().ok())
            .collect();
        (Some(ids), Some(readable_folders(rbac, user).await?))
    };
    let page = rbac
        .store
        .search_rules(
            visible.as_deref(),
            folders.as_deref(),
            organization,
            workspace,
            &search,
        )
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let rules: Vec<Value> = page.items.iter().map(rule_view).collect();
    Ok(Json(json!({ "rules": rules, "total": page.total })))
}

/// → `{rules: [...]}`: those of the workspace, `view`; a rule scoped to a
/// folder only for those who read the folder.
pub async fn of_workspace(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(ws): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &ws, "view", user).await?;
    let mut rules = rbac
        .store
        .rules_of_workspace(ws.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    if rules.iter().any(|r| r.folder_id.is_some()) {
        let folders = readable_folders(rbac, user).await?;
        rules.retain(|r| r.folder_id.is_none_or(|f| folders.contains(&f)));
    }
    let mut out = Vec::with_capacity(rules.len());
    for rule in rules {
        out.push(rule_view(&rule_listing(rbac, rule, &ws).await?));
    }
    Ok(Json(json!({ "rules": out })))
}

/// `view` on the workspace.
pub async fn get(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let (rule, ws) = visible_rule(rbac, &id, "view", user).await?;
    Ok(Json(rule_view(&rule_listing(rbac, rule, &ws).await?)))
}

/// `{description?, type?, role? | roleId?, workspaceId?, folderId?}`:
/// `manage` on the workspace (on the folder for a rule scoped to one), and
/// on the new one when `workspaceId` moves the rule. `folderId` scopes it to
/// a folder (`manage` there) or, `null`, to the whole workspace (`manage`
/// on it); a rule scoped to a folder moves to another workspace only with
/// a `folderId` (or `null`) there. Its members come along. A rule with a
/// default role moves to another organization's default role with the same
/// key; one with another role moves only with a role of the new
/// organization.
pub async fn update(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    request: Result<Json<RulePatch>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let (rule, from) = visible_rule(rbac, &id, "manage", user).await?;
    let patch = body(request)?;
    let text = match &patch.description {
        Some(d) => description(d)?,
        None => rule.description.clone(),
    };
    let r#type = match &patch.r#type {
        Some(t) => rule_type(t)?,
        None => rule.r#type.clone(),
    };
    let to = match &patch.workspace_id {
        Some(ws) if *ws != rule.workspace_id.to_string() => {
            visible_workspace(rbac, ws, "manage", user).await?
        }
        _ => from.clone(),
    };
    let folder = match &patch.folder_id {
        None if to.id != from.id && rule.folder_id.is_some() => {
            return Err(ApiError::bad_request(
                "Give the rule a folderId of the new workspace, or null for all of it",
            ))
        }
        None => rule.folder_id,
        Some(None) => None,
        Some(Some(id))
            if to.id == from.id && rule.folder_id.is_some_and(|f| f.to_string() == *id) =>
        {
            rule.folder_id
        }
        Some(Some(id)) => Some(rule_folder(rbac, id, &to, user).await?.id),
    };
    // Out of its folder, the rule applies to the whole workspace.
    if folder.is_none() && rule.folder_id.is_some() && to.id == from.id {
        rbac.require(&workspace_ref(to.id), "manage", user).await?;
    }
    // A group belongs to the rule's organization: it does not move along.
    if to.organization_id != from.organization_id
        && !super::groups::groups_of_rule(rbac, rule.id).await?.is_empty()
    {
        return Err(ApiError::bad_request(
            "Take the rule's groups out of it before moving it to another organization",
        ));
    }
    let current = rule.role_ref();
    let role = match requested_role(
        rbac,
        patch.role.as_deref(),
        patch.role_id.as_deref(),
        to.organization_id,
    )
    .await?
    {
        Some(role) => role,
        None => kept_role(rbac, current, &from, &to).await?,
    };

    // Only what changes, as one atomic write: SpiceDB refuses the same
    // relationship twice in a request, and the rule never grants in two
    // places.
    let old = placement(rule.id, &from, current, rule.folder_id);
    let new = placement(rule.id, &to, role, folder);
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

    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let updated = tx
        .update_rule(rule.id, to.id, &text, &r#type, role, folder)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .ok_or_else(not_found)?;
    rbac.authz
        .write(&updates, &[])
        .await
        // Dropping `tx` rolls the row back.
        .map_err(authz_error)?;
    tx.commit().await.map_err(|e| store_error(e, "Conflict"))?;
    Ok(Json(rule_view(&rule_listing(rbac, updated, &to).await?)))
}

/// The role a rule keeps when an update names none, in `to`'s organization:
/// its own, or there the default role with its key. A rule not yet moved
/// off a built-in role moves to its default role now.
async fn kept_role(
    rbac: &Rbac,
    current: RuleRole<'_>,
    from: &Workspace,
    to: &Workspace,
) -> Result<RuleRole<'static>, ApiError> {
    let id = match current {
        RuleRole::Builtin(r) => {
            let key = builtin_role(r)?;
            return Ok(RuleRole::Custom(
                default_role(rbac, to.organization_id, key).await?,
            ));
        }
        RuleRole::Custom(id) if to.organization_id == from.organization_id => {
            return Ok(RuleRole::Custom(id))
        }
        RuleRole::Custom(id) => id,
    };
    let key = rbac
        .store
        .role(id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .and_then(|r| r.builtin);
    match key {
        Some(key) => Ok(RuleRole::Custom(
            default_role(rbac, to.organization_id, &key).await?,
        )),
        None => Err(ApiError::bad_request(
            "The rule's role belongs to its organization: give a role of the new one",
        )),
    }
}

/// `manage` on the workspace. The row goes only after SpiceDB forgot the
/// rule; its members lose what it gave them.
pub async fn delete(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let (rule, ws) = visible_rule(rbac, &id, "manage", user).await?;
    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    tx.delete_rule(rule.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    forget(rbac, &rule, &ws).await?;
    tx.commit().await.map_err(|e| store_error(e, "Conflict"))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes every relationship of `rule`: its placement first (so a failure
/// midway takes access away rather than leaving it), then its members and
/// role.
pub(crate) async fn forget(rbac: &Rbac, rule: &Rule, ws: &Workspace) -> Result<(), ApiError> {
    rbac.authz
        .delete(&placement(rule.id, ws, rule.role_ref(), rule.folder_id))
        .await
        .map_err(authz_error)?;
    rbac.authz
        .delete_matching(&RelationshipFilter {
            kind: "rule",
            id: Some(rule.id.to_string()),
            relation: None,
            subject: None,
        })
        .await
        .map_err(authz_error)
}

/// The ids of the rule's members, sorted.
async fn read_members(rbac: &Rbac, rule: Uuid) -> Result<Vec<String>, ApiError> {
    let mut members: Vec<String> = rbac
        .authz
        .read(&RelationshipFilter {
            kind: "rule",
            id: Some(rule.to_string()),
            relation: Some("member"),
            subject: None,
        })
        .await
        .map_err(authz_error)?
        .into_iter()
        .filter(|r| r.subject.kind == "user")
        .map(|r| r.subject.id)
        .collect();
    members.sort();
    Ok(members)
}

/// → `{members: [{user, username}]}`, `user` the UUID: `view` on the
/// workspace.
pub async fn members(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let (rule, _) = visible_rule(rbac, &id, "view", user).await?;
    let members = read_members(rbac, rule.id).await?;
    let names = super::workspaces::usernames(rbac, &members).await?;
    let members: Vec<Value> = members
        .into_iter()
        .map(|user| json!({ "username": names.get(&user), "user": user }))
        .collect();
    Ok(Json(json!({ "members": members })))
}

/// `manage` on the workspace: the user joins the rule.
pub async fn add_member(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, member)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let (rule, _) = visible_rule(rbac, &id, "manage", user).await?;
    let member = existing_user(rbac, &member).await?;
    rbac.authz
        .touch(&[membership(rule.id, &member.id)])
        .await
        .map_err(authz_error)?;
    Ok(Json(
        json!({ "user": member.id, "username": member.username }),
    ))
}

/// `manage` on the workspace: the user leaves the rule.
pub async fn remove_member(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, member)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let (rule, _) = visible_rule(rbac, &id, "manage", user).await?;
    let member =
        super::member_subject(rbac, &member, "rule", rule.id.to_string(), &["member"]).await?;
    rbac.authz
        .delete(&[membership(rule.id, &member)])
        .await
        .map_err(authz_error)?;
    Ok(StatusCode::NO_CONTENT)
}
