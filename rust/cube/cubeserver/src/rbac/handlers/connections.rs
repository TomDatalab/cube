//! Organization connections and their release to workspaces:
//! `/v1/organizations/{id}/connections`, `/v1/connections/{name}` and
//! `/v1/workspaces/{id}/connections`.
//!
//! A connection is a data source of `cube.yml` that belongs to one
//! organization (a `connections` row and `connection#organization`). The
//! organization's admins edit it with the data-source handlers and release
//! it to the organization's workspaces (`connection#workspace`). A data
//! source without an organization ("Platform": `default` and those from
//! before organizations owned every new one) is for platform admins only.
//!
//! A connection the organization created (`origin: created`) is edited and
//! deleted by the organization's owners; a data source a platform admin
//! assigned to it (`origin: assigned`) is only used and released by them:
//! editing or deleting it is for platform admins, who can also move it to
//! another organization or take it back to Platform (no organization).
//!
//! A connection the caller can neither query nor manage answers 404.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::organizations::{organization_ref, visible_organization};
use super::workspaces::{visible_workspace, workspace_ref};
use super::{body, caller, resource_id, store_error};
use crate::app::AppState;
use crate::error::ApiError;
use crate::handlers::data_sources::{self, data_source_types, CreateRequest, UpdateRequest};
use crate::handlers::data_sources_rbac;
use crate::rbac::store::{ConnectionOrigin, ConnectionRow, StoreError, Workspace};
use crate::rbac::{
    authz_error, unavailable, ObjectRef, Precondition, Rbac, Relationship, RelationshipFilter,
    Update,
};
use crate::services::RequestContext;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssignOrganization {
    #[serde(rename = "organizationId")]
    organization_id: String,
}

fn connection_ref(name: &str) -> ObjectRef {
    ObjectRef::new("connection", name)
}

fn organization_relationship(name: &str, org: Uuid) -> Relationship {
    Relationship {
        resource: connection_ref(name),
        relation: "organization",
        subject: organization_ref(org),
    }
}

fn release_relationship(name: &str, ws: Uuid) -> Relationship {
    Relationship {
        resource: connection_ref(name),
        relation: "workspace",
        subject: workspace_ref(ws),
    }
}

fn not_found() -> ApiError {
    ApiError::not_found("connection not found")
}

/// A connection name from the path. One SpiceDB could not hold as an object
/// id cannot exist: 404.
fn connection_name(name: &str) -> Result<(), ApiError> {
    let valid = !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if valid {
        Ok(())
    } else {
        Err(not_found())
    }
}

/// 503 for any RBAC database failure: these reads only grant access.
fn read_error(e: StoreError) -> ApiError {
    tracing::error!("RBAC store failed: {e}");
    unavailable()
}

/// The names of the connections released to `workspace`: the
/// `connection:<name>#workspace@workspace:<id>` relationships whose
/// connection belongs to the workspace's organization (a release from
/// another organization's connection never counts). Empty for an unknown
/// workspace; 503 when SpiceDB or the RBAC database cannot answer.
pub async fn released_connections(
    rbac: &Rbac,
    workspace: &str,
) -> Result<BTreeSet<String>, ApiError> {
    let Ok(id) = workspace.parse::<Uuid>() else {
        return Ok(BTreeSet::new());
    };
    let Some(ws) = rbac.store.workspace(id).await.map_err(read_error)? else {
        return Ok(BTreeSet::new());
    };
    let releases = rbac
        .authz
        .read(&RelationshipFilter {
            kind: "connection",
            id: None,
            relation: Some("workspace"),
            subject: Some(workspace_ref(id)),
        })
        .await
        .map_err(authz_error)?;
    let names: Vec<String> = releases.into_iter().map(|r| r.resource.id).collect();
    let rows = rbac
        .store
        .connections_by_names(&names)
        .await
        .map_err(read_error)?;
    Ok(rows
        .into_iter()
        .filter(|c| c.organization_id == ws.organization_id)
        .map(|c| c.name)
        .collect())
}

