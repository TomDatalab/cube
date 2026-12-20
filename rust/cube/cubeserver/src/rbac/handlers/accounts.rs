//! Accounts (`rbac::accounts`): sign up with an e-mailed code, password
//! reset, OAuth sign-in, invitations by e-mail and a new user's first
//! organization.
//!
//! Public: `GET /v1/auth/options`, `POST /v1/auth/signup/{start,verify,complete}`,
//! `POST /v1/auth/password/{forgot,verify,reset}`,
//! `GET /v1/auth/oauth/:provider/{start,callback}`, `POST /v1/auth/oauth/exchange`.
//! Behind a token: `GET /v1/me/invitations`, `POST /v1/invitations/:id/accept`,
//! `DELETE /v1/invitations/:id`, `GET|POST /v1/workspaces/:id/invitations`,
//! `POST /v1/onboarding/organization`.

use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::workspaces::{put_member, visible_workspace, ROLES};
use super::{body, caller, rbac_of, resource_id, resource_name, store_error};
use crate::app::AppState;
use crate::error::ApiError;
use crate::rbac::accounts::codes::{self, Checked, Issued, Purpose, Ticket};
use crate::rbac::accounts::mailer::Mail;
use crate::rbac::accounts::{normalize_email, username_base, Accounts, Signup};
use crate::rbac::identity::{hash_password, user_token_claims, MIN_PASSWORD_LENGTH};
use crate::rbac::store::{NewUser, StoreError, User};
use crate::rbac::{authz_error, unavailable, Rbac};
use crate::services::RequestContext;

/// Largest organization image, as a `data:` URL (about 1 MB of image).
const MAX_IMAGE_URL: usize = 1_400_000;

/// Invitation e-mails one user may send in an hour.
const MAX_INVITES_PER_HOUR: i64 = 20;

/// The cookie that ties an OAuth sign-in to the browser that started it.
const OAUTH_COOKIE: &str = "cube_oauth";

#[derive(Deserialize)]
pub struct EmailBody {
    email: String,
}

#[derive(Deserialize)]
pub struct CodeBody {
    email: String,
    code: String,
}

