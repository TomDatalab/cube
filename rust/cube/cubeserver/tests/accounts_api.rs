//! Accounts through the HTTP API: sign up with an e-mailed code, password
//! reset, "keep me signed in", OAuth sign-in, invitations and the first
//! organization of a new user.
//!
//! Runs only when `CUBE_TEST_PG_URL` points at a Postgres server (each test in
//! its own throw-away database); SpiceDB is the in-memory fake and e-mails are
//! captured.

mod support;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use cubeauth::AuthConfig;
use cubeserver::auth_adapter::CubeAuthService;
use cubeserver::rbac::accounts::mailer::CaptureMailer;
use cubeserver::rbac::accounts::oauth::{Kind, Provider};
use cubeserver::rbac::accounts::{Accounts, AccountsConfig, Signup};
use cubeserver::rbac::config::RbacConfig;
use cubeserver::rbac::testing::FakeAuthz;
use cubeserver::rbac::Rbac;
use cubeserver::services::{AlwaysHealthy, MetaService, RequestContext, UnimplementedQueryService};
use cubeserver::{build_app, ApiError, AppState, ServerConfig};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use support::TestDb;
use tower::ServiceExt;

const SECRET: &str = "accounts-test-secret";
const ADMIN: &str = "admin";
const ADMIN_PASSWORD: &str = "admin-password-1";

#[derive(Debug)]
struct NoMeta;

#[async_trait]
impl MetaService for NoMeta {
    async fn meta(&self, _: &RequestContext, _: bool) -> Result<Value, ApiError> {
        Ok(json!({ "cubes": [] }))
    }
}

fn rbac_config() -> RbacConfig {
    RbacConfig {
        spicedb_endpoint: "http://unused".into(),
        preshared_key: "unused".into(),
        db_url: "postgres://unused".into(),
        admins: vec![ADMIN.into()],
        admin_password: Some(ADMIN_PASSWORD.into()),
        token_ttl: Duration::from_secs(3600),
        failure_delay: Duration::ZERO,
        max_concurrent_hashes: 4,
        hash_queue_wait: Duration::from_secs(2),
        secret_key: cubeserver::rbac::secrets::SecretKey::from_base64(
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        )
        .unwrap(),
        sync_user: "sofiadb-sync".into(),
    }
}

struct Env {
    router: axum::Router,
    rbac: Arc<Rbac>,
    mail: Arc<CaptureMailer>,
}

async fn env(db: &TestDb, config: AccountsConfig) -> Env {
    let authz = Arc::new(FakeAuthz::new());
    let rbac = Arc::new(
        Rbac::with_parts(authz, db.store.clone(), rbac_config())
            .await
            .expect("rbac starts"),
    );
    let mail = CaptureMailer::new();
    rbac.accounts
        .set(Arc::new(Accounts {
            config,
            mailer: mail.clone(),
        }))
        .unwrap();
    let state = AppState {
        config: Arc::new(ServerConfig::default()),
        query_config: Arc::new(cubequery::QueryConfig::default()),
        auth: Arc::new(CubeAuthService::new(
            AuthConfig::builder()
                .api_secret(SECRET)
                .enforce_security_checks(true)
                .default_api_scopes(["graphql", "meta", "data", "sql", "data_sources"])
                .build(),
        )),
        meta: Arc::new(NoMeta),
        health: Arc::new(AlwaysHealthy),
        query: Arc::new(UnimplementedQueryService),
        pre_aggregations: Arc::new(cubeserver::services::UnimplementedPreAggregationService),
        sql_conversion: Arc::new(cubeserver::services::UnimplementedSqlConversionService),
        graphql: Default::default(),
        model_index: Default::default(),
        model_runtime: None,
        model_writer: None,
        ws: Default::default(),
        tenants: None,
        rbac: Some(rbac.clone()),
    };
    Env {
        router: build_app(state),
        rbac,
        mail,
    }
}