/// The organization holding each connection, as `{id, name}` by connection
/// name; a data source missing here has none ("Platform"). 503 when the
/// RBAC database cannot answer.
pub(crate) async fn owners(rbac: &Rbac) -> Result<BTreeMap<String, Value>, ApiError> {
    let rows = rbac.store.all_connections().await.map_err(read_error)?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.organization_id).collect();
    let names: BTreeMap<Uuid, String> = rbac
        .store
        .organizations_by_ids(&ids)
        .await
        .map_err(read_error)?
        .into_iter()
        .map(|o| (o.id, o.name))
        .collect();
    Ok(rows
        .into_iter()
        .map(|r| {
            let name = names.get(&r.organization_id).cloned();
            (r.name, json!({ "id": r.organization_id, "name": name }))
        })
        .collect())
}

/// The workspaces `name` is released to, as relationships.
async fn releases_of(rbac: &Rbac, name: &str) -> Result<Vec<Relationship>, ApiError> {
    rbac.authz
        .read(&RelationshipFilter {
            kind: "connection",
            id: Some(name.to_string()),
            relation: Some("workspace"),
            subject: None,
        })
        .await
        .map_err(authz_error)
}

/// The connection in the path, for editing or deleting it: 404 when the
/// caller can neither query nor manage it, 403 when they can only query it
/// or when it was assigned by a platform admin (its settings are the
/// platform's, not the organization's). Platform admins pass for any name;
/// the row is `None` for a data source without an organization (or none at
/// all).
pub(crate) async fn managed_connection(
    rbac: &Rbac,
    ctx: &RequestContext,
    user: &str,
    name: &str,
) -> Result<Option<ConnectionRow>, ApiError> {
    connection_name(name)?;
    if !ctx.platform_admin {
        rbac.require_visible(&connection_ref(name), "query", "manage", user)
            .await?;
    }
    let row = rbac
        .store
        .connection(name)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    if !ctx.platform_admin {
        match &row {
            None => return Err(not_found()),
            Some(r) if r.origin != ConnectionOrigin::Created => {
                return Err(ApiError::forbidden(
                    "This connection was assigned by a platform admin; only platform admins \
                     edit or delete it",
                ));
            }
            Some(_) => {}
        }
    }
    Ok(row)
}

/// → `{connections: [{name, type, origin, workspaces}]}`: `admin` on the
/// organization. `origin` is `created` or `assigned`; `workspaces` are the
/// ids it is released to.
pub async fn list(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let org = visible_organization(rbac, &id, "admin", user).await?;
    let rows = rbac
        .store
        .connections_of_organization(org.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let types = data_source_types(&state).await?;
    let mut connections = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut workspaces: Vec<String> = releases_of(rbac, &row.name)
            .await?
            .into_iter()
            .map(|r| r.subject.id)
            .collect();
        workspaces.sort();
        connections.push(json!({
            "name": row.name,
            "type": types.get(&row.name),
            "origin": row.origin.as_str(),
            "workspaces": workspaces,
        }));
    }
    Ok(Json(json!({ "connections": connections })))
}

/// → `{connections: [{name, organizationId, origin}]}`: every connection
/// that belongs to an organization. Platform admins only.
pub async fn list_all(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, _) = caller(&state, &ctx)?;
    if !ctx.platform_admin {
        return Err(ApiError::forbidden(
            "Only platform admins list every connection",
        ));
    }
    let rows = rbac
        .store
        .all_connections()
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let connections: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "name": row.name,
                "organizationId": row.organization_id,
                "origin": row.origin.as_str(),
            })
        })
        .collect();
    Ok(Json(json!({ "connections": connections })))
}

/// The body of `POST /v1/data-sources` → 201: `manage_connections` on the
/// organization. The row and `connection#organization` are written first,
/// so the data source never exists without its organization; both are
/// undone when it cannot be added.
pub async fn create(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    request: Result<Json<CreateRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let org = visible_organization(rbac, &id, "manage_connections", user).await?;
    let request = body(request)?;
    if request.organization_id.is_some() {
        return Err(ApiError::bad_request("organizationId comes from the path"));
    }
    let response = create_owned(&state, rbac, org.id, ConnectionOrigin::Created, request).await?;
    Ok((StatusCode::CREATED, response).into_response())
}