#[derive(Deserialize)]
pub struct CompleteSignup {
    ticket: String,
    name: String,
    password: String,
    #[serde(default)]
    remember: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetPassword {
    ticket: String,
    new_password: String,
}

#[derive(Deserialize)]
pub struct TicketBody {
    ticket: String,
}

#[derive(Deserialize)]
pub struct StartQuery {
    remember: Option<bool>,
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Onboarding {
    name: String,
    industry: Option<String>,
    image: Option<String>,
    workspace: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invite {
    email: String,
    role: String,
}

fn store_failed(e: StoreError) -> ApiError {
    store_error(e, "Conflict")
}

fn email_of(raw: &str) -> Result<String, ApiError> {
    normalize_email(raw).ok_or_else(|| ApiError::bad_request("Enter a valid e-mail address"))
}

/// `status` with a JSON body that carries more than `error`.
fn answer(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn wait_answer(seconds: i64) -> Response {
    answer(
        StatusCode::TOO_MANY_REQUESTS,
        json!({
            "error": format!("Please wait {seconds} seconds before asking for another code"),
            "retryAfter": seconds,
        }),
    )
}

async fn send_mail(accounts: &Accounts, mail: Mail) -> Result<(), ApiError> {
    let to = mail.to.clone();
    accounts.mailer.send(mail).await.map_err(|e| {
        tracing::error!(%to, "Cannot send an e-mail: {e}");
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The e-mail could not be sent. Try again in a moment.",
        )
    })
}

fn code_mail(to: &str, code: &str, purpose: Purpose) -> Mail {
    let (subject, what) = match purpose {
        Purpose::Signup => ("Your Cube verification code", "finish creating your Cube account"),
        Purpose::Reset => ("Your Cube password reset code", "reset your Cube password"),
    };
    Mail {
        to: to.to_string(),
        subject: subject.to_string(),
        text: format!(
            "Use this code to {what}:\n\n    {code}\n\nThe code expires in {} minutes. \
             If you did not ask for it, you can ignore this e-mail.\n",
            codes::CODE_TTL.num_minutes()
        ),
    }
}

/// The scheme and host the browser used, for links back to this server.
fn origin(accounts: &Accounts, headers: &HeaderMap) -> String {
    if let Some(url) = &accounts.config.public_url {
        return url.clone();
    }
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|h| h.to_str().ok())
        .unwrap_or("localhost");
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("http");
    format!("{scheme}://{host}")
}

fn base_path(state: &AppState) -> String {
    state.config.base_path.trim_end_matches('/').to_string()
}

/// What the browser keeps after a sign-in: the token and who it is for.
pub(crate) async fn session(
    state: &AppState,
    rbac: &Rbac,
    user: &User,
    remember: bool,
) -> Result<Value, ApiError> {
    let platform_admin = rbac.is_platform_admin(&user.id).await?;
    let owned = rbac.owned_organizations(&user.id).await?;
    let needs_organization = !platform_admin
        && rbac
            .authz
            .lookup_resources("organization", "view", &user.id)
            .await
            .map_err(authz_error)?
            .is_empty();
    let ttl = if remember {
        rbac.accounts().config.remember_ttl
    } else {
        rbac.config.token_ttl
    };
    let (claims, expires_at) = user_token_claims(&user.id, ttl);
    let token = state.auth.issue_token(claims).await?;
    Ok(json!({
        "token": token,
        "expiresAt": expires_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "user": {
            "id": user.id,
            "username": user.username,
            "name": user.name,
            "email": user.email,
            "platformAdmin": platform_admin,
            "needsOrganization": needs_organization,
            "canCreateOrganization": rbac.accounts().config.signup == Signup::Open,
            "ownedOrganizations": owned
                .iter()
                .map(|o| json!({ "id": o.id, "slug": o.slug, "name": o.name }))
                .collect::<Vec<_>>(),
        },
    }))
}

/// → `{signup, providers: [{id, label}], termsUrl, privacyUrl}`.
pub async fn options(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let accounts = rbac_of(&state)?.accounts();
    let c = &accounts.config;
    Ok(Json(json!({
        "signup": c.signup != Signup::Off,
        "providers": c.providers.iter().map(|p| json!({ "id": p.id, "label": p.label })).collect::<Vec<_>>(),
        "termsUrl": c.terms_url,
        "privacyUrl": c.privacy_url,
    })))
}

/// The pending invitations of `email`, newest first.
async fn invitations_of(rbac: &Rbac, email: &str) -> Result<Vec<Value>, ApiError> {
    let c = rbac.store.conn().await.map_err(store_failed)?;
    let rows = c
        .query(
            "SELECT i.id, i.role, w.id, w.name, o.id, o.name, o.image, u.name, u.username \
             FROM invitations i JOIN workspaces w ON w.id = i.workspace_id \
             JOIN organizations o ON o.id = w.organization_id \
             LEFT JOIN users u ON u.id = i.invited_by \
             WHERE i.email = $1 AND i.accepted_at IS NULL ORDER BY i.created_at DESC",
            &[&email],
        )
        .await
        .map_err(|e| store_failed(e.into()))?;
    Ok(rows
        .iter()
        .map(|r| {
            let invited_by: Option<String> = r.get::<_, Option<String>>(7).or(r.get(8));
            json!({
                "id": r.get::<_, Uuid>(0),
                "role": r.get::<_, String>(1),
                "workspace": { "id": r.get::<_, Uuid>(2), "name": r.get::<_, String>(3) },
                "organization": {
                    "id": r.get::<_, Uuid>(4),
                    "name": r.get::<_, String>(5),
                    "image": r.get::<_, Option<String>>(6),
                },
                "invitedBy": invited_by,
            })
        })
        .collect())
}

/// `{email}` → 202 `{expiresAt}`: e-mails a code. An address that already
/// has an account gets a note saying so instead (the answer is the same).
pub async fn signup_start(
    State(state): State<AppState>,
    request: Result<Json<EmailBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let rbac = rbac_of(&state)?;
    let accounts = rbac.accounts();
    let email = email_of(&body(request)?.email)?;
    if accounts.config.signup == Signup::Off {
        return Err(ApiError::forbidden(
            "Sign up is turned off. Ask an administrator for an account.",
        ));
    }
    let existing = rbac.store.user_by_email(&email).await.map_err(store_failed)?;
    if accounts.config.signup == Signup::Invite
        && existing.is_none()
        && invitations_of(rbac, &email).await?.is_empty()
    {
        return Err(ApiError::forbidden(
            "Sign up needs an invitation. Ask your organization's administrator to invite this e-mail.",
        ));
    }
    let (code, expires_at) = match codes::issue_code(&rbac.store, &email, Purpose::Signup)
        .await
        .map_err(store_failed)?
    {
        Issued::Code { code, expires_at } => (code, expires_at),
        Issued::TooSoon(s) => return Ok(wait_answer(s)),
        Issued::TooMany => return Ok(wait_answer(3600)),
    };
    let mail = if existing.is_some() {
        Mail {
            to: email.clone(),
            subject: "You already have a Cube account".into(),
            text: "Someone asked to create a Cube account with this e-mail, but you already \
                   have an account. Sign in instead, or use \"Forgot your password?\" on the \
                   sign-in page.\n"
                .into(),
        }
    } else {
        code_mail(&email, &code, Purpose::Signup)
    };
    send_mail(&accounts, mail).await?;
    Ok(answer(
        StatusCode::ACCEPTED,
        json!({ "expiresAt": expires_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true) }),
    ))
}

async fn verify(rbac: &Rbac, email: &str, code: &str, purpose: Purpose) -> Result<Result<(), Response>, ApiError> {
    match codes::check_code(&rbac.store, email, purpose, code)
        .await
        .map_err(store_failed)?
    {
        Checked::Right => Ok(Ok(())),
        Checked::Wrong(left) => {
            tokio::time::sleep(rbac.config.failure_delay).await;
            Ok(Err(answer(
                StatusCode::BAD_REQUEST,
                json!({ "error": "The code is not correct", "attemptsLeft": left }),
            )))
        }
        Checked::Void => {
            tokio::time::sleep(rbac.config.failure_delay).await;
            Ok(Err(answer(
                StatusCode::BAD_REQUEST,
                json!({ "error": "The code has expired or was tried too many times. Ask for a new one.", "attemptsLeft": 0 }),
            )))
        }
    }
}

/// `{email, code}` → `{ticket, invitations}`.
pub async fn signup_verify(
    State(state): State<AppState>,
    request: Result<Json<CodeBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let rbac = rbac_of(&state)?;
    let request = body(request)?;
    let email = email_of(&request.email)?;
    if let Err(refused) = verify(rbac, &email, &request.code, Purpose::Signup).await? {
        return Ok(refused);
    }
    let ticket = codes::issue_ticket(
        &rbac.store,
        "signup",
        &Ticket {
            email: Some(email.clone()),
            user_id: None,
            remember: false,
            name: None,
            browser: None,
        },
    )
    .await
    .map_err(store_failed)?;
    let invitations = invitations_of(rbac, &email).await?;
    Ok(Json(json!({ "ticket": ticket, "invitations": invitations })).into_response())
}

fn check_new_password(password: &str) -> Result<(), ApiError> {
    if password.chars().count() < MIN_PASSWORD_LENGTH {
        return Err(ApiError::bad_request(format!(
            "The password must have at least {MIN_PASSWORD_LENGTH} characters"
        )));
    }
    Ok(())
}

/// A new user for `email`, with a username of their own made from it.
async fn create_account(
    rbac: &Rbac,
    email: &str,
    name: Option<String>,
    password_hash: String,
) -> Result<User, ApiError> {
    let base = username_base(email);
    for n in 1..=50 {
        let username = if n == 1 { base.clone() } else { format!("{base}-{n}") };
        if rbac
            .store
            .user_by_username(&username)
            .await
            .map_err(store_failed)?
            .is_some()
        {
            continue;
        }
        match rbac
            .store
            .create_user(&NewUser {
                username,
                name: name.clone(),
                email: Some(email.to_string()),
                password_hash: password_hash.clone(),
            })
            .await
        {
            Ok(user) => return Ok(user),
            Err(StoreError::Conflict(c)) if c.contains("email") => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "An account with this e-mail already exists. Sign in instead.",
                ))
            }
            Err(StoreError::Conflict(_)) => continue,
            Err(e) => return Err(store_failed(e)),
        }
    }
    Err(ApiError::new(StatusCode::CONFLICT, "No free username is left for this e-mail"))
}

