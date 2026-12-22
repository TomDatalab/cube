//! `POST /v1/auth/login` and `PUT /v1/auth/password`.

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::Value;

use super::{body, rbac_of};
use crate::app::AppState;
use crate::error::ApiError;
use crate::rbac::identity::{
    check_password, hash_password, login_user, validate_user_id,
};
use crate::rbac::store::StoreError;
use crate::rbac::{unauthenticated, unavailable, Rbac};
use crate::services::RequestContext;

/// The same answer for an unknown user, a wrong password and a disabled user.
const INVALID_LOGIN: &str = "Invalid username or password";

#[derive(Deserialize)]
pub struct LoginRequest {
    /// The username or the e-mail.
    username: String,
    password: String,
    /// "Keep me signed in": a token of `CUBE_RBAC_REMEMBER_TTL`.
    #[serde(default)]
    remember: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

/// Waits before answering a failure, to slow down guessing.
async fn failure(rbac: &Rbac, error: ApiError) -> ApiError {
    tokio::time::sleep(rbac.config.failure_delay).await;
    error
}

/// `{username, password, remember?}` → `{token, expiresAt, user: {id, username, name, email, platformAdmin, needsOrganization, ownedOrganizations: [{id, slug, name}]}}`;
/// `username` may be the e-mail;
/// `id` is the user's UUID.
pub async fn login(
    State(state): State<AppState>,
    request: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let rbac = rbac_of(&state)?;
    let request = body(request)?;

    // SpiceDB is asked before the password is checked, so an outage answers
    // 503 whether or not the password is right: the answer never tells a
    // correct password from a wrong one. An unknown name is asked about too
    // (it holds nothing), so an outage does not tell it from a known one; a
    // name that is not a valid id cannot be asked about, and is refused
    // below like an unknown user. The owned organizations are looked up here
    // too, and only put in the answer once the password is right.
    let user = login_user(rbac, &request.username).await?;
    let key = match &user {
        Some(user) => Some(user.id.as_str()),
        None => validate_user_id(&request.username)
            .is_ok()
            .then_some(request.username.as_str()),
    };
    // Asked for timing only: the session below asks again.
    if let Some(key) = key {
        rbac.is_platform_admin(key).await?;
        rbac.owned_organizations(key).await?;
    }

    let Some(user) = check_password(rbac, user, &request.password).await? else {
        return Err(failure(rbac, ApiError::new(StatusCode::UNAUTHORIZED, INVALID_LOGIN)).await);
    };
    Ok(Json(
        super::accounts::session(&state, rbac, &user, request.remember).await?,
    ))
}

/// `{currentPassword, newPassword}`: users change their own password. Every
/// token issued before stops working.
pub async fn change_password(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    request: Result<Json<ChangePasswordRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let rbac = rbac_of(&state)?;
    let user = ctx.user.as_deref().ok_or_else(unauthenticated)?;
    let request = body(request)?;

    let current = rbac.store.user(user).await.map_err(|e| {
        tracing::error!("RBAC store unavailable: {e}");
        unavailable()
    })?;
    if check_password(rbac, current, &request.current_password)
        .await?
        .is_none()
    {
        return Err(failure(
            rbac,
            ApiError::forbidden("The current password is not correct"),
        )
        .await);
    }

    let new_password = request.new_password;
    let hash = rbac
        .run_hashing(move || hash_password(&new_password))
        .await??;
    rbac.store
        .set_password_hash(user, &hash)
        .await
        .map_err(|e| match e {
            StoreError::NotFound => unauthenticated(),
            e => {
                tracing::error!("Cannot store a new password: {e}");
                unavailable()
            }
        })?;

    Ok(StatusCode::NO_CONTENT)
}
