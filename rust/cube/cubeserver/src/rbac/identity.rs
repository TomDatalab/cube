//! Passwords (argon2id) and the user a token speaks for.

use std::sync::LazyLock;

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use serde_json::Value;

use super::{unauthenticated, unavailable, Rbac};
use crate::error::ApiError;

pub const MIN_PASSWORD_LENGTH: usize = 10;

/// Longest user id.
pub const MAX_USER_ID_LENGTH: usize = 64;

/// A user id is 1 to 64 of `a-z`, `0-9`, `_` and `-`. SpiceDB object ids
/// reject `.`, and `*` is its wildcard, so neither is ever allowed.
pub fn validate_user_id(id: &str) -> Result<(), ApiError> {
    let valid = (1..=MAX_USER_ID_LENGTH).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if valid {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!(
            "Invalid user id: use 1 to {MAX_USER_ID_LENGTH} characters among a-z, 0-9, _ and -"
        )))
    }
}

/// A username to create or rename to: a valid user id that is not shaped
/// like one ([`super::store::is_uuid`]), so it is never mistaken for an id.
pub fn validate_new_username(username: &str) -> Result<(), ApiError> {
    validate_user_id(username)?;
    if super::store::is_uuid(username) {
        return Err(ApiError::bad_request(
            "Invalid username: it cannot be a UUID",
        ));
    }
    Ok(())
}

/// argon2id with the crate's default (OWASP) parameters.
pub fn hash_password(password: &str) -> Result<String, ApiError> {
    if password.chars().count() < MIN_PASSWORD_LENGTH {
        return Err(ApiError::bad_request(format!(
            "The password must have at least {MIN_PASSWORD_LENGTH} characters"
        )));
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|e| {
            tracing::error!("Password hashing failed: {e}");
            ApiError::internal()
        })
}

/// Constant-time comparison; a malformed hash never matches.
pub fn verify_password(hash: &str, password: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

/// Checked when the user does not exist, so an unknown name costs the same
/// time as a wrong password.
/// An empty hash would fail fast and reveal the user does not exist, so this
/// panics instead; [`Rbac::with_parts`] forces it at start-up.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(b"no user has this password", &salt)
        .map(|hash| hash.to_string())
        .expect("argon2 hashes a constant password")
});

/// Computes the dummy hash now rather than on the first failed login.
pub(crate) fn prepare_dummy_hash() {
    LazyLock::force(&DUMMY_HASH);
}

/// The user who logs in as `username`, looked up before the password is
/// checked. `None` for an unknown name and for one that is not a valid
/// username (never asked about).
pub(crate) async fn login_user(
    rbac: &Rbac,
    username: &str,
) -> Result<Option<crate::rbac::store::User>, ApiError> {
    let found = if username.contains('@') {
        match super::accounts::normalize_email(username) {
            Some(email) => rbac.store.user_by_email(&email).await,
            None => return Ok(None),
        }
    } else if validate_user_id(username).is_err() {
        return Ok(None);
    } else {
        rbac.store.user_by_username(username).await
    };
    found.map_err(|e| {
        tracing::error!("RBAC store unavailable: {e}");
        unavailable()
    })
}

/// `user` when `password` is theirs and they are enabled.
///
/// A missing user is checked against a dummy hash so its answer takes as
/// long as a wrong password.
pub(crate) async fn check_password(
    rbac: &Rbac,
    user: Option<crate::rbac::store::User>,
    password: &str,
) -> Result<Option<crate::rbac::store::User>, ApiError> {
    let hash = match &user {
        Some(user) => user.password_hash.clone(),
        None => DUMMY_HASH.clone(),
    };
    let password = password.to_string();
    let matches = rbac
        .run_hashing(move || verify_password(&hash, &password))
        .await?;

    Ok(user.filter(|user| matches && !user.disabled))
}

/// Who a token speaks for.
#[derive(Debug, Clone)]
pub struct Identity {
    /// The user's UUID.
    pub id: String,
    pub username: String,
    pub platform_admin: bool,
}