/// `{ticket, name, password, remember?}` → a session, as login answers.
pub async fn signup_complete(
    State(state): State<AppState>,
    request: Result<Json<CompleteSignup>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let rbac = rbac_of(&state)?;
    let request = body(request)?;
    let name = request.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::bad_request("Enter your name (up to 100 characters)"));
    }
    check_new_password(&request.password)?;
    let ticket = codes::take_ticket(&rbac.store, "signup", &request.ticket, None)
        .await
        .map_err(store_failed)?
        .ok_or_else(|| ApiError::bad_request("This sign-up has expired. Start again."))?;
    let email = ticket.email.unwrap_or_default();
    if rbac.store.user_by_email(&email).await.map_err(store_failed)?.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "An account with this e-mail already exists. Sign in instead.",
        ));
    }
    let password = request.password;
    let hash = rbac.run_hashing(move || hash_password(&password)).await??;
    let user = create_account(rbac, &email, Some(name), hash).await?;
    Ok(Json(session(&state, rbac, &user, request.remember).await?))
}

/// `{email}` → 202, always: a code goes out only to an enabled account.
pub async fn password_forgot(
    State(state): State<AppState>,
    request: Result<Json<EmailBody>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let rbac = rbac_of(&state)?;
    let email = email_of(&body(request)?.email)?;
    let user = rbac.store.user_by_email(&email).await.map_err(store_failed)?;
    if let Some(user) = user.filter(|u| !u.disabled) {
        let to = user.email.unwrap_or(email.clone());
        if let Issued::Code { code, .. } = codes::issue_code(&rbac.store, &email, Purpose::Reset)
            .await
            .map_err(store_failed)?
        {
            send_mail(&rbac.accounts(), code_mail(&to, &code, Purpose::Reset)).await?;
        }
    }
    Ok(StatusCode::ACCEPTED)
}