/// Adds the data source of `request` as a connection of `org`. The row and
/// `connection#organization` are written first, so the data source never
/// exists without its organization; both are undone when it cannot be
/// added. Answers what [`data_sources::create`] answers.
pub(crate) async fn create_owned(
    state: &AppState,
    rbac: &Rbac,
    org: Uuid,
    origin: ConnectionOrigin,
    request: CreateRequest,
) -> Result<Response, ApiError> {
    let _guard = data_sources::WRITE.lock().await;
    let (name, variables) = data_sources::validated(&request)?;
    // A data source without an organization is not taken over.
    if data_source_types(state).await?.contains_key(&name) {
        return Err(ApiError::bad_request(format!(
            "A data source named {name} already exists"
        )));
    }
    data_sources_rbac::prepare_create(state, rbac, &name, &variables).await?;
    let row = crate::rbac::data_sources::sealed(&rbac.config.secret_key, &name, &variables)
        .map_err(ApiError::bad_request)?;

    // The settings and the organization are written in one transaction:
    // the data source never exists without its organization.
    let conflict = "A connection with this name already exists";
    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, conflict))?;
    tx.create_connection(&name, org, origin)
        .await
        .map_err(|e| store_error(e, conflict))?;
    tx.put_data_source(&name, &row.db_type, &row.settings, row.secrets.as_deref())
        .await
        .map_err(|e| store_error(e, conflict))?;
    let relationship = organization_relationship(&name, org);
    rbac.authz
        .touch(std::slice::from_ref(&relationship))
        .await
        // Dropping `tx` rolls the row back.
        .map_err(authz_error)?;
    let undo = || async {
        if let Err(e) = rbac.authz.delete(std::slice::from_ref(&relationship)).await {
            tracing::error!(connection = %name, "Cannot undo connection#organization: {e}");
        }
    };
    if let Err(e) = tx.commit().await {
        undo().await;
        return Err(store_error(e, conflict));
    }
    tracing::info!(data_source = %name, "data source added for an organization (RBAC)");
    crate::rbac::ownership::refresh_after_commit(state).await;
    let restarting = data_sources::restart_if_enabled(state, Vec::new(), Vec::new());
    Ok(Json(json!({ "name": name, "restarting": restarting })).into_response())
}

/// `POST /v1/data-sources` and `POST /playground/data-sources` with RBAC
/// on: platform admins add a data source for the organization
/// `organizationId` names (`origin: assigned`). Without one, 400: every new
/// data source belongs to an organization. A name a `connections` row still
/// holds is refused first (409), so it cannot inherit that row's grants.
pub(crate) async fn create_for_platform(
    state: &AppState,
    rbac: &Rbac,
    request: CreateRequest,
) -> Result<Response, ApiError> {
    refuse_tracked_name(rbac, &request.name).await?;
    let Some(id) = request.organization_id.as_deref() else {
        return Err(ApiError::bad_request(
            "Choose the organization that owns the data source",
        ));
    };
    let org_id = resource_id(id, "organization")?;
    let org = rbac
        .store
        .organization(org_id)
        .await
        .map_err(read_error)?
        .ok_or_else(|| ApiError::not_found("organization not found"))?;
    create_owned(state, rbac, org.id, ConnectionOrigin::Assigned, request).await
}

/// The body of `PUT /v1/data-sources/{name}`: `connection#manage` on a
/// connection the organization created; platform admins for the rest.
pub async fn update(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(name): Path<String>,
    request: Result<Json<UpdateRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    managed_connection(rbac, &ctx, user, &name).await?;
    let request = body(request)?;
    data_sources::update(State(state.clone()), Path(name), Json(request))
        .await
        .map(IntoResponse::into_response)
}

/// `connection#manage` on a connection the organization created; platform
/// admins for the rest: [`delete_with_grants`].
pub async fn delete(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    managed_connection(rbac, &ctx, user, &name).await?;
    delete_with_grants(&state, rbac, &name).await
}