/// Resolve o usuário do token: 401 sem `sub`, usuário inexistente/desativado,
/// ou `iat` < password_changed_at.
///
/// `sub` is the user's UUID; a token issued before users had one names the
/// username instead, and still works until it expires, unless the username
/// changed after it was issued (`username_changed_at`).
pub async fn resolve_identity(
    rbac: &Rbac,
    security_context: &Value,
) -> Result<Identity, ApiError> {
    let sub = security_context
        .get("sub")
        .and_then(Value::as_str)
        .filter(|sub| super::store::is_uuid(sub) || validate_user_id(sub).is_ok())
        .ok_or_else(unauthenticated)?;
    // Tokens without `iat` cannot be compared with the last password change.
    let issued_at = security_context
        .get("iat")
        .and_then(Value::as_f64)
        .ok_or_else(unauthenticated)?;

    let user = rbac
        .store
        .resolve_user(sub)
        .await
        .map_err(|e| {
            tracing::error!("RBAC store unavailable: {e}");
            unavailable()
        })?
        .filter(|user| !user.disabled)
        .ok_or_else(unauthenticated)?;

    // `iat` carries milliseconds (see `issue_user_token`), so a login right
    // after a password change is not mistaken for an older token.
    if iat_millis(issued_at) < user.password_changed_at.timestamp_millis() {
        return Err(unauthenticated());
    }
    // A legacy `sub` names the user by username. Once that username changed
    // it may belong to someone else (a rename, a swap), so such a token
    // issued before the change is void; one naming the UUID is not affected.
    if !super::store::is_uuid(sub)
        && user
            .username_changed_at
            .is_some_and(|at| iat_millis(issued_at) < at.timestamp_millis())
    {
        return Err(unauthenticated());
    }

    let platform_admin = rbac.is_platform_admin(&user.id).await?;
    Ok(Identity {
        id: user.id,
        username: user.username,
        platform_admin,
    })
}

/// `true` once the token's `exp` (a NumericDate, seconds) has passed. A
/// long-lived connection (a WebSocket) authenticated once checks it again
/// before every method. Tokens without `exp` never expire here.
pub fn token_expired(security_context: &Value) -> bool {
    let Some(exp) = security_context.get("exp").and_then(Value::as_f64) else {
        return false;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(f64::MAX);
    exp <= now
}

/// Milliseconds of a NumericDate. Rounded, not truncated: `x.123` is stored
/// as a float slightly below or above it.
fn iat_millis(iat: f64) -> i64 {
    (iat * 1000.0).round() as i64
}

/// Claims of a token for the user whose UUID is `user`, valid for `ttl`:
/// `{sub, iat, exp}`.
///
/// `iat` is a NumericDate with millisecond precision (RFC 7519 allows
/// fractions), compared with `password_changed_at` on every request.
pub fn user_token_claims(
    user: &str,
    ttl: std::time::Duration,
) -> (
    serde_json::Map<String, Value>,
    chrono::DateTime<chrono::Utc>,
) {
    let now = chrono::Utc::now();
    let expires_at = now + chrono::Duration::seconds(ttl.as_secs() as i64);
    let mut claims = serde_json::Map::new();
    claims.insert("sub".into(), Value::from(user));
    claims.insert(
        "iat".into(),
        Value::from(now.timestamp_millis() as f64 / 1000.0),
    );
    claims.insert("exp".into(), Value::from(expires_at.timestamp()));
    (claims, expires_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_ids() {
        for good in ["ann", "a", "tom_datalab", "svc-etl-01", &"a".repeat(64)] {
            assert!(validate_user_id(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "Ana",
            "a b",
            "a.b",
            "*",
            "user:*",
            "ann\n",
            "jos\u{e9}",
            &"a".repeat(65),
        ] {
            let err = validate_user_id(bad).unwrap_err();
            assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn iat_round_trips_to_the_millisecond() {
        let base = chrono::Utc::now().timestamp_millis();
        for ms in base..base + 5000 {
            assert_eq!(iat_millis(ms as f64 / 1000.0), ms);
        }
        let (claims, _) = user_token_claims("ann", std::time::Duration::from_secs(60));
        assert!(claims["iat"].as_f64().unwrap() >= base as f64 / 1000.0);
    }
}