/// `{email, code}` → `{ticket}`.
pub async fn password_verify(
    State(state): State<AppState>,
    request: Result<Json<CodeBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let rbac = rbac_of(&state)?;
    let request = body(request)?;
    let email = email_of(&request.email)?;
    if let Err(refused) = verify(rbac, &email, &request.code, Purpose::Reset).await? {
        return Ok(refused);
    }
    let user = rbac
        .store
        .user_by_email(&email)
        .await
        .map_err(store_failed)?
        .filter(|u| !u.disabled)
        .ok_or_else(|| ApiError::bad_request("The code is not correct"))?;
    let ticket = codes::issue_ticket(
        &rbac.store,
        "reset",
        &Ticket {
            email: Some(email),
            user_id: Some(user.id),
            remember: false,
            name: None,
            browser: None,
        },
    )
    .await
    .map_err(store_failed)?;
    Ok(Json(json!({ "ticket": ticket })).into_response())
}

/// `{ticket, newPassword}` → 204. Every token issued before stops working.
pub async fn password_reset(
    State(state): State<AppState>,
    request: Result<Json<ResetPassword>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let rbac = rbac_of(&state)?;
    let request = body(request)?;
    check_new_password(&request.new_password)?;
    let ticket = codes::take_ticket(&rbac.store, "reset", &request.ticket, None)
        .await
        .map_err(store_failed)?
        .ok_or_else(|| ApiError::bad_request("This password reset has expired. Start again."))?;
    let password = request.new_password;
    let hash = rbac.run_hashing(move || hash_password(&password)).await??;
    let user_id = ticket.user_id.unwrap_or_default();
    rbac.store
        .set_password_hash(&user_id, &hash)
        .await
        .map_err(store_failed)?;
    // Codes verified earlier gave other reset tickets: they go too.
    codes::drop_tickets(&rbac.store, &user_id, "reset")
        .await
        .map_err(store_failed)?;
    Ok(StatusCode::NO_CONTENT)
}

