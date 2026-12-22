//! Organizations and their owners: `/v1/organizations`.
//!
//! An organization the caller cannot `view` answers 404, as if it did not
//! exist; one they can see but not administer answers 403.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::{body, caller, existing_user, resource_id, resource_name, store_error, SearchParams};
use crate::app::AppState;
use crate::error::ApiError;
use crate::rbac::identity::validate_user_id;
use crate::rbac::slug::{slugify, unique_slug, validate_slug};
use crate::rbac::store::{Organization, StoreError};
use crate::rbac::{
    authz_error, platform, ObjectRef, Precondition, Rbac, Relationship, RelationshipFilter, Update,
};
use crate::services::RequestContext;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateOrganization {
    name: String,
    slug: Option<String>,
    owner: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateOrganization {
    name: String,
}

pub(crate) fn organization_ref(id: Uuid) -> ObjectRef {
    ObjectRef::new("organization", id.to_string())
}

pub(crate) fn user_ref(id: &str) -> ObjectRef {
    ObjectRef::new("user", id)
}

fn view(org: &Organization) -> Value {
    json!({
        "id": org.id,
        "name": org.name,
        "slug": org.slug,
        "createdAt": org.created_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "createdBy": org.created_by,
    })
}

fn not_found() -> ApiError {
    ApiError::not_found("organization not found")
}

/// The organization in the path, after `permission` is checked (404 when the
/// caller cannot view it, 403 when they lack `permission`).
pub(crate) async fn visible_organization(
    rbac: &Rbac,
    id: &str,
    permission: &str,
    user: &str,
) -> Result<Organization, ApiError> {
    let id = resource_id(id, "organization")?;
    rbac.require_visible(&organization_ref(id), "view", permission, user)
        .await?;
    rbac.store
        .organization(id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .ok_or_else(not_found)
}

/// `{name, owner}` → 201. Platform admins only; the owner (UUID or
/// username) must be an existing, enabled user.
pub async fn create(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    request: Result<Json<CreateOrganization>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, _) = caller(&state, &ctx)?;
    if !ctx.platform_admin {
        return Err(ApiError::forbidden(
            "Only platform admins create organizations",
        ));
    }
    let request = body(request)?;
    let name = resource_name(&request.name)?;
    // `owner` names the user by UUID or by username. Not `named_user`: a
    // bad owner is a bad body (400), not a missing path resource (404).
    validate_user_id(&request.owner)?;
    let owner = rbac
        .store
        .resolve_user(&request.owner)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .filter(|o| !o.disabled)
        .ok_or_else(|| ApiError::bad_request("The owner must be an existing, enabled user"))?;

    let org = create_owned(&state, rbac, &name, request.slug.as_deref(), &owner.id, super::actor(&ctx)?).await?;
    Ok((StatusCode::CREATED, Json(view(&org))))
}

/// A new organization owned by `owner` (a UUID), with its default roles.
/// `slug` is derived from `name` when not given.
pub(crate) async fn create_owned(
    state: &AppState,
    rbac: &Rbac,
    name: &str,
    slug: Option<&str>,
    owner: &str,
    actor: &str,
) -> Result<Organization, ApiError> {
    let explicit = slug;
    // An explicit slug that is taken is a 409. A derived one is recomputed
    // and retried when a concurrent create took it first.
    if let Some(s) = slug {
        validate_slug(s).map_err(ApiError::bad_request)?;
    }
    let base = slugify(name);
    let mut attempt = 0;
    let (tx, org) = loop {
        attempt += 1;
        let slug = match explicit {
            Some(s) => s.to_string(),
            None => {
                let used = rbac
                    .store
                    .slugs_like(&base)
                    .await
                    .map_err(|e| store_error(e, "Conflict"))?;
                unique_slug(&base, &|s| used.iter().any(|u| u == s))
            }
        };
        let tx = rbac
            .store
            .transaction()
            .await
            .map_err(|e| store_error(e, "Conflict"))?;
        match tx.create_organization(name, &slug, actor).await {
            Ok(org) => break (tx, org),
            Err(StoreError::Conflict(c))
                if explicit.is_none() && attempt < 5 && c.contains("organizations_slug") => {}
            Err(e) => return Err(store_error(e, "Conflict")),
        }
    };
    let roles = tx
        .seed_default_roles(org.id, actor)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let resource = organization_ref(org.id);
    let mut relationships = vec![
        Relationship {
            resource: resource.clone(),
            relation: "platform",
            subject: platform(),
        },
        Relationship {
            resource,
            relation: "owner",
            subject: user_ref(owner),
        },
    ];
    for role in &roles {
        relationships.extend(super::roles::wildcard_grants(role.id, &role.permissions));
    }
    rbac.authz
        .touch(&relationships)
        .await
        // Dropping `tx` rolls the row back.
        .map_err(authz_error)?;
    tx.commit().await.map_err(|e| store_error(e, "Conflict"))?;
    // Its folder is owned from now on.
    crate::rbac::ownership::refresh_after_commit(state).await;
    Ok(org)
}

/// → `{organizations: [...]}`: those the caller can view, plus `total` when
/// `q`, `limit` or `offset` came.
pub(crate) async fn list(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(params): Query<SearchParams>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let search = params.search()?;
    let visible = if ctx.platform_admin {
        None
    } else {
        let ids: Vec<Uuid> = rbac
            .authz
            .lookup_resources("organization", "view", user)
            .await
            .map_err(authz_error)?
            .iter()
            .filter_map(|id| id.parse().ok())
            .collect();
        Some(ids)
    };
    let page = rbac
        .store
        .search_organizations(visible.as_deref(), &search)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let orgs: Vec<Value> = page.items.iter().map(view).collect();
    if params.has_paging() {
        Ok(Json(json!({ "organizations": orgs, "total": page.total })))
    } else {
        Ok(Json(json!({ "organizations": orgs })))
    }
}

/// `view`.
pub async fn get(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let org = visible_organization(rbac, &id, "view", user).await?;
    Ok(Json(view(&org)))
}

/// `{name}`: `admin`.
pub async fn update(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    request: Result<Json<UpdateOrganization>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let org = visible_organization(rbac, &id, "admin", user).await?;
    let name = resource_name(&body(request)?.name)?;
    let org = rbac
        .store
        .update_organization(org.id, &name)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .ok_or_else(not_found)?;
    Ok(Json(view(&org)))
}

/// `admin`. Refused (400) while the organization has workspaces or
/// connections. The row and its relationships go together: the row delete
/// is committed only after SpiceDB's.
pub async fn delete(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let org = visible_organization(rbac, &id, "admin", user).await?;
    let in_use =
        || ApiError::bad_request("Delete the organization's workspaces and connections first");
    let workspaces = rbac
        .store
        .workspaces_of_organization(org.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    let connections = rbac
        .store
        .connections_of_organization(org.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    if !workspaces.is_empty() || !connections.is_empty() {
        return Err(in_use());
    }
    if rbac
        .store
        .organization_has_model_files(org.id)
        .await
        .map_err(|e| store_error(e, "Conflict"))?
    {
        return Err(ApiError::bad_request(
            "Mova ou apague os arquivos do modelo antes",
        ));
    }
    // Its roles go with the row; their grants go after the commit.
    let roles = rbac
        .store
        .roles_of_organization(org.id, None)
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    // Its groups too; their members go after the commit (with no workspace
    // left, no rule holds them).
    let groups = rbac
        .store
        .search_groups(None, Some(org.id), &Default::default())
        .await
        .map_err(|e| store_error(e, "Conflict"))?
        .items;

    // The row goes in a transaction committed only once SpiceDB forgot the
    // organization: a failure leaves both or neither.
    let tx = rbac
        .store
        .transaction()
        .await
        .map_err(|e| store_error(e, "Conflict"))?;
    match tx.delete_organization(org.id).await {
        Ok(_) => {}
        // A workspace or connection was added meanwhile.
        Err(StoreError::Conflict(_)) => return Err(in_use()),
        Err(e) => return Err(store_error(e, "Conflict")),
    }
    rbac.authz
        .delete_matching(&RelationshipFilter {
            kind: "organization",
            id: Some(org.id.to_string()),
            relation: None,
            subject: None,
        })
        .await
        // Dropping `tx` rolls the row delete back.
        .map_err(authz_error)?;
    tx.commit().await.map_err(|e| store_error(e, "Conflict"))?;
    for role in &roles {
        super::roles::forget(rbac, role.role.id).await?;
    }
    for group in &groups {
        super::groups::forget(rbac, group.group.id).await?;
    }
    crate::rbac::ownership::refresh_after_commit(&state).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `admin`: makes an existing user an owner.
pub async fn add_owner(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, owner)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let org = visible_organization(rbac, &id, "admin", user).await?;
    let owner = existing_user(rbac, &owner).await?;
    rbac.authz
        .touch(&[owner_relationship(org.id, &owner.id)])
        .await
        .map_err(authz_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `admin`. The last owner cannot be removed (400); a user who is not an
/// owner answers 404.
pub async fn remove_owner(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path((id, owner)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let org = visible_organization(rbac, &id, "admin", user).await?;
    // Like a member: an owner subject with no user row is removable too.
    let key = owner;
    let owner =
        super::member_subject(rbac, &key, "organization", org.id.to_string(), &["owner"]).await?;
    let owners = rbac
        .authz
        .read(&RelationshipFilter {
            kind: "organization",
            id: Some(org.id.to_string()),
            relation: Some("owner"),
            subject: None,
        })
        .await
        .map_err(authz_error)?;
    let owners: Vec<&str> = owners
        .iter()
        .filter(|r| r.subject.kind == "user")
        .map(|r| r.subject.id.as_str())
        .collect();
    if !owners.contains(&owner.as_str()) {
        return Err(ApiError::not_found(format!(
            "{key} is not an owner of this organization"
        )));
    }
    // Remove only while another owner is still there: two concurrent
    // removals cannot leave the organization without owners.
    let Some(other) = owners.iter().find(|o| **o != owner.as_str()) else {
        return Err(ApiError::bad_request(
            "The last owner of an organization cannot be removed",
        ));
    };
    rbac.authz
        .write(
            &[Update::Delete(owner_relationship(org.id, &owner))],
            &[Precondition::MustMatch(RelationshipFilter {
                kind: "organization",
                id: Some(org.id.to_string()),
                relation: Some("owner"),
                subject: Some(user_ref(other)),
            })],
        )
        .await
        .map_err(authz_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn owner_relationship(org: Uuid, user: &str) -> Relationship {
    Relationship {
        resource: organization_ref(org),
        relation: "owner",
        subject: user_ref(user),
    }
}