/// Deletes data source `name` with everything RBAC holds about it, so a
/// later data source of the same name inherits no grant: its relationships
/// first (restored if the data source cannot be deleted), then the data
/// source, then its `connections` row. Also behind `DELETE /v1/data-sources`.
pub(crate) async fn delete_with_grants(
    state: &AppState,
    rbac: &Rbac,
    name: &str,
) -> Result<Response, ApiError> {
    // A name SpiceDB could not hold never got a grant or a row.
    let tracked = connection_name(name).is_ok();
    let mut existing = Vec::new();
    if tracked {
        let filter = RelationshipFilter {
            kind: "connection",
            id: Some(name.to_string()),
            relation: None,
            subject: None,
        };
        existing = rbac.authz.read(&filter).await.map_err(authz_error)?;
        rbac.authz
            .delete_matching(&filter)
            .await
            .map_err(authz_error)?;
    }
    let response = match data_sources::delete(State(state.clone()), Path(name.to_string())).await {
        Ok(response) => response.into_response(),
        Err(e) => {
            if !existing.is_empty() {
                if let Err(err) = rbac.authz.touch(&existing).await {
                    tracing::error!(connection = %name, "Cannot restore the connection's relationships: {err}");
                }
            }
            return Err(e);
        }
    };
    if tracked {
        rbac.store
            .delete_connection(name)
            .await
            .map_err(|e| store_error(e, "Conflict"))?;
        crate::rbac::ownership::refresh_after_commit(state).await;
    }
    Ok(response)
}

/// 409 when `name` (as `POST /v1/data-sources` trims it) still has a
/// `connections` row: a new data source never adopts an old one's
/// organization and releases.
pub(crate) async fn refuse_tracked_name(rbac: &Rbac, name: &str) -> Result<(), ApiError> {
    let row = rbac
        .store
        .connection(name.trim())
        .await
        .map_err(read_error)?;
    if row.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "A connection with this name still belongs to an organization",
        ));
    }
    Ok(())
}

/// `{organizationId}`: platform admins. Assigns a data source of
/// `cube.yml` to an organization (`origin: assigned`), or moves a
/// connection another organization holds there: its releases to that
/// organization's workspaces are withdrawn and it becomes `assigned` (its new
/// organization did not create it). [`unassign_organization`] takes it back
/// to Platform. `default` is never assigned (400). Assigning it again to its
/// organization is a no-op.
pub async fn assign_organization(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(name): Path<String>,
    request: Result<Json<AssignOrganization>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let (rbac, _) = caller(&state, &ctx)?;
    require_platform_admin(&ctx, "assign connections to organizations")?;
    connection_name(&name)?;
    let request = body(request)?;
    if name == "default" {
        return Err(ApiError::bad_request(
            "The default data source cannot be assigned to an organization",
        ));
    }
    let org_id = resource_id(&request.organization_id, "organization")?;
    let org = rbac
        .store
        .organization(org_id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .ok_or_else(|| ApiError::not_found("organization not found"))?;
    if !data_source_types(&state).await?.contains_key(&name) {
        return Err(not_found());
    }

    let row = rbac
        .store
        .connection(&name)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let relationship = organization_relationship(&name, org.id);
    let conflict = "The connection changed concurrently; try again";
    match row {
        Some(row) if row.organization_id != org.id => {
            move_connection(rbac, &name, row.organization_id, org.id).await?;
            policy_changed(&state, &name, &org.slug).await?;
            Ok(StatusCode::NO_CONTENT)
        }
        Some(_) => {
            // Already this organization's: repair the relationship only.
            rbac.authz
                .touch(std::slice::from_ref(&relationship))
                .await
                .map_err(authz_error)?;
            policy_changed(&state, &name, &org.slug).await?;
            Ok(StatusCode::NO_CONTENT)
        }
        None => {
            let tx = rbac
                .store
                .transaction()
                .await
                .map_err(|e| store_error(e, conflict))?;
            tx.create_connection(&name, org.id, ConnectionOrigin::Assigned)
                .await
                .map_err(|e| store_error(e, conflict))?;
            rbac.authz
                .touch(std::slice::from_ref(&relationship))
                .await
                // Dropping `tx` rolls the row back.
                .map_err(authz_error)?;
            if let Err(e) = tx.commit().await {
                if let Err(err) = rbac.authz.delete(std::slice::from_ref(&relationship)).await {
                    tracing::error!(connection = %name, "Cannot undo connection#organization: {err}");
                }
                return Err(store_error(e, conflict));
            }
            policy_changed(&state, &name, &org.slug).await?;
            Ok(StatusCode::NO_CONTENT)
        }
    }
}

/// A connection changed organization: installs the policy that follows it so
/// the models are read with the new owners, with no restart. The cubes the
/// new owner rejects are logged with where their files should go; the tree
/// shows them as the organization's `errors`.
async fn policy_changed(state: &AppState, name: &str, destination: &str) -> Result<(), ApiError> {
    let rejections = crate::rbac::ownership::refresh_after_commit(state).await;
    crate::rbac::ownership::warn_rejections(name, destination, &rejections);
    Ok(())
}

/// Moves the connection `name` from organization `from` to `to`: the row
/// changes in a transaction, and one atomic SpiceDB write drops every
/// release and the old `connection#organization` and adds the new one. A
/// failed SpiceDB write rolls the row back; a failed commit writes the
/// relationships back.
async fn move_connection(rbac: &Rbac, name: &str, from: Uuid, to: Uuid) -> Result<(), ApiError> {
    let conflict = "The connection changed concurrently; try again";
    let releases = releases_of(rbac, name).await?;
    let old = organization_relationship(name, from);
    let new = organization_relationship(name, to);
    let mut updates: Vec<Update> = releases.iter().cloned().map(Update::Delete).collect();
    updates.push(Update::Delete(old.clone()));
    updates.push(Update::Touch(new.clone()));

    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, conflict))?;
    if !tx
        .move_connection(name, from, to)
        .await
        .map_err(|e| store_error(e, conflict))?
    {
        // Moved or deleted since it was read: its relationships are not
        // the ones read above.
        return Err(ApiError::new(StatusCode::CONFLICT, conflict));
    }
    rbac.authz
        .write(&updates, &[])
        .await
        // Dropping `tx` rolls the row back.
        .map_err(authz_error)?;
    if let Err(e) = tx.commit().await {
        let mut undo: Vec<Update> = releases.into_iter().map(Update::Touch).collect();
        undo.push(Update::Touch(old));
        undo.push(Update::Delete(new));
        if let Err(err) = rbac.authz.write(&undo, &[]).await {
            tracing::error!(connection = %name, "Cannot undo the move of the connection: {err}");
        }
        return Err(store_error(e, conflict));
    }
    Ok(())
}