fn found(location: &str) -> Response {
    (StatusCode::FOUND, [(header::LOCATION, location.to_string())]).into_response()
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// The OAuth cookie the browser sent, if any.
fn oauth_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, value)| *name == OAUTH_COOKIE && !value.is_empty())
        .map(|(_, value)| value.to_string())
}

/// `Set-Cookie` for the OAuth cookie: `value`, or `None` to drop it.
fn oauth_cookie_header(state: &AppState, accounts: &Accounts, headers: &HeaderMap, value: Option<&str>) -> String {
    let secure = if origin(accounts, headers).starts_with("https://") { "; Secure" } else { "" };
    let (value, age) = match value {
        Some(v) => (v, 1800),
        None => ("", 0),
    };
    format!(
        "{OAUTH_COOKIE}={value}; Path={}/v1/auth/oauth; Max-Age={age}; HttpOnly; SameSite=Lax{secure}",
        base_path(state)
    )
}

fn callback_url(state: &AppState, accounts: &Accounts, headers: &HeaderMap, provider: &str) -> String {
    format!(
        "{}{}/v1/auth/oauth/{provider}/callback",
        origin(accounts, headers),
        base_path(state)
    )
}

/// 302 to the provider's sign-in page.
pub async fn oauth_start(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    Query(query): Query<StartQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let rbac = rbac_of(&state)?;
    let accounts = rbac.accounts();
    let p = accounts
        .provider(&provider)
        .ok_or_else(|| ApiError::not_found("This sign-in provider is not configured"))?;
    let st = codes::random_token(24);
    let verifier = codes::random_token(48);
    // Reuse the browser's cookie when it has one: two sign-ins started
    // side by side in two tabs both come back to it.
    let browser = oauth_cookie(&headers).unwrap_or_else(|| codes::random_token(32));
    codes::save_state(
        &rbac.store,
        &st,
        p.id,
        &verifier,
        query.remember.unwrap_or(false),
        &codes::browser_hash(&browser),
    )
    .await
    .map_err(store_failed)?;
    let mut response = found(&p.authorize(&callback_url(&state, &accounts, &headers, p.id), &st, &verifier));
    let cookie = oauth_cookie_header(&state, &accounts, &headers, Some(&browser));
    response
        .headers_mut()
        .insert(header::SET_COOKIE, cookie.parse().map_err(|_| ApiError::internal())?);
    Ok(response)
}