async fn raw(
    router: &axum::Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> axum::response::Response {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "cube.test");
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

async fn raw_with(
    router: &axum::Router,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> axum::response::Response {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "cube.test");
    for (k, v) in headers {
        request = request.header(*k, *v);
    }
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

async fn json_of(response: axum::response::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn send(
    router: &axum::Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = raw(router, method, path, token, body).await;
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn post(env: &Env, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    send(&env.router, Method::POST, path, token, Some(body)).await
}

async fn get(env: &Env, path: &str, token: Option<&str>) -> (StatusCode, Value) {
    send(&env.router, Method::GET, path, token, None).await
}

/// Signs `email` up and answers the session.
async fn sign_up(env: &Env, email: &str, password: &str) -> Value {
    let (status, body) = post(env, "/cube/v1/auth/signup/start", None, json!({ "email": email })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let code = env.mail.last_code(email).expect("a code was e-mailed");
    let (status, body) = post(
        env,
        "/cube/v1/auth/signup/verify",
        None,
        json!({ "email": email, "code": code }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ticket = body["ticket"].as_str().unwrap().to_string();
    let (status, body) = post(
        env,
        "/cube/v1/auth/signup/complete",
        None,
        json!({ "ticket": ticket, "name": "New Person", "password": password }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn admin_token(env: &Env) -> String {
    let (status, body) = post(
        env,
        "/cube/v1/auth/login",
        None,
        json!({ "username": ADMIN, "password": ADMIN_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["token"].as_str().unwrap().to_string()
}

macro_rules! db {
    () => {
        match TestDb::create().await {
            Some(db) => db,
            None => return,
        }
    };
}

#[tokio::test]
async fn options_say_what_the_sign_in_page_offers() {
    let db = db!();
    let env = env(
        &db,
        AccountsConfig {
            terms_url: Some("https://example.com/terms".into()),
            ..Default::default()
        },
    )
    .await;
    let (status, body) = get(&env, "/cube/v1/auth/options", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["signup"], true);
    assert_eq!(body["providers"], json!([]));
    assert_eq!(body["termsUrl"], "https://example.com/terms");
    assert_eq!(body["privacyUrl"], Value::Null);
    db.drop_db().await;
}

#[tokio::test]
async fn sign_up_with_an_emailed_code_then_sign_in_by_email_or_username() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    let session = sign_up(&env, "Ann.Lee@Example.com", "a-long-password-1").await;
    assert!(session["token"].is_string());
    assert_eq!(session["user"]["username"], "ann-lee");
    assert_eq!(session["user"]["name"], "New Person");
    assert_eq!(session["user"]["email"], "ann.lee@example.com");

    // The code e-mail names the product, never another brand.
    let mail = &env.mail.to("ann.lee@example.com")[0];
    assert!(mail.subject.contains("Cube"), "{}", mail.subject);

    for login in ["ann.lee@example.com", "ANN.LEE@example.com", "ann-lee"] {
        let (status, body) = post(
            &env,
            "/cube/v1/auth/login",
            None,
            json!({ "username": login, "password": "a-long-password-1" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{login}: {body}");
    }

    db.drop_db().await;
}

#[tokio::test]
async fn an_existing_email_gets_no_code_to_sign_up_again() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    sign_up(&env, "bob@example.com", "a-long-password-1").await;
    let before = env.mail.to("bob@example.com").len();
    let (status, _) = post(&env, "/cube/v1/auth/signup/start", None, json!({ "email": "bob@example.com" })).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let mails = env.mail.to("bob@example.com");
    assert_eq!(mails.len(), before + 1);
    let last = mails.last().unwrap();
    assert!(last.text.contains("already have an account"), "{}", last.text);
    assert!(cubeserver::rbac::accounts::mailer::code_in(&last.text).is_none());
    db.drop_db().await;
}

#[tokio::test]
async fn a_wrong_code_costs_a_try_and_five_void_it() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    let (status, _) = post(&env, "/cube/v1/auth/signup/start", None, json!({ "email": "cy@example.com" })).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let code = env.mail.last_code("cy@example.com").unwrap();
    let wrong = if code == "000000" { "111111" } else { "000000" };
    let (status, body) = post(
        &env,
        "/cube/v1/auth/signup/verify",
        None,
        json!({ "email": "cy@example.com", "code": wrong }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["attemptsLeft"], 4);
    for _ in 0..4 {
        post(&env, "/cube/v1/auth/signup/verify", None, json!({ "email": "cy@example.com", "code": wrong })).await;
    }
    let (status, body) = post(
        &env,
        "/cube/v1/auth/signup/verify",
        None,
        json!({ "email": "cy@example.com", "code": code }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"].as_str().unwrap().contains("expired"), "{body}");

    // Asking again at once is refused, with the wait.
    let (status, body) = post(&env, "/cube/v1/auth/signup/start", None, json!({ "email": "cy@example.com" })).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(body["retryAfter"].as_i64().unwrap() > 0);
    db.drop_db().await;
}

#[tokio::test]
async fn keep_me_signed_in_gives_a_longer_session() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    sign_up(&env, "dee@example.com", "a-long-password-1").await;
    let expiry = |body: &Value| {
        chrono::DateTime::parse_from_rfc3339(body["expiresAt"].as_str().unwrap())
            .unwrap()
            .timestamp()
            - chrono::Utc::now().timestamp()
    };
    let (_, short) = post(&env, "/cube/v1/auth/login", None, json!({ "username": "dee@example.com", "password": "a-long-password-1" })).await;
    let (_, long) = post(&env, "/cube/v1/auth/login", None, json!({ "username": "dee@example.com", "password": "a-long-password-1", "remember": true })).await;
    assert!(expiry(&short) <= 3600, "{short}");
    assert!(expiry(&long) > 29 * 24 * 3600, "{long}");
    db.drop_db().await;
}

#[tokio::test]
async fn a_forgotten_password_is_reset_with_a_code_and_old_tokens_stop() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    let session = sign_up(&env, "eve@example.com", "a-long-password-1").await;
    let old = session["token"].as_str().unwrap().to_string();

    // An unknown address answers the same, and gets nothing.
    let (status, _) = post(&env, "/cube/v1/auth/password/forgot", None, json!({ "email": "nobody@example.com" })).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(env.mail.to("nobody@example.com").is_empty());

    let (status, _) = post(&env, "/cube/v1/auth/password/forgot", None, json!({ "email": "EVE@example.com" })).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let code = env.mail.last_code("eve@example.com").unwrap();
    let (status, body) = post(&env, "/cube/v1/auth/password/verify", None, json!({ "email": "eve@example.com", "code": code })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ticket = body["ticket"].as_str().unwrap().to_string();

    // A reset ticket does not finish a sign up (and stays usable).
    let (status, _) = post(&env, "/cube/v1/auth/signup/complete", None, json!({ "ticket": ticket, "name": "x", "password": "a-long-password-2" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Tokens are checked to the second: the reset must come after.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let (status, body) = post(&env, "/cube/v1/auth/password/reset", None, json!({ "ticket": ticket, "newPassword": "a-long-password-2" })).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, _) = get(&env, "/cube/v1/me/invitations", Some(&old)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = post(&env, "/cube/v1/auth/login", None, json!({ "username": "eve@example.com", "password": "a-long-password-2" })).await;
    assert_eq!(status, StatusCode::OK);
    db.drop_db().await;
}

#[tokio::test]
async fn a_new_user_creates_their_organization_once() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    let session = sign_up(&env, "fay@example.com", "a-long-password-1").await;
    let token = session["token"].as_str().unwrap();
    assert_eq!(session["user"]["needsOrganization"], true);

    let png = "data:image/png;base64,iVBORw0KGgo=";
    let (status, body) = post(
        &env,
        "/cube/v1/onboarding/organization",
        Some(token),
        json!({ "name": "Fay Labs", "industry": "Energy", "image": png, "workspace": "Analytics" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["organization"]["name"], "Fay Labs");
    assert_eq!(body["organization"]["industry"], "Energy");
    assert_eq!(body["organization"]["image"], png);
    assert_eq!(body["workspace"]["name"], "Analytics");

    let (status, body) = get(&env, "/cube/v1/organizations", Some(token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["organizations"][0]["name"], "Fay Labs");
    let ws = body["organizations"][0]["id"].as_str().unwrap().to_string();
    let (status, body) = get(&env, &format!("/cube/v1/organizations/{ws}/workspaces"), Some(token)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["workspaces"][0]["name"], "Analytics");

    let (_, login) = post(&env, "/cube/v1/auth/login", None, json!({ "username": "fay@example.com", "password": "a-long-password-1" })).await;
    assert_eq!(login["user"]["needsOrganization"], false);

    let (status, _) = post(
        &env,
        "/cube/v1/onboarding/organization",
        Some(token),
        json!({ "name": "Second", "workspace": "W" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Anything but a PNG or a JPEG image is refused.
    let other = sign_up(&env, "gil@example.com", "a-long-password-1").await;
    let (status, _) = post(
        &env,
        "/cube/v1/onboarding/organization",
        other["token"].as_str(),
        json!({ "name": "Gil", "image": "data:text/html;base64,PGI+", "workspace": "W" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    db.drop_db().await;
}

#[tokio::test]
async fn an_invitation_shows_at_sign_up_and_makes_a_member() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    let owner = sign_up(&env, "own@example.com", "a-long-password-1").await;
    let owner_token = owner["token"].as_str().unwrap().to_string();
    let (_, created) = post(
        &env,
        "/cube/v1/onboarding/organization",
        Some(&owner_token),
        json!({ "name": "Acme", "workspace": "Sales" }),
    )
    .await;
    let ws = created["workspace"]["id"].as_str().unwrap().to_string();

    let (status, body) = post(
        &env,
        &format!("/cube/v1/workspaces/{ws}/invitations"),
        Some(&owner_token),
        json!({ "email": "New@Example.com", "role": "editor" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["email"], "new@example.com");
    let invite_mail = env.mail.to("new@example.com").pop().expect("an invitation e-mail");
    assert!(invite_mail.text.contains("Acme"), "{}", invite_mail.text);

    let (status, body) = get(&env, &format!("/cube/v1/workspaces/{ws}/invitations"), Some(&owner_token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["invitations"].as_array().unwrap().len(), 1);

    // Someone without `manage` on the workspace cannot invite.
    let stranger = sign_up(&env, "str@example.com", "a-long-password-1").await;
    let (status, _) = post(
        &env,
        &format!("/cube/v1/workspaces/{ws}/invitations"),
        stranger["token"].as_str(),
        json!({ "email": "x@example.com", "role": "viewer" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The code check already tells the newcomer about it.
    post(&env, "/cube/v1/auth/signup/start", None, json!({ "email": "new@example.com" })).await;
    let code = env.mail.last_code("new@example.com").unwrap();
    let (_, verified) = post(&env, "/cube/v1/auth/signup/verify", None, json!({ "email": "new@example.com", "code": code })).await;
    assert_eq!(verified["invitations"][0]["organization"]["name"], "Acme");
    assert_eq!(verified["invitations"][0]["workspace"]["name"], "Sales");
    let (_, session) = post(
        &env,
        "/cube/v1/auth/signup/complete",
        None,
        json!({ "ticket": verified["ticket"], "name": "New", "password": "a-long-password-1" }),
    )
    .await;
    let token = session["token"].as_str().unwrap().to_string();

    let (_, mine) = get(&env, "/cube/v1/me/invitations", Some(&token)).await;
    let id = mine["invitations"][0]["id"].as_str().unwrap().to_string();

    // Not someone else's invitation.
    let (status, _) = post(&env, &format!("/cube/v1/invitations/{id}/accept"), stranger["token"].as_str(), json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = post(&env, &format!("/cube/v1/invitations/{id}/accept"), Some(&token), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, members) = get(&env, &format!("/cube/v1/workspaces/{ws}/members"), Some(&owner_token)).await;
    let roles: Vec<(String, String)> = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["username"].as_str().unwrap_or("").to_string(), m["role"].as_str().unwrap().to_string()))
        .collect();
    assert!(roles.contains(&("new".to_string(), "editor".to_string())), "{roles:?}");

    let (_, mine) = get(&env, "/cube/v1/me/invitations", Some(&token)).await;
    assert_eq!(mine["invitations"], json!([]));
    let (status, _) = post(&env, &format!("/cube/v1/invitations/{id}/accept"), Some(&token), json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    db.drop_db().await;
}

#[tokio::test]
async fn invite_only_sign_up_refuses_an_address_with_no_invitation() {
    let db = db!();
    let env = env(
        &db,
        AccountsConfig {
            signup: Signup::Invite,
            ..Default::default()
        },
    )
    .await;
    let (_, options) = get(&env, "/cube/v1/auth/options", None).await;
    assert_eq!(options["signup"], true);
    let (status, body) = post(&env, "/cube/v1/auth/signup/start", None, json!({ "email": "out@example.com" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(env.mail.to("out@example.com").is_empty());
    let _ = admin_token(&env).await;
    db.drop_db().await;
}

/// A provider that answers like GitHub, on a local port.
async fn fake_github(email: &'static str) -> String {
    use axum::routing::{get, post};
    let app = axum::Router::new()
        .route(
            "/token",
            post(|body: String| async move {
                if body.contains("code=good") && body.contains("code_verifier=") {
                    axum::Json(json!({ "access_token": "at" }))
                } else {
                    axum::Json(json!({ "error": "bad_verification_code" }))
                }
            }),
        )
        .route(
            "/user",
            get(|| async { axum::Json(json!({ "login": "octo", "name": "Octo Cat" })) }),
        )
        .route(
            "/user/emails",
            get(move || async move {
                axum::Json(json!([
                    { "email": "other@example.com", "primary": false, "verified": true },
                    { "email": email, "primary": true, "verified": true }
                ]))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn github(base: &str) -> Provider {
    Provider {
        id: "github",
        label: "GitHub",
        kind: Kind::GitHub,
        client_id: "client".into(),
        client_secret: "not-a-real-secret".into(),
        authorize_url: format!("{base}/authorize"),
        token_url: format!("{base}/token"),
        userinfo_url: format!("{base}/user"),
        emails_url: Some(format!("{base}/user/emails")),
        scope: "read:user user:email",
        tenant: None,
    }
}

fn query_param(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

#[tokio::test]
async fn github_sign_in_creates_the_account_then_signs_it_in_again() {
    let db = db!();
    let base = fake_github("Octo@Example.com").await;
    let env = env(
        &db,
        AccountsConfig {
            providers: vec![github(&base)],
            public_url: Some("https://cube.example".into()),
            ..Default::default()
        },
    )
    .await;
    let (_, options) = get(&env, "/cube/v1/auth/options", None).await;
    assert_eq!(options["providers"], json!([{ "id": "github", "label": "GitHub" }]));

    for round in 0..2 {
        let start = raw(&env.router, Method::GET, "/cube/v1/auth/oauth/github/start?remember=true", None, None).await;
        assert_eq!(start.status(), StatusCode::FOUND);
        let cookie = start.headers()[header::SET_COOKIE].to_str().unwrap().to_string();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"), "{cookie}");
        let cookie = cookie.split(';').next().unwrap().to_string();
        let to = start.headers()[header::LOCATION].to_str().unwrap().to_string();
        assert!(to.starts_with(&format!("{base}/authorize?")), "{to}");
        assert!(to.contains("redirect_uri=https%3A%2F%2Fcube.example%2Fcube%2Fv1%2Fauth%2Foauth%2Fgithub%2Fcallback"), "{to}");
        let state = query_param(&to, "state").unwrap();

        let back = raw_with(
            &env.router,
            Method::GET,
            &format!("/cube/v1/auth/oauth/github/callback?code=good&state={state}"),
            &[("cookie", &cookie)],
            None,
        )
        .await;
        assert_eq!(back.status(), StatusCode::FOUND);
        let app = back.headers()[header::LOCATION].to_str().unwrap().to_string();
        assert!(app.starts_with("https://cube.example/?oauthTicket="), "{app}");
        let ticket = query_param(&app, "oauthTicket").unwrap();

        // Another browser (no cookie) cannot use the ticket.
        let (status, _) = post(&env, "/cube/v1/auth/oauth/exchange", None, json!({ "ticket": ticket })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, session) = json_of(
            raw_with(&env.router, Method::POST, "/cube/v1/auth/oauth/exchange", &[("cookie", &cookie)], Some(json!({ "ticket": ticket }))).await,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{session}");
        assert_eq!(session["user"]["email"], "octo@example.com");
        assert_eq!(session["user"]["username"], "octo");
        if round == 0 {
            assert_eq!(session["user"]["name"], "Octo Cat");
        }
        // A ticket works once.
        let (status, _) = json_of(
            raw_with(&env.router, Method::POST, "/cube/v1/auth/oauth/exchange", &[("cookie", &cookie)], Some(json!({ "ticket": ticket }))).await,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // The state too.
        let again = raw_with(
            &env.router,
            Method::GET,
            &format!("/cube/v1/auth/oauth/github/callback?code=good&state={state}"),
            &[("cookie", &cookie)],
            None,
        )
        .await;
        let to = again.headers()[header::LOCATION].to_str().unwrap().to_string();
        assert!(to.contains("oauthError="), "{to}");
    }
    let users = env.rbac.store.search_users(&Default::default()).await.unwrap();
    assert_eq!(users.items.iter().filter(|u| u.email.as_deref() == Some("octo@example.com")).count(), 1);
    db.drop_db().await;
}

#[tokio::test]
async fn an_unknown_provider_is_not_found() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    let start = raw(&env.router, Method::GET, "/cube/v1/auth/oauth/google/start", None, None).await;
    assert_eq!(start.status(), StatusCode::NOT_FOUND);
    db.drop_db().await;
}

#[tokio::test]
async fn an_oauth_callback_from_another_browser_signs_nobody_in() {
    let db = db!();
    let base = fake_github("victim@example.com").await;
    let env = env(
        &db,
        AccountsConfig {
            providers: vec![github(&base)],
            ..Default::default()
        },
    )
    .await;
    let start = raw(&env.router, Method::GET, "/cube/v1/auth/oauth/github/start", None, None).await;
    let to = start.headers()[header::LOCATION].to_str().unwrap().to_string();
    let state = query_param(&to, "state").unwrap();
    // The link is opened in a browser that never started this sign-in.
    let back = raw_with(
        &env.router,
        Method::GET,
        &format!("/cube/v1/auth/oauth/github/callback?code=good&state={state}"),
        &[("cookie", "cube_oauth=someone-else")],
        None,
    )
    .await;
    let to = back.headers()[header::LOCATION].to_str().unwrap().to_string();
    assert!(to.contains("oauthError="), "{to}");
    assert!(!to.contains("oauthTicket="), "{to}");
    db.drop_db().await;
}

#[tokio::test]
async fn a_provider_error_text_is_not_echoed() {
    let db = db!();
    let base = fake_github("x@example.com").await;
    let env = env(&db, AccountsConfig { providers: vec![github(&base)], ..Default::default() }).await;
    let back = raw(
        &env.router,
        Method::GET,
        "/cube/v1/auth/oauth/github/callback?error=access_denied&error_description=Call%20support%20at%20555",
        None,
        None,
    )
    .await;
    let to = back.headers()[header::LOCATION].to_str().unwrap().to_string();
    assert!(!to.contains("555"), "{to}");
    db.drop_db().await;
}

#[tokio::test]
async fn invitation_links_never_follow_a_forwarded_host_and_invites_are_limited() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    let owner = sign_up(&env, "own@example.com", "a-long-password-1").await;
    let token = owner["token"].as_str().unwrap().to_string();
    let (_, created) = post(&env, "/cube/v1/onboarding/organization", Some(&token), json!({ "name": "Acme", "workspace": "Sales" })).await;
    let ws = created["workspace"]["id"].as_str().unwrap().to_string();
    let bearer = format!("Bearer {token}");
    let response = raw_with(
        &env.router,
        Method::POST,
        &format!("/cube/v1/workspaces/{ws}/invitations"),
        &[("authorization", &bearer), ("x-forwarded-host", "evil.example")],
        Some(json!({ "email": "a@example.com", "role": "viewer" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let mail = env.mail.to("a@example.com").pop().unwrap();
    assert!(!mail.text.contains("evil.example"), "{}", mail.text);

    let mut refused = None;
    for n in 0..40 {
        let (status, _) = post(
            &env,
            &format!("/cube/v1/workspaces/{ws}/invitations"),
            Some(&token),
            json!({ "email": format!("p{n}@example.com"), "role": "viewer" }),
        )
        .await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            refused = Some(n);
            break;
        }
    }
    assert!(refused.is_some(), "invitations are not limited");
    db.drop_db().await;
}

#[tokio::test]
async fn without_open_sign_up_a_user_cannot_create_an_organization() {
    let db = db!();
    let env = env(&db, AccountsConfig { signup: Signup::Invite, ..Default::default() }).await;
    let admin = admin_token(&env).await;
    let (status, body) = post(
        &env,
        "/cube/v1/users",
        Some(&admin),
        json!({ "id": "lone", "name": "Lone", "email": "lone@example.com", "password": "a-long-password-1" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, session) = post(&env, "/cube/v1/auth/login", None, json!({ "username": "lone", "password": "a-long-password-1" })).await;
    let (status, _) = post(
        &env,
        "/cube/v1/onboarding/organization",
        session["token"].as_str(),
        json!({ "name": "Mine", "workspace": "W" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    db.drop_db().await;
}

#[tokio::test]
async fn sign_up_requests_do_not_use_up_the_password_reset_codes() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    sign_up(&env, "vic@example.com", "a-long-password-1").await;
    // Someone asks to sign the address up again and again.
    for _ in 0..6 {
        let c = support::connect(&support::with_db(&db.admin_url, &db.name)).await;
        c.execute("UPDATE auth_codes SET created_at = now() - interval '1 minute'", &[]).await.unwrap();
        drop(c);
        post(&env, "/cube/v1/auth/signup/start", None, json!({ "email": "vic@example.com" })).await;
    }
    let before = env.mail.to("vic@example.com").len();
    post(&env, "/cube/v1/auth/password/forgot", None, json!({ "email": "vic@example.com" })).await;
    let mails = env.mail.to("vic@example.com");
    assert_eq!(mails.len(), before + 1);
    assert!(mails.last().unwrap().subject.contains("password reset"));
    db.drop_db().await;
}

#[tokio::test]
async fn a_finished_reset_voids_the_other_reset_tickets() {
    let db = db!();
    let env = env(&db, AccountsConfig::default()).await;
    sign_up(&env, "rae@example.com", "a-long-password-1").await;
    let mut tickets = Vec::new();
    for _ in 0..2 {
        let c = support::connect(&support::with_db(&db.admin_url, &db.name)).await;
        c.execute("UPDATE auth_codes SET created_at = now() - interval '1 minute'", &[]).await.unwrap();
        drop(c);
        post(&env, "/cube/v1/auth/password/forgot", None, json!({ "email": "rae@example.com" })).await;
        let code = env.mail.last_code("rae@example.com").unwrap();
        let (_, body) = post(&env, "/cube/v1/auth/password/verify", None, json!({ "email": "rae@example.com", "code": code })).await;
        tickets.push(body["ticket"].as_str().unwrap().to_string());
    }
    let (status, _) = post(&env, "/cube/v1/auth/password/reset", None, json!({ "ticket": tickets[0], "newPassword": "a-long-password-2" })).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = post(&env, "/cube/v1/auth/password/reset", None, json!({ "ticket": tickets[1], "newPassword": "a-long-password-3" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    db.drop_db().await;
}