/// `DELETE /v1/connections/{name}/organization` → 204: platform admins
/// take a connection out of its organization, back to Platform. Its row is
/// locked for the whole change, so a move waits. SpiceDB loses
/// `connection#organization` and the releases to the organization's
/// workspaces in one write; a release written while the releases were read
/// cannot be after that write (a release requires `connection#organization`),
/// so the releases read again after it are the late ones, and they go too.
/// A failed SpiceDB write leaves everything; a failed commit writes the
/// relationships back. `default` is 400; a connection without an
/// organization (or none at all) 404.
pub async fn unassign_organization(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (rbac, _) = caller(&state, &ctx)?;
    require_platform_admin(&ctx, "take connections out of organizations")?;
    connection_name(&name)?;
    if name == "default" {
        return Err(ApiError::bad_request(
            "The default data source always belongs to the platform",
        ));
    }
    let conflict = "The connection changed concurrently; try again";
    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, conflict))?;
    let row = tx
        .lock_connection(&name)
        .await
        .map_err(|e| store_error(e, conflict))?
        .ok_or_else(|| ApiError::not_found("This connection belongs to no organization"))?;
    tx.delete_connection_of(&name, row.organization_id)
        .await
        .map_err(|e| store_error(e, conflict))?;

    let owner = organization_relationship(&name, row.organization_id);
    let mut withdrawn = releases_of(rbac, &name).await?;
    let mut updates: Vec<Update> = withdrawn.iter().cloned().map(Update::Delete).collect();
    updates.push(Update::Delete(owner.clone()));
    rbac.authz
        .write(&updates, &[])
        // Dropping `tx` rolls the row back.
        .await
        .map_err(authz_error)?;
    let undo = |withdrawn: Vec<Relationship>| {
        let mut undo: Vec<Update> = withdrawn.into_iter().map(Update::Touch).collect();
        undo.push(Update::Touch(owner.clone()));
        undo
    };
    let late = match releases_of(rbac, &name).await {
        Ok(late) => late,
        Err(e) => {
            if let Err(err) = rbac.authz.write(&undo(withdrawn), &[]).await {
                tracing::error!(connection = %name, "Cannot undo the unassignment of the connection: {err}");
            }
            return Err(e);
        }
    };
    if !late.is_empty() {
        let updates: Vec<Update> = late.iter().cloned().map(Update::Delete).collect();
        let written = rbac.authz.write(&updates, &[]).await;
        withdrawn.extend(late);
        if let Err(e) = written {
            if let Err(err) = rbac.authz.write(&undo(withdrawn), &[]).await {
                tracing::error!(connection = %name, "Cannot undo the unassignment of the connection: {err}");
            }
            return Err(authz_error(e));
        }
    }
    if let Err(e) = tx.commit().await {
        if let Err(err) = rbac.authz.write(&undo(withdrawn), &[]).await {
            tracing::error!(connection = %name, "Cannot undo the unassignment of the connection: {err}");
        }
        return Err(store_error(e, conflict));
    }
    tracing::info!(connection = %name, "connection taken back to Platform");
    policy_changed(&state, &name, cubemodel::ownership::PLATFORM_FOLDER).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn require_platform_admin(ctx: &RequestContext, what: &str) -> Result<(), ApiError> {
    if ctx.platform_admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!("Only platform admins {what}")))
    }
}