/// The provider sends the browser back here; it goes on to the app with a
/// one-time ticket (or an error).
pub async fn oauth_callback(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    Query(query): Query<CallbackQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let rbac = rbac_of(&state)?;
    let accounts = rbac.accounts();
    let app = format!("{}/", origin(&accounts, &headers));
    let fail = |message: &str| found(&format!("{app}?oauthError={}", encode(message)));
    let Some(p) = accounts.provider(&provider) else {
        return Ok(fail("This sign-in provider is not configured"));
    };
    if let Some(error) = query.error {
        // The provider's own text is not shown: anyone can put it in a link.
        tracing::info!(provider = p.id, %error, "OAuth sign-in refused by the provider");
        return Ok(fail(if error == "access_denied" {
            "The sign-in was cancelled."
        } else {
            "The provider did not sign you in. Try again."
        }));
    }
    let (Some(code), Some(st)) = (query.code, query.state) else {
        return Ok(fail("The sign-in answer is incomplete. Try again."));
    };
    let Some(browser) = oauth_cookie(&headers).map(|c| codes::browser_hash(&c)) else {
        return Ok(fail("Start the sign-in again from this browser."));
    };
    let Some((verifier, remember)) = codes::take_state(&rbac.store, &st, p.id, &browser)
        .await
        .map_err(store_failed)?
    else {
        return Ok(fail("This sign-in has expired or was started in another browser. Try again."));
    };
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| ApiError::internal())?;
    let identity = match p
        .identity(&http, &code, &callback_url(&state, &accounts, &headers, p.id), &verifier)
        .await
    {
        Ok(identity) => identity,
        Err(e) => {
            tracing::warn!(provider = p.id, "OAuth sign-in failed: {e}");
            return Ok(fail(&e));
        }
    };
    let Some(email) = normalize_email(&identity.email) else {
        return Ok(fail("The account has no usable e-mail address"));
    };
    let user = match rbac.store.user_by_email(&email).await.map_err(store_failed)? {
        Some(user) if user.disabled => return Ok(fail("This account is disabled")),
        Some(user) => user,
        None => {
            let allowed = match accounts.config.signup {
                Signup::Open => true,
                Signup::Invite => !invitations_of(rbac, &email).await?.is_empty(),
                Signup::Off => false,
            };
            if !allowed {
                return Ok(fail(&format!("No Cube account uses {email}")));
            }
            // A password nobody knows: "Forgot your password?" sets one.
            let secret = codes::random_token(32);
            let hash = rbac.run_hashing(move || hash_password(&secret)).await??;
            match create_account(rbac, &email, identity.name.clone(), hash).await {
                Ok(user) => user,
                Err(e) => return Ok(fail(&e.body.error)),
            }
        }
    };
    let ticket = codes::issue_ticket(
        &rbac.store,
        "oauth",
        &Ticket {
            email: Some(email),
            user_id: Some(user.id),
            remember,
            name: None,
            browser: Some(browser.clone()),
        },
    )
    .await
    .map_err(store_failed)?;
    Ok(found(&format!("{app}?oauthTicket={ticket}")))
}

/// `{ticket}` → a session, for the browser the sign-in started in only.
pub async fn oauth_exchange(
    State(state): State<AppState>,
    headers: HeaderMap,
    request: Result<Json<TicketBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let rbac = rbac_of(&state)?;
    let request = body(request)?;
    let expired = || ApiError::bad_request("This sign-in has expired. Try again.");
    let browser = oauth_cookie(&headers)
        .map(|c| codes::browser_hash(&c))
        .ok_or_else(expired)?;
    let ticket = codes::take_ticket(&rbac.store, "oauth", &request.ticket, Some(&browser))
        .await
        .map_err(store_failed)?
        .ok_or_else(expired)?;
    let user = rbac
        .store
        .user(ticket.user_id.as_deref().unwrap_or_default())
        .await
        .map_err(store_failed)?
        .filter(|u| !u.disabled)
        .ok_or_else(|| ApiError::bad_request("This account is disabled"))?;
    let session = session(&state, rbac, &user, ticket.remember).await?;
    let drop = oauth_cookie_header(&state, &rbac.accounts(), &headers, None);
    Ok(([(header::SET_COOKIE, drop)], Json(session)).into_response())
}

async fn me(rbac: &Rbac, user: &str) -> Result<User, ApiError> {
    rbac.store
        .user(user)
        .await
        .map_err(|e| {
            tracing::error!("RBAC store unavailable: {e}");
            unavailable()
        })?
        .ok_or_else(crate::rbac::unauthenticated)
}

/// → `{invitations: [...]}`: those waiting for the caller's e-mail.
pub async fn my_invitations(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let me = me(rbac, user).await?;
    let invitations = match me.email.as_deref().and_then(normalize_email) {
        Some(email) => invitations_of(rbac, &email).await?,
        None => Vec::new(),
    };
    Ok(Json(json!({ "invitations": invitations })))
}

/// Makes the caller a member of the invitation's workspace, with its role.
pub async fn accept_invitation(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let not_found = || ApiError::not_found("invitation not found");
    let id = resource_id(&id, "invitation")?;
    let me = me(rbac, user).await?;
    let email = me.email.as_deref().and_then(normalize_email).ok_or_else(not_found)?;
    let row = {
        let c = rbac.store.conn().await.map_err(store_failed)?;
        c.query_opt(
            "SELECT workspace_id, role FROM invitations \
             WHERE id = $1 AND email = $2 AND accepted_at IS NULL",
            &[&id, &email],
        )
        .await
        .map_err(|e| store_failed(e.into()))?
        .ok_or_else(not_found)?
    };
    let ws_id: Uuid = row.get(0);
    let role: String = row.get(1);
    let role = ROLES.iter().copied().find(|r| *r == role).ok_or_else(not_found)?;
    let ws = rbac
        .store
        .workspace(ws_id)
        .await
        .map_err(store_failed)?
        .ok_or_else(not_found)?;
    put_member(rbac, &ws, &me.id, role).await?;
    let c = rbac.store.conn().await.map_err(store_failed)?;
    c.execute(
        "UPDATE invitations SET accepted_at = now(), accepted_by = $2 WHERE id = $1",
        &[&id, &me.id],
    )
    .await
    .map_err(|e| store_failed(e.into()))?;
    Ok(Json(json!({
        "workspace": { "id": ws.id, "name": ws.name },
        "organizationId": ws.organization_id,
        "role": role,
    })))
}

fn invitation_view(r: &tokio_postgres::Row) -> Value {
    json!({
        "id": r.get::<_, Uuid>(0),
        "email": r.get::<_, String>(1),
        "role": r.get::<_, String>(2),
        "createdAt": r.get::<_, chrono::DateTime<chrono::Utc>>(3)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    })
}

/// → `{invitations: [...]}`: those still pending: `manage`.
pub async fn workspace_invitations(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "manage", user).await?;
    let c = rbac.store.conn().await.map_err(store_failed)?;
    let rows = c
        .query(
            "SELECT id, email, role, created_at FROM invitations \
             WHERE workspace_id = $1 AND accepted_at IS NULL ORDER BY created_at DESC",
            &[&ws.id],
        )
        .await
        .map_err(|e| store_failed(e.into()))?;
    Ok(Json(json!({ "invitations": rows.iter().map(invitation_view).collect::<Vec<_>>() })))
}

/// `{email, role}` → 201: `manage`. Inviting the same address again
/// changes the role; an e-mail tells them.
pub async fn invite(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
    request: Result<Json<Invite>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let ws = visible_workspace(rbac, &id, "manage", user).await?;
    let request = body(request)?;
    let email = email_of(&request.email)?;
    let role = ROLES
        .iter()
        .copied()
        .find(|r| *r == request.role)
        .ok_or_else(|| ApiError::bad_request("The role must be owner, editor or viewer"))?;
    if !codes::allow_send(&rbac.store, user, "invite", MAX_INVITES_PER_HOUR)
        .await
        .map_err(store_failed)?
    {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            format!("You can send up to {MAX_INVITES_PER_HOUR} invitations an hour. Try again later."),
        ));
    }
    let row = rbac
        .store
        .conn()
        .await
        .map_err(store_failed)?
        .query_one(
            "INSERT INTO invitations (id, workspace_id, email, role, invited_by) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (workspace_id, email) WHERE accepted_at IS NULL \
             DO UPDATE SET role = EXCLUDED.role, invited_by = EXCLUDED.invited_by \
             RETURNING id, email, role, created_at",
            &[&Uuid::new_v4(), &ws.id, &email, &role, &user],
        )
        .await
        .map_err(|e| store_failed(e.into()))?;
    let org = rbac
        .store
        .organization(ws.organization_id)
        .await
        .map_err(store_failed)?
        .map(|o| o.name)
        .unwrap_or_default();
    let inviter = me(rbac, user).await?;
    let who = inviter.name.unwrap_or(inviter.username);
    let accounts = rbac.accounts();
    // A link only to the address the administrator configured: the
    // request's own Host (or X-Forwarded-Host) is the inviter's to choose.
    let link = match &accounts.config.public_url {
        Some(url) => format!(":\n{}/\n", url.trim_end_matches('/')),
        None => " on the Cube sign-in page.\n".to_string(),
    };
    send_mail(
        &accounts,
        Mail {
            to: email.clone(),
            subject: format!("{who} invited you to {org} on Cube"),
            text: format!(
                "{who} invited you to join the {} workspace of {org} on Cube, as {role}.\n\n\
                 Sign up or sign in with this e-mail ({email}) to accept{link}",
                ws.name,
            ),
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(invitation_view(&row))))
}