/// The workspace and the connection of a release, after the checks:
/// 404 when the caller cannot view the workspace, 403 unless they administer
/// its organization, 404 when the connection is not of that organization.
async fn release_target(
    rbac: &Rbac,
    user: &str,
    id: &str,
    name: &str,
) -> Result<Workspace, ApiError> {
    let ws = visible_workspace(rbac, id, "view", user).await?;
    rbac.require(&organization_ref(ws.organization_id), "admin", user)
        .await?;
    connection_name(name)?;
    rbac.store
        .connection(name)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .filter(|c| c.organization_id == ws.organization_id)
        .ok_or_else(not_found)?;
    Ok(ws)
}

/// `organization#admin`: releases the connection to the workspace.
pub async fn release(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = release_target(rbac, user, &id, &name).await?;
    // Only while the connection is still the organization's.
    rbac.authz
        .write(
            &[Update::Touch(release_relationship(&name, ws.id))],
            &[Precondition::MustMatch(RelationshipFilter {
                kind: "connection",
                id: Some(name.clone()),
                relation: Some("organization"),
                subject: Some(organization_ref(ws.organization_id)),
            })],
        )
        .await
        .map_err(authz_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `organization#admin`: withdraws the release.
pub async fn withdraw(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = release_target(rbac, user, &id, &name).await?;
    rbac.authz
        .delete(&[release_relationship(&name, ws.id)])
        .await
        .map_err(authz_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// → `{connections: [{name, type}]}`: `view` on the workspace. The
/// connections released to it, without their settings.
pub async fn of_workspace(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "view", user).await?;
    let types = data_source_types(&state).await?;
    let connections: Vec<Value> = released_connections(rbac, &ws.id.to_string())
        .await?
        .into_iter()
        .map(|name| json!({ "type": types.get(&name), "name": name }))
        .collect();
    Ok(Json(json!({ "connections": connections })))
}

/// The Data Source page (`/playground/data-sources*`) with RBAC on. Platform
/// admins reach every data source, as before. Anyone else reaches those of
/// the organizations they administer (`manage_connections`), and nothing
/// else: the list keeps only them, a new one must name one of them, and the
/// others (another organization's, the platform's) are refused like the
/// `/v1/connections/{name}` routes refuse them ([`managed_connection`]).
pub mod page {
    use std::collections::BTreeSet;

    use axum::extract::{Path, State};
    use axum::response::{IntoResponse, Response};
    use axum::{Extension, Json};

    use super::{create_owned, delete_with_grants, managed_connection};
    use crate::app::AppState;
    use crate::error::ApiError;
    use crate::handlers::data_sources::{self, CreateRequest, TestRequest, UpdateRequest};
    use crate::rbac::handlers::caller;
    use crate::rbac::handlers::organizations::visible_organization;
    use crate::rbac::store::ConnectionOrigin;
    use crate::rbac::{authz_error, Rbac};
    use crate::services::RequestContext;

    /// `None` for a platform admin (no restriction); else the caller.
    fn owner<'a>(
        state: &'a AppState,
        ctx: &'a RequestContext,
    ) -> Result<Option<(&'a Rbac, &'a str)>, ApiError> {
        if ctx.platform_admin {
            return Ok(None);
        }
        caller(state, ctx).map(Some)
    }

    /// The organizations `user` adds data sources to; 403 for none.
    async fn administered(rbac: &Rbac, user: &str) -> Result<BTreeSet<String>, ApiError> {
        let orgs: BTreeSet<String> = rbac
            .authz
            .lookup_resources("organization", "manage_connections", user)
            .await
            .map_err(authz_error)?
            .into_iter()
            .collect();
        if orgs.is_empty() {
            return Err(ApiError::forbidden(
                "Permission denied: data sources are managed by platform admins and organization owners",
            ));
        }
        Ok(orgs)
    }

    /// `GET`: the data sources of the caller's organizations.
    pub async fn list(
        State(state): State<AppState>,
        Extension(ctx): Extension<RequestContext>,
    ) -> Result<Response, ApiError> {
        let Some((rbac, user)) = owner(&state, &ctx)? else {
            return data_sources::list(State(state)).await.map(IntoResponse::into_response);
        };
        let orgs = administered(rbac, user).await?;
        let Json(mut body) = data_sources::list(State(state.clone())).await?;
        if let Some(all) = body["dataSources"].as_array_mut() {
            all.retain(|ds| {
                ds["organization"]["id"]
                    .as_str()
                    .is_some_and(|id| orgs.contains(id))
            });
        }
        Ok(Json(body).into_response())
    }

    /// `POST`: one for an organization the caller administers, which then
    /// manages it (`origin: created`).
    pub async fn create(
        State(state): State<AppState>,
        Extension(ctx): Extension<RequestContext>,
        Json(request): Json<CreateRequest>,
    ) -> Result<Response, ApiError> {
        let Some((rbac, user)) = owner(&state, &ctx)? else {
            return data_sources::create_unless_tracked(State(state), Json(request)).await;
        };
        administered(rbac, user).await?;
        let Some(id) = request.organization_id.clone() else {
            return Err(ApiError::bad_request(
                "Choose the organization that owns the data source",
            ));
        };
        let org = visible_organization(rbac, &id, "manage_connections", user).await?;
        super::refuse_tracked_name(rbac, &request.name).await?;
        create_owned(&state, rbac, org.id, ConnectionOrigin::Created, request).await
    }

    /// `POST /test`: new settings, or a data source the caller manages.
    pub async fn test(
        State(state): State<AppState>,
        Extension(ctx): Extension<RequestContext>,
        Json(request): Json<TestRequest>,
    ) -> Result<Response, ApiError> {
        if let Some((rbac, user)) = owner(&state, &ctx)? {
            administered(rbac, user).await?;
            if let Some(name) = request.data_source() {
                managed_connection(rbac, &ctx, user, name).await?;
            }
        }
        data_sources::test(State(state), Json(request))
            .await
            .map(IntoResponse::into_response)
    }

    /// `GET /:name`: a data source the caller manages.
    pub async fn get(
        State(state): State<AppState>,
        Extension(ctx): Extension<RequestContext>,
        Path(name): Path<String>,
    ) -> Result<Response, ApiError> {
        if let Some((rbac, user)) = owner(&state, &ctx)? {
            administered(rbac, user).await?;
            managed_connection(rbac, &ctx, user, &name).await?;
        }
        data_sources::get(State(state), Path(name))
            .await
            .map(IntoResponse::into_response)
    }

    /// `PUT /:name`: a data source the caller manages.
    pub async fn update(
        State(state): State<AppState>,
        Extension(ctx): Extension<RequestContext>,
        Path(name): Path<String>,
        Json(request): Json<UpdateRequest>,
    ) -> Result<Response, ApiError> {
        if let Some((rbac, user)) = owner(&state, &ctx)? {
            administered(rbac, user).await?;
            managed_connection(rbac, &ctx, user, &name).await?;
        }
        data_sources::update(State(state), Path(name), Json(request))
            .await
            .map(IntoResponse::into_response)
    }

    /// `DELETE /:name`: a data source the caller manages, with its grants.
    pub async fn delete(
        State(state): State<AppState>,
        Extension(ctx): Extension<RequestContext>,
        Path(name): Path<String>,
    ) -> Result<Response, ApiError> {
        match owner(&state, &ctx)? {
            Some((rbac, user)) => {
                administered(rbac, user).await?;
                managed_connection(rbac, &ctx, user, &name).await?;
                delete_with_grants(&state, rbac, &name).await
            }
            None => data_sources::delete_with_its_grants(State(state), Path(name)).await,
        }
    }
}