/// Withdraws a pending invitation: `manage` on its workspace.
pub async fn delete_invitation(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    let id = resource_id(&id, "invitation")?;
    let ws: Uuid = rbac
        .store
        .conn()
        .await
        .map_err(store_failed)?
        .query_opt(
            "SELECT workspace_id FROM invitations WHERE id = $1 AND accepted_at IS NULL",
            &[&id],
        )
        .await
        .map_err(|e| store_failed(e.into()))?
        .ok_or_else(|| ApiError::not_found("invitation not found"))?
        .get(0);
    visible_workspace(rbac, &ws.to_string(), "manage", user).await?;
    let c = rbac.store.conn().await.map_err(store_failed)?;
    c.execute("DELETE FROM invitations WHERE id = $1", &[&id])
        .await
        .map_err(|e| store_failed(e.into()))?;
    Ok(StatusCode::NO_CONTENT)
}

fn check_image(image: &str) -> Result<(), ApiError> {
    let ok = (image.starts_with("data:image/png;base64,")
        || image.starts_with("data:image/jpeg;base64,"))
        && image.len() <= MAX_IMAGE_URL
        && image
            .split_once(',')
            .map(|(_, data)| {
                data.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
            })
            .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "The image must be a PNG or JPEG of at most 1 MB",
        ))
    }
}

/// `{name, industry?, image?, workspace}` → 201 `{organization, workspace}`:
/// a user who belongs to no organization creates theirs and owns it.
pub async fn onboarding_organization(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    request: Result<Json<Onboarding>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (rbac, user) = caller(&state, &ctx)?;
    if rbac.accounts().config.signup != Signup::Open {
        return Err(ApiError::forbidden(
            "Ask an administrator to add you to a workspace",
        ));
    }
    let request = body(request)?;
    let name = resource_name(&request.name)?;
    let workspace = resource_name(&request.workspace)?;
    let industry = request
        .industry
        .map(|i| i.trim().to_string())
        .filter(|i| !i.is_empty());
    if industry.as_ref().is_some_and(|i| i.chars().count() > 80) {
        return Err(ApiError::bad_request("The industry is too long"));
    }
    let image = request.image.filter(|i| !i.is_empty());
    if let Some(image) = &image {
        check_image(image)?;
    }
    let belongs = !rbac
        .authz
        .lookup_resources("organization", "view", user)
        .await
        .map_err(authz_error)?
        .is_empty();
    if belongs {
        return Err(ApiError::forbidden(
            "You already belong to an organization",
        ));
    }
    let actor = super::actor(&ctx)?;
    let org = super::organizations::create_owned(&state, rbac, &name, None, user, actor).await?;
    rbac.store
        .conn()
        .await
        .map_err(store_failed)?
        .execute(
            "UPDATE organizations SET industry = $2, image = $3 WHERE id = $1",
            &[&org.id, &industry, &image],
        )
        .await
        .map_err(|e| store_failed(e.into()))?;
    let ws = super::workspaces::create_in(rbac, org.id, &workspace, actor).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "organization": {
                "id": org.id, "name": org.name, "slug": org.slug,
                "industry": industry, "image": image,
            },
            "workspace": { "id": ws.id, "name": ws.name },
        })),
    ))
}
