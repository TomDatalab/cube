//! RBAC through the HTTP API: login, password changes and the identity every
//! authenticated request carries.
//!
//! The tests that need users run only when `CUBE_TEST_PG_URL` points at a
//! Postgres server (each in its own throw-away database); SpiceDB is the
//! in-memory fake.

mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use cubeauth::AuthConfig;
use cubeserver::auth_adapter::CubeAuthService;
use cubeserver::planner_adapter::{DataSources, PlannerQueryService};
use cubeserver::rbac::config::{check_rbac_compatible, RbacConfig};
use cubeserver::rbac::enforce::WORKSPACE_REQUIRED;
use cubeserver::rbac::identity::{hash_password, verify_password};
use cubeserver::rbac::store::{ConnectionOrigin, Store};
use cubeserver::rbac::testing::FakeAuthz;
use cubeserver::rbac::{Authz, ObjectRef, Rbac, Relationship, RelationshipFilter};
use cubeserver::services::{
    AlwaysHealthy, MetaService, NormalizedRequest, QueryService, RequestContext,
    UnimplementedQueryService,
};
use cubeserver::{build_app, ApiError, AppState, ServerConfig};
use http_body_util::BodyExt;
use serde_json::{json, Map, Value};
use support::TestDb;
use tower::ServiceExt;

const SECRET: &str = "rbac-test-secret";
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

fn auth_config() -> AuthConfig {
    AuthConfig::builder()
        .api_secret(SECRET)
        .enforce_security_checks(true)
        // `data_sources`, `execute` and `jobs` too, so a 403 there comes from
        // the RBAC check.
        .default_api_scopes([
            "graphql",
            "meta",
            "data",
            "sql",
            "data_sources",
            "execute",
            "jobs",
        ])
        .build()
}

fn rbac_config(failure_delay: Duration) -> RbacConfig {
    RbacConfig {
        spicedb_endpoint: "http://unused".into(),
        preshared_key: "unused".into(),
        db_url: "postgres://unused".into(),
        admins: vec![ADMIN.into()],
        admin_password: Some(ADMIN_PASSWORD.into()),
        token_ttl: Duration::from_secs(3600),
        failure_delay,
        max_concurrent_hashes: 4,
        hash_queue_wait: Duration::from_secs(2),
        secret_key: cubeserver::rbac::secrets::SecretKey::from_base64(
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        )
        .unwrap(),
        sync_user: "sofiadb-sync".into(),
    }
}

fn state(rbac: Option<Arc<Rbac>>) -> AppState {
    state_with(rbac, ServerConfig::default())
}

fn state_with(rbac: Option<Arc<Rbac>>, config: ServerConfig) -> AppState {
    AppState {
        config: Arc::new(config),
        query_config: Arc::new(cubequery::QueryConfig::default()),
        auth: Arc::new(CubeAuthService::new(auth_config())),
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
        rbac,
    }
}

struct Env {
    router: axum::Router,
    rbac: Arc<Rbac>,
    authz: Arc<FakeAuthz>,
}

async fn env(store: Store, failure_delay: Duration) -> Env {
    env_with(store, rbac_config(failure_delay)).await
}

async fn env_with(store: Store, config: RbacConfig) -> Env {
    env_with_server(store, config, ServerConfig::default()).await
}

async fn env_with_server(store: Store, config: RbacConfig, server: ServerConfig) -> Env {
    let authz = Arc::new(FakeAuthz::new());
    let rbac = Arc::new(
        Rbac::with_parts(authz.clone(), store, config)
            .await
            .expect("rbac starts"),
    );
    Env {
        router: build_app(state_with(Some(rbac.clone()), server)),
        rbac,
        authz,
    }
}

async fn send(
    router: &axum::Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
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
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

async fn login(router: &axum::Router, username: &str, password: &str) -> (StatusCode, Value) {
    send(
        router,
        Method::POST,
        "/cube/v1/auth/login",
        None,
        Some(json!({ "username": username, "password": password })),
    )
    .await
}

async fn login_token(router: &axum::Router, username: &str, password: &str) -> String {
    let (status, body) = login(router, username, password).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["token"].as_str().expect("a token").to_string()
}

/// The UUID of the user named `username`.
async fn uuid_of(env: &Env, username: &str) -> String {
    env.rbac
        .store
        .user_by_username(username)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("no user {username}"))
        .id
}

/// [`uuid_of`] for each of `usernames`.
async fn user_ids(env: &Env, usernames: &[&str]) -> std::collections::HashMap<String, String> {
    let mut ids = std::collections::HashMap::new();
    for username in usernames {
        ids.insert(username.to_string(), uuid_of(env, username).await);
    }
    ids
}

async fn meta(router: &axum::Router, token: Option<&str>) -> StatusCode {
    send(router, Method::GET, "/cube/v1/meta", token, None)
        .await
        .0
}

/// Runs `body` against a fresh database and always drops it.
macro_rules! db_test {
    ($name:ident, |$store:ident| $body:block) => {
        #[tokio::test]
        async fn $name() {
            let Some(db) = TestDb::create().await else {
                return;
            };
            let $store = db.store.clone();
            let result = tokio::spawn(async move $body).await;
            db.drop_db().await;
            result.unwrap();
        }
    };
}

db_test!(login_returns_a_token_that_authenticates, |store| {
    let env = env(store, Duration::ZERO).await;
    let (status, body) = login(&env.router, ADMIN, ADMIN_PASSWORD).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["expiresAt"].is_string(), "{body}");
    assert_eq!(body["user"]["username"], ADMIN);
    assert_eq!(body["user"]["platformAdmin"], json!(true));
    // Never the hash.
    assert!(!body.to_string().contains("argon2"), "{body}");

    let token = body["token"].as_str().unwrap();
    assert_eq!(meta(&env.router, Some(token)).await, StatusCode::OK);
    // No token at all.
    assert_eq!(meta(&env.router, None).await, StatusCode::UNAUTHORIZED);
});

db_test!(
    wrong_password_and_unknown_user_get_the_same_answer,
    |store| {
        let delay = Duration::from_millis(300);
        let env = env(store, delay).await;

        let started = Instant::now();
        let wrong = login(&env.router, ADMIN, "not-the-password").await;
        assert!(started.elapsed() >= delay, "a failure is slowed down");
        let unknown = login(&env.router, "nobody", ADMIN_PASSWORD).await;

        assert_eq!(wrong.0, StatusCode::UNAUTHORIZED);
        assert_eq!(wrong, unknown);
        assert_eq!(wrong.1, json!({ "error": "Invalid username or password" }));
    }
);

db_test!(short_passwords_are_refused, |store| {
    let env = env(store, Duration::ZERO).await;
    // Nine characters.
    let err = hash_password("123456789").unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert!(hash_password("1234567890").is_ok());

    let token = login_token(&env.router, ADMIN, ADMIN_PASSWORD).await;
    let (status, body) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/auth/password",
        Some(&token),
        Some(json!({ "currentPassword": ADMIN_PASSWORD, "newPassword": "123456789" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // The old password still works.
    login_token(&env.router, ADMIN, ADMIN_PASSWORD).await;
});

db_test!(
    a_token_issued_before_a_password_change_stops_working,
    |store| {
        let env = env(store, Duration::ZERO).await;
        let old = login_token(&env.router, ADMIN, ADMIN_PASSWORD).await;

        // A wrong current password changes nothing.
        let (status, _) = send(
            &env.router,
            Method::PUT,
            "/cube/v1/auth/password",
            Some(&old),
            Some(
                json!({ "currentPassword": "not-the-password", "newPassword": "a-new-password-2" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(meta(&env.router, Some(&old)).await, StatusCode::OK);

        let (status, body) = send(
            &env.router,
            Method::PUT,
            "/cube/v1/auth/password",
            Some(&old),
            Some(json!({ "currentPassword": ADMIN_PASSWORD, "newPassword": "a-new-password-2" })),
        )
        .await;
        assert!(status.is_success(), "{status} {body}");

        assert_eq!(
            meta(&env.router, Some(&old)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            login(&env.router, ADMIN, ADMIN_PASSWORD).await.0,
            StatusCode::UNAUTHORIZED
        );
        // A login right after the change, even within the same second, works.
        let new = login_token(&env.router, ADMIN, "a-new-password-2").await;
        assert_eq!(meta(&env.router, Some(&new)).await, StatusCode::OK);
    }
);

db_test!(a_disabled_user_is_locked_out_at_once, |store| {
    let env = env(store, Duration::ZERO).await;
    let user = cubeserver::rbac::store::NewUser {
        username: "ann".into(),
        name: Some("Ann".into()),
        email: None,
        password_hash: hash_password("ann-password-1").unwrap(),
    };
    let ann = env.rbac.store.create_user(&user).await.unwrap();
    let token = login_token(&env.router, "ann", "ann-password-1").await;
    assert_eq!(meta(&env.router, Some(&token)).await, StatusCode::OK);

    // What `PATCH /v1/users/ann {disabled: true}` does.
    env.rbac
        .store
        .update_user(&ann.id, None, None, None, Some(true))
        .await
        .unwrap();

    assert_eq!(
        meta(&env.router, Some(&token)).await,
        StatusCode::UNAUTHORIZED
    );
    let (status, body) = login(&env.router, "ann", "ann-password-1").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "Invalid username or password" }));
});

db_test!(a_token_without_sub_is_refused, |store| {
    let env = env(store, Duration::ZERO).await;
    let mut claims = Map::new();
    claims.insert("iat".into(), json!(chrono::Utc::now().timestamp()));
    let no_sub = cubeauth::issue_token(&auth_config(), claims, 3600).unwrap();
    assert_eq!(
        meta(&env.router, Some(&no_sub)).await,
        StatusCode::UNAUTHORIZED
    );

    // A `sub` naming nobody is no better.
    let mut claims = Map::new();
    claims.insert("sub".into(), json!("nobody"));
    claims.insert("iat".into(), json!(chrono::Utc::now().timestamp()));
    let unknown = cubeauth::issue_token(&auth_config(), claims, 3600).unwrap();
    assert_eq!(
        meta(&env.router, Some(&unknown)).await,
        StatusCode::UNAUTHORIZED
    );

    // Nor a token signed with another secret.
    let other = AuthConfig::builder().api_secret("another").build();
    let mut claims = Map::new();
    claims.insert("sub".into(), json!(ADMIN));
    claims.insert("iat".into(), json!(chrono::Utc::now().timestamp()));
    let forged = cubeauth::issue_token(&other, claims, 3600).unwrap();
    assert_eq!(
        meta(&env.router, Some(&forged)).await,
        StatusCode::UNAUTHORIZED
    );
});

db_test!(spicedb_outages_fail_closed, |store| {
    let env = env(store, Duration::ZERO).await;
    let token = login_token(&env.router, ADMIN, ADMIN_PASSWORD).await;
    env.authz.set_failing(true);

    assert_eq!(
        meta(&env.router, Some(&token)).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        login(&env.router, ADMIN, ADMIN_PASSWORD).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
});

db_test!(the_admins_are_bootstrapped_once, |store| {
    let env = env(store.clone(), Duration::ZERO).await;
    let first = store.user_by_username(ADMIN).await.unwrap().expect("admin created");
    assert!(env.rbac.is_platform_admin(&first.id).await.unwrap());
    assert!(verify_password(&first.password_hash, ADMIN_PASSWORD));

    // A restart with another bootstrap password keeps the existing one.
    let mut config = rbac_config(Duration::ZERO);
    config.admin_password = Some("another-password-9".into());
    Rbac::with_parts(env.authz.clone(), store.clone(), config)
        .await
        .unwrap();
    let again = store.user_by_username(ADMIN).await.unwrap().unwrap();
    assert_eq!(again.password_hash, first.password_hash);
});

/// The claims of a token, unverified.
fn token_claims(token: &str) -> Value {
    use base64::Engine;
    let payload = token.split('.').nth(1).expect("a JWT");
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .expect("base64url");
    serde_json::from_slice(&bytes).expect("JSON claims")
}

/// A token signed like a login's, with this `sub` and `iat` (seconds).
fn token_for(sub: &str, iat: f64) -> String {
    let mut claims = Map::new();
    claims.insert("sub".into(), json!(sub));
    claims.insert("iat".into(), json!(iat));
    cubeauth::issue_token(&auth_config(), claims, 3600).unwrap()
}

fn now_secs() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64 / 1000.0
}

db_test!(login_issues_a_token_whose_sub_is_the_uuid, |store| {
    let env = env(store.clone(), Duration::ZERO).await;
    let admin = store.user_by_username(ADMIN).await.unwrap().expect("admin");
    assert!(cubeserver::rbac::store::is_uuid(&admin.id), "{}", admin.id);

    let (status, body) = login(&env.router, ADMIN, ADMIN_PASSWORD).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["id"], json!(admin.id));
    assert_eq!(body["user"]["username"], json!(ADMIN));
    assert_eq!(body["user"]["platformAdmin"], json!(true));
    let token = body["token"].as_str().unwrap();
    assert_eq!(token_claims(token)["sub"], json!(admin.id));
    assert_eq!(meta(&env.router, Some(token)).await, StatusCode::OK);
});

db_test!(a_legacy_token_naming_the_username_still_authenticates, |store| {
    let env = env(store.clone(), Duration::ZERO).await;
    let legacy = token_for(ADMIN, now_secs());
    assert_eq!(meta(&env.router, Some(&legacy)).await, StatusCode::OK);
    // It speaks for the same user, a platform admin: users are admin-only.
    let (status, body) = send(&env.router, Method::GET, "/cube/v1/users", Some(&legacy), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // A `sub` that is neither a UUID nor a valid username is refused.
    for bad in ["Admin", "a.b", "user:*"] {
        assert_eq!(
            meta(&env.router, Some(&token_for(bad, now_secs()))).await,
            StatusCode::UNAUTHORIZED,
            "{bad}"
        );
    }
});

db_test!(a_legacy_token_issued_before_a_password_change_is_refused, |store| {
    let env = env(store.clone(), Duration::ZERO).await;
    let before = now_secs() - 5.0;
    let token = login_token(&env.router, ADMIN, ADMIN_PASSWORD).await;
    let (status, body) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/auth/password",
        Some(&token),
        Some(json!({ "currentPassword": ADMIN_PASSWORD, "newPassword": "a-new-password-2" })),
    )
    .await;
    assert!(status.is_success(), "{status} {body}");

    let old = token_for(ADMIN, before);
    assert_eq!(meta(&env.router, Some(&old)).await, StatusCode::UNAUTHORIZED);
    let fresh = token_for(ADMIN, now_secs() + 1.0);
    assert_eq!(meta(&env.router, Some(&fresh)).await, StatusCode::OK);
});

db_test!(an_admin_listed_by_username_is_platform_admin, |store| {
    let env = env(store.clone(), Duration::ZERO).await;
    let admin = store.user_by_username(ADMIN).await.unwrap().expect("admin created");
    assert!(env.rbac.is_platform_admin(&admin.id).await.unwrap());
    // SpiceDB names the admin by UUID, never by username.
    let admins = env
        .authz
        .read(&RelationshipFilter {
            kind: "platform",
            id: Some("main".into()),
            relation: Some("admin"),
            subject: None,
        })
        .await
        .unwrap();
    let subjects: Vec<&str> = admins.iter().map(|r| r.subject.id.as_str()).collect();
    assert_eq!(subjects, vec![admin.id.as_str()]);

    // A restart grants the same UUID again and creates no second user.
    Rbac::with_parts(env.authz.clone(), store.clone(), rbac_config(Duration::ZERO))
        .await
        .unwrap();
    let again = store.user_by_username(ADMIN).await.unwrap().unwrap();
    assert_eq!(again.id, admin.id);
});

db_test!(created_by_records_the_username, |store| {
    let env = env(store.clone(), Duration::ZERO).await;
    let admin = store.user_by_username(ADMIN).await.unwrap().unwrap();
    let token = admin_token(&env).await;
    let (status, org) = send(
        &env.router,
        Method::POST,
        "/cube/v1/organizations",
        Some(&token),
        Some(json!({ "name": "Acme", "owner": admin.id })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{org}");
    assert_eq!(org["createdBy"], json!(ADMIN));
    let org = org["id"].as_str().unwrap();
    let (status, ws) = create_workspace(&env, &token, org, "Sales").await;
    assert_eq!(status, StatusCode::CREATED, "{ws}");
    assert_eq!(ws["createdBy"], json!(ADMIN));
});

#[tokio::test]
async fn without_rbac_the_auth_routes_do_not_exist() {
    let router = build_app(state(None));
    let (status, _) = login(&router, ADMIN, ADMIN_PASSWORD).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test]
fn passwords_are_hashed_with_argon2id() {
    let hash = hash_password("a-long-password").unwrap();
    assert!(hash.starts_with("$argon2id$"), "{hash}");
    assert!(verify_password(&hash, "a-long-password"));
    assert!(!verify_password(&hash, "a-long-passworD"));
    assert!(!verify_password("not a hash", "a-long-password"));
}

#[test]
fn startup_refuses_tenants_with_rbac() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("cube.yml"),
        "version: 1\ndata_sources:\n  default:\n    type: postgres\ntenants:\n  claim: tenant_id\n  rules:\n    - match: acme\n      app_id: acme\n",
    )
    .unwrap();
    let with_tenants = cubeconfig::CubeConfig::load_with_env(dir.path(), &cubeconfig::Env::new())
        .expect("a valid cube.yml");
    assert!(with_tenants.has_tenants());
    let err = check_rbac_compatible(&with_tenants).unwrap_err();
    assert!(err.contains("tenants"), "{err}");

    let plain_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        plain_dir.path().join("cube.yml"),
        "version: 1\ndata_sources:\n  default:\n    type: postgres\n",
    )
    .unwrap();
    let plain =
        cubeconfig::CubeConfig::load_with_env(plain_dir.path(), &cubeconfig::Env::new()).unwrap();
    assert!(check_rbac_compatible(&plain).is_ok());
}

db_test!(
    an_outage_answers_alike_for_right_and_wrong_passwords,
    |store| {
        let env = env(store, Duration::ZERO).await;
        env.authz.set_failing(true);
        let right = login(&env.router, ADMIN, ADMIN_PASSWORD).await;
        let wrong = login(&env.router, ADMIN, "not-the-password").await;
        assert_eq!(right.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(right, wrong);
    }
);

db_test!(
    a_login_flood_is_refused_instead_of_queued_forever,
    |store| {
        let mut config = rbac_config(Duration::ZERO);
        config.max_concurrent_hashes = 1;
        config.hash_queue_wait = Duration::from_millis(200);
        let env = env_with(store, config).await;

        // A verification in flight holds the only slot.
        let held = env.rbac.hashing_permits().acquire_owned().await.unwrap();
        let (status, body) = login(&env.router, ADMIN, ADMIN_PASSWORD).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");

        drop(held);
        login_token(&env.router, ADMIN, ADMIN_PASSWORD).await;
    }
);

db_test!(names_that_are_not_user_ids_get_the_usual_answer, |store| {
    let delay = Duration::from_millis(200);
    let env = env(store, delay).await;
    let unknown = login(&env.router, "nobody", ADMIN_PASSWORD).await;
    for name in ["Admin", "admin.x", "*", "a b", ""] {
        let started = Instant::now();
        let answer = login(&env.router, name, ADMIN_PASSWORD).await;
        assert!(started.elapsed() >= delay, "{name}");
        assert_eq!(answer, unknown, "{name}");
    }
});

db_test!(a_token_whose_sub_is_not_a_user_id_is_refused, |store| {
    let env = env(store, Duration::ZERO).await;
    for sub in ["Admin", "admin.x", "*"] {
        let mut claims = Map::new();
        claims.insert("sub".into(), json!(sub));
        claims.insert("iat".into(), json!(chrono::Utc::now().timestamp() + 60));
        let token = cubeauth::issue_token(&auth_config(), claims, 3600).unwrap();
        assert_eq!(
            meta(&env.router, Some(&token)).await,
            StatusCode::UNAUTHORIZED,
            "{sub}"
        );
    }
});

#[tokio::test]
async fn a_non_ascii_authorization_header_is_401_with_rbac() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    let env = env(db.store.clone(), Duration::ZERO).await;
    let request = Request::builder()
        .uri("/cube/v1/meta")
        .header(
            header::AUTHORIZATION,
            axum::http::HeaderValue::from_bytes(b"Bearer \xff\xfe").unwrap(),
        )
        .body(Body::empty())
        .unwrap();
    let status = env.router.clone().oneshot(request).await.unwrap().status();
    db.drop_db().await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// Records what the WebSocket server sent.
#[derive(Debug, Default)]
struct Recorder {
    sent: tokio::sync::Mutex<Vec<Value>>,
}

#[async_trait]
impl cubeserver::ws::WsConnection for Recorder {
    async fn send(&self, _connection_id: &str, message: Value) {
        self.sent.lock().await.push(message);
    }
}

impl Recorder {
    async fn last(&self) -> Value {
        self.sent.lock().await.last().cloned().expect("a message")
    }
}

db_test!(a_websocket_loses_its_user_at_the_next_message, |store| {
    let env = env(store, Duration::ZERO).await;
    let user = cubeserver::rbac::store::NewUser {
        username: "ann".into(),
        name: None,
        email: None,
        password_hash: hash_password("ann-password-1").unwrap(),
    };
    let ann = env.rbac.store.create_user(&user).await.unwrap();
    let token = login_token(&env.router, "ann", "ann-password-1").await;

    let recorder = Arc::new(Recorder::default());
    let server =
        cubeserver::ws::SubscriptionServer::new(state(Some(env.rbac.clone())), recorder.clone());
    let meta_message = |id: u32| json!({ "method": "meta", "messageId": id }).to_string();
    server
        .process_message("c1", &json!({ "authorization": token }).to_string())
        .await;
    assert_eq!(recorder.last().await, json!({ "handshake": true }));
    server.process_message("c1", &meta_message(1)).await;
    assert_eq!(recorder.last().await, json!({ "messageProcessedId": "1" }));

    // Disabled: the next method (as every subscription re-run) is refused,
    // and the connection loses its authorization and subscriptions.
    env.rbac
        .store
        .update_user(&ann.id, None, None, None, Some(true))
        .await
        .unwrap();
    server.process_message("c1", &meta_message(2)).await;
    assert_eq!(recorder.last().await["status"], json!(401));
    env.rbac
        .store
        .update_user(&ann.id, None, None, None, Some(false))
        .await
        .unwrap();
    server.process_message("c1", &meta_message(3)).await;
    assert_eq!(recorder.last().await["status"], json!(403));
});

db_test!(a_websocket_loses_its_user_when_the_token_expires, |store| {
    let mut config = rbac_config(Duration::ZERO);
    config.token_ttl = Duration::from_secs(2);
    let env = env_with(store, config).await;
    let user = cubeserver::rbac::store::NewUser {
        username: "ann".into(),
        name: None,
        email: None,
        password_hash: hash_password("ann-password-1").unwrap(),
    };
    env.rbac.store.create_user(&user).await.unwrap();
    let token = login_token(&env.router, "ann", "ann-password-1").await;

    let recorder = Arc::new(Recorder::default());
    let server =
        cubeserver::ws::SubscriptionServer::new(state(Some(env.rbac.clone())), recorder.clone());
    let meta_message = |id: u32| json!({ "method": "meta", "messageId": id }).to_string();
    server
        .process_message("c1", &json!({ "authorization": token }).to_string())
        .await;
    assert_eq!(recorder.last().await, json!({ "handshake": true }));
    server.process_message("c1", &meta_message(0)).await;
    assert_eq!(recorder.last().await, json!({ "messageProcessedId": "0" }));

    // Past `exp`: the next method (as every subscription re-run) is refused
    // and the connection loses its authorization.
    tokio::time::sleep(Duration::from_millis(3100)).await;
    server.process_message("c1", &meta_message(1)).await;
    assert_eq!(recorder.last().await["status"], json!(401));
    server.process_message("c1", &meta_message(2)).await;
    assert_eq!(recorder.last().await["status"], json!(403));
});

// ---- user management (platform admins) ----

async fn admin_token(env: &Env) -> String {
    login_token(&env.router, ADMIN, ADMIN_PASSWORD).await
}

async fn create_user_as(env: &Env, token: &str, id: &str, password: &str) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::POST,
        "/cube/v1/users",
        Some(token),
        Some(
            json!({ "id": id, "name": "Some One", "email": "x@example.org", "password": password }),
        ),
    )
    .await
}

db_test!(only_platform_admins_manage_users, |store| {
    let env = env(store, Duration::ZERO).await;
    let admin = admin_token(&env).await;
    let (status, body) = create_user_as(&env, &admin, "ann", "ann-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let ann = login_token(&env.router, "ann", "ann-password-1").await;

    let calls = [
        (
            Method::POST,
            "/cube/v1/users",
            Some(json!({ "id": "bob", "password": "bob-password-1" })),
        ),
        (Method::GET, "/cube/v1/users", None),
        (
            Method::PATCH,
            "/cube/v1/users/ann",
            Some(json!({ "name": "Ann" })),
        ),
        (
            Method::PUT,
            "/cube/v1/users/ann/password",
            Some(json!({ "password": "another-pass-1" })),
        ),
        (Method::POST, "/cube/v1/users/ann/tokens", None),
    ];
    for (method, path, body) in calls {
        let (status, answer) =
            send(&env.router, method.clone(), path, Some(&ann), body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path} {answer}");
        let (status, _) = send(&env.router, method.clone(), path, None, body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    // Nothing happened.
    assert!(env.rbac.store.user("bob").await.unwrap().is_none());
    login_token(&env.router, "ann", "ann-password-1").await;
});

db_test!(user_listing_never_shows_password_hashes, |store| {
    let env = env(store, Duration::ZERO).await;
    let admin = admin_token(&env).await;
    let (status, created) = create_user_as(&env, &admin, "ann", "ann-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["username"], "ann");
    assert!(cubeserver::rbac::store::is_uuid(created["id"].as_str().unwrap()), "{created}");
    assert_eq!(created["disabled"], json!(false));

    let (status, list) = send(
        &env.router,
        Method::GET,
        "/cube/v1/users",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let ids: Vec<&str> = list["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["username"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["admin", "ann"]);

    let (status, patched) = send(
        &env.router,
        Method::PATCH,
        "/cube/v1/users/ann",
        Some(&admin),
        Some(json!({ "name": "Ann Lee", "disabled": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched["name"], "Ann Lee");

    for text in [created.to_string(), list.to_string(), patched.to_string()] {
        assert!(!text.contains("argon2"), "{text}");
        assert!(!text.to_lowercase().contains("password"), "{text}");
    }

    // Duplicates and unknown users.
    let (status, _) = create_user_as(&env, &admin, "ann", "ann-password-1").await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = send(
        &env.router,
        Method::PATCH,
        "/cube/v1/users/nobody",
        Some(&admin),
        Some(json!({ "name": "x" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(a_service_token_authenticates_as_its_user, |store| {
    let env = env(store, Duration::ZERO).await;
    let admin = admin_token(&env).await;
    create_user_as(&env, &admin, "etl", "etl-password-1").await;

    let (status, body) = send(
        &env.router,
        Method::POST,
        "/cube/v1/users/etl/tokens",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["expiresAt"].is_string());
    let token = body["token"].as_str().unwrap();
    assert_eq!(meta(&env.router, Some(token)).await, StatusCode::OK);

    // Disabled users get no token (409), and the old one stops working.
    send(
        &env.router,
        Method::PATCH,
        "/cube/v1/users/etl",
        Some(&admin),
        Some(json!({ "disabled": true })),
    )
    .await;
    assert_eq!(
        meta(&env.router, Some(token)).await,
        StatusCode::UNAUTHORIZED
    );
    let (status, _) = send(
        &env.router,
        Method::POST,
        "/cube/v1/users/etl/tokens",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = send(
        &env.router,
        Method::POST,
        "/cube/v1/users/nobody/tokens",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(invalid_user_ids_are_refused, |store| {
    let env = env(store, Duration::ZERO).await;
    let admin = admin_token(&env).await;
    for id in ["Ana", "a b", "joao.silva", "", "*"] {
        let (status, body) = create_user_as(&env, &admin, id, "long-password-1").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{id:?} {body}");
    }
    for path in ["/cube/v1/users/Ana", "/cube/v1/users/joao.silva"] {
        let (status, _) = send(
            &env.router,
            Method::PATCH,
            path,
            Some(&admin),
            Some(json!({ "name": "x" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
    }
    let (status, _) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/users/Ana/password",
        Some(&admin),
        Some(json!({ "password": "long-password-1" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // A short password is refused too, and nothing was created.
    let (status, _) = create_user_as(&env, &admin, "ann", "short").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(env.rbac.store.user("ann").await.unwrap().is_none());
});

db_test!(an_admin_password_reset_invalidates_old_tokens, |store| {
    let env = env(store, Duration::ZERO).await;
    let admin = admin_token(&env).await;
    create_user_as(&env, &admin, "ann", "ann-password-1").await;
    let old = login_token(&env.router, "ann", "ann-password-1").await;
    assert_eq!(meta(&env.router, Some(&old)).await, StatusCode::OK);

    let (status, _) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/users/ann/password",
        Some(&admin),
        Some(json!({ "password": "reset-password-2" })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        meta(&env.router, Some(&old)).await,
        StatusCode::UNAUTHORIZED
    );
    let new = login_token(&env.router, "ann", "reset-password-2").await;
    assert_eq!(meta(&env.router, Some(&new)).await, StatusCode::OK);

    let (status, _) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/users/nobody/password",
        Some(&admin),
        Some(json!({ "password": "reset-password-2" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(patch_guards_and_bad_requests, |store| {
    let env = env(store, Duration::ZERO).await;
    let admin = admin_token(&env).await;

    // An admin cannot disable themselves, and can still log in.
    let (status, body) = send(
        &env.router,
        Method::PATCH,
        "/cube/v1/users/admin",
        Some(&admin),
        Some(json!({ "disabled": true })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    login_token(&env.router, ADMIN, ADMIN_PASSWORD).await;

    // An empty patch is refused.
    let (status, _) = send(
        &env.router,
        Method::PATCH,
        "/cube/v1/users/admin",
        Some(&admin),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Malformed JSON.
    let request = Request::builder()
        .method(Method::POST)
        .uri("/cube/v1/users")
        .header(header::AUTHORIZATION, format!("Bearer {admin}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{not json"))
        .unwrap();
    let response = env.router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // A bad id on the token route.
    let (status, _) = send(
        &env.router,
        Method::POST,
        "/cube/v1/users/Ana/tokens",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
});

// ---- organizations and workspaces ----

/// The admin, `ana` (owner of organization A), `bia` and `caio`, all logged in.
struct Scenario {
    env: Env,
    admin: String,
    ana: String,
    bia: String,
    caio: String,
    org_a: String,
}

async fn scenario(store: Store) -> Scenario {
    scenario_with(store, ServerConfig::default()).await
}

async fn scenario_with(store: Store, server: ServerConfig) -> Scenario {
    let env = env_with_server(store, rbac_config(Duration::ZERO), server).await;
    scenario_from_env(env).await
}

async fn scenario_from_env(env: Env) -> Scenario {
    let admin = admin_token(&env).await;
    for id in ["ana", "bia", "caio"] {
        let (status, body) = create_user_as(&env, &admin, id, &format!("{id}-password-1")).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let org_a = create_org(&env, &admin, "A", "ana").await;
    // Ownership is not enabled here: an organization change installs no
    // folder policy, so the models at the root keep loading.
    assert!(cubemodel::ownership::current_policy().is_none());
    let ana = login_token(&env.router, "ana", "ana-password-1").await;
    let bia = login_token(&env.router, "bia", "bia-password-1").await;
    let caio = login_token(&env.router, "caio", "caio-password-1").await;
    Scenario {
        env,
        admin,
        ana,
        bia,
        caio,
        org_a,
    }
}

async fn create_org(env: &Env, token: &str, name: &str, owner: &str) -> String {
    let (status, body) = send(
        &env.router,
        Method::POST,
        "/cube/v1/organizations",
        Some(token),
        Some(json!({ "name": name, "owner": owner })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("an organization id").to_string()
}

async fn create_workspace(env: &Env, token: &str, org: &str, name: &str) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::POST,
        &format!("/cube/v1/organizations/{org}/workspaces"),
        Some(token),
        Some(json!({ "name": name })),
    )
    .await
}

async fn workspace_id(env: &Env, token: &str, org: &str, name: &str) -> String {
    let (status, body) = create_workspace(env, token, org, name).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("a workspace id").to_string()
}

async fn set_role(env: &Env, token: &str, ws: &str, user: &str, role: &str) -> StatusCode {
    send(
        &env.router,
        Method::PUT,
        &format!("/cube/v1/workspaces/{ws}/members/{user}"),
        Some(token),
        Some(json!({ "role": role })),
    )
    .await
    .0
}

fn names(list: &Value, key: &str) -> Vec<String> {
    list[key]
        .as_array()
        .unwrap_or_else(|| panic!("no {key} in {list}"))
        .iter()
        .map(|o| o["name"].as_str().unwrap().to_string())
        .collect()
}

db_test!(org_owner_creates_workspaces_and_sees_them, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    workspace_id(env, &s.ana, &s.org_a, "W2").await;
    // Same name in the same organization.
    let (status, _) = create_workspace(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(status, StatusCode::CONFLICT);
    // Only an organization admin creates workspaces.
    let (status, _) = create_workspace(env, &s.bia, &s.org_a, "W3").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}/workspaces", s.org_a),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(names(&list, "workspaces"), ["W1", "W2"]);

    let (status, ws) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{w1}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ws}");
    assert_eq!(ws["name"], "W1");
    assert_eq!(ws["organizationId"], json!(s.org_a));

    let (status, orgs) = send(
        &env.router,
        Method::GET,
        "/cube/v1/organizations",
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{orgs}");
    assert_eq!(names(&orgs, "organizations"), ["A"]);

    // Rename, then delete a workspace.
    let (status, renamed) = send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/workspaces/{w1}"),
        Some(&s.ana),
        Some(json!({ "name": "W1b" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["name"], "W1b");
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{w1}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{w1}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(env
        .rbac
        .store
        .workspace(w1.parse().unwrap())
        .await
        .unwrap()
        .is_none());
});

async fn org_names(env: &Env, token: &str) -> Vec<String> {
    let (status, body) = send(
        &env.router,
        Method::GET,
        "/cube/v1/organizations",
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    names(&body, "organizations")
}

db_test!(a_new_organization_has_its_default_roles_and_grants, |store| {
    let s = scenario(store.clone()).await;
    let env = &s.env;
    let org: uuid::Uuid = s.org_a.parse().unwrap();
    let roles = store.roles_of_organization(org, None).await.unwrap();
    assert_eq!(roles.len(), 3);
    for (key, permissions) in cubeserver::rbac::store::DEFAULT_ROLES {
        let role = roles
            .iter()
            .find(|r| r.role.builtin.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no {key} role"));
        assert_eq!(role.role.name, key);
        assert_eq!(role.role.permissions, permissions.to_vec());
        let mut granted: Vec<String> = env
            .authz
            .read(&RelationshipFilter {
                kind: "role",
                id: Some(role.role.id.to_string()),
                relation: None,
                subject: None,
            })
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.relation.to_string())
            .collect();
        granted.sort();
        let mut expected: Vec<String> =
            permissions.iter().map(|p| format!("can_{p}")).collect();
        expected.sort();
        assert_eq!(granted, expected, "{key}");
    }
});

db_test!(login_lists_owned_organizations, |store| {
    let s = scenario(store).await;
    create_org(&s.env, &s.admin, "Teste", "ana").await;
    let (status, body) = login(&s.env.router, "ana", "ana-password-1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let owned = body["user"]["ownedOrganizations"]
        .as_array()
        .unwrap_or_else(|| panic!("no ownedOrganizations in {body}"));
    let mut found: Vec<(String, String)> = owned
        .iter()
        .map(|o| {
            assert!(o["id"].as_str().is_some(), "{o}");
            (
                o["slug"].as_str().unwrap().to_string(),
                o["name"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(
        found.contains(&("teste".to_string(), "Teste".to_string())),
        "{body}"
    );
    // Sorted by name: "A" (the scenario organization) before "Teste".
    found.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(
        owned.iter().map(|o| o["name"].as_str().unwrap()).collect::<Vec<_>>(),
        found.iter().map(|f| f.1.as_str()).collect::<Vec<_>>()
    );

    let (status, body) = login(&s.env.router, "bia", "bia-password-1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["ownedOrganizations"], json!([]));
});

db_test!(failed_login_has_no_owned_organizations, |store| {
    let s = scenario(store).await;
    let (status, body) = login(&s.env.router, "ana", "wrong-password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(!body.to_string().contains("ownedOrganizations"), "{body}");
    assert!(body.get("user").is_none(), "{body}");
});

db_test!(organizations_list_only_what_the_user_can_view, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    create_org(env, &s.admin, "B", "bia").await;

    assert!(org_names(env, &s.caio).await.is_empty());
    assert_eq!(org_names(env, &s.ana).await, ["A"]);
    assert_eq!(org_names(env, &s.bia).await, ["B"]);
    assert_eq!(org_names(env, &s.admin).await, ["A", "B"]);

    // Only platform admins create organizations; the owner must exist.
    let (status, _) = send(
        &env.router,
        Method::POST,
        "/cube/v1/organizations",
        Some(&s.ana),
        Some(json!({ "name": "C", "owner": "ana" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &env.router,
        Method::POST,
        "/cube/v1/organizations",
        Some(&s.admin),
        Some(json!({ "name": "C", "owner": "nobody" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // `caio` cannot see A at all.
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}", s.org_a),
        Some(&s.caio),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(a_member_of_one_workspace_does_not_see_the_others, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let w2 = workspace_id(env, &s.ana, &s.org_a, "W2").await;
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "viewer").await,
        StatusCode::OK
    );

    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}/workspaces", s.org_a),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(names(&list, "workspaces"), ["W1"]);

    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{w2}"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A viewer sees W1 but cannot manage it.
    let (status, _) = send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/workspaces/{w1}"),
        Some(&s.bia),
        Some(json!({ "name": "mine" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        set_role(env, &s.bia, &w1, "caio", "viewer").await,
        StatusCode::FORBIDDEN
    );
});

db_test!(role_change_replaces_the_old_role, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let ws = ObjectRef::new("workspace", w1.clone());
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "editor").await,
        StatusCode::OK
    );
    assert!(env.authz.check(&ws, "edit", &uuid_of(env, "bia").await).await.unwrap());
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "viewer").await,
        StatusCode::OK
    );

    let (status, members) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{w1}/members"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{members}");
    assert_eq!(
        members,
        json!({ "members": [{ "user": uuid_of(env, "bia").await, "username": "bia", "role": "viewer" }] })
    );
    assert!(!env.authz.check(&ws, "edit", &uuid_of(env, "bia").await).await.unwrap());
    assert!(env.authz.check(&ws, "view", &uuid_of(env, "bia").await).await.unwrap());

    // Bad role, bad user id, unknown user.
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "god").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        set_role(env, &s.ana, &w1, "Bia", "viewer").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        set_role(env, &s.ana, &w1, "nobody", "viewer").await,
        StatusCode::NOT_FOUND
    );

    // Removing the last role also removes the organization membership.
    let org = ObjectRef::new("organization", s.org_a.clone());
    assert!(env.authz.check(&org, "view", &uuid_of(env, "bia").await).await.unwrap());
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{w1}/members/bia"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!env.authz.check(&ws, "view", &uuid_of(env, "bia").await).await.unwrap());
    assert!(!env.authz.check(&org, "view", &uuid_of(env, "bia").await).await.unwrap());
});

db_test!(
    membership_survives_while_another_workspace_role_remains,
    |store| {
        let s = scenario(store).await;
        let env = &s.env;
        let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
        let w2 = workspace_id(env, &s.ana, &s.org_a, "W2").await;
        set_role(env, &s.ana, &w1, "bia", "viewer").await;
        set_role(env, &s.ana, &w2, "bia", "owner").await;
        let (status, _) = send(
            &env.router,
            Method::DELETE,
            &format!("/cube/v1/workspaces/{w1}/members/bia"),
            Some(&s.ana),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let org = ObjectRef::new("organization", s.org_a.clone());
        assert!(env.authz.check(&org, "view", &uuid_of(env, "bia").await).await.unwrap());
        // Deleting W2 takes the last role, and the membership, with it.
        let (status, _) = send(
            &env.router,
            Method::DELETE,
            &format!("/cube/v1/workspaces/{w2}"),
            Some(&s.ana),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(!env.authz.check(&org, "view", &uuid_of(env, "bia").await).await.unwrap());
    }
);

db_test!(another_orgs_workspace_is_404, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let org_b = create_org(env, &s.admin, "B", "bia").await;
    let wb = workspace_id(env, &s.bia, &org_b, "WB").await;

    for (method, path) in [
        (Method::GET, format!("/cube/v1/workspaces/{wb}")),
        (Method::GET, format!("/cube/v1/workspaces/{wb}/members")),
        (Method::DELETE, format!("/cube/v1/workspaces/{wb}")),
        (Method::GET, format!("/cube/v1/organizations/{org_b}")),
        (
            Method::GET,
            format!("/cube/v1/organizations/{org_b}/workspaces"),
        ),
        (Method::GET, "/cube/v1/workspaces/not-a-uuid".to_string()),
    ] {
        let (status, _) = send(&env.router, method.clone(), &path, Some(&s.ana), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    assert_eq!(
        set_role(env, &s.ana, &wb, "ana", "owner").await,
        StatusCode::NOT_FOUND
    );
    let (status, _) = create_workspace(env, &s.ana, &org_b, "mine").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(the_last_org_owner_cannot_be_removed, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let owners = format!("/cube/v1/organizations/{}/owners", s.org_a);
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("{owners}/ana"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Not an owner: 404 (and nothing changes), not a silent 204.
    let (status, body) = send(
        &env.router,
        Method::DELETE,
        &format!("{owners}/caio"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("not an owner"),
        "{body}"
    );

    // With a second owner, the first can go.
    let (status, _) = send(
        &env.router,
        Method::PUT,
        &format!("{owners}/bia"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("{owners}/ana"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("{owners}/bia"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        &env.router,
        Method::PUT,
        &format!("{owners}/nobody"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // `ana` is no longer an owner.
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}", s.org_a),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(deleting_an_org_with_workspaces_is_refused, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let org = format!("/cube/v1/organizations/{}", s.org_a);
    let (status, body) = send(&env.router, Method::DELETE, &org, Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // Nothing was revoked.
    let (status, _) = send(&env.router, Method::GET, &org, Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::OK);

    send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{w1}"),
        Some(&s.ana),
        None,
    )
    .await;
    let (status, renamed) = send(
        &env.router,
        Method::PATCH,
        &org,
        Some(&s.ana),
        Some(json!({ "name": "A2" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["name"], "A2");
    let (status, _) = send(&env.router, Method::DELETE, &org, Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(&env.router, Method::GET, &org, Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(env
        .rbac
        .store
        .organization(s.org_a.parse().unwrap())
        .await
        .unwrap()
        .is_none());
});

db_test!(a_failed_spicedb_write_leaves_no_row, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    // SpiceDB down altogether: 503.
    env.authz.set_failing(true);
    let (status, _) = create_workspace(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    env.authz.set_failing(false);
    // Checks pass but the relationship write fails: the row is rolled back.
    env.authz.set_failing_writes(true);
    let (status, _) = create_workspace(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, _) = send(
        &env.router,
        Method::POST,
        "/cube/v1/organizations",
        Some(&s.admin),
        Some(json!({ "name": "Z", "owner": "ana" })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    env.authz.set_failing_writes(false);

    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}/workspaces", s.org_a),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(names(&list, "workspaces").is_empty());
    // The name is free: no row was left behind.
    workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(org_names(env, &s.admin).await, ["A"]);
});

db_test!(a_workspace_owner_cannot_act_as_org_owner, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "owner").await,
        StatusCode::OK
    );
    let org = format!("/cube/v1/organizations/{}", s.org_a);

    // Organization-level actions: visible (bia is a member), but forbidden.
    let (status, _) = send(
        &env.router,
        Method::PUT,
        &format!("{org}/owners/bia"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("{org}/owners/ana"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &env.router,
        Method::PATCH,
        &org,
        Some(&s.bia),
        Some(json!({ "name": "mine" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(&env.router, Method::DELETE, &org, Some(&s.bia), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{w1}"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = create_workspace(env, &s.bia, &s.org_a, "W9").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let org_ref = ObjectRef::new("organization", s.org_a.clone());
    assert!(!env.authz.check(&org_ref, "admin", &uuid_of(env, "bia").await).await.unwrap());

    // Workspace-level management is hers.
    let (status, _) = send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/workspaces/{w1}"),
        Some(&s.bia),
        Some(json!({ "name": "W1b" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        set_role(env, &s.bia, &w1, "caio", "editor").await,
        StatusCode::OK
    );
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{w1}/members/caio"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
});

db_test!(a_viewer_cannot_remove_members, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    set_role(env, &s.ana, &w1, "bia", "viewer").await;
    set_role(env, &s.ana, &w1, "caio", "editor").await;
    for target in ["caio", "bia"] {
        let (status, _) = send(
            &env.router,
            Method::DELETE,
            &format!("/cube/v1/workspaces/{w1}/members/{target}"),
            Some(&s.bia),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{target}");
    }
    // An editor cannot manage members either.
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{w1}/members/bia"),
        Some(&s.caio),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let ws = ObjectRef::new("workspace", w1.clone());
    assert!(env.authz.check(&ws, "edit", &uuid_of(env, "caio").await).await.unwrap());
    assert!(env.authz.check(&ws, "view", &uuid_of(env, "bia").await).await.unwrap());
});

db_test!(workspace_listings_stay_within_their_organization, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let org_b = create_org(env, &s.admin, "B", "bia").await;
    let wa = workspace_id(env, &s.ana, &s.org_a, "WA").await;
    let wb = workspace_id(env, &s.bia, &org_b, "WB").await;
    workspace_id(env, &s.ana, &s.org_a, "WA2").await;
    set_role(env, &s.ana, &wa, "caio", "viewer").await;
    set_role(env, &s.bia, &wb, "caio", "editor").await;

    assert_eq!(org_names(env, &s.caio).await, ["A", "B"]);
    for (org, expected) in [(&s.org_a, "WA"), (&org_b, "WB")] {
        let (status, list) = send(
            &env.router,
            Method::GET,
            &format!("/cube/v1/organizations/{org}/workspaces"),
            Some(&s.caio),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(names(&list, "workspaces"), [expected]);
    }
    // The platform admin sees every workspace, still split by organization.
    let (_, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}/workspaces", s.org_a),
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(names(&list, "workspaces"), ["WA", "WA2"]);
});

db_test!(a_spicedb_outage_fails_listings_closed, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    workspace_id(env, &s.ana, &s.org_a, "W1").await;
    env.authz.set_failing(true);
    for path in [
        "/cube/v1/organizations".to_string(),
        format!("/cube/v1/organizations/{}/workspaces", s.org_a),
    ] {
        let (status, _) = send(&env.router, Method::GET, &path, Some(&s.ana), None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
    }
    env.authz.set_failing(false);
});

db_test!(disabled_users_get_no_roles, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let (status, _) = send(
        &env.router,
        Method::PATCH,
        "/cube/v1/users/caio",
        Some(&s.admin),
        Some(json!({ "disabled": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        set_role(env, &s.ana, &w1, "caio", "viewer").await,
        StatusCode::BAD_REQUEST
    );
    let (status, body) = send(
        &env.router,
        Method::PUT,
        &format!("/cube/v1/organizations/{}/owners/caio", s.org_a),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "User is disabled");
    let org = ObjectRef::new("organization", s.org_a.clone());
    assert!(!env.authz.check(&org, "view", &uuid_of(env, "caio").await).await.unwrap());
});

db_test!(a_failed_delete_leaves_the_org_or_workspace_whole, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "viewer").await,
        StatusCode::OK
    );
    let ws_ref = ObjectRef::new("workspace", w1.clone());
    let org_ref = ObjectRef::new("organization", s.org_a.clone());
    let ana = s.ana.as_str();
    let delete = |path: String| async move {
        send(&env.router, Method::DELETE, &path, Some(ana), None)
            .await
            .0
    };

    env.authz.set_failing_writes(true);
    assert_eq!(
        delete(format!("/cube/v1/workspaces/{w1}")).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    env.authz.set_failing_writes(false);
    // The row and every relationship are still there.
    assert!(env
        .rbac
        .store
        .workspace(w1.parse().unwrap())
        .await
        .unwrap()
        .is_some());
    assert!(env.authz.check(&ws_ref, "view", &uuid_of(env, "bia").await).await.unwrap());
    assert!(env.authz.check(&ws_ref, "manage", &uuid_of(env, "ana").await).await.unwrap());

    assert_eq!(
        delete(format!("/cube/v1/workspaces/{w1}")).await,
        StatusCode::NO_CONTENT
    );
    assert!(env
        .rbac
        .store
        .workspace(w1.parse().unwrap())
        .await
        .unwrap()
        .is_none());
    assert!(!env.authz.check(&ws_ref, "view", &uuid_of(env, "bia").await).await.unwrap());

    env.authz.set_failing_writes(true);
    assert_eq!(
        delete(format!("/cube/v1/organizations/{}", s.org_a)).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    env.authz.set_failing_writes(false);
    assert!(env
        .rbac
        .store
        .organization(s.org_a.parse().unwrap())
        .await
        .unwrap()
        .is_some());
    assert!(env.authz.check(&org_ref, "admin", &uuid_of(env, "ana").await).await.unwrap());

    assert_eq!(
        delete(format!("/cube/v1/organizations/{}", s.org_a)).await,
        StatusCode::NO_CONTENT
    );
    assert!(env
        .rbac
        .store
        .organization(s.org_a.parse().unwrap())
        .await
        .unwrap()
        .is_none());
    assert!(!env.authz.check(&org_ref, "admin", &uuid_of(env, "ana").await).await.unwrap());
});

// ---- connections ----

/// A scenario whose server reads a `cube.yml` (with the data sources
/// `default` and `shared`, a platform one to assign) and an `.env` from `dir`.
async fn connections_scenario(store: Store, dir: &tempfile::TempDir) -> Scenario {
    let file = dir.path().join("cube.yml");
    std::fs::write(
        &file,
        "version: 1\ndata_sources:\n  default:\n    type: postgres\n    host: db\n    password: secret\n  \
         shared:\n    type: postgres\n    host: db2\n    password: secret2\n",
    )
    .unwrap();
    std::fs::write(dir.path().join(".env"), "PORT=4000\n").unwrap();
    let server = ServerConfig {
        config_file: Some(file),
        schema_path: dir.path().join("model").to_string_lossy().into_owned(),
        ..ServerConfig::default()
    };
    scenario_with(store, server).await
}

/// `POST /v1/organizations/{org}/connections`: a SQLite data source in `dir`.
async fn add_connection(
    env: &Env,
    token: &str,
    org: &str,
    name: &str,
    dir: &tempfile::TempDir,
) -> (StatusCode, Value) {
    let database = dir.path().join(format!("{name}.db"));
    send(
        &env.router,
        Method::POST,
        &format!("/cube/v1/organizations/{org}/connections"),
        Some(token),
        Some(json!({
            "name": name,
            "variables": {
                "CUBEJS_DB_TYPE": "sqlite",
                "CUBEJS_DB_NAME": database.to_string_lossy(),
            }
        })),
    )
    .await
}

async fn release(env: &Env, token: &str, method: Method, ws: &str, name: &str) -> StatusCode {
    send(
        &env.router,
        method,
        &format!("/cube/v1/workspaces/{ws}/connections/{name}"),
        Some(token),
        None,
    )
    .await
    .0
}

async fn workspace_connections(env: &Env, token: &str, ws: &str) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{ws}/connections"),
        Some(token),
        None,
    )
    .await
}

async fn released(env: &Env, ws: &str) -> Vec<String> {
    cubeserver::rbac::handlers::connections::released_connections(&env.rbac, ws)
        .await
        .unwrap()
        .into_iter()
        .collect()
}

db_test!(org_owner_adds_a_connection_and_releases_it, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["name"], "x");
    // Kept in RBAC, not in the files.
    let row = env.rbac.store.data_source("x").await.unwrap().unwrap();
    assert_eq!(row.db_type, "sqlite");
    let yml = std::fs::read_to_string(dir.path().join("cube.yml")).unwrap();
    assert!(!yml.contains("  x:"), "{yml}");
    // The same name again, as `POST /v1/data-sources` answers it.
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("already exists"),
        "{body}"
    );
    // The federated data sources' names are reserved.
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x__federado", &dir).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["error"],
        "O nome x__federado é reservado para a conexão federada"
    );
    assert!(env.rbac.store.connection("x__federado").await.unwrap().is_none());
    // A data source that exists without an organization is not taken over.
    let (status, _) = add_connection(env, &s.ana, &s.org_a, "default", &dir).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(env
        .rbac
        .store
        .connection("default")
        .await
        .unwrap()
        .is_none());

    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let w2 = workspace_id(env, &s.ana, &s.org_a, "W2").await;
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "x").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "viewer").await,
        StatusCode::OK
    );

    for token in [&s.ana, &s.bia] {
        let (status, list) = workspace_connections(env, token, &w1).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(
            list,
            json!({ "connections": [{ "name": "x", "type": "sqlite" }] })
        );
    }
    let (status, list) = workspace_connections(env, &s.ana, &w2).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list, json!({ "connections": [] }));
    assert_eq!(released(env, &w1).await, ["x"]);

    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}/connections", s.org_a),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list,
        json!({ "connections": [{ "name": "x", "type": "sqlite", "origin": "created", "workspaces": [w1] }] })
    );

    // Withdrawn, released again, then the connection is deleted.
    assert_eq!(
        release(env, &s.ana, Method::DELETE, &w1, "x").await,
        StatusCode::NO_CONTENT
    );
    assert!(released(env, &w1).await.is_empty());
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "x").await,
        StatusCode::NO_CONTENT
    );
    let (status, body) = send(
        &env.router,
        Method::DELETE,
        "/cube/v1/connections/x",
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(env.rbac.store.data_source("x").await.unwrap().is_none());
    assert!(env.rbac.store.connection("x").await.unwrap().is_none());
    assert!(released(env, &w1).await.is_empty());
    let connection = ObjectRef::new("connection", "x");
    assert!(!env.authz.check(&connection, "manage", &uuid_of(env, "ana").await).await.unwrap());
});

db_test!(
    a_connection_cannot_be_released_to_another_orgs_workspace,
    |store| {
        let dir = tempfile::tempdir().unwrap();
        let s = connections_scenario(store, &dir).await;
        let env = &s.env;
        let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let org_b = create_org(env, &s.admin, "B", "bia").await;
        let wb = workspace_id(env, &s.bia, &org_b, "WB").await;

        // Even a platform admin, who administers both organizations.
        for token in [&s.admin, &s.ana, &s.bia] {
            assert_eq!(
                release(env, token, Method::PUT, &wb, "x").await,
                StatusCode::NOT_FOUND
            );
        }
        assert!(released(env, &wb).await.is_empty());
    }
);

db_test!(workspace_members_cannot_manage_connections, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "x").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "owner").await,
        StatusCode::OK
    );

    // `bia` owns W1 and sees x through it, but administers nothing.
    let (status, list) = workspace_connections(env, &s.bia, &w1).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    for method in [Method::PUT, Method::DELETE] {
        assert_eq!(
            release(env, &s.bia, method.clone(), &w1, "x").await,
            StatusCode::FORBIDDEN,
            "{method}"
        );
    }
    let (status, _) = add_connection(env, &s.bia, &s.org_a, "y", &dir).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for (method, path, body) in [
        (
            Method::GET,
            format!("/cube/v1/organizations/{}/connections", s.org_a),
            None,
        ),
        (
            Method::PUT,
            "/cube/v1/connections/x".to_string(),
            Some(json!({ "variables": {} })),
        ),
        (Method::DELETE, "/cube/v1/connections/x".to_string(), None),
    ] {
        let (status, _) = send(&env.router, method.clone(), &path, Some(&s.bia), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    assert!(env.rbac.store.connection("x").await.unwrap().is_some());
    assert_eq!(released(env, &w1).await, ["x"]);
});

async fn assign(env: &Env, token: &str, name: &str, org: &str) -> StatusCode {
    let status = send(
        &env.router,
        Method::PUT,
        &format!("/cube/v1/connections/{name}/organization"),
        Some(token),
        Some(json!({ "organizationId": org })),
    )
    .await
    .0;
    assert!(cubemodel::ownership::current_policy().is_none());
    status
}

db_test!(assigning_an_existing_data_source_to_an_org, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    // Platform admins only.
    assert_eq!(
        assign(env, &s.ana, "shared", &s.org_a).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        assign(env, &s.admin, "nope", &s.org_a).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        assign(
            env,
            &s.admin,
            "shared",
            "00000000-0000-0000-0000-000000000000"
        )
        .await,
        StatusCode::NOT_FOUND
    );
    // `default` is the platform's: never assigned.
    assert_eq!(
        assign(env, &s.admin, "default", &s.org_a).await,
        StatusCode::BAD_REQUEST
    );
    assert!(env
        .rbac
        .store
        .connection("default")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        assign(env, &s.admin, "shared", &s.org_a).await,
        StatusCode::NO_CONTENT
    );
    // Again: a no-op.
    assert_eq!(
        assign(env, &s.admin, "shared", &s.org_a).await,
        StatusCode::NO_CONTENT
    );

    let row = env.rbac.store.connection("shared").await.unwrap().unwrap();
    assert_eq!(row.organization_id.to_string(), s.org_a);
    assert_eq!(row.origin, ConnectionOrigin::Assigned);
    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}/connections", s.org_a),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list,
        json!({ "connections": [{
            "name": "shared", "type": "postgres", "origin": "assigned", "workspaces": []
        }] })
    );
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "shared").await,
        StatusCode::NO_CONTENT
    );

    // Owned by A: assigning it to B moves it there.
    let org_b = create_org(env, &s.admin, "B", "bia").await;
    assert_eq!(
        assign(env, &s.admin, "shared", &org_b).await,
        StatusCode::NO_CONTENT
    );
    assert!(released(env, &w1).await.is_empty());
    let connection = ObjectRef::new("connection", "shared");
    assert!(!env.authz.check(&connection, "manage", &uuid_of(env, "ana").await).await.unwrap());
    assert!(env.authz.check(&connection, "manage", &uuid_of(env, "bia").await).await.unwrap());
    let row = env.rbac.store.connection("shared").await.unwrap().unwrap();
    assert_eq!(row.organization_id.to_string(), org_b);
});

db_test!(
    org_owners_cannot_edit_or_delete_an_assigned_connection,
    |store| {
        let dir = tempfile::tempdir().unwrap();
        let s = connections_scenario(store, &dir).await;
        let env = &s.env;
        assert_eq!(
            assign(env, &s.admin, "shared", &s.org_a).await,
            StatusCode::NO_CONTENT
        );
        let yml = std::fs::read_to_string(dir.path().join("cube.yml")).unwrap();

        // `ana` administers A and could manage the connection in SpiceDB, but
        // its settings are the platform's.
        let connection = ObjectRef::new("connection", "shared");
        assert!(env.authz.check(&connection, "manage", &uuid_of(env, "ana").await).await.unwrap());
        let (status, body) = send(
            &env.router,
            Method::PUT,
            "/cube/v1/connections/shared",
            Some(&s.ana),
            Some(json!({ "variables": { "CUBEJS_DB_HOST": "attacker.example" } })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, body) = send(
            &env.router,
            Method::DELETE,
            "/cube/v1/connections/shared",
            Some(&s.ana),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("cube.yml")).unwrap(),
            yml
        );
        assert!(env.rbac.store.connection("shared").await.unwrap().is_some());

        // She still releases and withdraws it.
        let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
        for method in [Method::PUT, Method::DELETE] {
            assert_eq!(
                release(env, &s.ana, method.clone(), &w1, "shared").await,
                StatusCode::NO_CONTENT,
                "{method}"
            );
        }

        // A connection A created stays hers to delete; platform admins delete
        // the assigned one.
        let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(
            env.rbac
                .store
                .connection("x")
                .await
                .unwrap()
                .unwrap()
                .origin,
            ConnectionOrigin::Created
        );
        for (token, name) in [(&s.ana, "x"), (&s.admin, "shared")] {
            let (status, body) = send(
                &env.router,
                Method::DELETE,
                &format!("/cube/v1/connections/{name}"),
                Some(token),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{name}: {body}");
            assert!(env.rbac.store.connection(name).await.unwrap().is_none());
        }
    }
);

db_test!(moving_a_connection_withdraws_its_releases, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let org_b = create_org(env, &s.admin, "B", "bia").await;
    let bia = login_token(&env.router, "bia", "bia-password-1").await;
    assert_eq!(
        assign(env, &s.admin, "shared", &org_b).await,
        StatusCode::NO_CONTENT
    );
    let wb = workspace_id(env, &bia, &org_b, "WB").await;
    let wb2 = workspace_id(env, &bia, &org_b, "WB2").await;
    for ws in [&wb, &wb2] {
        assert_eq!(
            release(env, &bia, Method::PUT, ws, "shared").await,
            StatusCode::NO_CONTENT
        );
    }

    // Platform admins only; `default` never moves; an unknown name is 404.
    assert_eq!(
        assign(env, &bia, "shared", &s.org_a).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        assign(env, &s.admin, "default", &s.org_a).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        assign(env, &s.admin, "nope", &s.org_a).await,
        StatusCode::NOT_FOUND
    );
    // To its own organization: nothing changes.
    assert_eq!(
        assign(env, &s.admin, "shared", &org_b).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(released(env, &wb).await, ["shared"]);

    // A failing SpiceDB write keeps it where it was.
    env.authz.set_failing_writes(true);
    assert_eq!(
        assign(env, &s.admin, "shared", &s.org_a).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    env.authz.set_failing_writes(false);
    let row = env.rbac.store.connection("shared").await.unwrap().unwrap();
    assert_eq!(row.organization_id.to_string(), org_b);
    assert_eq!(released(env, &wb).await, ["shared"]);
    assert_eq!(released(env, &wb2).await, ["shared"]);

    assert_eq!(
        assign(env, &s.admin, "shared", &s.org_a).await,
        StatusCode::NO_CONTENT
    );
    let row = env.rbac.store.connection("shared").await.unwrap().unwrap();
    assert_eq!(row.organization_id.to_string(), s.org_a);
    assert!(released(env, &wb).await.is_empty());
    assert!(released(env, &wb2).await.is_empty());
    let all = env
        .authz
        .read(&RelationshipFilter {
            kind: "connection",
            id: Some("shared".into()),
            relation: None,
            subject: None,
        })
        .await
        .unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].relation, "organization");
    assert_eq!(all[0].subject.id, s.org_a);

    // B holds no connection any more: once its workspaces go, it can go.
    for ws in [&wb, &wb2] {
        let (status, _) = send(
            &env.router,
            Method::DELETE,
            &format!("/cube/v1/workspaces/{ws}"),
            Some(&bia),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/organizations/{org_b}"),
        Some(&bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
});

db_test!(moving_a_created_connection_makes_it_assigned, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "x").await,
        StatusCode::NO_CONTENT
    );
    let org_b = create_org(env, &s.admin, "B", "bia").await;
    let bia = login_token(&env.router, "bia", "bia-password-1").await;
    assert_eq!(
        assign(env, &s.admin, "x", &org_b).await,
        StatusCode::NO_CONTENT
    );
    let row = env.rbac.store.connection("x").await.unwrap().unwrap();
    assert_eq!(row.organization_id.to_string(), org_b);
    assert_eq!(row.origin, ConnectionOrigin::Assigned);
    assert!(released(env, &w1).await.is_empty());
    let (status, _) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/connections/x",
        Some(&bia),
        Some(json!({ "variables": {} })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let connection = ObjectRef::new("connection", "x");
    assert!(!env.authz.check(&connection, "manage", &uuid_of(env, "ana").await).await.unwrap());
});

db_test!(data_sources_routes_are_admin_only_with_rbac, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = send(
        &env.router,
        Method::GET,
        "/cube/v1/data-sources",
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    for (method, path) in [
        (Method::GET, "/cube/v1/data-sources/default"),
        (Method::DELETE, "/cube/v1/data-sources/default"),
    ] {
        let (status, _) = send(&env.router, method.clone(), path, Some(&s.ana), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    let (status, body) = send(
        &env.router,
        Method::GET,
        "/cube/v1/data-sources",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
});

db_test!(another_orgs_connection_is_404, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "x").await,
        StatusCode::NO_CONTENT
    );
    let org_b = create_org(env, &s.admin, "B", "bia").await;
    let wb = workspace_id(env, &s.bia, &org_b, "WB").await;

    for (method, path, body) in [
        (
            Method::GET,
            format!("/cube/v1/organizations/{}/connections", s.org_a),
            None,
        ),
        (
            Method::POST,
            format!("/cube/v1/organizations/{}/connections", s.org_a),
            Some(json!({ "name": "y", "variables": { "CUBEJS_DB_TYPE": "sqlite" } })),
        ),
        (
            Method::PUT,
            "/cube/v1/connections/x".to_string(),
            Some(json!({ "variables": {} })),
        ),
        (Method::DELETE, "/cube/v1/connections/x".to_string(), None),
        (
            Method::PUT,
            "/cube/v1/connections/nope".to_string(),
            Some(json!({ "variables": {} })),
        ),
        (
            Method::GET,
            format!("/cube/v1/workspaces/{w1}/connections"),
            None,
        ),
        (
            Method::PUT,
            format!("/cube/v1/workspaces/{w1}/connections/x"),
            None,
        ),
        (
            Method::DELETE,
            format!("/cube/v1/workspaces/{w1}/connections/x"),
            None,
        ),
        (
            Method::PUT,
            format!("/cube/v1/workspaces/{wb}/connections/x"),
            None,
        ),
        (
            Method::DELETE,
            format!("/cube/v1/workspaces/{wb}/connections/x"),
            None,
        ),
    ] {
        let (status, _) = send(&env.router, method.clone(), &path, Some(&s.bia), body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    // Listings never show it.
    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{org_b}/connections"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list, json!({ "connections": [] }));
    let (status, list) = workspace_connections(env, &s.bia, &wb).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list, json!({ "connections": [] }));
    assert_eq!(released(env, &w1).await, ["x"]);
});

db_test!(a_failed_spicedb_write_adds_no_connection, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let before = std::fs::read_to_string(dir.path().join("cube.yml")).unwrap();
    env.authz.set_failing_writes(true);
    let (status, _) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    env.authz.set_failing_writes(false);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(env.rbac.store.connection("x").await.unwrap().is_none());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("cube.yml")).unwrap(),
        before
    );

    // A connection that does not connect leaves nothing either.
    let (status, _) = send(
        &env.router,
        Method::POST,
        &format!("/cube/v1/organizations/{}/connections", s.org_a),
        Some(&s.ana),
        Some(json!({
            "name": "broken",
            "variables": {
                "CUBEJS_DB_TYPE": "postgres",
                "CUBEJS_DB_HOST": "127.0.0.1",
                "CUBEJS_DB_PORT": "1",
                "CUBEJS_DB_NAME": "x",
                "CUBEJS_DB_USER": "x",
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(env.rbac.store.connection("broken").await.unwrap().is_none());
    let connection = ObjectRef::new("connection", "broken");
    assert!(!env.authz.check(&connection, "manage", &uuid_of(env, "ana").await).await.unwrap());
});

db_test!(a_recreated_data_source_inherits_no_grant, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "x").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "viewer").await,
        StatusCode::OK
    );

    // A platform admin deletes x through /v1/data-sources and makes a new x.
    let (status, body) = send(
        &env.router,
        Method::DELETE,
        "/cube/v1/data-sources/x",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(env.rbac.store.connection("x").await.unwrap().is_none());
    let database = dir.path().join("x2.db");
    // Recreated for another organization: nothing of A's carries over.
    let org_b = create_org(env, &s.admin, "B", "caio").await;
    let (status, body) = send(
        &env.router,
        Method::POST,
        "/cube/v1/data-sources",
        Some(&s.admin),
        Some(json!({
            "name": "x",
            "organizationId": org_b,
            "variables": {
                "CUBEJS_DB_TYPE": "sqlite",
                "CUBEJS_DB_NAME": database.to_string_lossy(),
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    assert!(released(env, &w1).await.is_empty());
    let (status, _) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/connections/x",
        Some(&s.ana),
        Some(json!({ "variables": {} })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, list) = workspace_connections(env, &s.bia, &w1).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list, json!({ "connections": [] }));
    let connection = ObjectRef::new("connection", "x");
    assert!(!env.authz.check(&connection, "query", &uuid_of(env, "bia").await).await.unwrap());
});

db_test!(a_data_source_never_adopts_a_stale_row, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    // A row left behind (its data source removed by hand, say).
    env.rbac
        .store
        .create_connection("z", s.org_a.parse().unwrap(), ConnectionOrigin::Assigned)
        .await
        .unwrap();
    let (status, body) = send(
        &env.router,
        Method::POST,
        "/cube/v1/data-sources",
        Some(&s.admin),
        Some(json!({
            "name": "z",
            "variables": {
                "CUBEJS_DB_TYPE": "sqlite",
                "CUBEJS_DB_NAME": dir.path().join("z.db").to_string_lossy(),
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let yml = std::fs::read_to_string(dir.path().join("cube.yml")).unwrap();
    assert!(!yml.contains("  z:"), "{yml}");
});

db_test!(another_orgs_release_is_never_listed, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let org_b = create_org(env, &s.admin, "B", "bia").await;
    let (status, _) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/connections/shared/organization",
        Some(&s.admin),
        Some(json!({ "organizationId": org_b })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // A release that should never have been written: B's connection on
    // A's workspace.
    env.authz
        .touch(&[Relationship {
            resource: ObjectRef::new("connection", "shared"),
            relation: "workspace",
            subject: ObjectRef::new("workspace", w1.clone()),
        }])
        .await
        .unwrap();

    assert!(released(env, &w1).await.is_empty());
    let (status, list) = workspace_connections(env, &s.ana, &w1).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list, json!({ "connections": [] }));

    // Failures answer 503, never a partial list.
    env.authz.set_failing(true);
    let err = cubeserver::rbac::handlers::connections::released_connections(&env.rbac, &w1)
        .await
        .unwrap_err();
    env.authz.set_failing(false);
    assert_eq!(err.status, StatusCode::SERVICE_UNAVAILABLE);
});

db_test!(a_release_needs_the_connection_still_in_the_org, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    // SpiceDB already moved x away (a reassignment midway): the row still
    // says A, the relationship no longer does.
    let org_rel = Relationship {
        resource: ObjectRef::new("connection", "x"),
        relation: "organization",
        subject: ObjectRef::new("organization", s.org_a.clone()),
    };
    env.authz.delete(&[org_rel]).await.unwrap();

    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "x").await,
        StatusCode::CONFLICT
    );
    let releases = env
        .authz
        .read(&RelationshipFilter {
            kind: "connection",
            id: Some("x".into()),
            relation: Some("workspace"),
            subject: None,
        })
        .await
        .unwrap();
    assert!(releases.is_empty(), "{releases:?}");
});

// ---- objects and per-workspace data access ----

const DATA_MODEL: &str = r#"
cubes:
  - name: a_orders
    data_source: a_sqlite
    sql_table: orders
    joins:
      - name: b_orders
        sql: "{CUBE}.id = {b_orders}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: status
        sql: status
        type: string
      - name: region
        sql: region
        type: string
      - name: margin
        sql: margin
        type: number
      - name: margin_pct
        sql: "{margin} * 100"
        type: number
    measures:
      - name: count
        type: count
    hierarchies:
      - name: by_money
        levels: [margin, region]
      - name: by_margin
        levels: [margin]
    folders:
      - name: money
        includes: [margin, margin_pct]

  - name: b_orders
    data_source: b_sqlite
    sql_table: orders
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: status
        sql: status
        type: string
    measures:
      - name: count
        type: count

  - name: c_orders
    data_source: c_sqlite
    sql_table: orders
    measures:
      - name: count
        type: count

  # No data_source: the `default` one, released like any other.
  - name: plain_orders
    sql_table: orders
    measures:
      - name: count
        type: count

views:
  - name: b_view
    cubes:
      - join_path: b_orders
        includes: [status, count]

  # Spans a_sqlite and b_sqlite.
  - name: mixed_view
    cubes:
      - join_path: a_orders
        includes: [count]
      - join_path: a_orders.b_orders
        prefix: true
        includes: [status]

  # a_orders without `region`.
  - name: a_view
    cubes:
      - join_path: a_orders
        includes: [count, status]
"#;

/// Answers every query with no rows and keeps what it was asked. Its
/// data-source snapshot stands for the planner's.
#[derive(Debug)]
struct RecordingQuery {
    seen: std::sync::Mutex<Vec<Value>>,
    /// The statements the SQL runner sent, with their connection.
    statements: std::sync::Mutex<Vec<(String, String)>>,
    sources: Arc<DataSources>,
}

impl RecordingQuery {
    fn new(model: &std::path::Path) -> Self {
        Self {
            seen: Default::default(),
            statements: Default::default(),
            sources: Arc::new(
                DataSources::load(model, &cubemodel::TemplateContext::default()).unwrap(),
            ),
        }
    }

    fn record(&self, request: &NormalizedRequest) -> Value {
        let queries: Vec<Value> = request
            .queries
            .iter()
            .map(|q| serde_json::to_value(q).unwrap())
            .collect();
        self.seen.lock().unwrap().extend(queries.iter().cloned());
        queries.into_iter().next().unwrap_or(Value::Null)
    }

    fn seen(&self) -> Vec<Value> {
        self.seen.lock().unwrap().clone()
    }
}

#[async_trait]
impl QueryService for RecordingQuery {
    fn data_sources(&self) -> Option<Arc<DataSources>> {
        Some(self.sources.clone())
    }

    /// Plans nothing, so it joins nothing: there is no statement to check.
    fn checks_joins(&self) -> bool {
        true
    }

    async fn load(
        &self,
        _: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        let query = self.record(&request);
        Ok(json!({ "data": [], "query": query }))
    }

    async fn sql(&self, _: &RequestContext, request: NormalizedRequest) -> Result<Value, ApiError> {
        self.record(&request);
        Ok(json!({ "sql": { "sql": ["SELECT 1", []] } }))
    }

    async fn dry_run(
        &self,
        _: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        self.record(&request);
        Ok(json!({ "queryType": "regularQuery" }))
    }

    async fn execute_sql(
        &self,
        _: &RequestContext,
        data_source: &str,
        sql: String,
    ) -> Result<Value, ApiError> {
        self.statements
            .lock()
            .unwrap()
            .push((data_source.to_string(), sql));
        Ok(json!({ "data": [{ "id": 1, "region": "Sul" }, { "id": 2, "region": null }] }))
    }
}

struct DataScenario {
    s: Scenario,
    _dir: tempfile::TempDir,
    /// Owned by ana (organization A); `a_sqlite` is released to it; bia is
    /// a viewer and caio an editor.
    w1: String,
    /// Organization A too; `b_sqlite` is released to it; nobody else is in it.
    w2: String,
    queries: Arc<RecordingQuery>,
    /// The server's state, for the WebSocket transport.
    state: AppState,
}

/// Organization A with the connections `a_sqlite` and `b_sqlite`, a server
/// whose model has `a_orders` (on `a_sqlite`), `b_orders` and `b_view` (on
/// `b_sqlite`), and a query service that records what reaches it.
async fn data_scenario(store: Store) -> DataScenario {
    data_scenario_on(store, DATA_MODEL, false).await
}

/// As [`data_scenario`], with the `model` given and, with `planner`, the
/// real planner (Tesseract) behind the RBAC checks instead of the recorder.
async fn data_scenario_on(store: Store, data_model: &str, planner: bool) -> DataScenario {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cube.yml");
    std::fs::write(
        &file,
        "version: 1\ndata_sources:\n  default:\n    type: postgres\n    host: db\n    password: secret\n",
    )
    .unwrap();
    std::fs::write(dir.path().join(".env"), "PORT=4000\n").unwrap();
    let model = dir.path().join("model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(model.join("model.yml"), data_model).unwrap();
    let server = ServerConfig {
        config_file: Some(file),
        schema_path: model.to_string_lossy().into_owned(),
        ..ServerConfig::default()
    };

    let queries = Arc::new(RecordingQuery::new(&model));
    let authz = Arc::new(FakeAuthz::new());
    let rbac = Arc::new(
        Rbac::with_parts(authz.clone(), store, rbac_config(Duration::ZERO))
            .await
            .expect("rbac starts"),
    );
    let mut state = state_with(Some(rbac.clone()), server);
    state.query = if planner {
        Arc::new(
            PlannerQueryService::load_with_dialects(
                &model,
                cubeplanner::Dialect::Postgres,
                ["a_sqlite", "b_sqlite", "c_sqlite"]
                    .into_iter()
                    .map(|name| (name.to_string(), cubeplanner::Dialect::Sqlite))
                    .collect(),
                1,
                cubemodel::TemplateContext::default(),
            )
            .expect("the model plans"),
        )
    } else {
        queries.clone()
    };
    state.meta = Arc::new(cubeserver::meta_adapter::ModelMetaService::load(&model, false).unwrap());
    let env = Env {
        router: build_app(state.clone()),
        rbac,
        authz,
    };
    let s = scenario_from_env(env).await;
    let env = &s.env;
    for name in ["a_sqlite", "b_sqlite"] {
        let (status, body) = add_connection(env, &s.ana, &s.org_a, name, &dir).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let w2 = workspace_id(env, &s.ana, &s.org_a, "W2").await;
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "a_sqlite").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w2, "b_sqlite").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "viewer").await,
        StatusCode::OK
    );
    assert_eq!(
        set_role(env, &s.ana, &w1, "caio", "editor").await,
        StatusCode::OK
    );
    DataScenario {
        s,
        _dir: dir,
        w1,
        w2,
        queries,
        state,
    }
}

struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    bytes: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or(Value::Null)
    }
}

/// A request with extra headers, answered with its raw body.
async fn call(
    router: &axum::Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Answer {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Answer {
        status,
        headers,
        bytes,
    }
}

/// `POST /v1/load` in `workspace` (no header when `None`).
async fn load_in(
    env: &Env,
    token: &str,
    workspace: Option<&str>,
    query: Value,
) -> (StatusCode, Value) {
    let headers: Vec<(&str, &str)> = workspace
        .map(|ws| vec![("x-cube-workspace", ws)])
        .unwrap_or_default();
    let answer = call(
        &env.router,
        Method::POST,
        "/cube/v1/load",
        Some(token),
        &headers,
        Some(json!({ "query": query })),
    )
    .await;
    (answer.status, answer.json())
}

async fn meta_cubes(env: &Env, token: &str, workspace: Option<&str>) -> (StatusCode, Vec<String>) {
    let headers: Vec<(&str, &str)> = workspace
        .map(|ws| vec![("x-cube-workspace", ws)])
        .unwrap_or_default();
    let answer = call(
        &env.router,
        Method::GET,
        "/cube/v1/meta",
        Some(token),
        &headers,
        None,
    )
    .await;
    let body = answer.json();
    let mut cubes: Vec<String> = body["cubes"]
        .as_array()
        .map(|cubes| {
            cubes
                .iter()
                .map(|c| c["name"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default();
    cubes.sort();
    (answer.status, cubes)
}

async fn create_object(env: &Env, token: &str, ws: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::POST,
        &format!("/cube/v1/workspaces/{ws}/objects"),
        Some(token),
        Some(body),
    )
    .await
}

fn pipeline(name: &str, content: &str) -> Value {
    json!({ "type": "pipeline", "name": name, "contentType": "application/json", "content": content })
}

db_test!(
    editor_creates_and_updates_objects_viewer_only_reads,
    |store| {
        let d = data_scenario(store).await;
        let (env, w1) = (&d.s.env, &d.w1);

        let (status, _) = create_object(env, &d.s.bia, w1, pipeline("p", "{}")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, created) = create_object(env, &d.s.caio, w1, pipeline("p", "{\"a\":1}")).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["version"], json!(1));
        assert_eq!(created["workspaceId"], json!(w1));
        assert_eq!(created["createdBy"], "caio");
        let id = created["id"].as_str().unwrap().to_string();
        let path = format!("/cube/v1/objects/{id}");

        let (status, read) = send(&env.router, Method::GET, &path, Some(&d.s.bia), None).await;
        assert_eq!(status, StatusCode::OK, "{read}");
        assert_eq!(read["content"], "{\"a\":1}");
        assert_eq!(read["name"], "p");
        assert_eq!(read["canWrite"], json!(false), "a viewer reads only");
        let (_, mine) = send(&env.router, Method::GET, &path, Some(&d.s.caio), None).await;
        assert_eq!(mine["canWrite"], json!(true), "{mine}");
        let list_path = format!("/cube/v1/workspaces/{w1}/objects");
        let (_, list) = send(&env.router, Method::GET, &list_path, Some(&d.s.bia), None).await;
        assert_eq!(list["canWrite"], json!(false), "{list}");
        assert_eq!(list["objects"][0]["canWrite"], json!(false), "{list}");
        let (_, list) = send(&env.router, Method::GET, &list_path, Some(&d.s.caio), None).await;
        assert_eq!(list["canWrite"], json!(true), "{list}");

        let update = json!({ "content": "{\"a\":2}", "version": 1 });
        let (status, _) = send(
            &env.router,
            Method::PUT,
            &path,
            Some(&d.s.bia),
            Some(update.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = send(&env.router, Method::DELETE, &path, Some(&d.s.bia), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, updated) = send(
            &env.router,
            Method::PUT,
            &path,
            Some(&d.s.caio),
            Some(update),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{updated}");
        assert_eq!(updated["version"], json!(2));
        assert_eq!(updated["updatedBy"], "caio");
        let (_, read) = send(&env.router, Method::GET, &path, Some(&d.s.bia), None).await;
        assert_eq!(read["content"], "{\"a\":2}");

        let (status, _) = send(&env.router, Method::DELETE, &path, Some(&d.s.caio), None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = send(&env.router, Method::GET, &path, Some(&d.s.caio), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(env
            .rbac
            .store
            .object(id.parse().unwrap())
            .await
            .unwrap()
            .is_none());
    }
);

db_test!(stale_version_is_409, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let (_, created) = create_object(env, &d.s.caio, &d.w1, pipeline("p", "1")).await;
    let path = format!("/cube/v1/objects/{}", created["id"].as_str().unwrap());
    let (status, _) = send(
        &env.router,
        Method::PUT,
        &path,
        Some(&d.s.caio),
        Some(json!({ "content": "2", "version": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // A second writer still holding version 1.
    let (status, body) = send(
        &env.router,
        Method::PUT,
        &path,
        Some(&d.s.ana),
        Some(json!({ "content": "3", "version": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (_, read) = send(&env.router, Method::GET, &path, Some(&d.s.caio), None).await;
    assert_eq!(read["content"], "2");
    assert_eq!(read["version"], json!(2));
    // `version` is required.
    let (status, _) = send(
        &env.router,
        Method::PUT,
        &path,
        Some(&d.s.caio),
        Some(json!({ "content": "4" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
});

db_test!(object_listing_filters_by_type_and_omits_content, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    create_object(env, &d.s.caio, &d.w1, pipeline("p1", "secret-1")).await;
    create_object(env, &d.s.caio, &d.w1, pipeline("p2", "secret-2")).await;
    let (status, _) = create_object(
        env,
        &d.s.caio,
        &d.w1,
        json!({ "type": "dashboard", "name": "d", "contentType": "text/plain", "content": "secret-3" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    // Another workspace's object never shows up.
    create_object(env, &d.s.ana, &d.w2, pipeline("other", "secret-4")).await;

    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{}/objects?type=pipeline", d.w1),
        Some(&d.s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(names(&list, "objects"), ["p1", "p2"]);
    assert!(!list.to_string().contains("secret"), "{list}");
    assert!(list["objects"][0]["content"].is_null(), "{list}");

    let (_, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{}/objects", d.w1),
        Some(&d.s.bia),
        None,
    )
    .await;
    assert_eq!(names(&list, "objects"), ["d", "p1", "p2"]);
    // bia is not in W2.
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{}/objects", d.w2),
        Some(&d.s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(raw_content_with_accept_header, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let xml = "<pipeline><step name=\"a\"/></pipeline>";
    let (status, created) = create_object(
        env,
        &d.s.caio,
        &d.w1,
        json!({ "type": "pipeline", "name": "x", "contentType": "application/xml", "content": xml }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let path = format!("/cube/v1/objects/{}", created["id"].as_str().unwrap());

    let raw = call(
        &env.router,
        Method::GET,
        &path,
        Some(&d.s.bia),
        &[("accept", "application/xml")],
        None,
    )
    .await;
    assert_eq!(raw.status, StatusCode::OK);
    assert_eq!(raw.headers[header::CONTENT_TYPE], "application/xml");
    assert_eq!(raw.bytes, xml.as_bytes());

    // Any other Accept gets the JSON envelope.
    let wrapped = call(
        &env.router,
        Method::GET,
        &path,
        Some(&d.s.bia),
        &[("accept", "application/json")],
        None,
    )
    .await;
    assert_eq!(wrapped.status, StatusCode::OK);
    assert_eq!(wrapped.json()["content"], xml);
    assert_eq!(wrapped.json()["contentType"], "application/xml");

    // A content type that could not be a header value is refused.
    let (status, _) = create_object(
        env,
        &d.s.caio,
        &d.w1,
        json!({ "type": "pipeline", "name": "y", "contentType": "text/plain\r\nX-Evil: 1", "content": "" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
});

db_test!(base64_content_roundtrips_binary, |store| {
    use base64::Engine;
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let bytes: Vec<u8> = vec![0, 159, 146, 150, 255, 10, 13];
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let (status, created) = create_object(
        env,
        &d.s.caio,
        &d.w1,
        json!({ "type": "model", "name": "bin", "contentType": "application/octet-stream",
                "content": encoded, "encoding": "base64" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id: uuid::Uuid = created["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        env.rbac.store.object(id).await.unwrap().unwrap().content,
        bytes
    );
    let path = format!("/cube/v1/objects/{id}");

    let (_, read) = send(&env.router, Method::GET, &path, Some(&d.s.bia), None).await;
    assert_eq!(read["encoding"], "base64");
    assert_eq!(read["content"], json!(encoded));

    let raw = call(
        &env.router,
        Method::GET,
        &path,
        Some(&d.s.bia),
        &[("accept", "application/octet-stream")],
        None,
    )
    .await;
    assert_eq!(raw.bytes, bytes);

    // Malformed base64 is a 400, not stored garbage.
    let (status, _) = send(
        &env.router,
        Method::PUT,
        &path,
        Some(&d.s.caio),
        Some(json!({ "content": "not base64!", "encoding": "base64", "version": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
});

db_test!(another_orgs_object_is_404, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let (status, body) = create_user_as(env, &d.s.admin, "dan", "dan-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let dan = login_token(&env.router, "dan", "dan-password-1").await;
    let org_b = create_org(env, &d.s.admin, "B", "dan").await;
    let wb = workspace_id(env, &dan, &org_b, "WB").await;
    let (status, created) = create_object(env, &dan, &wb, pipeline("theirs", "secret")).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let path = format!("/cube/v1/objects/{}", created["id"].as_str().unwrap());

    // Neither a member of organization A nor its owner sees it.
    for token in [&d.s.caio, &d.s.ana] {
        let (status, body) = send(&env.router, Method::GET, &path, Some(token), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert!(!body.to_string().contains("secret"));
        let (status, _) = send(
            &env.router,
            Method::PUT,
            &path,
            Some(token),
            Some(json!({ "content": "mine", "version": 1 })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = send(&env.router, Method::DELETE, &path, Some(token), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = create_object(env, token, &wb, pipeline("intruder", "x")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    // Unknown and malformed ids look the same.
    for path in [
        format!("/cube/v1/objects/{}", uuid::Uuid::new_v4()),
        "/cube/v1/objects/not-a-uuid".to_string(),
    ] {
        let (status, _) = send(&env.router, Method::GET, &path, Some(&d.s.caio), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    // The platform admin sees it.
    let (status, _) = send(&env.router, Method::GET, &path, Some(&d.s.admin), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, read) = send(&env.router, Method::GET, &path, Some(&dan), None).await;
    assert_eq!(read["content"], "secret");
});

db_test!(a_query_on_a_released_connection_runs, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let query = json!({ "measures": ["a_orders.count"], "dimensions": ["a_orders.status"] });
    let (status, body) = load_in(env, &d.s.bia, Some(&d.w1), query.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(d.queries.seen().len(), 1);
    assert_eq!(d.queries.seen()[0]["measures"], json!(["a_orders.count"]));
    for path in ["/cube/v1/sql", "/cube/v1/dry-run", "/cube/v1/subscribe"] {
        let answer = call(
            &env.router,
            Method::POST,
            path,
            Some(&d.s.bia),
            &[("x-cube-workspace", &d.w1)],
            Some(json!({ "query": query })),
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{path} {}", answer.json());
    }
    assert_eq!(d.queries.seen().len(), 4);
});

db_test!(a_query_touching_an_unreleased_cube_is_403, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let query = json!({ "measures": ["a_orders.count", "b_orders.count"] });
    let (status, body) = load_in(env, &d.s.bia, Some(&d.w1), query.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("b_orders"),
        "{body}"
    );
    // Not even an organization owner: the workspace decides.
    let (status, _) = load_in(env, &d.s.ana, Some(&d.w1), query.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for path in ["/cube/v1/sql", "/cube/v1/dry-run"] {
        let answer = call(
            &env.router,
            Method::POST,
            path,
            Some(&d.s.bia),
            &[("x-cube-workspace", &d.w1)],
            Some(json!({ "query": query })),
        )
        .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
    }
    // A member not in the model fails closed.
    let (status, _) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["nowhere.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // A member of the workspace only: bia is not in W2.
    let (status, _) = load_in(
        env,
        &d.s.bia,
        Some(&d.w2),
        json!({ "measures": ["b_orders.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(d.queries.seen().is_empty(), "{:?}", d.queries.seen());
});

db_test!(
    a_forbidden_member_hidden_in_a_nested_or_filter_is_403,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        let query = json!({
            "measures": ["a_orders.count"],
            "filters": [{ "or": [
                { "member": "a_orders.status", "operator": "equals", "values": ["x"] },
                { "and": [
                    { "member": "a_orders.status", "operator": "set" },
                    { "member": "b_orders.status", "operator": "equals", "values": ["shipped"] },
                ] },
            ] }],
        });
        let (status, body) = load_in(env, &d.s.bia, Some(&d.w1), query).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert!(
            body["error"].as_str().unwrap().contains("b_orders"),
            "{body}"
        );
        // Ordering and time dimensions count as well.
        for query in [
            json!({ "measures": ["a_orders.count"], "order": [["b_orders.status", "asc"]] }),
            json!({ "measures": ["a_orders.count"], "segments": ["b_orders.some_segment"] }),
            json!({ "measures": ["a_orders.count"],
                "timeDimensions": [{ "dimension": "b_orders.status", "granularity": "day" }] }),
        ] {
            let (status, body) = load_in(env, &d.s.bia, Some(&d.w1), query.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{query} {body}");
        }
        assert!(d.queries.seen().is_empty(), "{:?}", d.queries.seen());
    }
);

db_test!(a_view_over_an_unreleased_cube_is_403, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["b_view.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body["error"].as_str().unwrap().contains("b_view"), "{body}");
    assert!(d.queries.seen().is_empty());
    // In W2, where b_sqlite is released, the view runs.
    let (status, body) = load_in(
        env,
        &d.s.ana,
        Some(&d.w2),
        json!({ "measures": ["b_view.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
});

db_test!(meta_shows_only_released_cubes, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    assert_eq!(
        meta_cubes(env, &d.s.bia, Some(&d.w1)).await,
        (
            StatusCode::OK,
            vec!["a_orders".to_string(), "a_view".to_string()]
        )
    );
    assert_eq!(
        meta_cubes(env, &d.s.ana, Some(&d.w2)).await,
        (
            StatusCode::OK,
            vec!["b_orders".to_string(), "b_view".to_string()]
        )
    );
    // Without a workspace: the connections the user can query somewhere.
    assert_eq!(
        meta_cubes(env, &d.s.bia, None).await,
        (
            StatusCode::OK,
            vec!["a_orders".to_string(), "a_view".to_string()]
        )
    );
    assert_eq!(
        meta_cubes(env, &d.s.ana, None).await.1,
        ["a_orders", "a_view", "b_orders", "b_view", "mixed_view"]
    );
    // A workspace the user is not in shows nothing of it.
    let (status, cubes) = meta_cubes(env, &d.s.bia, Some(&d.w2)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(cubes.is_empty());
    // The platform admin sees everything, with or without a workspace.
    assert_eq!(
        meta_cubes(env, &d.s.admin, None).await.1,
        [
            "a_orders",
            "a_view",
            "b_orders",
            "b_view",
            "c_orders",
            "mixed_view",
            "plain_orders"
        ]
    );
    // A user with no workspace sees no cube.
    let (status, body) = create_user_as(env, &d.s.admin, "dan", "dan-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let dan = login_token(&env.router, "dan", "dan-password-1").await;
    assert_eq!(meta_cubes(env, &dan, None).await, (StatusCode::OK, vec![]));
});

db_test!(
    data_requests_without_a_workspace_are_400_for_members_and_fine_for_admins,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        let query = json!({ "measures": ["a_orders.count"] });
        for path in [
            "/cube/v1/load",
            "/cube/v1/sql",
            "/cube/v1/dry-run",
            "/cube/v1/subscribe",
        ] {
            let answer = call(
                &env.router,
                Method::POST,
                path,
                Some(&d.s.bia),
                &[],
                Some(json!({ "query": query })),
            )
            .await;
            assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{path}");
            assert_eq!(answer.json()["error"], "X-Cube-Workspace is required");
        }
        assert!(d.queries.seen().is_empty());
        let (status, body) = load_in(
            env,
            &d.s.admin,
            None,
            json!({ "measures": ["a_orders.count", "b_orders.count"] }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(d.queries.seen().len(), 1);
    }
);

db_test!(graphql_goes_through_the_same_check, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let graphql = |token: String, workspace: Option<String>, query: &'static str| {
        let router = env.router.clone();
        async move {
            let headers: Vec<(&str, &str)> = workspace
                .as_deref()
                .map(|ws| vec![("x-cube-workspace", ws)])
                .unwrap_or_default();
            call(
                &router,
                Method::POST,
                "/cube/graphql",
                Some(&token),
                &headers,
                Some(json!({ "query": query })),
            )
            .await
            .json()
        }
    };
    let b = "{ cube { b_orders { count } } }";
    let a = "{ cube { a_orders { count } } }";

    let body = graphql(d.s.bia.clone(), Some(d.w1.clone()), b).await;
    assert!(!body["errors"].as_array().unwrap().is_empty(), "{body}");
    // Without a workspace the query check refuses even a released cube.
    let body = graphql(d.s.bia.clone(), None, a).await;
    let errors = body["errors"].to_string();
    assert!(errors.contains("X-Cube-Workspace is required"), "{body}");
    // ana sees b_orders in the schema without a workspace (she manages the
    // connection), but W1 has not released it: the query check refuses.
    let body = graphql(d.s.ana.clone(), Some(d.w1.clone()), b).await;
    assert!(!body["errors"].as_array().unwrap().is_empty(), "{body}");
    assert!(d.queries.seen().is_empty(), "{:?}", d.queries.seen());

    let body = graphql(d.s.bia.clone(), Some(d.w1.clone()), a).await;
    assert!(body["errors"].is_null(), "{body}");
    assert_eq!(d.queries.seen().len(), 1);
});

const ADMIN_ONLY: &str = "Permission denied: platform admins only";

db_test!(cubesql_is_admin_only, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let routes = [
        (
            Method::POST,
            "/cube/v1/cubesql",
            Some(json!({ "query": "SELECT 1" })),
        ),
        (
            Method::POST,
            "/cube/v1/convert-query",
            Some(json!({ "query": "SELECT 1" })),
        ),
        (
            Method::POST,
            "/cube/v1/pre-aggregations/can-use",
            Some(json!({})),
        ),
        (
            Method::POST,
            "/cube/v1/pre-aggregations/jobs",
            Some(json!({})),
        ),
        (Method::GET, "/cube-system/v1/context", None),
        (Method::GET, "/cube-system/v1/pre-aggregations", None),
        (
            Method::POST,
            "/cube-system/v1/pre-aggregations/build",
            Some(json!({})),
        ),
    ];
    for (method, path, body) in routes {
        let answer = call(
            &env.router,
            method.clone(),
            path,
            Some(&d.s.ana),
            &[("x-cube-workspace", &d.w1)],
            body.clone(),
        )
        .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{method} {path}");
        assert_eq!(answer.json()["error"], ADMIN_ONLY, "{method} {path}");
        // The admin gets past the RBAC check (the route's own checks, such
        // as the Playground signature of /cube-system, still apply).
        let answer = call(
            &env.router,
            method.clone(),
            path,
            Some(&d.s.admin),
            &[],
            body,
        )
        .await;
        assert_ne!(answer.json()["error"], ADMIN_ONLY, "{method} {path}");
    }
});

db_test!(
    execute_needs_workspace_owner_and_a_released_connection,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        let execute = |token: String, workspace: Option<String>, connection: Value| {
            let router = env.router.clone();
            async move {
                let headers: Vec<(&str, &str)> = workspace
                    .as_deref()
                    .map(|ws| vec![("x-cube-workspace", ws)])
                    .unwrap_or_default();
                let answer = call(
                    &router,
                    Method::POST,
                    "/cube/v1/execute",
                    Some(&token),
                    &headers,
                    Some(json!({ "connection": connection, "query": "SELECT 1 AS one" })),
                )
                .await;
                (answer.status, answer.json())
            }
        };
        let w1 = Some(d.w1.clone());

        // An editor cannot execute; an owner can, on a released connection only.
        let (status, _) = execute(d.s.caio.clone(), w1.clone(), json!("a_sqlite")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            set_role(env, &d.s.ana, &d.w1, "caio", "owner").await,
            StatusCode::OK
        );
        let (status, body) = execute(d.s.caio.clone(), None, json!("a_sqlite")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"], "X-Cube-Workspace is required");
        let (status, body) = execute(d.s.caio.clone(), w1.clone(), json!("b_sqlite")).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, _) = execute(d.s.caio.clone(), w1.clone(), json!("default")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = execute(d.s.caio.clone(), w1.clone(), json!("a_sqlite")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["rows"], json!([[1]]), "{body}");

        // Ad hoc settings: platform admins only.
        let database = d._dir.path().join("adhoc.db");
        let settings =
            json!({ "CUBEJS_DB_TYPE": "sqlite", "CUBEJS_DB_NAME": database.to_string_lossy() });
        let (status, _) = execute(d.s.caio.clone(), w1.clone(), settings.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = execute(d.s.admin.clone(), None, settings).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = execute(d.s.admin.clone(), None, json!("b_sqlite")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
);

db_test!(spicedb_down_means_503_not_data, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let (_, created) = create_object(env, &d.s.caio, &d.w1, pipeline("p", "secret")).await;
    let path = format!("/cube/v1/objects/{}", created["id"].as_str().unwrap());

    env.authz.set_failing(true);
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let (status, _) = login(&env.router, "bia", "bia-password-1").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, body) = send(&env.router, Method::GET, &path, Some(&d.s.bia), None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(!body.to_string().contains("secret"));
    let (status, _) = meta_cubes(env, &d.s.bia, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    env.authz.set_failing(false);
    assert!(d.queries.seen().is_empty());
});

// The middleware already answers 503 when SpiceDB is down (it resolves the
// identity there), so this calls the RBAC services directly with an
// identity in hand: they must fail closed on their own.
db_test!(rbac_services_fail_closed_when_spicedb_is_down, |store| {
    use cubeserver::rbac::enforce::{RbacMetaService, RbacQueryService};
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let query = RbacQueryService::new(d.queries.clone(), env.rbac.clone());
    let meta = RbacMetaService::new(
        Arc::new(
            cubeserver::meta_adapter::ModelMetaService::load(d._dir.path().join("model"), false)
                .unwrap(),
        ),
        env.rbac.clone(),
        d.queries.data_sources(),
    );
    let ctx = RequestContext {
        user: Some(uuid_of(env, "bia").await),
        username: Some("bia".into()),
        workspace: Some(d.w1.clone()),
        ..RequestContext::default()
    };
    let request = |measure: &str| {
        let value = json!({ "measures": [measure] });
        let (query_type, queries) = cubequery::get_normalized_queries(
            &value,
            false,
            None,
            &cubequery::QueryConfig::default(),
        )
        .unwrap();
        let pivot_query = cubequery::get_pivot_query(query_type, &queries).unwrap();
        NormalizedRequest {
            query_type,
            queries,
            pivot_query,
            join_check: None,
        }
    };

    query.load(&ctx, request("a_orders.count")).await.unwrap();
    assert_eq!(d.queries.seen().len(), 1);
    let err = query
        .load(&ctx, request("b_orders.count"))
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::FORBIDDEN);
    let cubes = meta.meta(&ctx, false).await.unwrap();
    assert_eq!(cubes["cubes"].as_array().unwrap().len(), 2, "{cubes}");

    env.authz.set_failing(true);
    let err = query
        .load(&ctx, request("a_orders.count"))
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::SERVICE_UNAVAILABLE);
    for ctx in [
        ctx.clone(),
        RequestContext {
            workspace: None,
            ..ctx.clone()
        },
    ] {
        let err = meta.meta(&ctx, false).await.unwrap_err();
        assert_eq!(err.status, StatusCode::SERVICE_UNAVAILABLE);
    }
    env.authz.set_failing(false);
    assert_eq!(d.queries.seen().len(), 1);
});

/// A load that runs until told to finish, and records cancels.
#[derive(Debug)]
struct BlockingQuery {
    sources: Arc<DataSources>,
    started: tokio::sync::Notify,
    finish: tokio::sync::Notify,
    cancelled: std::sync::Mutex<Vec<String>>,
}

#[async_trait]
impl QueryService for BlockingQuery {
    fn data_sources(&self) -> Option<Arc<DataSources>> {
        Some(self.sources.clone())
    }

    async fn load(&self, _: &RequestContext, _: NormalizedRequest) -> Result<Value, ApiError> {
        self.started.notify_one();
        self.finish.notified().await;
        Ok(json!({ "data": [] }))
    }

    async fn cancel_query(&self, _: &RequestContext, request_id: &str) -> Result<bool, ApiError> {
        self.cancelled.lock().unwrap().push(request_id.to_string());
        Ok(true)
    }
}

db_test!(
    only_the_user_who_runs_a_query_or_an_admin_cancels_it,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        let inner = Arc::new(BlockingQuery {
            sources: d.queries.data_sources().unwrap(),
            started: Default::default(),
            finish: Default::default(),
            cancelled: Default::default(),
        });
        let service = Arc::new(cubeserver::rbac::enforce::RbacQueryService::new(
            inner.clone(),
            env.rbac.clone(),
        ));
        let ids = user_ids(env, &["bia", "caio", ADMIN]).await;
        let ctx = |user: &str, platform_admin: bool| RequestContext {
            request_id: "req-1-span-1".into(),
            user: Some(ids[user].clone()),
            username: Some(user.into()),
            workspace: Some(d.w1.clone()),
            platform_admin,
            ..RequestContext::default()
        };
        let value = json!({ "measures": ["a_orders.count"] });
        let (query_type, queries) = cubequery::get_normalized_queries(
            &value,
            false,
            None,
            &cubequery::QueryConfig::default(),
        )
        .unwrap();
        let pivot_query = cubequery::get_pivot_query(query_type, &queries).unwrap();
        let request = NormalizedRequest {
            query_type,
            queries,
            pivot_query,
            join_check: None,
        };

        // Nothing runs yet: 404 for everyone.
        for (user, admin) in [("bia", false), (ADMIN, true)] {
            let err = service
                .cancel_query(&ctx(user, admin), "req-1")
                .await
                .unwrap_err();
            assert_eq!(err.status, StatusCode::NOT_FOUND, "{user}");
        }

        let load = {
            let service = service.clone();
            let ctx = ctx("bia", false);
            tokio::spawn(async move { service.load(&ctx, request).await })
        };
        inner.started.notified().await;

        // caio is in the workspace too, but did not start it.
        let err = service
            .cancel_query(&ctx("caio", false), "req-1")
            .await
            .unwrap_err();
        assert_eq!(err.status, StatusCode::NOT_FOUND);
        assert!(service
            .cancel_query(&ctx("bia", false), "req-1")
            .await
            .unwrap());
        assert!(service
            .cancel_query(&ctx(ADMIN, true), "req-1-span-7")
            .await
            .unwrap());
        assert_eq!(*inner.cancelled.lock().unwrap(), ["req-1", "req-1-span-7"]);

        // Finished: forgotten.
        inner.finish.notify_one();
        load.await.unwrap().unwrap();
        let err = service
            .cancel_query(&ctx("bia", false), "req-1")
            .await
            .unwrap_err();
        assert_eq!(err.status, StatusCode::NOT_FOUND);
    }
);

db_test!(
    a_query_without_members_never_runs_for_a_workspace,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        for query in [json!({}), json!({ "measures": [] }), json!({ "limit": 10 })] {
            let (status, body) = load_in(env, &d.s.bia, Some(&d.w1), query.clone()).await;
            assert!(
                status == StatusCode::BAD_REQUEST || status == StatusCode::FORBIDDEN,
                "{query}: {status} {body}"
            );
        }
        assert!(d.queries.seen().is_empty(), "{:?}", d.queries.seen());
    }
);

db_test!(
    the_websocket_names_its_workspace_when_authenticating,
    |store| {
        let d = data_scenario(store).await;
        let load = |id: u32, measure: &str| {
            json!({ "method": "load", "messageId": id, "params": { "query": { "measures": [measure] } } })
            .to_string()
        };

        // No workspace: data methods are refused like the HTTP ones.
        let recorder = Arc::new(Recorder::default());
        let server = cubeserver::ws::SubscriptionServer::new(d.state.clone(), recorder.clone());
        server
            .process_message("c1", &json!({ "authorization": d.s.bia }).to_string())
            .await;
        server
            .process_message("c1", &load(1, "a_orders.count"))
            .await;
        let answer = recorder.last().await;
        assert_eq!(answer["status"], json!(400), "{answer}");
        assert_eq!(answer["message"]["error"], WORKSPACE_REQUIRED);

        // With W1: a_orders runs, b_orders is refused.
        let recorder = Arc::new(Recorder::default());
        let server = cubeserver::ws::SubscriptionServer::new(d.state.clone(), recorder.clone());
        server
            .process_message(
                "c2",
                &json!({ "authorization": d.s.bia, "workspace": d.w1 }).to_string(),
            )
            .await;
        assert_eq!(recorder.last().await, json!({ "handshake": true }));
        server
            .process_message("c2", &load(2, "b_orders.count"))
            .await;
        assert_eq!(recorder.last().await["status"], json!(403));
        assert!(d.queries.seen().is_empty());
        server
            .process_message("c2", &load(3, "a_orders.count"))
            .await;
        assert_eq!(recorder.last().await, json!({ "messageProcessedId": "3" }));
        assert_eq!(d.queries.seen().len(), 1);
    }
);

/// A connection made directly: its row in `org`, `connection#organization`,
/// and a release to each of `workspaces`.
async fn grant_connection(env: &Env, name: &str, org: &str, workspaces: &[&str]) {
    env.rbac
        .store
        .create_connection(name, org.parse().unwrap(), ConnectionOrigin::Assigned)
        .await
        .unwrap();
    let mut relationships = vec![Relationship {
        resource: ObjectRef::new("connection", name.to_string()),
        relation: "organization",
        subject: ObjectRef::new("organization", org.to_string()),
    }];
    for ws in workspaces {
        relationships.push(Relationship {
            resource: ObjectRef::new("connection", name.to_string()),
            relation: "workspace",
            subject: ObjectRef::new("workspace", ws.to_string()),
        });
    }
    env.authz.touch(&relationships).await.unwrap();
}

db_test!(
    a_view_spanning_an_unreleased_source_is_403_member_by_member,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        // mixed_view.count is an a_orders member (released to W1), but the view
        // also spans b_sqlite: refused, as /v1/meta hides the view.
        let (status, body) = load_in(
            env,
            &d.s.bia,
            Some(&d.w1),
            json!({ "measures": ["mixed_view.count"] }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert!(
            body["error"].as_str().unwrap().contains("mixed_view"),
            "{body}"
        );
        assert!(d.queries.seen().is_empty());
        // Released both: the view runs.
        let w3 = workspace_id(env, &d.s.ana, &d.s.org_a, "W3").await;
        for name in ["a_sqlite", "b_sqlite"] {
            assert_eq!(
                release(env, &d.s.ana, Method::PUT, &w3, name).await,
                StatusCode::NO_CONTENT
            );
        }
        let (status, body) = load_in(
        env,
        &d.s.ana,
        Some(&w3),
        json!({ "measures": ["mixed_view.count"], "dimensions": ["mixed_view.b_orders_status"] }),
    )
    .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            meta_cubes(env, &d.s.ana, Some(&w3)).await.1,
            ["a_orders", "a_view", "b_orders", "b_view", "mixed_view"]
        );
    }
);

db_test!(the_default_data_source_must_be_released_too, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let query = json!({ "measures": ["plain_orders.count"] });
    let (status, body) = load_in(env, &d.s.bia, Some(&d.w1), query.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("plain_orders"),
        "{body}"
    );
    assert!(!meta_cubes(env, &d.s.bia, Some(&d.w1))
        .await
        .1
        .contains(&"plain_orders".to_string()));

    grant_connection(env, "default", &d.s.org_a, &[&d.w1]).await;
    let (status, body) = load_in(env, &d.s.bia, Some(&d.w1), query).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        meta_cubes(env, &d.s.bia, Some(&d.w1)).await.1,
        ["a_orders", "a_view", "plain_orders"]
    );
});

db_test!(
    meta_without_a_workspace_ignores_other_orgs_connections,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        let (status, body) = create_user_as(env, &d.s.admin, "dan", "dan-password-1").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let dan = login_token(&env.router, "dan", "dan-password-1").await;
        let org_b = create_org(env, &d.s.admin, "B", "dan").await;
        // c_sqlite belongs to B, but a stale relationship releases it to A's W1.
        grant_connection(env, "c_sqlite", &org_b, &[&d.w1]).await;

        assert_eq!(
            meta_cubes(env, &d.s.bia, None).await.1,
            ["a_orders", "a_view"]
        );
        assert_eq!(
            meta_cubes(env, &d.s.bia, Some(&d.w1)).await.1,
            ["a_orders", "a_view"]
        );
        // B's owner sees it.
        assert_eq!(meta_cubes(env, &dan, None).await.1, ["c_orders"]);
    }
);

/// Serves `/v1/meta?extended` from the model, as a deployment with it would.
#[derive(Debug)]
struct ExtendedMeta(cubeserver::meta_adapter::ModelMetaService);

#[async_trait]
impl MetaService for ExtendedMeta {
    async fn meta(&self, ctx: &RequestContext, only_views: bool) -> Result<Value, ApiError> {
        self.0.meta(ctx, only_views).await
    }

    async fn meta_extended(
        &self,
        ctx: &RequestContext,
        only_views: bool,
    ) -> Result<Value, ApiError> {
        let mut meta = self.0.meta(ctx, only_views).await?;
        meta["extended"] = json!(true);
        Ok(meta)
    }
}

db_test!(meta_extended_is_filtered_too, |store| {
    use cubeserver::rbac::enforce::RbacMetaService;
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let meta = RbacMetaService::new(
        Arc::new(ExtendedMeta(
            cubeserver::meta_adapter::ModelMetaService::load(d._dir.path().join("model"), false)
                .unwrap(),
        )),
        env.rbac.clone(),
        d.queries.data_sources(),
    );
    let ctx = RequestContext {
        user: Some(uuid_of(env, "bia").await),
        username: Some("bia".into()),
        workspace: Some(d.w1.clone()),
        ..RequestContext::default()
    };
    let extended = meta.meta_extended(&ctx, false).await.unwrap();
    assert_eq!(extended["extended"], json!(true));
    let names: Vec<&str> = extended["cubes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a_orders", "a_view"]);
});

db_test!(a_query_service_without_a_snapshot_is_503, |store| {
    use cubeserver::rbac::enforce::{RbacMetaService, RbacQueryService};
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let query = RbacQueryService::new(Arc::new(UnimplementedQueryService), env.rbac.clone());
    let ctx = RequestContext {
        user: Some(uuid_of(env, "bia").await),
        username: Some("bia".into()),
        workspace: Some(d.w1.clone()),
        ..RequestContext::default()
    };
    let value = json!({ "measures": ["a_orders.count"] });
    let (query_type, queries) =
        cubequery::get_normalized_queries(&value, false, None, &cubequery::QueryConfig::default())
            .unwrap();
    let pivot_query = cubequery::get_pivot_query(query_type, &queries).unwrap();
    let err = query
        .sql(
            &ctx,
            NormalizedRequest {
                query_type,
                queries,
                pivot_query,
                join_check: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::SERVICE_UNAVAILABLE);

    let meta = RbacMetaService::new(
        Arc::new(
            cubeserver::meta_adapter::ModelMetaService::load(d._dir.path().join("model"), false)
                .unwrap(),
        ),
        env.rbac.clone(),
        None,
    );
    let err = meta.meta(&ctx, false).await.unwrap_err();
    assert_eq!(err.status, StatusCode::SERVICE_UNAVAILABLE);
});

// The real tenant runtime (planner included), so the check reads the
// planner's snapshot: a model edited on disk changes nothing until the
// runtime reloads, and then the check and the planner move together.
db_test!(the_check_follows_the_planner_not_the_files, |store| {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("model");
    std::fs::create_dir(&model).unwrap();
    let file = model.join("model.yml");
    std::fs::write(&file, DATA_MODEL).unwrap();
    std::fs::write(
        dir.path().join("cube.yml"),
        "version: 1\ndata_sources:\n  default:\n    type: postgres\n  a_sqlite:\n    type: sqlite\n  b_sqlite:\n    type: sqlite\n  c_sqlite:\n    type: sqlite\n",
    )
    .unwrap();
    let config = cubeconfig::CubeConfig::load_with_env(
        dir.path(),
        &cubeconfig::Env::new().with("CUBEJS_SCHEMA_PATH", model.to_string_lossy()),
    )
    .expect("valid cube.yml");
    let registry = Arc::new(cubeserver::tenants::TenantRegistry::new(
        Arc::new(config),
        cubeplanner::Dialect::Postgres,
        Some("postgres".to_string()),
        1,
        false,
    ));
    let authz = Arc::new(FakeAuthz::new());
    let rbac = Arc::new(
        Rbac::with_parts(authz.clone(), store, rbac_config(Duration::ZERO))
            .await
            .expect("rbac starts"),
    );
    let mut state = state_with(Some(rbac.clone()), ServerConfig::default());
    state.tenants = Some(registry.clone());
    let env = Env {
        router: build_app(state),
        rbac,
        authz,
    };
    let s = scenario_from_env(env).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "viewer").await,
        StatusCode::OK
    );
    grant_connection(env, "a_sqlite", &s.org_a, &[&w1]).await;
    grant_connection(env, "b_sqlite", &s.org_a, &[]).await;

    let sql = |measure: &'static str| {
        let router = env.router.clone();
        let token = s.bia.clone();
        let w1 = w1.clone();
        async move {
            let answer = call(
                &router,
                Method::POST,
                "/cube/v1/sql",
                Some(&token),
                &[("x-cube-workspace", &w1)],
                Some(json!({ "query": { "measures": [measure] } })),
            )
            .await;
            (answer.status, answer.json())
        }
    };
    let (status, body) = sql("a_orders.count").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(sql("b_orders.count").await.0, StatusCode::FORBIDDEN);

    // a_orders moves to b_sqlite on disk, and b_orders to a_sqlite. The
    // runtime has not reloaded: its planner still runs a_orders on a_sqlite,
    // so the check still says the same.
    let swapped = DATA_MODEL
        .replacen("data_source: a_sqlite", "data_source: TMP", 1)
        .replacen("data_source: b_sqlite", "data_source: a_sqlite", 1)
        .replacen("data_source: TMP", "data_source: b_sqlite", 1);
    std::fs::write(&file, swapped).unwrap();
    let (status, body) = sql("a_orders.count").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(sql("b_orders.count").await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        meta_cubes(env, &s.bia, Some(&w1)).await.1,
        ["a_orders", "a_view"]
    );

    // After the reload both move together.
    assert!(registry.reload_all().await.is_empty());
    assert_eq!(sql("a_orders.count").await.0, StatusCode::FORBIDDEN);
    let (status, body) = sql("b_orders.count").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        meta_cubes(env, &s.bia, Some(&w1)).await.1,
        ["b_orders", "b_view"]
    );
});

// ---- the Playground ----

/// A server that mounts the Playground, with a `cube.yml` (the data source
/// `default`), an `.env` and a model directory in `dir`.
fn playground_server(dir: &tempfile::TempDir) -> ServerConfig {
    let assets = dir.path().join("playground");
    std::fs::create_dir_all(assets.join("assets")).unwrap();
    std::fs::write(
        assets.join("index.html"),
        r#"<html><div id="playground-root"></div></html>"#,
    )
    .unwrap();
    let model = dir.path().join("model");
    std::fs::create_dir_all(&model).unwrap();
    std::fs::write(model.join("orders.yml"), "cubes: []").unwrap();
    let file = dir.path().join("cube.yml");
    std::fs::write(
        &file,
        "version: 1\ndata_sources:\n  default:\n    type: postgres\n    host: db\n    password: secret\n",
    )
    .unwrap();
    std::fs::write(dir.path().join(".env"), "PORT=4000\n").unwrap();
    ServerConfig {
        config_file: Some(file),
        schema_path: model.to_string_lossy().into_owned(),
        playground_path: Some(assets.to_string_lossy().into_owned()),
        data_sources: vec![("default".to_string(), "postgres".to_string())],
        ..ServerConfig::default()
    }
}

/// A Playground call as the page makes it: under `localhost`, with the key
/// `/playground/context` hands out.
async fn playground(
    router: &axum::Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    use cubeserver::handlers::playground::{playground_key, PLAYGROUND_KEY_HEADER};
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "localhost:4000")
        .header(PLAYGROUND_KEY_HEADER, playground_key());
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
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Every helper route but the context, with a body where it takes one.
fn playground_helpers() -> Vec<(Method, &'static str, Option<Value>)> {
    vec![
        (Method::GET, "/playground/files", None),
        (Method::GET, "/playground/db-schema", None),
        (Method::GET, "/playground/driver?driver=postgres", None),
        (
            Method::POST,
            "/playground/generate-schema",
            Some(json!({ "format": "yaml", "tables": [] })),
        ),
        (Method::GET, "/playground/data-sources", None),
        (
            Method::POST,
            "/playground/data-sources",
            Some(json!({ "name": "y", "variables": { "CUBEJS_DB_TYPE": "sqlite" } })),
        ),
        (
            Method::POST,
            "/playground/data-sources/test",
            Some(json!({ "variables": { "CUBEJS_DB_TYPE": "sqlite" } })),
        ),
        (Method::GET, "/playground/data-sources/default", None),
        (
            Method::PUT,
            "/playground/data-sources/default",
            Some(json!({ "variables": {} })),
        ),
        (Method::DELETE, "/playground/data-sources/default", None),
        (Method::POST, "/playground/env", Some(json!({}))),
        (Method::POST, "/playground/test-connection", Some(json!({}))),
        (
            Method::POST,
            "/playground/schema/pre-aggregation",
            Some(json!({})),
        ),
    ]
}

db_test!(playground_context_hands_out_no_token_with_rbac, |store| {
    let dir = tempfile::tempdir().unwrap();
    let env = env_with_server(store, rbac_config(Duration::ZERO), playground_server(&dir)).await;
    let (status, body) =
        playground(&env.router, Method::GET, "/playground/context", None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.get("cubejsToken").is_none(), "{body}");
    assert_eq!(body["authRequired"], json!(true), "{body}");
    assert_eq!(body["rbac"], json!(true), "{body}");
    // The key comes only with the flag that says a login is needed: alone
    // it opens nothing.
    assert!(body["playgroundKey"].is_string(), "{body}");
    assert_eq!(body["basePath"], "/cube", "{body}");
});

db_test!(playground_token_minting_is_gone_with_rbac, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = scenario_with(store, playground_server(&dir)).await;
    for token in [None, Some(s.admin.as_str()), Some(s.ana.as_str())] {
        let (status, body) = playground(
            &s.env.router,
            Method::POST,
            "/playground/token",
            token,
            Some(json!({ "payload": { "sub": "admin" } })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert!(body.get("token").is_none(), "{body}");
    }
});

/// Authenticates as the real service does, but reports the token as not
/// verified: the dev-mode fallthrough that lets a request through anyway.
#[derive(Debug)]
struct Unverified(CubeAuthService);

#[async_trait]
impl cubeserver::services::AuthService for Unverified {
    async fn authenticate(
        &self,
        authorization: Option<&str>,
    ) -> Result<cubeserver::services::AuthenticatedRequest, ApiError> {
        let mut authenticated = self.0.authenticate(authorization).await?;
        authenticated.token_verified = false;
        Ok(authenticated)
    }

    async fn api_scopes(&self, security_context: &Value) -> Result<Vec<String>, ApiError> {
        self.0.api_scopes(security_context).await
    }
}

/// A SQLite data source in `dir` for organization `org`, as the Data Source
/// page adds it.
fn sqlite_source(name: &str, org: &str, dir: &tempfile::TempDir) -> Value {
    json!({
        "name": name,
        "organizationId": org,
        "variables": {
            "CUBEJS_DB_TYPE": "sqlite",
            "CUBEJS_DB_NAME": dir.path().join(format!("{name}.db")).to_string_lossy(),
        },
    })
}

db_test!(an_organization_owner_manages_its_own_data_sources, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = scenario_with(store, playground_server(&dir)).await;
    let router = &s.env.router;
    let org_b = create_org(&s.env, &s.admin, "B", "bia").await;
    let names = |body: &Value| -> Vec<String> {
        body["dataSources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["name"].as_str().unwrap().to_string())
            .collect()
    };

    // The admin adds one for B.
    let (status, body) = playground(
        router,
        Method::POST,
        "/playground/data-sources",
        Some(&s.admin),
        Some(sqlite_source("theirs", &org_b, &dir)),
    )
    .await;
    assert!(status.is_success(), "{body}");

    // `ana` owns A: she adds one for A...
    let (status, body) = playground(
        router,
        Method::POST,
        "/playground/data-sources",
        Some(&s.ana),
        Some(sqlite_source("mine", &s.org_a, &dir)),
    )
    .await;
    assert!(status.is_success(), "{body}");
    let row = s.env.rbac.store.connection("mine").await.unwrap().expect("a connection row");
    assert_eq!(row.organization_id.to_string(), s.org_a);

    // ...and sees only A's: not B's, not the platform's (`default`).
    let (status, body) =
        playground(router, Method::GET, "/playground/data-sources", Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["mine"], "{body}");
    assert_eq!(body["dataSources"][0]["organization"]["id"], json!(s.org_a), "{body}");
    // The admin still sees them all.
    let (_, body) =
        playground(router, Method::GET, "/playground/data-sources", Some(&s.admin), None).await;
    for name in ["default", "mine", "theirs"] {
        assert!(names(&body).iter().any(|n| n == name), "{name}: {body}");
    }

    // Not for B, not without an organization.
    for request in [
        sqlite_source("intruder", &org_b, &dir),
        json!({ "name": "nowhere", "variables": { "CUBEJS_DB_TYPE": "sqlite" } }),
    ] {
        let (status, body) = playground(
            router,
            Method::POST,
            "/playground/data-sources",
            Some(&s.ana),
            Some(request),
        )
        .await;
        assert!(status.is_client_error(), "{body}");
    }
    assert!(s.env.rbac.store.connection("intruder").await.unwrap().is_none());

    // Hers she reads, tests, edits and deletes; the others she cannot touch.
    let (status, body) =
        playground(router, Method::GET, "/playground/data-sources/mine", Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = playground(
        router,
        Method::POST,
        "/playground/data-sources/test",
        Some(&s.ana),
        Some(json!({ "variables": sqlite_source("probe", &s.org_a, &dir)["variables"] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for other in ["theirs", "default"] {
        let path = format!("/playground/data-sources/{other}");
        for (method, request) in [
            (Method::GET, None),
            (Method::PUT, Some(json!({ "variables": {} }))),
            (Method::DELETE, None),
        ] {
            let (status, body) =
                playground(router, method.clone(), &path, Some(&s.ana), request).await;
            assert!(
                status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
                "{method} {path}: {status} {body}"
            );
        }
        let (status, body) = playground(
            router,
            Method::POST,
            "/playground/data-sources/test",
            Some(&s.ana),
            Some(json!({ "dataSource": other })),
        )
        .await;
        assert!(
            status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
            "test {other}: {status} {body}"
        );
    }
    assert!(s.env.rbac.store.connection("theirs").await.unwrap().is_some());
    let (status, body) = playground(
        router,
        Method::DELETE,
        "/playground/data-sources/mine",
        Some(&s.ana),
        None,
    )
    .await;
    assert!(status.is_success(), "{body}");
    assert!(s.env.rbac.store.connection("mine").await.unwrap().is_none());
});

db_test!(playground_helpers_need_a_platform_admin, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = scenario_with(store, playground_server(&dir)).await;
    let router = &s.env.router;
    for (method, path, body) in playground_helpers() {
        for token in [None, Some("not-a-token")] {
            let (status, answer) =
                playground(router, method.clone(), path, token, body.clone()).await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "{method} {path}: {answer}"
            );
        }
        // `caio` administers nothing: refused everywhere.
        let (status, answer) =
            playground(router, method.clone(), path, Some(&s.caio), body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {answer}");
        // `ana` owns an organization: only its data sources open to her
        // (an_organization_owner_manages_its_own_data_sources).
        if !path.starts_with("/playground/data-sources") {
            let (status, answer) =
                playground(router, method.clone(), path, Some(&s.ana), body.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {answer}");
        }
    }

    // A platform admin gets through.
    let (status, body) = playground(
        router,
        Method::GET,
        "/playground/files",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["files"][0]["fileName"], "orders.yml", "{body}");
    let (status, body) = playground(
        router,
        Method::GET,
        "/playground/driver?driver=postgres",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = playground(
        router,
        Method::GET,
        "/playground/data-sources",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Still only with the key, and only under a name that cannot be rebound.
    let request = |key: bool, host: &str| {
        let mut request = Request::builder()
            .uri("/playground/data-sources")
            .header(header::HOST, host)
            .header(header::AUTHORIZATION, format!("Bearer {}", s.admin));
        if key {
            request = request.header(
                cubeserver::handlers::playground::PLAYGROUND_KEY_HEADER,
                cubeserver::handlers::playground::playground_key(),
            );
        }
        request.body(Body::empty()).unwrap()
    };
    let status = router
        .clone()
        .oneshot(request(false, "localhost"))
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::FORBIDDEN);
    let status = router
        .clone()
        .oneshot(request(true, "evil.example"))
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A token the authenticator did not verify is no login, even the
    // admin's.
    let mut state = state_with(Some(s.env.rbac.clone()), playground_server(&dir));
    state.auth = Arc::new(Unverified(CubeAuthService::new(auth_config())));
    let unverified = build_app(state);
    let (status, body) = playground(
        &unverified,
        Method::GET,
        "/playground/files",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
});

#[tokio::test]
async fn playground_unchanged_without_rbac() {
    let dir = tempfile::tempdir().unwrap();
    let router = build_app(state_with(None, playground_server(&dir)));
    let (status, body) = playground(&router, Method::GET, "/playground/context", None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["cubejsToken"].is_string(), "{body}");
    assert!(body.get("authRequired").is_none(), "{body}");
    assert!(body.get("rbac").is_none(), "{body}");
    let (status, body) = playground(
        &router,
        Method::POST,
        "/playground/token",
        None,
        Some(json!({ "payload": { "tenant": "a" } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["token"].is_string(), "{body}");
    // The helpers take no login, as before.
    let (status, body) = playground(&router, Method::GET, "/playground/files", None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

db_test!(playground_delete_drops_the_connections_grants, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = scenario_with(store, playground_server(&dir)).await;
    let env = &s.env;
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(
        release(env, &s.ana, Method::PUT, &w1, "x").await,
        StatusCode::NO_CONTENT
    );

    let (status, body) = playground(
        &env.router,
        Method::DELETE,
        "/playground/data-sources/x",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(env.rbac.store.connection("x").await.unwrap().is_none());
    assert!(released(env, &w1).await.is_empty());
});

db_test!(playground_create_refuses_a_tracked_name, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = scenario_with(store, playground_server(&dir)).await;
    let env = &s.env;
    env.rbac
        .store
        .create_connection("z", s.org_a.parse().unwrap(), ConnectionOrigin::Assigned)
        .await
        .unwrap();
    let (status, body) = playground(
        &env.router,
        Method::POST,
        "/playground/data-sources",
        Some(&s.admin),
        Some(json!({
            "name": "z",
            "variables": {
                "CUBEJS_DB_TYPE": "sqlite",
                "CUBEJS_DB_NAME": dir.path().join("z.db").to_string_lossy(),
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let yml = std::fs::read_to_string(dir.path().join("cube.yml")).unwrap();
    assert!(!yml.contains("  z:"), "{yml}");
});

db_test!(listing_users_without_paging_is_unchanged, |store| {
    let s = scenario(store).await;
    let (status, list) = send(
        &s.env.router,
        Method::GET,
        "/cube/v1/users",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(list.get("total").is_none(), "{list}");
    assert_eq!(list["users"].as_array().unwrap().len(), 4);
});

db_test!(users_search_and_paging, |store| {
    let s = scenario(store).await;
    let (status, list) = send(
        &s.env.router,
        Method::GET,
        "/cube/v1/users?q=bi",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let ids: Vec<&str> = list["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["username"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["bia"]);
    assert_eq!(list["total"], 1);

    let (status, list) = send(
        &s.env.router,
        Method::GET,
        "/cube/v1/users?limit=2&offset=0",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["users"].as_array().unwrap().len(), 2);
    assert_eq!(list["total"], 4);
});

db_test!(a_limit_above_200_is_400, |store| {
    let s = scenario(store).await;
    for path in [
        "/cube/v1/users?limit=201",
        "/cube/v1/users?limit=-1",
        "/cube/v1/organizations?offset=-1",
    ] {
        let (status, body) = send(&s.env.router, Method::GET, path, Some(&s.admin), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
    }
});

db_test!(
    workspaces_listing_spans_organizations_and_respects_visibility,
    |store| {
        let s = scenario(store).await;
        let env = &s.env;
        let alpha = create_org(env, &s.admin, "Alpha", "ana").await;
        let beta = create_org(env, &s.admin, "Beta", "ana").await;
        workspace_id(env, &s.admin, &alpha, "ops").await;
        let fin = workspace_id(env, &s.admin, &beta, "fin").await;
        assert_eq!(
            set_role(env, &s.admin, &fin, "bia", "viewer").await,
            StatusCode::OK
        );

        let get = |path: String, token: String| async move {
            send(&env.router, Method::GET, &path, Some(&token), None).await
        };
        let (status, list) = get("/cube/v1/workspaces".into(), s.admin.clone()).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(names(&list, "workspaces"), ["ops", "fin"]);
        assert_eq!(list["total"], 2);
        let orgs: Vec<&str> = list["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["organizationName"].as_str().unwrap())
            .collect();
        assert_eq!(orgs, ["Alpha", "Beta"]);

        let (_, list) = get("/cube/v1/workspaces".into(), s.bia.clone()).await;
        assert_eq!(names(&list, "workspaces"), ["fin"]);

        let (_, list) = get(
            format!("/cube/v1/workspaces?organizationId={alpha}"),
            s.admin.clone(),
        )
        .await;
        assert_eq!(names(&list, "workspaces"), ["ops"]);

        let (_, list) = get("/cube/v1/workspaces?q=alp".into(), s.admin.clone()).await;
        assert_eq!(names(&list, "workspaces"), ["ops"]);

        let (status, _) = get(
            "/cube/v1/workspaces?organizationId=nope".into(),
            s.admin.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
);

db_test!(connections_listing_is_for_platform_admins, |store| {
    let s = scenario(store).await;
    let (status, _) = send(
        &s.env.router,
        Method::GET,
        "/cube/v1/connections",
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = send(
        &s.env.router,
        Method::GET,
        "/cube/v1/connections",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["connections"].is_array(), "{body}");
});

// ---- access graph ----

async fn access_graph(env: &Env, token: &str, user: &str) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/users/{user}/access"),
        Some(token),
        None,
    )
    .await
}

fn has_grant(graph: &Value, resource: &str, permission: &str) -> bool {
    graph["grants"]
        .as_array()
        .unwrap()
        .iter()
        .any(|g| g["resource"] == resource && g["permission"] == permission)
}

db_test!(access_graph_is_for_platform_admins, |store| {
    let s = scenario(store).await;
    let (status, _) = access_graph(&s.env, &s.ana, "ana").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = access_graph(&s.env, &s.admin, "nobody").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = access_graph(&s.env, &s.admin, "ana").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["id"], json!(uuid_of(&s.env, "ana").await));
    assert_eq!(body["user"]["username"], "ana");
    assert_eq!(body["platformAdmin"], false);
});

db_test!(access_graph_agrees_with_check, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let ops = workspace_id(env, &s.ana, &s.org_a, "ops").await;
    let fin = workspace_id(env, &s.ana, &s.org_a, "fin").await;
    assert_eq!(
        set_role(env, &s.ana, &ops, "bia", "editor").await,
        StatusCode::OK
    );
    assert_eq!(
        set_role(env, &s.ana, &fin, "caio", "viewer").await,
        StatusCode::OK
    );
    for user in ["ana", "bia", "caio"] {
        let (status, graph) = access_graph(env, &s.admin, user).await;
        let id = uuid_of(env, user).await;
        assert_eq!(status, StatusCode::OK, "{graph}");
        let org = ObjectRef::new("organization", s.org_a.clone());
        for permission in ["admin", "view", "manage_connections"] {
            assert_eq!(
                has_grant(&graph, &format!("organization:{}", s.org_a), permission),
                env.authz.check(&org, permission, &id).await.unwrap(),
                "{user} {permission} on the organization: {graph}"
            );
        }
        for ws in [&ops, &fin] {
            let resource = ObjectRef::new("workspace", ws.clone());
            for permission in ["manage", "edit", "view", "query", "execute"] {
                assert_eq!(
                    has_grant(&graph, &format!("workspace:{ws}"), permission),
                    env.authz.check(&resource, permission, &id).await.unwrap(),
                    "{user} {permission} on {ws}: {graph}"
                );
            }
        }
    }
});

db_test!(access_graph_hides_manage_on_assigned_connections, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    assert_eq!(
        assign(env, &s.admin, "shared", &s.org_a).await,
        StatusCode::NO_CONTENT
    );
    let ops = workspace_id(env, &s.ana, &s.org_a, "ops").await;
    assert_eq!(
        release(env, &s.ana, Method::PUT, &ops, "shared").await,
        StatusCode::NO_CONTENT
    );
    let (status, graph) = access_graph(env, &s.admin, "ana").await;
    assert_eq!(status, StatusCode::OK, "{graph}");
    assert!(has_grant(&graph, "connection:shared", "query"), "{graph}");
    assert!(!has_grant(&graph, "connection:shared", "manage"), "{graph}");
    let node = graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "connection:shared")
        .unwrap_or_else(|| panic!("no connection node: {graph}"));
    assert!(
        node["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("assigned")),
        "{node}"
    );
    // The API agrees: the owner of the organization cannot edit it.
    let (status, body) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/connections/shared",
        Some(&s.ana),
        Some(json!({ "variables": { "CUBEJS_DB_HOST": "elsewhere" } })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
});

db_test!(listings_and_the_access_graph_need_a_token, |store| {
    let s = scenario(store).await;
    for path in [
        "/cube/v1/workspaces",
        "/cube/v1/connections",
        "/cube/v1/users/ana/access",
    ] {
        let (status, body) = send(&s.env.router, Method::GET, path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}: {body}");
    }
});

db_test!(access_graph_queries_only_configured_connections, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = add_connection(env, &s.ana, &s.org_a, "x", &dir).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A connection whose data source is gone from cube.yml (removed by hand).
    env.rbac
        .store
        .create_connection("gone", s.org_a.parse().unwrap(), ConnectionOrigin::Created)
        .await
        .unwrap();
    env.authz
        .touch(&[Relationship {
            resource: ObjectRef::new("connection", "gone"),
            relation: "organization",
            subject: ObjectRef::new("organization", s.org_a.clone()),
        }])
        .await
        .unwrap();
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    for name in ["x", "gone"] {
        assert_eq!(
            release(env, &s.ana, Method::PUT, &w1, name).await,
            StatusCode::NO_CONTENT,
            "{name}"
        );
    }
    assert_eq!(
        set_role(env, &s.ana, &w1, "bia", "viewer").await,
        StatusCode::OK
    );

    let (status, graph) = access_graph(env, &s.admin, "bia").await;
    assert_eq!(status, StatusCode::OK, "{graph}");
    let (status, list) = workspace_connections(env, &s.bia, &w1).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let listed: std::collections::BTreeMap<&str, &Value> = list["connections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["name"].as_str().unwrap(), &c["type"]))
        .collect();

    // x: released, configured and queryable, as the graph says.
    assert_eq!(listed.get("x"), Some(&&json!("sqlite")), "{list}");
    let x = ObjectRef::new("connection", "x");
    assert!(env.authz.check(&x, "query", &uuid_of(env, "bia").await).await.unwrap());
    assert!(has_grant(&graph, "connection:x", "query"), "{graph}");

    // gone: released, but there is no data source to run it on, so the
    // workspace lists it without a type and the graph gives no query.
    assert_eq!(listed.get("gone"), Some(&&Value::Null), "{list}");
    assert!(!has_grant(&graph, "connection:gone", "query"), "{graph}");
    let node = graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "connection:gone")
        .unwrap_or_else(|| panic!("no connection node: {graph}"));
    assert_eq!(node["notes"], json!(["data source missing"]), "{node}");
});

// ---- rules ----

async fn create_rule(env: &Env, token: &str, ws: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::POST,
        &format!("/cube/v1/workspaces/{ws}/rules"),
        Some(token),
        Some(body),
    )
    .await
}

async fn rule_member(env: &Env, token: &str, method: Method, rule: &str, user: &str) -> StatusCode {
    send(
        &env.router,
        method,
        &format!("/cube/v1/rules/{rule}/members/{user}"),
        Some(token),
        None,
    )
    .await
    .0
}

async fn patch_rule(env: &Env, token: &str, rule: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/rules/{rule}"),
        Some(token),
        Some(body),
    )
    .await
}

async fn rename_status(env: &Env, token: &str, ws: &str) -> StatusCode {
    send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/workspaces/{ws}"),
        Some(token),
        Some(json!({ "name": format!("renamed-{}", uuid::Uuid::new_v4().simple()) })),
    )
    .await
    .0
}

async fn workspace_status(env: &Env, token: &str, ws: &str) -> StatusCode {
    send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{ws}"),
        Some(token),
        None,
    )
    .await
    .0
}

db_test!(
    a_rule_gives_its_members_its_type_in_the_workspace,
    |store| {
        let s = scenario(store).await;
        let env = &s.env;
        let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;

        let (status, rule) = create_rule(
            env,
            &s.ana,
            &w1,
            json!({ "description": "  Analysts  ", "type": "Analytics", "role": "viewer" }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{rule}");
        assert_eq!(rule["description"], "Analysts");
        assert_eq!(rule["type"], "Analytics");
        assert_eq!(rule["role"], "viewer");
        assert_eq!(rule["workspaceId"], json!(w1));
        assert_eq!(rule["workspaceName"], "W1");
        assert_eq!(rule["organizationId"], json!(s.org_a));
        assert_eq!(rule["organizationName"], "A");
        let rule = rule["id"].as_str().unwrap().to_string();

        // Before joining, bia sees nothing.
        assert_eq!(
            workspace_status(env, &s.bia, &w1).await,
            StatusCode::NOT_FOUND
        );
        assert!(org_names(env, &s.bia).await.is_empty());

        assert_eq!(
            rule_member(env, &s.ana, Method::PUT, &rule, "bia").await,
            StatusCode::OK
        );
        // A viewer: sees the workspace and its organization, cannot manage it.
        assert_eq!(workspace_status(env, &s.bia, &w1).await, StatusCode::OK);
        assert_eq!(org_names(env, &s.bia).await, ["A"]);
        assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::FORBIDDEN);
        // Nor manage the rule.
        assert_eq!(
            rule_member(env, &s.bia, Method::PUT, &rule, "caio").await,
            StatusCode::FORBIDDEN
        );

        let (status, members) = send(
            &env.router,
            Method::GET,
            &format!("/cube/v1/rules/{rule}/members"),
            Some(&s.bia),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{members}");
        assert_eq!(
            members["members"],
            json!([{ "user": uuid_of(env, "bia").await, "username": "bia" }])
        );

        // A new type is only a label: the role stays.
        let (status, body) =
            patch_rule(env, &s.ana, &rule, json!({ "type": "Finance team" })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            (body["type"].as_str(), body["role"].as_str()),
            (Some("Finance team"), Some("viewer"))
        );
        assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::FORBIDDEN);
        // The role changes the access.
        let (status, body) = patch_rule(env, &s.ana, &rule, json!({ "role": "owner" })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::OK);

        // bia lists the rule.
        let (status, list) = send(
            &env.router,
            Method::GET,
            "/cube/v1/rules?q=finance",
            Some(&s.bia),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["total"], 1, "{list}");
        assert_eq!(list["rules"][0]["id"], json!(rule));
        // caio sees none.
        let (_, list) = send(
            &env.router,
            Method::GET,
            "/cube/v1/rules",
            Some(&s.caio),
            None,
        )
        .await;
        assert_eq!(list["total"], 0, "{list}");

        // Leaving the rule takes the access away.
        assert_eq!(
            rule_member(env, &s.ana, Method::DELETE, &rule, "bia").await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            workspace_status(env, &s.bia, &w1).await,
            StatusCode::NOT_FOUND
        );
        assert!(org_names(env, &s.bia).await.is_empty());
    }
);

db_test!(a_rule_moves_between_workspaces_with_its_members, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let w2 = workspace_id(env, &s.ana, &s.org_a, "W2").await;
    let org_b = create_org(env, &s.admin, "B", "caio").await;
    let wb = workspace_id(env, &s.admin, &org_b, "WB").await;

    let (_, rule) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "Ops", "type": "Ops", "role": "editor" }),
    )
    .await;
    let rule = rule["id"].as_str().unwrap().to_string();
    rule_member(env, &s.ana, Method::PUT, &rule, "bia").await;

    let (status, moved) = patch_rule(env, &s.ana, &rule, json!({ "workspaceId": w2 })).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["workspaceName"], "W2");
    assert_eq!(
        workspace_status(env, &s.bia, &w1).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(workspace_status(env, &s.bia, &w2).await, StatusCode::OK);

    // Into another organization only with `manage` on the target too.
    let (status, _) = patch_rule(env, &s.ana, &rule, json!({ "workspaceId": wb })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, moved) = patch_rule(env, &s.admin, &rule, json!({ "workspaceId": wb })).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["organizationName"], "B");
    assert_eq!(org_names(env, &s.bia).await, ["B"]);
    assert_eq!(workspace_status(env, &s.bia, &wb).await, StatusCode::OK);
    assert_eq!(
        workspace_status(env, &s.bia, &w2).await,
        StatusCode::NOT_FOUND
    );

    // Deleting the workspace takes the rule and every relationship of it.
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{wb}"),
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let left = env
        .authz
        .read(&RelationshipFilter {
            kind: "rule",
            id: None,
            relation: None,
            subject: None,
        })
        .await
        .unwrap();
    assert!(left.is_empty(), "{left:?}");
    let in_org = env
        .authz
        .read(&RelationshipFilter {
            kind: "organization",
            id: Some(org_b.clone()),
            relation: Some("rule"),
            subject: None,
        })
        .await
        .unwrap();
    assert!(in_org.is_empty(), "{in_org:?}");
    assert!(org_names(env, &s.bia).await.is_empty());
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/rules/{rule}"),
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(rules_validate_their_fields_and_delete, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    for body in [
        json!({ "description": " ", "type": "Analytics", "role": "viewer" }),
        json!({ "description": "x", "type": "Ops", "role": "admin" }),
        json!({ "description": "x", "type": " ", "role": "viewer" }),
        json!({ "description": "x", "type": "t".repeat(101), "role": "viewer" }),
        json!({ "description": "x", "type": "Ops" }),
        json!({ "description": "x".repeat(501), "type": "Analytics", "role": "viewer" }),
        json!({ "description": "x", "role": "viewer" }),
    ] {
        let (status, answer) = create_rule(env, &s.ana, &w1, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    }
    // Only who manages the workspace creates rules.
    let (status, _) = create_rule(
        env,
        &s.bia,
        &w1,
        json!({ "description": "x", "type": "Analytics", "role": "viewer" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, rule) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "Temp", "type": "Analytics", "role": "viewer" }),
    )
    .await;
    let rule = rule["id"].as_str().unwrap().to_string();
    // Disabled and unknown users do not join.
    assert_eq!(
        rule_member(env, &s.ana, Method::PUT, &rule, "nobody").await,
        StatusCode::NOT_FOUND
    );
    rule_member(env, &s.ana, Method::PUT, &rule, "bia").await;
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/rules/{rule}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        workspace_status(env, &s.bia, &w1).await,
        StatusCode::NOT_FOUND
    );
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/rules/{rule}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

// ---- organization roles ----

async fn create_role(env: &Env, token: &str, org: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::POST,
        &format!("/cube/v1/organizations/{org}/roles"),
        Some(token),
        Some(body),
    )
    .await
}

async fn patch_role(env: &Env, token: &str, role: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/roles/{role}"),
        Some(token),
        Some(body),
    )
    .await
}

/// How many objects of `ws` the caller lists (the listing must answer 200).
async fn listed_objects(env: &Env, token: &str, ws: &str) -> usize {
    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{ws}/objects"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list["objects"].as_array().unwrap().len()
}

async fn objects_status(env: &Env, token: &str, ws: &str) -> StatusCode {
    send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{ws}/objects"),
        Some(token),
        None,
    )
    .await
    .0
}

db_test!(
    an_organization_role_grants_exactly_its_permissions,
    |store| {
        let s = scenario(store).await;
        let env = &s.env;
        let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;

        let (status, role) = create_role(
            env,
            &s.ana,
            &s.org_a,
            json!({ "name": "Analyst", "permissions": ["query"] }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{role}");
        // What `query` implies comes along.
        assert_eq!(role["permissions"], json!(["view", "query"]));
        let role = role["id"].as_str().unwrap().to_string();

        let (status, rule) = create_rule(
            env,
            &s.ana,
            &w1,
            json!({ "description": "Analysts", "type": "finance", "roleId": role }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{rule}");
        assert_eq!(rule["role"], Value::Null);
        assert_eq!(rule["roleId"], json!(role));
        assert_eq!(rule["roleName"], "Analyst");
        assert_eq!(rule["permissions"], json!(["view", "query"]));
        let rule = rule["id"].as_str().unwrap().to_string();
        rule_member(env, &s.ana, Method::PUT, &rule, "bia").await;

        // view and query only: no objects, no managing.
        assert_eq!(workspace_status(env, &s.bia, &w1).await, StatusCode::OK);
        assert_eq!(org_names(env, &s.bia).await, ["A"]);
        // Listing takes `view` only: without `read_objects`, nothing is listed.
        assert_eq!(listed_objects(env, &s.bia, &w1).await, 0);
        let (status, _) = create_object(env, &s.bia, &w1, pipeline("p", "{}")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::FORBIDDEN);

        // Editing the role reaches the rule at once.
        let (status, edited) = patch_role(
            env,
            &s.ana,
            &role,
            json!({ "permissions": ["query", "write_objects"] }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{edited}");
        assert_eq!(
            edited["permissions"],
            json!(["view", "query", "read_objects", "write_objects"])
        );
        assert_eq!(edited["rules"], 1);
        assert_eq!(objects_status(env, &s.bia, &w1).await, StatusCode::OK);
        let (status, body) = create_object(env, &s.bia, &w1, pipeline("p", "{}")).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::FORBIDDEN);

        let (status, _) =
            patch_role(env, &s.ana, &role, json!({ "permissions": ["manage"] })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::OK);

        let (status, _) = patch_role(env, &s.ana, &role, json!({ "permissions": ["view"] })).await;
        assert_eq!(status, StatusCode::OK);
        // Listing takes `view` only: without `read_objects`, nothing is listed.
        assert_eq!(listed_objects(env, &s.bia, &w1).await, 0);
        assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::FORBIDDEN);
        assert_eq!(workspace_status(env, &s.bia, &w1).await, StatusCode::OK);

        // The access graph names the role: the rule reaches it, and carries
        // its name to the workspace.
        let (status, graph) = access_graph(env, &s.admin, "bia").await;
        assert_eq!(status, StatusCode::OK, "{graph}");
        let edges = graph["edges"].as_array().unwrap();
        assert!(
            edges
                .iter()
                .any(|e| e["label"] == "Analyst" && e["from"].as_str().unwrap().starts_with("rule:")),
            "{graph}"
        );
        assert!(
            edges.iter().any(|e| e["label"] == "role" && e["to"] == format!("role:{role}")),
            "{graph}"
        );

        // A rule turns from the custom role to the default editor and back.
        let editor = default_role_id(env, &s.ana, &s.org_a, "editor").await;
        let (status, body) = patch_rule(env, &s.ana, &rule, json!({ "role": "editor" })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            (body["role"].as_str(), body["roleId"].as_str()),
            (Some("editor"), Some(editor.as_str()))
        );
        assert_eq!(objects_status(env, &s.bia, &w1).await, StatusCode::OK);
        let (status, body) = patch_rule(env, &s.ana, &rule, json!({ "roleId": role })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Listing takes `view` only: without `read_objects`, nothing is listed.
        assert_eq!(listed_objects(env, &s.bia, &w1).await, 0);
    }
);

db_test!(organization_roles_stay_in_their_organization, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let org_b = create_org(env, &s.admin, "B", "caio").await;
    let wb = workspace_id(env, &s.admin, &org_b, "WB").await;
    let (_, role_a) = create_role(
        env,
        &s.ana,
        &s.org_a,
        json!({ "name": "R", "permissions": ["view"] }),
    )
    .await;
    let role_a = role_a["id"].as_str().unwrap().to_string();
    let (_, role_b) = create_role(
        env,
        &s.caio,
        &org_b,
        json!({ "name": "R", "permissions": ["query"] }),
    )
    .await;
    let role_b = role_b["id"].as_str().unwrap().to_string();

    // A role of B in a workspace of A.
    let (status, _) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "x", "type": "t", "roleId": role_b }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Both or neither.
    let (status, _) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "x", "type": "t", "role": "viewer", "roleId": role_a }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (_, rule) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "x", "type": "t", "roleId": role_a }),
    )
    .await;
    let rule = rule["id"].as_str().unwrap().to_string();
    rule_member(env, &s.ana, Method::PUT, &rule, "bia").await;
    // To B only with a role of B.
    let (status, _) = patch_rule(env, &s.admin, &rule, json!({ "workspaceId": wb })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, moved) = patch_rule(
        env,
        &s.admin,
        &rule,
        json!({ "workspaceId": wb, "roleId": role_b }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["permissions"], json!(["view", "query"]));
    assert_eq!(
        workspace_status(env, &s.bia, &w1).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(workspace_status(env, &s.bia, &wb).await, StatusCode::OK);
    assert_eq!(org_names(env, &s.bia).await, ["B"]);

    // Only the organization's admins manage its roles; members list them.
    let (status, _) = create_role(
        env,
        &s.bia,
        &org_b,
        json!({ "name": "S", "permissions": ["view"] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{org_b}/roles"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let r = list["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == json!(role_b))
        .unwrap_or_else(|| panic!("{list}"));
    assert_eq!(r["rules"], 1, "{list}");
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}/roles", s.org_a),
        Some(&s.caio),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(roles_validate_and_cannot_be_deleted_while_in_use, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    for body in [
        json!({ "name": " ", "permissions": ["view"] }),
        json!({ "name": "x", "permissions": [] }),
        json!({ "name": "x", "permissions": ["admin"] }),
        json!({ "name": "x".repeat(101), "permissions": ["view"] }),
    ] {
        let (status, answer) = create_role(env, &s.ana, &s.org_a, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    }
    let (_, role) = create_role(
        env,
        &s.ana,
        &s.org_a,
        json!({ "name": "Ops", "permissions": ["execute"] }),
    )
    .await;
    let role = role["id"].as_str().unwrap().to_string();
    let (status, _) = create_role(
        env,
        &s.ana,
        &s.org_a,
        json!({ "name": "Ops", "permissions": ["view"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (_, rule) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "x", "type": "t", "roleId": role }),
    )
    .await;
    let rule = rule["id"].as_str().unwrap().to_string();
    let role_path = format!("/cube/v1/roles/{role}");
    let delete_role = || send(&env.router, Method::DELETE, &role_path, Some(&s.ana), None);
    assert_eq!(delete_role().await.0, StatusCode::CONFLICT);
    send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/rules/{rule}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(delete_role().await.0, StatusCode::NO_CONTENT);
    let left = env
        .authz
        .read(&RelationshipFilter {
            kind: "role",
            id: Some(role.clone()),
            relation: None,
            subject: None,
        })
        .await
        .unwrap();
    assert!(left.is_empty(), "{left:?}");
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/roles/{role}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

// ---- default roles ----

async fn list_roles(env: &Env, token: &str, org: &str) -> Vec<Value> {
    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{org}/roles"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list["roles"].as_array().unwrap().clone()
}

/// The id of the organization's default role with `key`.
async fn default_role_id(env: &Env, token: &str, org: &str, key: &str) -> String {
    let roles = list_roles(env, token, org).await;
    roles
        .iter()
        .find(|r| r["builtin"] == key)
        .unwrap_or_else(|| panic!("no default {key} role: {roles:?}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn rule_relationships(env: &Env, ws: &str) -> Vec<Relationship> {
    env.authz
        .read(&RelationshipFilter {
            kind: "workspace",
            id: Some(ws.to_string()),
            relation: None,
            subject: None,
        })
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.subject.kind == "rule")
        .collect()
}

db_test!(a_rule_created_with_a_builtin_key_uses_the_default_role, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let editor = default_role_id(env, &s.ana, &s.org_a, "editor").await;

    let (status, rule) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "Editors", "type": "t", "role": "editor" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    assert_eq!(rule["role"], "editor");
    assert_eq!(rule["roleId"], json!(editor));
    assert_eq!(rule["roleName"], "editor");
    assert_eq!(
        rule["permissions"],
        json!(["view", "query", "read_objects", "write_objects", "write_data", "read_files", "write_files"])
    );
    let id = rule["id"].as_str().unwrap().to_string();

    // Placed as a role of the organization, never as a built-in relation.
    let rels = rule_relationships(env, &w1).await;
    assert_eq!(rels.len(), 1, "{rels:?}");
    assert_eq!(rels[0].relation, "rule");
    assert_eq!(rels[0].subject.id, id);
    let role_of_rule = env
        .authz
        .read(&RelationshipFilter {
            kind: "rule",
            id: Some(id.clone()),
            relation: Some("role"),
            subject: None,
        })
        .await
        .unwrap();
    assert_eq!(role_of_rule.len(), 1, "{role_of_rule:?}");
    assert_eq!(role_of_rule[0].subject.id, editor);

    // Reading it again gives the same answer.
    let (status, got) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/rules/{id}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        (got["role"].as_str(), got["roleId"].as_str()),
        (Some("editor"), Some(editor.as_str()))
    );

    // Its members hold what an editor held.
    rule_member(env, &s.ana, Method::PUT, &id, "bia").await;
    assert_eq!(objects_status(env, &s.bia, &w1).await, StatusCode::OK);
    let (status, body) = create_object(env, &s.bia, &w1, pipeline("p", "{}")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::FORBIDDEN);

    // Changing the key moves it to another default role.
    let owner = default_role_id(env, &s.ana, &s.org_a, "owner").await;
    let (status, body) = patch_rule(env, &s.ana, &id, json!({ "role": "owner" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (body["role"].as_str(), body["roleId"].as_str()),
        (Some("owner"), Some(owner.as_str()))
    );
    assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::OK);
    let rels = rule_relationships(env, &w1).await;
    assert_eq!(rels.len(), 1, "{rels:?}");
    assert_eq!(rels[0].relation, "rule");
    // Only the owner role: the editor one is gone.
    let role_of_rule = env
        .authz
        .read(&RelationshipFilter {
            kind: "rule",
            id: Some(id.clone()),
            relation: Some("role"),
            subject: None,
        })
        .await
        .unwrap();
    assert_eq!(role_of_rule.len(), 1, "{role_of_rule:?}");
    assert_eq!(
        (role_of_rule[0].subject.kind, role_of_rule[0].subject.id.as_str()),
        ("role", owner.as_str())
    );
});

db_test!(the_key_still_resolves_after_the_default_role_is_renamed, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let viewer = default_role_id(env, &s.ana, &s.org_a, "viewer").await;
    let (status, renamed) = patch_role(env, &s.ana, &viewer, json!({ "name": "Readers" })).await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["builtin"], "viewer");

    let (status, rule) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "x", "type": "t", "role": "viewer" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    assert_eq!(rule["role"], "viewer");
    assert_eq!(rule["roleId"], json!(viewer));
    assert_eq!(rule["roleName"], "Readers");
    assert_eq!(rule["permissions"], json!(["view", "query", "read_objects", "read_files"]));

    // Searching by the key still finds it.
    let (status, list) = send(
        &env.router,
        Method::GET,
        "/cube/v1/rules?q=viewer",
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 1, "{list}");
    assert_eq!(list["rules"][0]["id"], rule["id"]);
});

db_test!(a_rule_moved_to_another_organization_takes_its_default_role, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let org_b = create_org(env, &s.admin, "B", "caio").await;
    let wb = workspace_id(env, &s.admin, &org_b, "WB").await;
    let org_c = create_org(env, &s.admin, "C", "caio").await;
    let wc = workspace_id(env, &s.admin, &org_c, "WC").await;
    let editor_b = default_role_id(env, &s.admin, &org_b, "editor").await;
    let editor_c = default_role_id(env, &s.admin, &org_c, "editor").await;

    let (_, rule) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "Ops", "type": "Ops", "role": "editor" }),
    )
    .await;
    let rule = rule["id"].as_str().unwrap().to_string();
    let (status, moved) = patch_rule(env, &s.admin, &rule, json!({ "workspaceId": wb })).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(
        (moved["role"].as_str(), moved["roleId"].as_str()),
        (Some("editor"), Some(editor_b.as_str()))
    );

    // Without a default editor in C, the move is refused.
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/roles/{editor_c}"),
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = patch_rule(env, &s.admin, &rule, json!({ "workspaceId": wc })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "This organization has no editor role");
    let (_, got) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/rules/{rule}"),
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(got["workspaceId"], json!(wb));
    assert_eq!(got["roleId"], json!(editor_b));
});

db_test!(
    a_default_role_in_use_cannot_be_deleted_and_once_deleted_its_key_is_400,
    |store| {
        let s = scenario(store).await;
        let env = &s.env;
        let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
        let owner = default_role_id(env, &s.ana, &s.org_a, "owner").await;
        let (_, rule) = create_rule(
            env,
            &s.ana,
            &w1,
            json!({ "description": "x", "type": "t", "role": "owner" }),
        )
        .await;
        let rule = rule["id"].as_str().unwrap().to_string();
        let role_path = format!("/cube/v1/roles/{owner}");
        let delete_role = || send(&env.router, Method::DELETE, &role_path, Some(&s.ana), None);
        assert_eq!(delete_role().await.0, StatusCode::CONFLICT);

        // Moved off it, the default role goes.
        let (status, body) = patch_rule(env, &s.ana, &rule, json!({ "role": "viewer" })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(delete_role().await.0, StatusCode::NO_CONTENT);

        let (status, body) = create_rule(
            env,
            &s.ana,
            &w1,
            json!({ "description": "y", "type": "t", "role": "owner" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"], "This organization has no owner role");
        let (status, body) = patch_rule(env, &s.ana, &rule, json!({ "role": "owner" })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"], "This organization has no owner role");
        // An unknown key keeps its own answer.
        let (status, body) = create_rule(
            env,
            &s.ana,
            &w1,
            json!({ "description": "y", "type": "t", "role": "admin" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"], "The role must be owner, editor or viewer");
    }
);

db_test!(editing_the_default_viewer_changes_what_its_rules_grant, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let viewer = default_role_id(env, &s.ana, &s.org_a, "viewer").await;
    let (_, rule) = create_rule(
        env,
        &s.ana,
        &w1,
        json!({ "description": "x", "type": "t", "role": "viewer" }),
    )
    .await;
    let rule = rule["id"].as_str().unwrap().to_string();
    rule_member(env, &s.ana, Method::PUT, &rule, "bia").await;
    assert_eq!(objects_status(env, &s.bia, &w1).await, StatusCode::OK);
    let (status, _) = create_object(env, &s.bia, &w1, pipeline("p", "{}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, edited) = patch_role(
        env,
        &s.ana,
        &viewer,
        json!({ "permissions": ["write_objects"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    assert_eq!(edited["rules"], 1);
    let (status, body) = create_object(env, &s.bia, &w1, pipeline("p", "{}")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The rule shows the role's permissions, not fixed ones.
    let (_, got) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/rules/{rule}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(
        got["permissions"],
        json!(["view", "read_objects", "write_objects"])
    );
    assert_eq!(got["role"], "viewer");

    let (status, _) = patch_role(env, &s.ana, &viewer, json!({ "permissions": ["view"] })).await;
    assert_eq!(status, StatusCode::OK);
    // Listing takes `view` only: without `read_objects`, nothing is listed.
    assert_eq!(listed_objects(env, &s.bia, &w1).await, 0);
    assert_eq!(workspace_status(env, &s.bia, &w1).await, StatusCode::OK);
});

db_test!(roles_list_marks_default_roles, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let (status, analyst) = create_role(
        env,
        &s.ana,
        &s.org_a,
        json!({ "name": "Analyst", "permissions": ["query"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{analyst}");
    assert_eq!(analyst["builtin"], Value::Null);

    let roles = list_roles(env, &s.ana, &s.org_a).await;
    let mut marks: Vec<(String, Value)> = roles
        .iter()
        .map(|r| (r["name"].as_str().unwrap().to_string(), r["builtin"].clone()))
        .collect();
    marks.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        marks,
        vec![
            ("Analyst".to_string(), Value::Null),
            ("editor".to_string(), json!("editor")),
            ("owner".to_string(), json!("owner")),
            ("viewer".to_string(), json!("viewer")),
        ]
    );
    let owner = default_role_id(env, &s.ana, &s.org_a, "owner").await;
    let (status, got) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/roles/{owner}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["builtin"], "owner");
    assert_eq!(
        got["permissions"],
        json!([
            "view",
            "query",
            "read_objects",
            "write_objects",
            "write_data",
            "read_files",
            "write_files",
            "execute",
            "manage"
        ])
    );
});

async fn set_attributes(env: &Env, token: &str, user: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::PUT,
        &format!("/cube/v1/users/{user}/attributes"),
        Some(token),
        Some(body),
    )
    .await
}

async fn get_attributes(env: &Env, token: &str, user: &str) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/users/{user}/attributes"),
        Some(token),
        None,
    )
    .await
}

db_test!(
    user_attributes_are_set_and_read_by_platform_admins,
    |store| {
        let s = scenario(store).await;
        let env = &s.env;
        let attributes = json!({ "attributes": { "region": ["south", "north"], "team": [] } });
        let (status, saved) = set_attributes(env, &s.admin, "bia", attributes.clone()).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved, attributes);
        let (status, read) = get_attributes(env, &s.admin, "bia").await;
        assert_eq!(status, StatusCode::OK, "{read}");
        assert_eq!(read, attributes);

        // The whole set is replaced.
        let (status, saved) =
            set_attributes(env, &s.admin, "bia", json!({ "attributes": {} })).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved, json!({ "attributes": {} }));

        // Only platform admins.
        let (status, _) = get_attributes(env, &s.ana, "bia").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = set_attributes(env, &s.ana, "bia", attributes.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Unknown user.
        let (status, _) = get_attributes(env, &s.admin, "nobody").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = set_attributes(env, &s.admin, "nobody", attributes).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // Malformed names are refused.
        let (status, _) = set_attributes(
            env,
            &s.admin,
            "bia",
            json!({ "attributes": { "Bad Name": ["x"] } }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
);

db_test!(
    role_restrictions_are_saved_validated_and_returned,
    |store| {
        let s = scenario(store).await;
        let env = &s.env;
        let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
        set_role(env, &s.ana, &w1, "bia", "viewer").await;
        let restrictions = json!({
            "rowFilters": [
                { "member": "a_orders.region", "operator": "equals", "attribute": "region" },
                { "member": "a_orders.status", "operator": "notEquals", "values": ["internal"] }
            ],
            "blockedMembers": ["a_customers.cpf", "a_orders.margin"]
        });
        let (status, role) = create_role(
            env,
            &s.ana,
            &s.org_a,
            json!({ "name": "R", "permissions": ["view"], "restrictions": restrictions }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{role}");
        assert_eq!(role["restrictions"], restrictions);
        let id = role["id"].as_str().unwrap().to_string();

        // Without `restrictions`, a patch keeps them.
        let (status, patched) = patch_role(env, &s.ana, &id, json!({ "name": "R2" })).await;
        assert_eq!(status, StatusCode::OK, "{patched}");
        assert_eq!(patched["restrictions"], restrictions);

        let (status, patched) = patch_role(
            env,
            &s.ana,
            &id,
            json!({ "restrictions": { "blockedMembers": ["a_orders.status"] } }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{patched}");
        assert_eq!(
            patched["restrictions"],
            json!({ "rowFilters": [], "blockedMembers": ["a_orders.status"] })
        );
        let (status, got) = send(
            &env.router,
            Method::GET,
            &format!("/cube/v1/roles/{id}"),
            Some(&s.ana),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(got["restrictions"], patched["restrictions"]);

        // A role without restrictions answers both keys, empty.
        let (_, plain) = create_role(
            env,
            &s.ana,
            &s.org_a,
            json!({ "name": "Plain", "permissions": ["view"] }),
        )
        .await;
        assert_eq!(
            plain["restrictions"],
            json!({ "rowFilters": [], "blockedMembers": [] })
        );

        let (status, answer) = patch_role(
        env,
        &s.ana,
        &id,
        json!({ "restrictions": { "rowFilters": [{ "member": "a_orders.status", "operator": "equals" }] } }),
    )
    .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");

        let (status, _) = patch_role(
            env,
            &s.bia,
            &id,
            json!({ "restrictions": { "blockedMembers": [] } }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
);

// ---- role restrictions on queries ----

/// A role of organization A with `restrictions`, on a rule in `ws` whose
/// only member is `user`.
async fn restricted_rule(d: &DataScenario, ws: &str, user: &str, restrictions: Value) -> String {
    let env = &d.s.env;
    let (status, role) = create_role(
        env,
        &d.s.ana,
        &d.s.org_a,
        json!({ "name": "Restricted", "permissions": ["view", "query"], "restrictions": restrictions }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let (status, rule) = create_rule(
        env,
        &d.s.ana,
        ws,
        json!({ "description": "Restricted", "type": "t", "roleId": role["id"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let rule = rule["id"].as_str().unwrap().to_string();
    assert_eq!(
        rule_member(env, &d.s.ana, Method::PUT, &rule, user).await,
        StatusCode::OK
    );
    rule
}

fn by_region() -> Value {
    json!({
        "rowFilters": [{ "member": "a_orders.region", "operator": "equals", "attribute": "region" }],
        "blockedMembers": ["a_orders.margin"]
    })
}

fn region_leaf(values: &[&str]) -> Value {
    json!({ "member": "a_orders.region", "operator": "equals", "values": values })
}

/// The filters of the last query that reached the planner.
fn last_filters(d: &DataScenario) -> Value {
    d.queries.seen().last().unwrap()["filters"].clone()
}

db_test!(
    a_restricted_role_filters_the_rows_that_reach_the_planner,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        restricted_rule(&d, &d.w1, "bia", by_region()).await;
        let (status, _) = set_attributes(
            env,
            &d.s.admin,
            "bia",
            json!({ "attributes": { "region": ["Sul"] } }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, body) = load_in(
            env,
            &d.s.bia,
            Some(&d.w1),
            json!({
                "measures": ["a_orders.count"],
                "filters": [{ "member": "a_orders.status", "operator": "equals", "values": ["x"] }]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            last_filters(&d),
            json!([
                { "member": "a_orders.status", "operator": "equals", "values": ["x"] },
                region_leaf(&["Sul"])
            ])
        );

        // Without the attribute, nothing runs.
        set_attributes(env, &d.s.admin, "bia", json!({ "attributes": {} })).await;
        let before = d.queries.seen().len();
        let (status, body) = load_in(
            env,
            &d.s.bia,
            Some(&d.w1),
            json!({ "measures": ["a_orders.count"] }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(
            body["error"],
            "Permission denied: you have no region attribute, which a_orders needs"
        );
        assert_eq!(d.queries.seen().len(), before);
    }
);

db_test!(a_restricted_role_blocks_members, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    restricted_rule(&d, &d.w1, "bia", by_region()).await;
    set_attributes(
        env,
        &d.s.admin,
        "bia",
        json!({ "attributes": { "region": ["Sul"] } }),
    )
    .await;
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"], "dimensions": ["a_orders.margin"] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["error"],
        "Permission denied: a_orders.margin is not available to you"
    );
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "dimensions": ["a_orders.margin_pct"] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["error"],
        "Permission denied: a_orders.margin_pct depends on a_orders.margin, which is not available to you"
    );
    assert!(d.queries.seen().is_empty());
});

db_test!(restrictions_apply_even_with_an_unrestricted_role, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    // bia is also a `viewer` of W1 (from `data_scenario`): rule B.
    restricted_rule(&d, &d.w1, "bia", by_region()).await;
    set_attributes(
        env,
        &d.s.admin,
        "bia",
        json!({ "attributes": { "region": ["Sul"] } }),
    )
    .await;
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(last_filters(&d), json!([region_leaf(&["Sul"])]));
    // caio, an editor without the restricted rule, is not filtered.
    let (status, body) = load_in(
        env,
        &d.s.caio,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(last_filters(&d), json!([]));
});

db_test!(platform_admins_are_not_restricted, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    restricted_rule(&d, &d.w1, ADMIN, by_region()).await;
    let query = json!({ "measures": ["a_orders.count"], "dimensions": ["a_orders.margin"] });
    let (status, body) = load_in(env, &d.s.admin, Some(&d.w1), query).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(last_filters(&d), json!([]));
});

db_test!(restrictions_stay_in_their_workspace, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    restricted_rule(
        &d,
        &d.w1,
        "bia",
        json!({
            "rowFilters": [{ "member": "b_orders.status", "operator": "equals", "values": ["open"] }],
            "blockedMembers": ["b_orders.id"]
        }),
    )
    .await;
    assert_eq!(
        set_role(env, &d.s.ana, &d.w2, "bia", "viewer").await,
        StatusCode::OK
    );
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w2),
        json!({ "measures": ["b_orders.count"], "dimensions": ["b_orders.id"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(last_filters(&d), json!([]));
});

db_test!(
    changing_attributes_takes_effect_on_the_next_query,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        restricted_rule(&d, &d.w1, "bia", by_region()).await;
        let query = json!({ "measures": ["a_orders.count"] });
        set_attributes(
            env,
            &d.s.admin,
            "bia",
            json!({ "attributes": { "region": ["Sul"] } }),
        )
        .await;
        let (status, _) = load_in(env, &d.s.bia, Some(&d.w1), query.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(last_filters(&d), json!([region_leaf(&["Sul"])]));
        set_attributes(
            env,
            &d.s.admin,
            "bia",
            json!({ "attributes": { "region": ["Norte"] } }),
        )
        .await;
        let (status, _) = load_in(env, &d.s.bia, Some(&d.w1), query).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(last_filters(&d), json!([region_leaf(&["Norte"])]));
    }
);

db_test!(restrictions_apply_on_sql_and_dry_run, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    restricted_rule(&d, &d.w1, "bia", by_region()).await;
    set_attributes(
        env,
        &d.s.admin,
        "bia",
        json!({ "attributes": { "region": ["Sul"] } }),
    )
    .await;
    for path in ["/cube/v1/sql", "/cube/v1/dry-run"] {
        let before = d.queries.seen().len();
        let answer = call(
            &env.router,
            Method::POST,
            path,
            Some(&d.s.bia),
            &[("x-cube-workspace", &d.w1)],
            Some(json!({ "query": { "measures": ["a_orders.count"] } })),
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{path} {}", answer.json());
        assert_eq!(d.queries.seen().len(), before + 1, "{path}");
        assert_eq!(last_filters(&d), json!([region_leaf(&["Sul"])]), "{path}");
        let answer = call(
            &env.router,
            Method::POST,
            path,
            Some(&d.s.bia),
            &[("x-cube-workspace", &d.w1)],
            Some(json!({ "query": { "dimensions": ["a_orders.margin"] } })),
        )
        .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(d.queries.seen().len(), before + 1, "{path}");
    }
});

db_test!(a_rule_missing_from_the_store_is_503, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let rule = restricted_rule(&d, &d.w1, "bia", by_region()).await;
    set_attributes(
        env,
        &d.s.admin,
        "bia",
        json!({ "attributes": { "region": ["Sul"] } }),
    )
    .await;
    // The row goes, SpiceDB keeps the rule: its restrictions are unknown.
    assert!(env
        .rbac
        .store
        .delete_rule(rule.parse().unwrap())
        .await
        .unwrap());
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(d.queries.seen().is_empty());
});

/// Drops the row of `rule` from the store, as a failed cleanup would leave
/// it: SpiceDB keeps `rule#member`.
async fn orphan(env: &Env, rule: &str) {
    assert!(env
        .rbac
        .store
        .delete_rule(rule.parse().unwrap())
        .await
        .unwrap());
}

async fn meta_status(env: &Env, token: &str, workspace: Option<&str>) -> (StatusCode, Value) {
    let headers: Vec<(&str, &str)> = workspace
        .map(|ws| vec![("x-cube-workspace", ws)])
        .unwrap_or_default();
    let answer = call(
        &env.router,
        Method::GET,
        "/cube/v1/meta",
        Some(token),
        &headers,
        None,
    )
    .await;
    (answer.status, answer.json())
}

db_test!(an_orphan_rule_no_workspace_places_is_ignored, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let rule = restricted_rule(&d, &d.w1, "bia", by_region()).await;
    orphan(env, &rule).await;
    // Nothing places it any more: it grants nothing, so it restricts nothing.
    env.authz
        .delete_matching(&RelationshipFilter {
            kind: "workspace",
            id: None,
            relation: None,
            subject: Some(ObjectRef::new("rule", rule.clone())),
        })
        .await
        .unwrap();
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(last_filters(&d), json!([]));
    let (status, body) = meta_status(env, &d.s.bia, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
});

db_test!(an_orphan_rule_placed_elsewhere_holds_only_there, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let rule = restricted_rule(&d, &d.w2, "bia", by_region()).await;
    orphan(env, &rule).await;
    // Placed in W2: a query in W1 is not its business.
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The meta of every workspace includes W2's.
    let (status, body) = meta_status(env, &d.s.bia, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let (status, body) = meta_status(env, &d.s.bia, Some(&d.w1)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
});

db_test!(a_rule_member_that_is_not_a_uuid_is_503, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    env.authz
        .touch(&[Relationship {
            resource: ObjectRef::new("rule", "not-a-uuid"),
            relation: "member",
            subject: ObjectRef::new("user", uuid_of(env, "bia").await),
        }])
        .await
        .unwrap();
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"] }),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(d.queries.seen().is_empty());
});

// ---- restrictions through the real planner ----

const PLANNER_MODEL: &str = r#"
cubes:
  - name: a_orders
    data_source: a_sqlite
    sql_table: orders
    joins:
      - name: a_buyers
        sql: "{CUBE}.buyer_id = {a_buyers}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: region
        sql: region
        type: string
      - name: status
        sql: status
        type: string
      - name: buyer_orders
        sql: "{a_buyers.count}"
        type: number
        sub_query: true
      # Reaches a sub_query dimension one level down.
      - name: size
        sql: "CASE WHEN {buyer_orders} > 1 THEN 'big' ELSE 'small' END"
        type: string
    measures:
      - name: count
        type: count

  - name: a_buyers
    data_source: a_sqlite
    sql_table: buyers
    measures:
      - name: count
        type: count
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: name
        sql: name
        type: string
      - name: order_count
        sql: "{a_orders.count}"
        type: number
        sub_query: true
      - name: propagated_count
        sql: "{a_orders.count}"
        type: number
        sub_query: true
        propagate_filters_to_sub_query: true

views:
  # Exposes the filtered member.
  - name: regional
    cubes:
      - join_path: a_orders
        includes: [count, region]

  # Reads a_orders only to join through it to a_buyers.
  - name: buyers_by_order
    cubes:
      - join_path: a_orders.a_buyers
        includes: [name]
"#;

/// The SQL the real planner generates for `query` as bia in W1, and its
/// parameters.
async fn planned_sql(d: &DataScenario, query: Value) -> (StatusCode, String, Value) {
    let answer = call(
        &d.s.env.router,
        Method::POST,
        "/cube/v1/sql",
        Some(&d.s.bia),
        &[("x-cube-workspace", &d.w1)],
        Some(json!({ "query": query })),
    )
    .await;
    let body = answer.json();
    let sql = body["sql"]["sql"][0]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (answer.status, sql, body)
}

/// bia, in W1, may read only the Sul rows of a_orders.
async fn planner_scenario(store: Store) -> DataScenario {
    let d = data_scenario_on(store, PLANNER_MODEL, true).await;
    restricted_rule(
        &d,
        &d.w1,
        "bia",
        json!({
            "rowFilters": [{ "member": "a_orders.region", "operator": "equals", "attribute": "region" }]
        }),
    )
    .await;
    let (status, _) = set_attributes(
        &d.s.env,
        &d.s.admin,
        "bia",
        json!({ "attributes": { "region": ["Sul"] } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    d
}

/// The planned SQL filters `region` by the Sul parameter.
fn filters_by_region(sql: &str, body: &Value) {
    assert!(
        sql.contains("\"region\"") || sql.contains(".region"),
        "{sql}"
    );
    assert!(sql.to_lowercase().contains("where"), "{sql}");
    assert_eq!(body["sql"]["sql"][1], json!(["Sul"]), "{body}");
}

db_test!(the_planner_applies_a_row_filter_on_a_cube, |store| {
    let d = planner_scenario(store).await;
    let (status, sql, body) = planned_sql(
        &d,
        json!({ "measures": ["a_orders.count"], "dimensions": ["a_orders.status"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    filters_by_region(&sql, &body);
});

db_test!(
    the_planner_applies_a_row_filter_through_a_view_that_exposes_it,
    |store| {
        let d = planner_scenario(store).await;
        let (status, sql, body) = planned_sql(&d, json!({ "measures": ["regional.count"] })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        filters_by_region(&sql, &body);
    }
);

db_test!(
    the_planner_applies_a_row_filter_on_a_cube_a_view_joins_through,
    |store| {
        let d = planner_scenario(store).await;
        let (status, sql, body) =
            planned_sql(&d, json!({ "dimensions": ["buyers_by_order.name"] })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        filters_by_region(&sql, &body);
        assert!(sql.contains("orders"), "{sql}");
    }
);

db_test!(
    the_planner_propagates_a_row_filter_into_a_sub_query_that_asks_for_it,
    |store| {
        let d = planner_scenario(store).await;
        let (status, sql, body) =
            planned_sql(&d, json!({ "dimensions": ["a_buyers.propagated_count"] })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Once in the subquery, once outside it.
        let subquery = sql
            .split("LEFT JOIN (")
            .nth(1)
            .and_then(|rest| rest.split(") AS").next())
            .unwrap_or_else(|| panic!("no subquery in {sql}"));
        assert!(subquery.contains("\"a_orders\".region = ?"), "{sql}");
        assert_eq!(sql.matches("region = ?").count(), 2, "{sql}");
        assert_eq!(body["sql"]["sql"][1], json!(["Sul", "Sul"]), "{body}");
    }
);

db_test!(
    the_planner_never_sees_a_row_filter_it_cannot_apply_in_a_sub_query,
    |store| {
        let d = planner_scenario(store).await;
        let (status, _, body) =
            planned_sql(&d, json!({ "dimensions": ["a_buyers.order_count"] })).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(
            body["error"],
            "Permission denied: your row filter on a_orders cannot be applied inside a_buyers.order_count"
        );
        // Without the restriction the same query plans: the refusal is ours.
        let answer = call(
            &d.s.env.router,
            Method::POST,
            "/cube/v1/sql",
            Some(&d.s.caio),
            &[("x-cube-workspace", &d.w1)],
            Some(json!({ "query": { "dimensions": ["a_buyers.order_count"] } })),
        )
        .await;
        let body = answer.json();
        assert_eq!(answer.status, StatusCode::OK, "{body}");
        assert!(body["sql"]["sql"][0].is_string(), "{body}");
    }
);

db_test!(
    the_planner_never_sees_a_row_filter_that_reaches_a_sub_query_dimension,
    |store| {
        let d = data_scenario_on(store, PLANNER_MODEL, true).await;
        restricted_rule(
            &d,
            &d.w1,
            "bia",
            json!({
                "rowFilters": [{ "member": "a_orders.size", "operator": "equals", "values": ["small"] }]
            }),
        )
        .await;
        // The planner would leave the filter out of the propagated ones.
        let (status, sql, body) =
            planned_sql(&d, json!({ "dimensions": ["a_buyers.propagated_count"] })).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{sql}");
        assert_eq!(
            body["error"],
            "Permission denied: your row filter on a_orders cannot be applied inside a_buyers.propagated_count"
        );
    }
);

/// D→A, D→C and A→X→Y→C: the planner joins A to C through X and Y,
/// though D is fewer hops away either way.
const DIRECTED_PLANNER_MODEL: &str = r#"
cubes:
  - name: a_d
    data_source: a_sqlite
    sql_table: d
    joins:
      - name: a_a
        sql: "{CUBE}.a_id = {a_a}.id"
        relationship: many_to_one
      - name: a_c
        sql: "{CUBE}.c_id = {a_c}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
  - name: a_a
    data_source: a_sqlite
    sql_table: a
    joins:
      - name: a_x
        sql: "{CUBE}.x_id = {a_x}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
    measures:
      - name: count
        type: count
  - name: a_x
    data_source: a_sqlite
    sql_table: x
    joins:
      - name: a_y
        sql: "{CUBE}.y_id = {a_y}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: region
        sql: region
        type: string
  - name: a_y
    data_source: a_sqlite
    sql_table: y
    joins:
      - name: a_c
        sql: "{CUBE}.c_id = {a_c}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: region
        sql: region
        type: string
  - name: a_c
    data_source: a_sqlite
    sql_table: c
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: name
        sql: name
        type: string
"#;

db_test!(
    the_planner_filters_the_cubes_its_directed_join_goes_through,
    |store| {
        let d = data_scenario_on(store, DIRECTED_PLANNER_MODEL, true).await;
        restricted_rule(
            &d,
            &d.w1,
            "bia",
            json!({
                "rowFilters": [
                    { "member": "a_x.region", "operator": "equals", "values": ["Sul"] },
                    { "member": "a_y.region", "operator": "equals", "values": ["Norte"] }
                ]
            }),
        )
        .await;
        let (status, sql, body) = planned_sql(
            &d,
            json!({ "measures": ["a_a.count"], "dimensions": ["a_c.name"] }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // The planner really joins through X and Y, not D.
        assert!(sql.contains("AS \"a_x\" ON"), "{sql}");
        assert!(sql.contains("AS \"a_y\" ON"), "{sql}");
        assert!(!sql.contains("\"a_d\""), "{sql}");
        assert!(sql.contains("\"a_x\".region = ?"), "{sql}");
        assert!(sql.contains("\"a_y\".region = ?"), "{sql}");
        assert_eq!(body["sql"]["sql"][1], json!(["Sul", "Norte"]), "{body}");
    }
);

/// A→P→Q→X→B, X→Z→A, B→W→A: a filter on X makes the planner root the
/// join at X, which joins Z.
const LOOP_PLANNER_MODEL: &str = r#"
cubes:
  - name: a_a
    data_source: a_sqlite
    sql_table: a
    joins:
      - name: a_p
        sql: "{CUBE}.p_id = {a_p}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
    measures:
      - name: count
        type: count
  - name: a_p
    data_source: a_sqlite
    sql_table: p
    joins:
      - name: a_q
        sql: "{CUBE}.q_id = {a_q}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
  - name: a_q
    data_source: a_sqlite
    sql_table: q
    joins:
      - name: a_x
        sql: "{CUBE}.x_id = {a_x}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
  - name: a_x
    data_source: a_sqlite
    sql_table: x
    joins:
      - name: a_b
        sql: "{CUBE}.b_id = {a_b}.id"
        relationship: many_to_one
      - name: a_z
        sql: "{CUBE}.z_id = {a_z}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: region
        sql: region
        type: string
  - name: a_z
    data_source: a_sqlite
    sql_table: z
    joins:
      - name: a_a
        sql: "{CUBE}.a_id = {a_a}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: region
        sql: region
        type: string
  - name: a_b
    data_source: a_sqlite
    sql_table: b
    joins:
      - name: a_w
        sql: "{CUBE}.w_id = {a_w}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: name
        sql: name
        type: string
  - name: a_w
    data_source: a_sqlite
    sql_table: w
    joins:
      - name: a_a
        sql: "{CUBE}.a_id = {a_a}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
"#;

db_test!(
    the_planner_filters_the_cubes_an_injected_filter_makes_it_join,
    |store| {
        let d = data_scenario_on(store, LOOP_PLANNER_MODEL, true).await;
        restricted_rule(
            &d,
            &d.w1,
            "bia",
            json!({
                "rowFilters": [
                    { "member": "a_x.region", "operator": "equals", "values": ["Sul"] },
                    { "member": "a_z.region", "operator": "equals", "values": ["Norte"] }
                ]
            }),
        )
        .await;
        let (status, sql, body) = planned_sql(
            &d,
            json!({ "measures": ["a_a.count"], "dimensions": ["a_b.name"] }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Whatever the planner joins, every filtered cube it joins is filtered.
        for cube in ["a_x", "a_z"] {
            if sql.contains(&format!("AS \"{cube}\"")) {
                assert!(sql.contains(&format!("\"{cube}\".region = ?")), "{sql}");
            }
        }
        assert!(sql.contains("AS \"a_z\""), "{sql}");
    }
);

/// The names of the `kind` members (`measures`, `dimensions`, `segments`)
/// of `cube` in the meta (empty when the cube is not listed).
async fn meta_members(
    env: &Env,
    token: &str,
    workspace: Option<&str>,
    cube: &str,
    kind: &str,
) -> Vec<String> {
    let headers: Vec<(&str, &str)> = workspace
        .map(|ws| vec![("x-cube-workspace", ws)])
        .unwrap_or_default();
    let answer = call(
        &env.router,
        Method::GET,
        "/cube/v1/meta",
        Some(token),
        &headers,
        None,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let body = answer.json();
    let mut names: Vec<String> = body["cubes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"] == cube)
        .flat_map(|c| c[kind].as_array().cloned().unwrap_or_default())
        .map(|m| m["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    names
}

db_test!(
    meta_hides_blocked_members_and_what_depends_on_them,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        let ws = Some(d.w1.as_str());
        let before = meta_members(env, &d.s.bia, ws, "a_orders", "dimensions").await;
        assert!(
            before.contains(&"a_orders.margin_pct".to_string()),
            "{before:?}"
        );
        // `a_view` exposes `a_orders.status` as `a_view.status`.
        restricted_rule(
            &d,
            &d.w1,
            "bia",
            json!({ "blockedMembers": ["a_orders.margin", "a_orders.status"] }),
        )
        .await;
        let dims = meta_members(env, &d.s.bia, ws, "a_orders", "dimensions").await;
        assert_eq!(dims, ["a_orders.region"]);
        assert_eq!(
            meta_members(env, &d.s.bia, ws, "a_orders", "measures").await,
            ["a_orders.count"]
        );
        assert_eq!(
            meta_members(env, &d.s.bia, ws, "a_view", "dimensions").await,
            Vec::<String>::new()
        );
        assert_eq!(
            meta_members(env, &d.s.bia, ws, "a_view", "measures").await,
            ["a_view.count"]
        );
        // No blocked name, nor one built on it, is left anywhere in the body.
        let answer = call(
            &env.router,
            Method::GET,
            "/cube/v1/meta",
            Some(&d.s.bia),
            &[("x-cube-workspace", &d.w1)],
            None,
        )
        .await;
        let text = String::from_utf8(answer.bytes).unwrap();
        for name in ["a_orders.margin", "a_orders.margin_pct", "a_view.status"] {
            assert!(!text.contains(name), "{name} leaks in {text}");
        }
        let meta: Value = serde_json::from_str(&text).unwrap();
        let cube = meta["cubes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "a_orders")
            .unwrap();
        // The hierarchy left with a level stays; the emptied ones and the
        // folder are gone; the drill members lose only the blocked one.
        assert_eq!(cube["hierarchies"].as_array().unwrap().len(), 1);
        assert_eq!(cube["hierarchies"][0]["levels"], json!(["a_orders.region"]));
        assert_eq!(cube["folders"], json!([]));
        assert_eq!(cube["nestedFolders"], json!([]));
        // caio has no restricted rule: nothing is hidden.
        assert_eq!(
            meta_members(env, &d.s.caio, ws, "a_orders", "dimensions").await,
            before
        );
    }
);

db_test!(
    meta_without_a_workspace_hides_members_blocked_anywhere,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        restricted_rule(
            &d,
            &d.w1,
            "bia",
            json!({ "blockedMembers": ["a_orders.margin"] }),
        )
        .await;
        let dims = meta_members(env, &d.s.bia, None, "a_orders", "dimensions").await;
        assert!(!dims.contains(&"a_orders.margin".to_string()), "{dims:?}");
        assert!(
            !dims.contains(&"a_orders.margin_pct".to_string()),
            "{dims:?}"
        );
        assert!(dims.contains(&"a_orders.region".to_string()), "{dims:?}");
    }
);

db_test!(row_filters_do_not_change_the_meta, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let ws = Some(d.w1.as_str());
    let before = meta_members(env, &d.s.bia, ws, "a_orders", "dimensions").await;
    restricted_rule(
        &d,
        &d.w1,
        "bia",
        json!({
            "rowFilters": [{ "member": "a_orders.region", "operator": "equals", "attribute": "region" }]
        }),
    )
    .await;
    assert_eq!(
        meta_members(env, &d.s.bia, ws, "a_orders", "dimensions").await,
        before
    );
});

db_test!(organization_model_members_list_only_its_cubes, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let path = format!("/cube/v1/organizations/{}/model-members", d.s.org_a);
    let answer = call(&env.router, Method::GET, &path, Some(&d.s.ana), &[], None).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.json());
    let body = answer.json();
    let mut names: Vec<&str> = body["cubes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["a_orders", "b_orders"]);
    let a = body["cubes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "a_orders")
        .unwrap();
    assert!(a["measures"][0]["name"]
        .as_str()
        .unwrap()
        .starts_with("a_orders."));
    assert!(a["measures"][0]["title"].is_string(), "{a}");
    assert!(a["dimensions"].is_array() && a["segments"].is_array());
    // Only an admin of the organization lists them.
    let answer = call(&env.router, Method::GET, &path, Some(&d.s.bia), &[], None).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
});

/// A→B→C and A→C, on `a_sqlite`. The view `a_v` reaches `a_c` through
/// a_a.a_b.a_c, so a view member of `a_c` makes the planner join `a_b`.
/// `a_a.via_b` reads `{a_b.a_c.name}`, which joins `a_b` too.
const VIEW_PATH_PLANNER_MODEL: &str = r#"
cubes:
  - name: a_a
    data_source: a_sqlite
    sql_table: a
    joins:
      - name: a_b
        sql: "{CUBE}.b_id = {a_b}.id"
        relationship: many_to_one
      - name: a_c
        sql: "{CUBE}.c_id = {a_c}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: name
        sql: name
        type: string
      - name: label
        sql: "{a_c.name}"
        type: string
      - name: via_b
        sql: "{a_b.a_c.name}"
        type: string
  - name: a_b
    data_source: a_sqlite
    sql_table: b
    joins:
      - name: a_c
        sql: "{CUBE}.c_id = {a_c}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: region
        sql: region
        type: string
  - name: a_c
    data_source: a_sqlite
    sql_table: c
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: name
        sql: name
        type: string
      - name: region
        sql: region
        type: string
views:
  - name: a_v
    cubes:
      - join_path: a_a
        includes: [name, label]
      - join_path: a_a.a_b.a_c
        includes: [region]
"#;

/// Every filtered cube of `cubes` the SQL joins carries its filter.
fn assert_filtered_where_joined(sql: &str, cubes: &[&str]) {
    for cube in cubes {
        if sql.contains(&format!("AS \"{cube}\"")) {
            assert!(sql.contains(&format!("\"{cube}\".region = ?")), "{sql}");
        }
    }
}

db_test!(
    the_planner_filters_the_cubes_the_view_path_of_an_injected_leaf_joins,
    |store| {
        let d = data_scenario_on(store, VIEW_PATH_PLANNER_MODEL, true).await;
        restricted_rule(
            &d,
            &d.w1,
            "bia",
            json!({
                "rowFilters": [
                    { "member": "a_a.label", "operator": "equals", "values": ["x"] },
                    { "member": "a_c.region", "operator": "equals", "values": ["Sul"] },
                    { "member": "a_b.region", "operator": "equals", "values": ["Norte"] }
                ]
            }),
        )
        .await;
        let (status, sql, body) = planned_sql(&d, json!({ "dimensions": ["a_v.name"] })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // The view leaf on a_c.region joins a_b through the view's path.
        assert!(sql.contains("AS \"a_b\""), "{sql}");
        assert_filtered_where_joined(&sql, &["a_b", "a_c"]);
    }
);

db_test!(
    the_planner_filters_the_cubes_a_dotted_reference_joins_through,
    |store| {
        let d = data_scenario_on(store, VIEW_PATH_PLANNER_MODEL, true).await;
        restricted_rule(
            &d,
            &d.w1,
            "bia",
            json!({
                "rowFilters": [
                    { "member": "a_b.region", "operator": "equals", "values": ["Norte"] }
                ]
            }),
        )
        .await;
        let (status, sql, body) = planned_sql(&d, json!({ "dimensions": ["a_a.via_b"] })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(sql.contains("AS \"a_b\""), "{sql}");
        assert_filtered_where_joined(&sql, &["a_b"]);
    }
);

/// The real planner, whose plan for the guard is honest but whose plan that
/// runs joins one more cube: two plans of the same request that differ, as
/// a tie broken differently would make them.
#[derive(Debug)]
struct RunsADifferentPlan {
    planner: PlannerQueryService,
    extra: &'static str,
}

impl RunsADifferentPlan {
    fn widened(&self, mut request: NormalizedRequest) -> NormalizedRequest {
        for query in &mut request.queries {
            query
                .dimensions
                .push(cubequery::types::QueryMember::Name(self.extra.to_string()));
        }
        request
    }
}

#[async_trait]
impl QueryService for RunsADifferentPlan {
    fn data_sources(&self) -> Option<Arc<DataSources>> {
        QueryService::data_sources(&self.planner)
    }

    fn checks_joins(&self) -> bool {
        true
    }

    async fn sql(
        &self,
        ctx: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        self.planner.sql(ctx, self.widened(request)).await
    }

    async fn dry_run(
        &self,
        ctx: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        self.planner.dry_run(ctx, self.widened(request)).await
    }

    async fn load(
        &self,
        ctx: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        // Plans what it would run, as the orchestrated load does; running
        // it after that is the leak.
        self.planner
            .plan_query(ctx, &self.widened(request), 0)
            .await?;
        Ok(json!({ "data": [] }))
    }
}

db_test!(
    the_row_filter_check_runs_on_the_plan_that_executes,
    |store| {
        let d = data_scenario_on(store, VIEW_PATH_PLANNER_MODEL, true).await;
        restricted_rule(
            &d,
            &d.w1,
            "bia",
            json!({
                "rowFilters": [
                    { "member": "a_c.region", "operator": "equals", "values": ["Sul"] }
                ]
            }),
        )
        .await;
        let model = d._dir.path().join("model");
        let planner = PlannerQueryService::load_with_dialects(
            &model,
            cubeplanner::Dialect::Postgres,
            [("a_sqlite".to_string(), cubeplanner::Dialect::Sqlite)]
                .into_iter()
                .collect(),
            1,
            cubemodel::TemplateContext::default(),
        )
        .unwrap();
        let service = cubeserver::rbac::enforce::RbacQueryService::new(
            Arc::new(RunsADifferentPlan {
                planner,
                extra: "a_c.name",
            }),
            d.s.env.rbac.clone(),
        );
        let ids = user_ids(&d.s.env, &["bia", "caio"]).await;
        let ctx = |user: &str| RequestContext {
            request_id: "req-executed-plan".into(),
            user: Some(ids[user].clone()),
            username: Some(user.into()),
            workspace: Some(d.w1.clone()),
            ..RequestContext::default()
        };
        let request = || {
            let value = json!({ "dimensions": ["a_a.name"] });
            let (query_type, queries) = cubequery::get_normalized_queries(
                &value,
                false,
                None,
                &cubequery::QueryConfig::default(),
            )
            .unwrap();
            let pivot_query = cubequery::get_pivot_query(query_type, &queries).unwrap();
            NormalizedRequest {
                query_type,
                queries,
                pivot_query,
                join_check: None,
            }
        };
        let message =
            "Permission denied: your row filter on a_c could not be applied to this query";
        let sql = service.sql(&ctx("bia"), request()).await;
        assert_eq!(
            sql.as_ref().map_err(|e| e.status),
            Err(StatusCode::FORBIDDEN),
            "{sql:?}"
        );
        assert_eq!(sql.unwrap_err().body.error, message);
        let dry_run = service.dry_run(&ctx("bia"), request()).await;
        assert_eq!(
            dry_run.map_err(|e| e.status).err(),
            Some(StatusCode::FORBIDDEN)
        );
        let load = service.load(&ctx("bia"), request()).await;
        assert_eq!(
            load.map_err(|e| e.status).err(),
            Some(StatusCode::FORBIDDEN)
        );
        // caio has no row filter: the widened query runs and joins a_c.
        let caio = service.sql(&ctx("caio"), request()).await.unwrap();
        assert!(caio.to_string().contains("AS \\\"a_c\\\""), "{caio}");
    }
);

/// A query service with a snapshot that cannot say what a query joins.
#[derive(Debug)]
struct Unreporting {
    sources: Arc<DataSources>,
}

#[async_trait]
impl QueryService for Unreporting {
    fn data_sources(&self) -> Option<Arc<DataSources>> {
        Some(self.sources.clone())
    }

    async fn sql(&self, _: &RequestContext, _: NormalizedRequest) -> Result<Value, ApiError> {
        Ok(json!({ "sql": { "sql": ["SELECT 1", []] } }))
    }
}

db_test!(
    a_row_filter_is_unavailable_when_the_planner_cannot_report_its_joins,
    |store| {
        let d = data_scenario(store).await;
        restricted_rule(
            &d,
            &d.w1,
            "bia",
            json!({
                "rowFilters": [{ "member": "a_orders.region", "operator": "equals", "values": ["Sul"] }]
            }),
        )
        .await;
        let service = cubeserver::rbac::enforce::RbacQueryService::new(
            Arc::new(Unreporting {
                sources: d.queries.data_sources().unwrap(),
            }),
            d.s.env.rbac.clone(),
        );
        let ids = user_ids(&d.s.env, &["bia", "caio"]).await;
        let ctx = |user: &str| RequestContext {
            request_id: "req-unreporting".into(),
            user: Some(ids[user].clone()),
            username: Some(user.into()),
            workspace: Some(d.w1.clone()),
            ..RequestContext::default()
        };
        let request = || {
            let value = json!({ "measures": ["a_orders.count"] });
            let (query_type, queries) = cubequery::get_normalized_queries(
                &value,
                false,
                None,
                &cubequery::QueryConfig::default(),
            )
            .unwrap();
            let pivot_query = cubequery::get_pivot_query(query_type, &queries).unwrap();
            NormalizedRequest {
                query_type,
                queries,
                pivot_query,
                join_check: None,
            }
        };
        let err = service.sql(&ctx("bia"), request()).await.unwrap_err();
        assert_eq!(err.status, StatusCode::SERVICE_UNAVAILABLE);
        // No row filter, nothing to check.
        assert!(service.sql(&ctx("caio"), request()).await.is_ok());
    }
);

/// `POST {path}` as a platform admin: a SQLite data source in `dir`, with
/// `organization` as `organizationId` when given.
async fn platform_create(
    env: &Env,
    token: &str,
    path: &str,
    name: &str,
    organization: Option<&str>,
    dir: &tempfile::TempDir,
) -> (StatusCode, Value) {
    let mut body = json!({
        "name": name,
        "variables": {
            "CUBEJS_DB_TYPE": "sqlite",
            "CUBEJS_DB_NAME": dir.path().join(format!("{name}.db")).to_string_lossy(),
        }
    });
    if let Some(org) = organization {
        body["organizationId"] = json!(org);
    }
    if path.starts_with("/playground") {
        playground(&env.router, Method::POST, path, Some(token), Some(body)).await
    } else {
        send(&env.router, Method::POST, path, Some(token), Some(body)).await
    }
}

/// Whether data source `name` exists: in RBAC, where a new one goes, or
/// in `cube.yml`.
async fn stored(env: &Env, dir: &tempfile::TempDir, name: &str) -> bool {
    env.rbac.store.data_source(name).await.unwrap().is_some()
        || std::fs::read_to_string(dir.path().join("cube.yml"))
            .unwrap()
            .contains(&format!("  {name}:"))
}

db_test!(platform_create_needs_an_organization, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let path = "/cube/v1/data-sources";
    let (status, body) = platform_create(env, &s.admin, path, "x", None, &dir).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["error"],
        "Choose the organization that owns the data source"
    );
    let unknown = uuid::Uuid::new_v4().to_string();
    let (status, body) = platform_create(env, &s.admin, path, "x", Some(&unknown), &dir).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = platform_create(env, &s.admin, path, "x", Some("x"), &dir).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!stored(env, &dir, "x").await);
    assert!(env.rbac.store.connection("x").await.unwrap().is_none());
});

async fn assert_assigned_to(env: &Env, s: &Scenario, name: &str) {
    let row = env.rbac.store.connection(name).await.unwrap().unwrap();
    assert_eq!(row.organization_id.to_string(), s.org_a);
    assert_eq!(row.origin, ConnectionOrigin::Assigned);
    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/organizations/{}/connections", s.org_a),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let listed = list["connections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .cloned()
        .unwrap_or_else(|| panic!("{name} not listed: {list}"));
    assert_eq!(listed["origin"], "assigned");
    let (status, _) = send(
        &env.router,
        Method::PUT,
        &format!("/cube/v1/connections/{name}"),
        Some(&s.ana),
        Some(json!({ "variables": {} })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

db_test!(platform_create_assigns_the_organization, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = platform_create(
        env,
        &s.admin,
        "/cube/v1/data-sources",
        "x",
        Some(&s.org_a),
        &dir,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(stored(env, &dir, "x").await);
    assert_assigned_to(env, &s, "x").await;
});

db_test!(playground_create_assigns_the_organization, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = scenario_with(store, playground_server(&dir)).await;
    let env = &s.env;
    let (status, body) = platform_create(
        env,
        &s.admin,
        "/playground/data-sources",
        "x",
        None,
        &dir,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = platform_create(
        env,
        &s.admin,
        "/playground/data-sources",
        "x",
        Some(&s.org_a),
        &dir,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_assigned_to(env, &s, "x").await;
});

db_test!(a_failed_platform_create_leaves_no_row, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    // SpiceDB refuses the write: nothing is added.
    env.authz.set_failing_writes(true);
    let (status, _) = platform_create(
        env,
        &s.admin,
        "/cube/v1/data-sources",
        "x",
        Some(&s.org_a),
        &dir,
    )
    .await;
    env.authz.set_failing_writes(false);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(env.rbac.store.connection("x").await.unwrap().is_none());
    assert!(!stored(env, &dir, "x").await);

    // The connection does not connect: the row and the relationship go.
    let (status, _) = send(
        &env.router,
        Method::POST,
        "/cube/v1/data-sources",
        Some(&s.admin),
        Some(json!({
            "name": "broken",
            "organizationId": s.org_a,
            "variables": {
                "CUBEJS_DB_TYPE": "postgres",
                "CUBEJS_DB_HOST": "127.0.0.1",
                "CUBEJS_DB_PORT": "1",
                "CUBEJS_DB_NAME": "x",
                "CUBEJS_DB_USER": "x",
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(env.rbac.store.connection("broken").await.unwrap().is_none());
    let organization = env
        .authz
        .read(&RelationshipFilter {
            kind: "connection",
            id: Some("broken".into()),
            relation: None,
            subject: None,
        })
        .await
        .unwrap();
    assert!(organization.is_empty(), "{organization:?}");
    assert!(!stored(env, &dir, "broken").await);
});

db_test!(org_create_refuses_an_organization_in_the_body, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = send(
        &env.router,
        Method::POST,
        &format!("/cube/v1/organizations/{}/connections", s.org_a),
        Some(&s.ana),
        Some(json!({
            "name": "x",
            "organizationId": s.org_a,
            "variables": {
                "CUBEJS_DB_TYPE": "sqlite",
                "CUBEJS_DB_NAME": dir.path().join("x.db").to_string_lossy(),
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "organizationId comes from the path");
    assert!(!stored(env, &dir, "x").await);
});

db_test!(data_sources_list_shows_the_owner, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    assert_eq!(
        assign(env, &s.admin, "shared", &s.org_a).await,
        StatusCode::NO_CONTENT
    );
    let (status, body) = send(
        &env.router,
        Method::GET,
        "/cube/v1/data-sources",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let of = |name: &str| {
        body["dataSources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|ds| ds["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} not listed: {body}"))
    };
    assert_eq!(
        of("shared")["organization"],
        json!({ "id": s.org_a, "name": "A" })
    );
    assert_eq!(of("default")["organization"], Value::Null);
    assert!(of("default").as_object().unwrap().contains_key("organization"));
});

db_test!(rbac_data_sources_live_in_rbac_not_in_the_files, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = scenario_with(store, playground_server(&dir)).await;
    let env = &s.env;
    let yml = std::fs::read_to_string(dir.path().join("cube.yml")).unwrap();
    let dot_env = std::fs::read_to_string(dir.path().join(".env")).unwrap();
    let database = dir.path().join("s.db").to_string_lossy().into_owned();

    // Created: in RBAC, with an id, the password sealed; files untouched.
    let (status, body) = playground(
        &env.router,
        Method::POST,
        "/playground/data-sources",
        Some(&s.admin),
        Some(json!({
            "name": "s",
            "organizationId": s.org_a,
            "variables": {
                "CUBEJS_DB_TYPE": "sqlite",
                "CUBEJS_DB_NAME": database,
                "CUBEJS_DB_PASS": "s-password",
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = env.rbac.store.data_source("s").await.unwrap().unwrap();
    assert_eq!(row.settings.get("CUBEJS_DB_NAME"), Some(&database));
    assert!(!row.settings.contains_key("CUBEJS_DB_PASS"));
    assert!(row.secrets.is_some());
    assert_eq!(std::fs::read_to_string(dir.path().join("cube.yml")).unwrap(), yml);
    assert_eq!(std::fs::read_to_string(dir.path().join(".env")).unwrap(), dot_env);

    // Listed with its id, next to the file's `default` (no id).
    let (status, body) = playground(&env.router, Method::GET, "/playground/data-sources", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = body["dataSources"].as_array().unwrap();
    let entry = listed.iter().find(|d| d["name"] == "s").expect("s listed");
    assert_eq!(entry["id"], json!(row.id.to_string()), "{body}");
    assert_eq!(entry["type"], "sqlite");
    assert_eq!(entry["database"], json!(database));
    assert_eq!(entry["hasPassword"], true);
    assert_eq!(entry["organization"]["id"], json!(s.org_a));
    assert!(listed.iter().any(|d| d["name"] == "default"), "{body}");

    // Read back without the secret.
    let (status, body) = playground(&env.router, Method::GET, "/playground/data-sources/s", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("s-password"), "{body}");
    assert_eq!(body["hasPassword"], true, "{body}");
    assert_eq!(body["variables"]["CUBEJS_DB_NAME"], json!(database));

    // An edit with the password left empty keeps it.
    let other = dir.path().join("s2.db").to_string_lossy().into_owned();
    let (status, body) = playground(
        &env.router,
        Method::PUT,
        "/playground/data-sources/s",
        Some(&s.admin),
        Some(json!({ "variables": { "CUBEJS_DB_NAME": other, "CUBEJS_DB_PASS": "" } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let key = env.rbac.config.secret_key.clone();
    let stored = cubeserver::rbac::data_sources::load(&env.rbac.store, &key, "s").await.unwrap().unwrap();
    assert_eq!(stored.variables.get("CUBEJS_DB_NAME"), Some(&other));
    assert_eq!(stored.variables.get("CUBEJS_DB_PASS").map(String::as_str), Some("s-password"));
    assert_eq!(row.id, stored.id);
    assert_eq!(std::fs::read_to_string(dir.path().join("cube.yml")).unwrap(), yml);

    // The same name again is refused.
    let (status, body) = playground(
        &env.router,
        Method::POST,
        "/playground/data-sources",
        Some(&s.admin),
        Some(json!({
            "name": "s",
            "organizationId": s.org_a,
            "variables": { "CUBEJS_DB_TYPE": "sqlite", "CUBEJS_DB_NAME": database }
        })),
    )
    .await;
    assert!(status.is_client_error(), "{status} {body}");

    // Deleted: gone from RBAC, files still untouched.
    let (status, body) = playground(&env.router, Method::DELETE, "/playground/data-sources/s", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(env.rbac.store.data_source("s").await.unwrap().is_none());
    assert_eq!(std::fs::read_to_string(dir.path().join("cube.yml")).unwrap(), yml);
    let (status, _) = playground(&env.router, Method::GET, "/playground/data-sources/s", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

async fn unassign(env: &Env, token: &str, name: &str) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/connections/{name}/organization"),
        Some(token),
        None,
    )
    .await
}

db_test!(unassign_returns_a_connection_to_platform, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    assert_eq!(assign(env, &s.admin, "shared", &s.org_a).await, StatusCode::NO_CONTENT);
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    assert_eq!(release(env, &s.ana, Method::PUT, &w1, "shared").await, StatusCode::NO_CONTENT);
    assert_eq!(released(env, &w1).await, ["shared"]);

    let (status, body) = unassign(env, &s.admin, "shared").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(env.rbac.store.connection("shared").await.unwrap().is_none());
    assert!(released(env, &w1).await.is_empty());
    let connection = ObjectRef::new("connection", "shared");
    assert!(!env.authz.check(&connection, "manage", &uuid_of(env, "ana").await).await.unwrap());
    assert!(!env.authz.check(&connection, "query", &uuid_of(env, "ana").await).await.unwrap());

    // Platform again: it can be assigned anew.
    assert_eq!(assign(env, &s.admin, "shared", &s.org_a).await, StatusCode::NO_CONTENT);
    assert!(env.rbac.store.connection("shared").await.unwrap().is_some());
});

db_test!(unassign_is_for_platform_admins, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    assert_eq!(assign(env, &s.admin, "shared", &s.org_a).await, StatusCode::NO_CONTENT);
    let (status, body) = unassign(env, &s.ana, "shared").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(env.rbac.store.connection("shared").await.unwrap().is_some());
});

db_test!(unassign_default_or_unknown, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    let (status, body) = unassign(env, &s.admin, "default").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // Platform already, or no such data source.
    let (status, body) = unassign(env, &s.admin, "shared").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = unassign(env, &s.admin, "nobody").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
});

db_test!(a_failed_spicedb_write_unassigns_nothing, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    assert_eq!(assign(env, &s.admin, "shared", &s.org_a).await, StatusCode::NO_CONTENT);
    env.authz.set_failing_writes(true);
    let (status, _) = unassign(env, &s.admin, "shared").await;
    env.authz.set_failing_writes(false);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(env.rbac.store.connection("shared").await.unwrap().is_some());
    let connection = ObjectRef::new("connection", "shared");
    assert!(env.authz.check(&connection, "manage", &uuid_of(env, "ana").await).await.unwrap());
});

db_test!(unassign_withdraws_a_release_written_while_it_ran, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    assert_eq!(assign(env, &s.admin, "shared", &s.org_a).await, StatusCode::NO_CONTENT);
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let w2 = workspace_id(env, &s.ana, &s.org_a, "W2").await;
    assert_eq!(release(env, &s.ana, Method::PUT, &w1, "shared").await, StatusCode::NO_CONTENT);
    // A release to W2 lands right after the unassignment read the releases.
    env.authz.add_after_next_read(vec![Relationship {
        resource: ObjectRef::new("connection", "shared"),
        relation: "workspace",
        subject: ObjectRef::new("workspace", w2.clone()),
    }]);

    let (status, body) = unassign(env, &s.admin, "shared").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(released(env, &w1).await.is_empty());
    assert!(released(env, &w2).await.is_empty(), "the late release dangles");

    // Given to the organization again, it is released nowhere.
    assert_eq!(assign(env, &s.admin, "shared", &s.org_a).await, StatusCode::NO_CONTENT);
    assert!(released(env, &w2).await.is_empty());
});

db_test!(a_damaged_data_source_does_not_break_the_listings, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    // Secrets no key opens (sealed under another key, or damaged).
    env.rbac
        .store
        .put_data_source("broken", "postgres", &Default::default(), Some(b"not sealed by this key"))
        .await
        .unwrap();

    let (status, body) = send(&env.router, Method::GET, "/cube/v1/data-sources", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list = body["dataSources"].as_array().unwrap();
    let broken = list.iter().find(|d| d["name"] == "broken").expect("broken is listed");
    assert_eq!(broken["type"], "postgres");
    assert!(broken["error"].as_str().is_some_and(|e| !e.is_empty()), "{broken}");
    assert!(list.iter().any(|d| d["name"] == "shared"), "{body}");

    // What only needs the names and types does not decrypt at all.
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let (status, body) = workspace_connections(env, &s.ana, &w1).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(assign(env, &s.admin, "shared", &s.org_a).await, StatusCode::NO_CONTENT);

    // As the listing advises, it can be deleted.
    let (status, body) = send(&env.router, Method::DELETE, "/cube/v1/data-sources/broken", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(env.rbac.store.data_source("broken").await.unwrap().is_none());
});

db_test!(deleting_a_data_source_the_file_also_declares_removes_it_there, |store| {
    let dir = tempfile::tempdir().unwrap();
    let s = connections_scenario(store, &dir).await;
    let env = &s.env;
    // `shared` moved into RBAC (edited) while cube.yml still declares it.
    let vars = [("CUBEJS_DB_TYPE", "postgres"), ("CUBEJS_DB_HOST", "db2")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let key = env.rbac.config.secret_key.clone();
    cubeserver::rbac::data_sources::save(&env.rbac.store, &key, "shared", &vars).await.unwrap();

    let (status, body) = send(&env.router, Method::DELETE, "/cube/v1/data-sources/shared", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(env.rbac.store.data_source("shared").await.unwrap().is_none());
    let yml = std::fs::read_to_string(dir.path().join("cube.yml")).unwrap();
    assert!(!yml.contains("  shared:"), "{yml}");
});

async fn post_org(env: &Env, token: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::POST,
        "/cube/v1/organizations",
        Some(token),
        Some(body),
    )
    .await
}

db_test!(organizations_get_a_slug, |store| {
    let env = env(store, Duration::ZERO).await;
    let token = login_token(&env.router, ADMIN, ADMIN_PASSWORD).await;
    let (status, body) = post_org(&env, &token, json!({ "name": "Digital", "owner": ADMIN })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["slug"], "digital");
    let (_, body) = post_org(&env, &token, json!({ "name": "Digital", "owner": ADMIN })).await;
    assert_eq!(body["slug"], "digital-2");
    let (status, body) = post_org(
        &env,
        &token,
        json!({ "name": "X", "slug": "_platform", "owner": ADMIN }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = post_org(
        &env,
        &token,
        json!({ "name": "On", "slug": "on", "owner": ADMIN }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["slug"], "on");
    let (status, body) = post_org(
        &env,
        &token,
        json!({ "name": "On again", "slug": "on", "owner": ADMIN }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
});

db_test!(renaming_keeps_the_slug, |store| {
    let env = env(store, Duration::ZERO).await;
    let token = login_token(&env.router, ADMIN, ADMIN_PASSWORD).await;
    let org = create_org(&env, &token, "Digital", ADMIN).await;
    let (status, body) = send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/organizations/{org}"),
        Some(&token),
        Some(json!({ "name": "Outro" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Outro");
    assert_eq!(body["slug"], "digital");
});

#[tokio::test]
async fn backfill_fills_existing_rows() {
    let Some(db) = TestDb::create().await else {
        return;
    };
    let store = db.store.clone();
    let raw = support::connect(&support::with_db(&db.admin_url, &db.name)).await;
    let result = tokio::spawn(async move {
        raw.execute(
            "INSERT INTO organizations (id, name, created_by, created_at) \
             VALUES (gen_random_uuid(), 'Digital', 'x', now() - interval '1 day'), \
                    (gen_random_uuid(), 'Digital', 'x', now())",
            &[],
        )
        .await
        .unwrap();
        assert_eq!(store.backfill_slugs().await.unwrap(), 2);
        // The oldest keeps the bare slug.
        let first = store.organization_by_slug("digital").await.unwrap().unwrap();
        let second = store.organization_by_slug("digital-2").await.unwrap().unwrap();
        assert!(first.created_at < second.created_at);
        assert_eq!(store.backfill_slugs().await.unwrap(), 0);
    })
    .await;
    db.drop_db().await;
    result.unwrap();
}

// ---- users named by UUID or username ----

async fn patch_user(env: &Env, token: &str, user: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/users/{user}"),
        Some(token),
        Some(body),
    )
    .await
}

db_test!(paths_take_the_uuid_or_the_username, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let bia = uuid_of(env, "bia").await;
    let ws = workspace_id(env, &s.ana, &s.org_a, "W").await;

    // /users/:id/...
    for key in [bia.as_str(), "bia"] {
        for (method, path, body) in [
            (Method::GET, format!("/cube/v1/users/{key}/attributes"), None),
            (
                Method::PUT,
                format!("/cube/v1/users/{key}/attributes"),
                Some(json!({ "attributes": { "region": ["south"] } })),
            ),
            (Method::GET, format!("/cube/v1/users/{key}/access"), None),
            (Method::POST, format!("/cube/v1/users/{key}/tokens"), None),
            (
                Method::PUT,
                format!("/cube/v1/users/{key}/password"),
                Some(json!({ "password": "bia-password-2" })),
            ),
            (
                Method::PATCH,
                format!("/cube/v1/users/{key}"),
                Some(json!({ "name": "Bia" })),
            ),
        ] {
            let (status, body) = send(&env.router, method.clone(), &path, Some(&s.admin), body).await;
            assert!(status.is_success(), "{method} {path}: {status} {body}");
        }
    }
    let (_, body) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/users/{bia}/access"),
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(body["user"]["id"], json!(bia));
    assert_eq!(body["user"]["username"], "bia");

    // A member set by username is removed by UUID, and the other way round;
    // SpiceDB names the UUID either way.
    let user_ref = || ObjectRef::new("user", bia.clone());
    let workspace = ObjectRef::new("workspace", ws.clone());
    assert_eq!(set_role(env, &s.ana, &ws, "bia", "viewer").await, StatusCode::OK);
    assert!(env.authz.check(&workspace, "view", &bia).await.unwrap());
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{ws}/members/{bia}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!env.authz.check(&workspace, "view", &bia).await.unwrap());
    assert_eq!(set_role(env, &s.ana, &ws, &bia, "viewer").await, StatusCode::OK);
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{ws}/members/bia"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!env.authz.check(&workspace, "view", &bia).await.unwrap());

    // Rule members.
    let (status, rule) = create_rule(
        env,
        &s.ana,
        &ws,
        json!({ "description": "Readers", "type": "t", "role": "viewer" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let rule = rule["id"].as_str().unwrap().to_string();
    assert_eq!(rule_member(env, &s.ana, Method::PUT, &rule, "bia").await, StatusCode::OK);
    assert!(env.authz.check(&workspace, "view", &bia).await.unwrap());
    assert_eq!(
        rule_member(env, &s.ana, Method::DELETE, &rule, &bia).await,
        StatusCode::NO_CONTENT
    );
    assert!(!env.authz.check(&workspace, "view", &bia).await.unwrap());

    // Organization owners, and the owner of a new organization.
    let org = ObjectRef::new("organization", s.org_a.clone());
    let owners = format!("/cube/v1/organizations/{}/owners", s.org_a);
    let (status, _) = send(&env.router, Method::PUT, &format!("{owners}/{bia}"), Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(env.authz.check(&org, "admin", &bia).await.unwrap());
    let (status, _) = send(&env.router, Method::DELETE, &format!("{owners}/bia"), Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!env.authz.check(&org, "admin", &bia).await.unwrap());
    for key in [bia.as_str(), "bia"] {
        let id = create_org(env, &s.admin, &format!("Owned by {key}"), key).await;
        let owned = ObjectRef::new("organization", id);
        assert!(env.authz.check(&owned, "admin", &bia).await.unwrap(), "{key}");
    }
    let subjects: Vec<String> = env
        .authz
        .read(&RelationshipFilter {
            kind: "organization",
            id: None,
            relation: Some("owner"),
            subject: Some(user_ref()),
        })
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.subject.id)
        .collect();
    assert_eq!(subjects.len(), 2);
    assert!(subjects.iter().all(|s| *s == bia), "{subjects:?}");

    // Unknown either way: 404.
    let ghost = "00000000-0000-4000-8000-000000000000";
    for key in ["ghost", ghost] {
        for (method, path, body) in [
            (Method::GET, format!("/cube/v1/users/{key}/attributes"), None),
            (Method::GET, format!("/cube/v1/users/{key}/access"), None),
            (Method::POST, format!("/cube/v1/users/{key}/tokens"), None),
            (Method::PATCH, format!("/cube/v1/users/{key}"), Some(json!({ "name": "x" }))),
            (
                Method::PUT,
                format!("/cube/v1/workspaces/{ws}/members/{key}"),
                Some(json!({ "role": "viewer" })),
            ),
            (Method::PUT, format!("/cube/v1/rules/{rule}/members/{key}"), None),
            (Method::PUT, format!("{owners}/{key}"), None),
        ] {
            let (status, body) = send(&env.router, method.clone(), &path, Some(&s.admin), body).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}: {body}");
            assert_eq!(body["error"], "User not found", "{method} {path}");
        }
    }
});

db_test!(renaming_keeps_access_and_tokens, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let bia = uuid_of(env, "bia").await;
    let ws = workspace_id(env, &s.ana, &s.org_a, "W").await;
    assert_eq!(set_role(env, &s.ana, &ws, "bia", "editor").await, StatusCode::OK);
    let (status, _) = send(
        &env.router,
        Method::PUT,
        "/cube/v1/users/bia/attributes",
        Some(&s.admin),
        Some(json!({ "attributes": { "region": ["south"] } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let workspace = format!("/cube/v1/workspaces/{ws}");

    // Taken, UUID-shaped or invalid: refused, nothing changes.
    let (status, body) = patch_user(env, &s.admin, "bia", json!({ "username": "caio" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap().contains("username"), "{body}");
    for bad in ["00000000-0000-4000-8000-000000000000", "Bea", "b e"] {
        let (status, body) = patch_user(env, &s.admin, "bia", json!({ "username": bad })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    assert_eq!(uuid_of(env, "bia").await, bia);

    let (status, body) = patch_user(env, &s.admin, "bia", json!({ "username": "bea" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], json!(bia));
    assert_eq!(body["username"], "bea");

    // Same id: her token, her role and her attributes stay.
    let (status, _) = send(&env.router, Method::GET, &workspace, Some(&s.bia), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = send(
        &env.router,
        Method::GET,
        "/cube/v1/users/bea/attributes",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["attributes"]["region"], json!(["south"]));

    // She logs in with the new name only.
    let (status, _) = login(&env.router, "bia", "bia-password-1").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = login(&env.router, "bea", "bia-password-1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["id"], json!(bia));
    assert_eq!(body["user"]["username"], "bea");
    let bea = body["token"].as_str().unwrap().to_string();
    let (status, _) = send(&env.router, Method::GET, &workspace, Some(&bea), None).await;
    assert_eq!(status, StatusCode::OK);

    // The old name is free, and paths by it now 404.
    let (status, _) = send(
        &env.router,
        Method::GET,
        "/cube/v1/users/bia/attributes",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = create_user_as(env, &s.admin, "bia", "new-bia-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_ne!(body["id"], json!(bia));
    let newcomer = login_token(&env.router, "bia", "new-bia-password-1").await;
    let (status, _) = send(&env.router, Method::GET, &workspace, Some(&newcomer), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, body) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{ws}/members"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(
        body["members"],
        json!([{ "user": bia, "username": "bea", "role": "editor" }])
    );
});

db_test!(member_lists_carry_the_username, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let ids = user_ids(env, &["bia", "caio"]).await;
    let ws = workspace_id(env, &s.ana, &s.org_a, "W").await;
    assert_eq!(set_role(env, &s.ana, &ws, "bia", "viewer").await, StatusCode::OK);
    let (status, body) = send(
        &env.router,
        Method::PUT,
        &format!("/cube/v1/workspaces/{ws}/members/caio"),
        Some(&s.ana),
        Some(json!({ "role": "editor" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "user": ids["caio"], "username": "caio", "role": "editor" })
    );

    let (status, body) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{ws}/members"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut members = body["members"].as_array().unwrap().clone();
    members.sort_by_key(|m| m["username"].as_str().unwrap().to_string());
    assert_eq!(
        members,
        vec![
            json!({ "user": ids["bia"], "username": "bia", "role": "viewer" }),
            json!({ "user": ids["caio"], "username": "caio", "role": "editor" }),
        ]
    );

    let (_, rule) = create_rule(
        env,
        &s.ana,
        &ws,
        json!({ "description": "Readers", "type": "t", "role": "viewer" }),
    )
    .await;
    let rule = rule["id"].as_str().unwrap().to_string();
    let (status, body) = send(
        &env.router,
        Method::PUT,
        &format!("/cube/v1/rules/{rule}/members/bia"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "user": ids["bia"], "username": "bia" }));
    let (_, body) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/rules/{rule}/members"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(
        body["members"],
        json!([{ "user": ids["bia"], "username": "bia" }])
    );

    // A user object: {id, username, name, email, disabled, createdAt}.
    let (_, body) = send(&env.router, Method::GET, "/cube/v1/users", Some(&s.admin), None).await;
    let bia = body["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "bia")
        .expect("bia listed")
        .clone();
    let mut keys: Vec<&str> = bia.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(
        keys,
        ["createdAt", "disabled", "email", "id", "name", "username"]
    );
    assert_eq!(bia["id"], json!(ids["bia"]));
});

db_test!(create_accepts_the_legacy_id_field_as_username, |store| {
    let env = env(store.clone(), Duration::ZERO).await;
    let admin = admin_token(&env).await;
    let create = |body: Value| send(&env.router, Method::POST, "/cube/v1/users", Some(&admin), Some(body));

    let (status, body) = create(json!({ "username": "dora", "password": "dora-password-1" })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["username"], "dora");
    assert!(cubeserver::rbac::store::is_uuid(body["id"].as_str().unwrap()), "{body}");

    // The old field name: `id` is the username.
    let (status, body) = create(json!({ "id": "eva", "password": "eva-password-1" })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["username"], "eva");
    assert_eq!(body["id"], json!(uuid_of(&env, "eva").await));
    login_token(&env.router, "eva", "eva-password-1").await;

    let (status, body) = create(json!({ "id": "eva", "password": "eva-password-1" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "A user with this username already exists");
    let (status, _) = create(json!({ "password": "x-password-1" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) =
        create(json!({ "username": "fia", "id": "gil", "password": "x-password-1" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = create(json!({
        "username": "00000000-0000-4000-8000-000000000000",
        "password": "x-password-1"
    }))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
});

db_test!(an_admin_cannot_disable_themself_by_username_either, |store| {
    let env = env(store.clone(), Duration::ZERO).await;
    let admin = admin_token(&env).await;
    let id = uuid_of(&env, ADMIN).await;
    for key in [ADMIN, id.as_str()] {
        let (status, body) = patch_user(&env, &admin, key, json!({ "disabled": true })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{key}: {body}");
    }
    let user = store.user(&id).await.unwrap().unwrap();
    assert!(!user.disabled);
});

db_test!(a_legacy_token_is_void_once_its_username_changes, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let ws = workspace_id(env, &s.ana, &s.org_a, "W").await;
    assert_eq!(set_role(env, &s.ana, &ws, "bia", "viewer").await, StatusCode::OK);
    let workspace = format!("/cube/v1/workspaces/{ws}");
    let legacy = token_for("bia", now_secs() - 1.0);
    let (status, _) = send(&env.router, Method::GET, &workspace, Some(&legacy), None).await;
    assert_eq!(status, StatusCode::OK);
    // Issued before the rename, under the name she is about to take.
    let renamed = token_for("bea", now_secs() - 1.0);

    let (status, _) = patch_user(env, &s.admin, "bia", json!({ "username": "bea" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(meta(&env.router, Some(&legacy)).await, StatusCode::UNAUTHORIZED);
    // Not even under her new name; the UUID token is unaffected.
    assert_eq!(meta(&env.router, Some(&renamed)).await, StatusCode::UNAUTHORIZED);
    let (status, _) = send(&env.router, Method::GET, &workspace, Some(&s.bia), None).await;
    assert_eq!(status, StatusCode::OK);
    // A name change that keeps the name is no change.
    let ana = token_for("ana", now_secs() - 1.0);
    let (status, _) = patch_user(env, &s.admin, "ana", json!({ "username": "ana" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(meta(&env.router, Some(&ana)).await, StatusCode::OK);
});

db_test!(after_a_username_swap_no_legacy_token_acts_as_the_other, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    // `ana` owns organization A; `caio` sees nothing.
    let org = format!("/cube/v1/organizations/{}", s.org_a);
    let ana = token_for("ana", now_secs() - 1.0);
    let caio = token_for("caio", now_secs() - 1.0);
    let (status, _) = send(&env.router, Method::GET, &org, Some(&ana), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&env.router, Method::GET, &org, Some(&caio), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    for (from, to) in [("ana", "tmp"), ("caio", "ana"), ("tmp", "caio")] {
        let (status, body) = patch_user(env, &s.admin, from, json!({ "username": to })).await;
        assert_eq!(status, StatusCode::OK, "{from} → {to}: {body}");
    }
    // `caio`'s old token names `ana`, now his name, and the other way round:
    // neither authenticates.
    for token in [&ana, &caio] {
        let (status, _) = send(&env.router, Method::GET, &org, Some(token), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    // Their UUID tokens still speak for who they were issued to.
    let (status, _) = send(&env.router, Method::GET, &org, Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&env.router, Method::GET, &org, Some(&s.caio), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(a_bootstrap_admin_or_the_sync_user_cannot_be_renamed, |store| {
    let env = env(store.clone(), Duration::ZERO).await;
    let admin = admin_token(&env).await;
    let (status, body) = patch_user(&env, &admin, ADMIN, json!({ "username": "boss" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap().contains("CUBE_RBAC_ADMINS"), "{body}");

    let (status, body) = create_user_as(&env, &admin, "sofiadb-sync", "sync-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) =
        patch_user(&env, &admin, "sofiadb-sync", json!({ "username": "sync2" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap().contains("CUBE_SYNC_USER"), "{body}");
    assert!(store.user_by_username(ADMIN).await.unwrap().is_some());
    assert!(store.user_by_username("sofiadb-sync").await.unwrap().is_some());

    // Other changes to them, and keeping the name, still work.
    let (status, body) = patch_user(
        &env,
        &admin,
        "sofiadb-sync",
        json!({ "username": "sofiadb-sync", "name": "Sync" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = patch_user(&env, &admin, ADMIN, json!({ "name": "Admin" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
});

db_test!(a_member_with_no_user_row_can_still_be_removed, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let ws = workspace_id(env, &s.ana, &s.org_a, "W").await;
    let (_, rule) = create_rule(
        env,
        &s.ana,
        &ws,
        json!({ "description": "Readers", "type": "t", "role": "viewer" }),
    )
    .await;
    let rule = rule["id"].as_str().unwrap().to_string();
    for orphan in ["00000000-0000-4000-8000-000000000000", "gone-user"] {
        let subject = ObjectRef::new("user", orphan);
        env.authz
            .touch(&[
                Relationship {
                    resource: ObjectRef::new("workspace", ws.clone()),
                    relation: "viewer",
                    subject: subject.clone(),
                },
                Relationship {
                    resource: ObjectRef::new("rule", rule.clone()),
                    relation: "member",
                    subject: subject.clone(),
                },
            ])
            .await
            .unwrap();
        let (_, body) = send(
            &env.router,
            Method::GET,
            &format!("/cube/v1/workspaces/{ws}/members"),
            Some(&s.ana),
            None,
        )
        .await;
        assert_eq!(
            body["members"],
            json!([{ "user": orphan, "username": null, "role": "viewer" }])
        );
        let (status, body) = send(
            &env.router,
            Method::DELETE,
            &format!("/cube/v1/workspaces/{ws}/members/{orphan}"),
            Some(&s.ana),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        assert_eq!(
            rule_member(env, &s.ana, Method::DELETE, &rule, orphan).await,
            StatusCode::NO_CONTENT
        );
        for kind in ["workspace", "rule"] {
            let left = env
                .authz
                .read(&RelationshipFilter {
                    kind,
                    id: None,
                    relation: None,
                    subject: Some(subject.clone()),
                })
                .await
                .unwrap();
            assert!(left.is_empty(), "{orphan} {kind}: {left:?}");
        }
    }
    // A malformed key is still 400.
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{ws}/members/Not%20Valid"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
});

/// The `user` subjects `kind`/`id` relates by `relation`, sorted.
async fn subjects_of(
    env: &Env,
    kind: &'static str,
    id: &str,
    relation: &'static str,
) -> Vec<String> {
    let mut ids: Vec<String> = env
        .authz
        .read(&RelationshipFilter {
            kind,
            id: Some(id.to_string()),
            relation: Some(relation),
            subject: None,
        })
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.subject.kind == "user")
        .map(|r| r.subject.id)
        .collect();
    ids.sort();
    ids
}

db_test!(an_orphan_member_wins_over_a_live_namesake, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let ws = workspace_id(env, &s.ana, &s.org_a, "W").await;
    let (_, rule) = create_rule(
        env,
        &s.ana,
        &ws,
        json!({ "description": "Readers", "type": "t", "role": "viewer" }),
    )
    .await;
    let rule = rule["id"].as_str().unwrap().to_string();
    // A subject left by a user who is gone, then a live user under its name.
    let orphan = ObjectRef::new("user", "bob");
    env.authz
        .touch(&[
            Relationship {
                resource: ObjectRef::new("workspace", ws.clone()),
                relation: "viewer",
                subject: orphan.clone(),
            },
            Relationship {
                resource: ObjectRef::new("rule", rule.clone()),
                relation: "member",
                subject: orphan.clone(),
            },
        ])
        .await
        .unwrap();
    let (status, body) = create_user_as(env, &s.admin, "bob", "bob-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let bob = uuid_of(env, "bob").await;
    assert_eq!(set_role(env, &s.ana, &ws, "bob", "editor").await, StatusCode::OK);
    assert_eq!(
        rule_member(env, &s.ana, Method::PUT, &rule, "bob").await,
        StatusCode::OK
    );

    // `bob` names the orphan: only it goes.
    let (status, body) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{ws}/members/bob"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(subjects_of(env, "workspace", &ws, "viewer").await.is_empty());
    assert_eq!(subjects_of(env, "workspace", &ws, "editor").await, [bob.clone()]);
    assert!(subjects_of(env, "organization", &s.org_a, "member")
        .await
        .contains(&bob));
    assert_eq!(
        rule_member(env, &s.ana, Method::DELETE, &rule, "bob").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(subjects_of(env, "rule", &rule, "member").await, [bob.clone()]);

    // With the orphan gone, `bob` is the live user again; so is their UUID.
    let (status, body) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{ws}/members/{bob}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(subjects_of(env, "workspace", &ws, "editor").await.is_empty());
    assert!(!subjects_of(env, "organization", &s.org_a, "member")
        .await
        .contains(&bob));
    assert_eq!(
        rule_member(env, &s.ana, Method::DELETE, &rule, "bob").await,
        StatusCode::NO_CONTENT
    );
    assert!(subjects_of(env, "rule", &rule, "member").await.is_empty());
});

db_test!(an_owner_with_no_user_row_can_still_be_removed, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let org = format!("/cube/v1/organizations/{}/owners", s.org_a);
    let ana = uuid_of(env, "ana").await;
    for orphan in ["00000000-0000-4000-8000-000000000000", "gone-user"] {
        env.authz
            .touch(&[Relationship {
                resource: ObjectRef::new("organization", s.org_a.clone()),
                relation: "owner",
                subject: ObjectRef::new("user", orphan),
            }])
            .await
            .unwrap();
        let (status, body) = send(
            &env.router,
            Method::DELETE,
            &format!("{org}/{orphan}"),
            Some(&s.ana),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{orphan}: {body}");
        assert_eq!(subjects_of(env, "organization", &s.org_a, "owner").await, [ana.clone()]);
    }

    // An orphan `bob` beside a live owner `bob`: `bob` removes the orphan.
    env.authz
        .touch(&[Relationship {
            resource: ObjectRef::new("organization", s.org_a.clone()),
            relation: "owner",
            subject: ObjectRef::new("user", "bob"),
        }])
        .await
        .unwrap();
    let (status, body) = create_user_as(env, &s.admin, "bob", "bob-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let bob = uuid_of(env, "bob").await;
    let (status, body) =
        send(&env.router, Method::PUT, &format!("{org}/bob"), Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) =
        send(&env.router, Method::DELETE, &format!("{org}/bob"), Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let mut owners = vec![ana.clone(), bob.clone()];
    owners.sort();
    assert_eq!(subjects_of(env, "organization", &s.org_a, "owner").await, owners);
    // Then `bob` is the live owner.
    let (status, body) =
        send(&env.router, Method::DELETE, &format!("{org}/bob"), Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(subjects_of(env, "organization", &s.org_a, "owner").await, [ana.clone()]);

    // Not an owner, live or orphan: 404; malformed: 400.
    for (key, want) in [
        ("caio", StatusCode::NOT_FOUND),
        ("nobody", StatusCode::NOT_FOUND),
        ("Not%20Valid", StatusCode::BAD_REQUEST),
    ] {
        let (status, _) =
            send(&env.router, Method::DELETE, &format!("{org}/{key}"), Some(&s.ana), None).await;
        assert_eq!(status, want, "{key}");
    }
});

db_test!(a_user_search_finds_a_pasted_uuid, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let bia = uuid_of(env, "bia").await;
    let (status, body) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/users?q={bia}"),
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [bia.as_str()], "{body}");
});

db_test!(a_legacy_token_cannot_act_as_a_newcomer_under_the_freed_name, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let ws = workspace_id(env, &s.ana, &s.org_a, "W").await;
    let legacy = token_for("bia", now_secs() - 1.0);
    let (status, _) = patch_user(env, &s.admin, "bia", json!({ "username": "bea" })).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = create_user_as(env, &s.admin, "bia", "new-bia-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The newcomer has a role, so acting as them would show the workspace.
    assert_eq!(set_role(env, &s.ana, &ws, "bia", "viewer").await, StatusCode::OK);
    let newcomer = login_token(&env.router, "bia", "new-bia-password-1").await;
    let path = format!("/cube/v1/workspaces/{ws}");
    let (status, _) = send(&env.router, Method::GET, &path, Some(&newcomer), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&env.router, Method::GET, &path, Some(&legacy), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
});

// ---- groups ----

async fn create_group(env: &Env, token: &str, org: &str, name: &str) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::POST,
        &format!("/cube/v1/organizations/{org}/groups"),
        Some(token),
        Some(json!({ "name": name })),
    )
    .await
}

async fn group_id(env: &Env, token: &str, org: &str, name: &str) -> String {
    let (status, body) = create_group(env, token, org, name).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("a group id").to_string()
}

async fn group_link(
    env: &Env,
    token: &str,
    method: Method,
    group: &str,
    kind: &str,
    target: &str,
) -> StatusCode {
    send(
        &env.router,
        method,
        &format!("/cube/v1/groups/{group}/{kind}/{target}"),
        Some(token),
        None,
    )
    .await
    .0
}

/// A viewer rule in a new workspace `W1` of A: its id and the workspace's.
async fn viewer_rule(s: &Scenario) -> (String, String) {
    let ws = workspace_id(&s.env, &s.ana, &s.org_a, "W1").await;
    let (status, rule) = create_rule(
        &s.env,
        &s.ana,
        &ws,
        json!({ "description": "Analysts", "type": "analytics", "role": "viewer" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    (rule["id"].as_str().unwrap().to_string(), ws)
}

db_test!(a_group_gives_its_members_the_rules_it_is_in, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let (rule, w1) = viewer_rule(&s).await;
    let group = group_id(env, &s.ana, &s.org_a, "  Finance team ").await;

    assert_eq!(
        group_link(env, &s.ana, Method::PUT, &group, "members", "bia").await,
        StatusCode::OK
    );
    // In the group, not yet in a rule: nothing.
    assert_eq!(workspace_status(env, &s.bia, &w1).await, StatusCode::NOT_FOUND);
    assert!(org_names(env, &s.bia).await.is_empty());

    assert_eq!(
        group_link(env, &s.ana, Method::PUT, &group, "rules", &rule).await,
        StatusCode::NO_CONTENT
    );
    // Through the group: the rule's viewer role and its organization.
    assert_eq!(workspace_status(env, &s.bia, &w1).await, StatusCode::OK);
    assert_eq!(org_names(env, &s.bia).await, ["A"]);
    assert_eq!(rename_status(env, &s.bia, &w1).await, StatusCode::FORBIDDEN);

    let (status, body) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/groups/{group}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Finance team");
    assert_eq!(body["organizationName"], "A");
    assert_eq!(body["members"], 1);
    assert_eq!(body["rules"], 1);
    let (_, members) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/groups/{group}/members"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(members["members"][0]["username"], "bia", "{members}");
    let (_, rules) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/groups/{group}/rules"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(rules["rules"][0]["id"], json!(rule), "{rules}");
    let (_, listed) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/groups?organizationId={}&q=finance", s.org_a),
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(listed["total"], 1, "{listed}");

    // A group in a rule is not deleted.
    let path = format!("/cube/v1/groups/{group}");
    let (status, _) = send(&env.router, Method::DELETE, &path, Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Leaving the group takes the access away.
    assert_eq!(
        group_link(env, &s.ana, Method::DELETE, &group, "members", "bia").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(workspace_status(env, &s.bia, &w1).await, StatusCode::NOT_FOUND);

    // Out of the rule, it goes; with it, its members.
    assert_eq!(
        group_link(env, &s.ana, Method::PUT, &group, "members", "caio").await,
        StatusCode::OK
    );
    assert_eq!(
        group_link(env, &s.ana, Method::DELETE, &group, "rules", &rule).await,
        StatusCode::NO_CONTENT
    );
    let (status, _) = send(&env.router, Method::DELETE, &path, Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let left = env
        .authz
        .read(&RelationshipFilter {
            kind: "group",
            id: Some(group.clone()),
            relation: None,
            subject: None,
        })
        .await
        .unwrap();
    assert!(left.is_empty(), "{left:?}");
});

db_test!(a_group_stays_in_its_organization, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let (rule, _) = viewer_rule(&s).await;
    let org_b = create_org(env, &s.admin, "B", "caio").await;
    let group_b = group_id(env, &s.caio, &org_b, "Team").await;

    // Only the organization's admins create its groups.
    let (status, _) = create_group(env, &s.bia, &s.org_a, "Mine").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Names are unique in the organization, not across them.
    let (status, _) = create_group(env, &s.caio, &org_b, "team").await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = create_group(env, &s.caio, &org_b, "Team").await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = create_group(env, &s.ana, &s.org_a, "Team").await;
    assert_eq!(status, StatusCode::CREATED);

    // Another organization's group, in A's rule: caio cannot manage it, and
    // the admin may not mix organizations.
    assert_eq!(
        group_link(env, &s.caio, Method::PUT, &group_b, "rules", &rule).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        group_link(env, &s.admin, Method::PUT, &group_b, "rules", &rule).await,
        StatusCode::BAD_REQUEST
    );

    // A rule with a group does not move to another organization.
    let group_a = group_id(env, &s.ana, &s.org_a, "Movers").await;
    assert_eq!(
        group_link(env, &s.ana, Method::PUT, &group_a, "rules", &rule).await,
        StatusCode::NO_CONTENT
    );
    let ws_b = workspace_id(env, &s.caio, &org_b, "WB").await;
    let (status, body) = patch_rule(env, &s.admin, &rule, json!({ "workspaceId": ws_b })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // caio lists B's groups, not A's.
    let (_, listed) = send(&env.router, Method::GET, "/cube/v1/groups", Some(&s.caio), None).await;
    let mut names: Vec<&str> = listed["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["Team", "team"], "{listed}");
});

db_test!(the_access_graph_shows_the_group_between_user_and_rule, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let (rule, w1) = viewer_rule(&s).await;
    let group = group_id(env, &s.ana, &s.org_a, "Finance team").await;
    group_link(env, &s.ana, Method::PUT, &group, "members", "bia").await;
    group_link(env, &s.ana, Method::PUT, &group, "rules", &rule).await;

    let (status, graph) = send(
        &env.router,
        Method::GET,
        "/cube/v1/users/bia/access",
        Some(&s.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{graph}");
    let bia = uuid_of(env, "bia").await;
    let group_node = format!("group:{group}");
    let rule_node = format!("rule:{rule}");
    assert!(
        graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == json!(group_node) && n["kind"] == "group" && n["name"] == "Finance team"),
        "{graph}"
    );
    let edge = |from: &str, to: &str| {
        graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["from"] == json!(from) && e["to"] == json!(to))
    };
    assert!(edge(&format!("user:{bia}"), &group_node), "{graph}");
    assert!(edge(&group_node, &rule_node), "{graph}");
    // Not a direct member of the rule.
    assert!(!edge(&format!("user:{bia}"), &rule_node), "{graph}");
    let query = graph["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["resource"] == json!(format!("workspace:{w1}")) && g["permission"] == "query")
        .unwrap_or_else(|| panic!("no query grant: {graph}"));
    let path = &query["reasons"][0]["path"];
    assert_eq!(
        path,
        &json!([format!("user:{bia}"), group_node, rule_node, format!("workspace:{w1}")]),
        "{query}"
    );
    assert!(
        query["reasons"][0]["text"]
            .as_str()
            .unwrap()
            .contains("(group Finance team)"),
        "{query}"
    );
});

// ---- a user's permissions, by kind ----

db_test!(the_permissions_list_what_a_user_reaches_by_kind, |store| {
    let s = scenario(store).await;
    let env = &s.env;
    let (rule, w1) = viewer_rule(&s).await;
    let group = group_id(env, &s.ana, &s.org_a, "Finance team").await;
    group_link(env, &s.ana, Method::PUT, &group, "members", "bia").await;
    group_link(env, &s.ana, Method::PUT, &group, "rules", &rule).await;
    let (status, object) = create_object(env, &s.ana, &w1, pipeline("daily", "{}")).await;
    assert_eq!(status, StatusCode::CREATED, "{object}");

    let get = |token: &str, user: &str| {
        let path = format!("/cube/v1/users/{user}/permissions");
        let token = token.to_string();
        async move { send(&env.router, Method::GET, &path, Some(&token), None).await }
    };
    assert_eq!(get(&s.ana, "bia").await.0, StatusCode::FORBIDDEN);
    assert_eq!(get(&s.admin, "nobody").await.0, StatusCode::NOT_FOUND);

    let (status, body) = get(&s.admin, "bia").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["username"], "bia");
    assert_eq!(body["platformAdmin"], false);
    let ids = |kind: &str| -> Vec<Value> {
        body[kind]
            .as_array()
            .unwrap_or_else(|| panic!("no {kind}: {body}"))
            .iter()
            .map(|x| x["id"].clone())
            .collect()
    };
    assert_eq!(ids("organizations"), [json!(s.org_a)], "{body}");
    assert_eq!(ids("groups"), [json!(group)], "{body}");
    assert_eq!(ids("rules"), [json!(rule)], "{body}");
    assert_eq!(body["rules"][0]["direct"], false, "{body}");
    assert_eq!(body["rules"][0]["groups"], json!([group]), "{body}");
    assert_eq!(body["rules"][0]["workspaceId"], json!(w1), "{body}");
    let role = body["rules"][0]["roleId"].clone();
    assert_eq!(ids("roles"), [role], "{body}");
    assert_eq!(body["roles"][0]["name"], "viewer", "{body}");
    assert_eq!(ids("workspaces"), [json!(w1)], "{body}");
    assert_eq!(
        body["workspaces"][0]["permissions"],
        json!(["view", "query", "read objects", "read files"]),
        "{body}"
    );
    assert_eq!(ids("objects"), [object["id"].clone()], "{body}");
    assert_eq!(body["objects"][0]["permissions"], json!(["read"]), "{body}");
    assert_eq!(body["objects"][0]["type"], "pipeline");
    assert!(body["cubes"].is_array() && body["connections"].is_array(), "{body}");

    // Out of the group, nothing is left.
    group_link(env, &s.ana, Method::DELETE, &group, "members", "bia").await;
    let (_, body) = get(&s.admin, "bia").await;
    for kind in ["organizations", "groups", "rules", "roles", "workspaces", "objects"] {
        assert_eq!(body[kind], json!([]), "{kind}: {body}");
    }
});

// ---- dashboard folders ----

/// Organization A's `W1` (owner ana through the organization, viewer bia,
/// editor caio) and `W2` (ana only); `dora` is in neither.
struct FolderScenario {
    s: Scenario,
    dora: String,
    w1: String,
    w2: String,
}

async fn folder_scenario(store: Store) -> FolderScenario {
    let s = scenario(store).await;
    let env = &s.env;
    let (status, body) = create_user_as(env, &s.admin, "dora", "dora-password-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let dora = login_token(&env.router, "dora", "dora-password-1").await;
    let w1 = workspace_id(env, &s.ana, &s.org_a, "W1").await;
    let w2 = workspace_id(env, &s.ana, &s.org_a, "W2").await;
    assert_eq!(set_role(env, &s.ana, &w1, "bia", "viewer").await, StatusCode::OK);
    assert_eq!(set_role(env, &s.ana, &w1, "caio", "editor").await, StatusCode::OK);
    FolderScenario { s, dora, w1, w2 }
}

async fn create_folder(env: &Env, token: &str, ws: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::POST,
        &format!("/cube/v1/workspaces/{ws}/folders"),
        Some(token),
        Some(body),
    )
    .await
}

/// The id of a new folder, which must be created.
async fn folder_id(env: &Env, token: &str, ws: &str, body: Value) -> String {
    let (status, folder) = create_folder(env, token, ws, body).await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    folder["id"].as_str().unwrap().to_string()
}

async fn patch_folder(env: &Env, token: &str, id: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/folders/{id}"),
        Some(token),
        Some(body),
    )
    .await
}

async fn list_folders(env: &Env, token: &str, ws: &str) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{ws}/folders"),
        Some(token),
        None,
    )
    .await
}

async fn list_objects(env: &Env, token: &str, ws: &str) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{ws}/objects"),
        Some(token),
        None,
    )
    .await
}

async fn move_object(env: &Env, token: &str, id: &str, body: Value) -> (StatusCode, Value) {
    send(
        &env.router,
        Method::PUT,
        &format!("/cube/v1/objects/{id}/folder"),
        Some(token),
        Some(body),
    )
    .await
}

fn dashboard(name: &str) -> Value {
    json!({ "type": "dashboard", "name": name, "contentType": "application/json", "content": "{}" })
}

/// The id of a new dashboard, in `folder` when given.
async fn dashboard_id(env: &Env, token: &str, ws: &str, name: &str, folder: Option<&str>) -> String {
    let mut body = dashboard(name);
    if let Some(folder) = folder {
        body["folderId"] = json!(folder);
    }
    let (status, created) = create_object(env, token, ws, body).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["folderId"], json!(folder), "{created}");
    created["id"].as_str().unwrap().to_string()
}

/// `(relation, subject id)` of every relationship of `kind:id`.
async fn relations_of(env: &Env, kind: &'static str, id: &str) -> Vec<(&'static str, String)> {
    let mut rels: Vec<(&'static str, String)> = env
        .authz
        .read(&RelationshipFilter {
            kind,
            id: Some(id.to_string()),
            relation: None,
            subject: None,
        })
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.relation, r.subject.id))
        .collect();
    rels.sort();
    rels
}

db_test!(folders_are_created_listed_and_renamed_by_permission, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);

    // An editor creates an open folder at the root, not a restricted one.
    let (status, sales) = create_folder(env, &s.caio, &f.w1, json!({ "name": " Sales " })).await;
    assert_eq!(status, StatusCode::CREATED, "{sales}");
    assert_eq!(sales["name"], "Sales");
    assert_eq!(sales["workspaceId"], json!(f.w1));
    assert_eq!(sales["parentId"], Value::Null);
    assert_eq!(sales["restricted"], json!(false));
    assert_eq!(sales["canWrite"], json!(true));
    assert_eq!(sales["canManage"], json!(false));
    assert_eq!(sales["createdBy"], "caio");
    assert!(sales["createdAt"].is_string(), "{sales}");
    let sales = sales["id"].as_str().unwrap().to_string();
    assert_eq!(
        relations_of(env, "folder", &sales).await,
        [("inherit_workspace", f.w1.clone()), ("workspace", f.w1.clone())]
    );
    let (status, _) = create_folder(
        env,
        &s.caio,
        &f.w1,
        json!({ "name": "Secret", "restricted": true }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // A viewer creates nothing; a stranger does not see the workspace.
    let (status, _) = create_folder(env, &s.bia, &f.w1, json!({ "name": "X" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = create_folder(env, &f.dora, &f.w1, json!({ "name": "X" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = list_folders(env, &f.dora, &f.w1).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Bad bodies.
    let (status, _) = create_folder(env, &s.caio, &f.w1, json!({ "name": "  " })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = create_folder(
        env,
        &s.caio,
        &f.w1,
        json!({ "name": "X", "parentId": "nope" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Siblings may share a name: a 409 would confirm hidden folders' names.
    let (status, twin) = create_folder(env, &s.caio, &f.w1, json!({ "name": "Sales" })).await;
    assert_eq!(status, StatusCode::CREATED, "{twin}");
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/folders/{}", twin["id"].as_str().unwrap()),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, sub) = create_folder(
        env,
        &s.caio,
        &f.w1,
        json!({ "name": "Sales", "parentId": sales }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sub}");
    assert_eq!(sub["parentId"], json!(sales));
    let sub = sub["id"].as_str().unwrap().to_string();
    assert_eq!(
        relations_of(env, "folder", &sub).await,
        [("inherit_folder", sales.clone()), ("workspace", f.w1.clone())]
    );
    folder_id(env, &s.ana, &f.w2, json!({ "name": "Sales" })).await;
    // A parent of another workspace.
    let (status, _) = create_folder(
        env,
        &s.ana,
        &f.w2,
        json!({ "name": "Y", "parentId": sales }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The owner makes a restricted one.
    let (status, secret) = create_folder(
        env,
        &s.ana,
        &f.w1,
        json!({ "name": "Secret", "restricted": true }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{secret}");
    assert_eq!(secret["restricted"], json!(true));
    assert_eq!(secret["canManage"], json!(true));
    let secret = secret["id"].as_str().unwrap().to_string();
    assert_eq!(
        relations_of(env, "folder", &secret).await,
        [("workspace", f.w1.clone())]
    );

    let (status, list) = list_folders(env, &s.bia, &f.w1).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(names(&list, "folders"), ["Sales", "Sales"]);
    assert!(list["folders"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x["canWrite"] == json!(false) && x["canManage"] == json!(false)));
    let (_, list) = list_folders(env, &s.ana, &f.w1).await;
    assert_eq!(names(&list, "folders"), ["Sales", "Sales", "Secret"]);
    assert!(list["folders"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x["canManage"] == json!(true)));

    // Renaming takes write; restricting takes manage.
    let (status, _) = patch_folder(env, &s.bia, &sales, json!({ "name": "Ventas" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = patch_folder(env, &s.caio, &sales, json!({ "name": "Ventas" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Ventas");
    let (status, _) = patch_folder(env, &s.caio, &sales, json!({ "name": "Secret" })).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = patch_folder(env, &s.caio, &sales, json!({ "restricted": true })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = patch_folder(env, &s.ana, &sales, json!({ "restricted": true })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["restricted"], json!(true));
    assert_eq!(
        relations_of(env, "folder", &sales).await,
        [("workspace", f.w1.clone())]
    );
    // Restricted, the editor no longer reaches it, nor its open subfolder.
    let (_, list) = list_folders(env, &s.caio, &f.w1).await;
    assert_eq!(names(&list, "folders"), Vec::<String>::new());
    let (status, _) = patch_folder(env, &s.caio, &sales, json!({ "name": "Z" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = patch_folder(env, &s.ana, &sales, json!({ "restricted": false })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        relations_of(env, "folder", &sales).await,
        [("inherit_workspace", f.w1.clone()), ("workspace", f.w1.clone())]
    );
    let (status, _) = send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/folders/{}", uuid::Uuid::new_v4()),
        Some(&s.ana),
        Some(json!({ "name": "Q" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(a_restricted_folder_is_seen_only_through_its_rules_and_managers, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let secret = folder_id(env, &s.ana, &f.w1, json!({ "name": "Secret", "restricted": true })).await;
    // An open subfolder of the restricted one inherits from it.
    let inner = folder_id(env, &s.ana, &f.w1, json!({ "name": "Inner", "parentId": secret })).await;
    let root = dashboard_id(env, &s.caio, &f.w1, "Root", None).await;
    let hidden = dashboard_id(env, &s.ana, &f.w1, "Hidden", Some(&secret)).await;
    let nested = dashboard_id(env, &s.ana, &f.w1, "Nested", Some(&inner)).await;
    assert_eq!(
        relations_of(env, "object", &hidden).await,
        [("folder", secret.clone())]
    );

    // The workspace's viewer and editor see neither the folders nor what
    // is in them.
    for token in [&s.bia, &s.caio] {
        let (status, list) = list_objects(env, token, &f.w1).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(names(&list, "objects"), ["Root"]);
        let (_, list) = list_folders(env, token, &f.w1).await;
        assert_eq!(names(&list, "folders"), Vec::<String>::new());
        for id in [&hidden, &nested] {
            let (status, _) = send(
                &env.router,
                Method::GET,
                &format!("/cube/v1/objects/{id}"),
                Some(token),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
        let (status, _) = create_object(env, token, &f.w1, {
            let mut d = dashboard("x");
            d["folderId"] = json!(secret);
            d
        })
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let (_, list) = list_objects(env, &s.caio, &f.w1).await;
    assert_eq!(list["canWrite"], json!(true));
    assert_eq!(list["objects"][0]["canWrite"], json!(true));
    assert_eq!(list["objects"][0]["folderId"], Value::Null);
    let (_, list) = list_objects(env, &s.ana, &f.w1).await;
    assert_eq!(names(&list, "objects"), ["Hidden", "Nested", "Root"]);

    // A rule scoped to the folder: its members see the workspace and the
    // folder (and its open subfolder), not the rest of the workspace.
    let (status, _) = create_rule(
        env,
        &s.caio,
        &f.w1,
        json!({ "description": "Readers", "type": "t", "role": "viewer", "folderId": secret }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, rule) = create_rule(
        env,
        &s.ana,
        &f.w1,
        json!({ "description": "Readers", "type": "t", "role": "viewer", "folderId": secret }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    assert_eq!(rule["folderId"], json!(secret));
    assert_eq!(rule["folderName"], "Secret");
    assert_eq!(rule["workspaceId"], json!(f.w1));
    let rule = rule["id"].as_str().unwrap().to_string();
    let placed = rule_relationships(env, &f.w1).await;
    assert_eq!(
        placed
            .iter()
            .map(|r| (r.relation, r.subject.id.clone()))
            .collect::<Vec<_>>(),
        [("folder_rule", rule.clone())],
        "never workspace#rule"
    );
    assert!(relations_of(env, "folder", &secret)
        .await
        .contains(&("rule", rule.clone())));
    assert_eq!(rule_member(env, &s.ana, Method::PUT, &rule, "dora").await, StatusCode::OK);

    assert_eq!(workspace_status(env, &f.dora, &f.w1).await, StatusCode::OK);
    let (status, list) = list_objects(env, &f.dora, &f.w1).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(names(&list, "objects"), ["Hidden", "Nested"]);
    assert_eq!(list["canWrite"], json!(false));
    assert!(list["objects"]
        .as_array()
        .unwrap()
        .iter()
        .all(|o| o["canWrite"] == json!(false)));
    let (_, list) = list_folders(env, &f.dora, &f.w1).await;
    assert_eq!(names(&list, "folders"), ["Inner", "Secret"]);
    // The folder rule does not grant the whole workspace.
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/objects/{root}"),
        Some(&f.dora),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = create_object(env, &f.dora, &f.w1, dashboard("mine")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = create_folder(env, &f.dora, &f.w1, json!({ "name": "Mine" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // The folder rule is shown only to those who read the folder.
    let rules_path = format!("/cube/v1/workspaces/{}/rules", f.w1);
    let (_, list) = send(&env.router, Method::GET, &rules_path, Some(&s.bia), None).await;
    assert_eq!(list["rules"], json!([]), "{list}");
    let (_, list) = send(&env.router, Method::GET, "/cube/v1/rules", Some(&s.bia), None).await;
    assert_eq!(list["rules"], json!([]), "{list}");
    assert_eq!(list["total"], json!(0), "{list}");
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/rules/{rule}"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, list) = send(&env.router, Method::GET, &rules_path, Some(&s.ana), None).await;
    assert_eq!(list["rules"][0]["folderName"], "Secret", "{list}");
    let (_, list) = send(&env.router, Method::GET, "/cube/v1/rules", Some(&s.ana), None).await;
    assert_eq!(list["rules"][0]["folderId"], json!(secret), "{list}");
    assert_eq!(list["rules"][0]["folderName"], "Secret", "{list}");

    // Out of the folder, the rule applies to the whole workspace; back in,
    // to the folder alone.
    let (status, body) = patch_rule(env, &s.ana, &rule, json!({ "folderId": null })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["folderId"], Value::Null);
    let (_, list) = list_objects(env, &f.dora, &f.w1).await;
    assert_eq!(names(&list, "objects"), ["Root"]);
    let (status, body) = patch_rule(env, &s.ana, &rule, json!({ "folderId": inner })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["folderName"], "Inner");
    let (_, list) = list_objects(env, &f.dora, &f.w1).await;
    assert_eq!(names(&list, "objects"), ["Nested"]);
    assert_eq!(
        rule_relationships(env, &f.w1)
            .await
            .iter()
            .map(|r| r.relation)
            .collect::<Vec<_>>(),
        ["folder_rule"]
    );
    assert!(!relations_of(env, "folder", &secret)
        .await
        .contains(&("rule", rule.clone())));
    // A folder of another workspace, and a move without a folder there.
    let other = folder_id(env, &s.ana, &f.w2, json!({ "name": "O" })).await;
    let (status, _) = patch_rule(env, &s.ana, &rule, json!({ "folderId": other })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = patch_rule(env, &s.ana, &rule, json!({ "workspaceId": f.w2 })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = patch_rule(
        env,
        &s.ana,
        &rule,
        json!({ "workspaceId": f.w2, "folderId": other }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["folderId"], json!(other));
    assert!(rule_relationships(env, &f.w1).await.is_empty());
    assert_eq!(workspace_status(env, &f.dora, &f.w1).await, StatusCode::NOT_FOUND);
    assert_eq!(workspace_status(env, &f.dora, &f.w2).await, StatusCode::OK);
});

db_test!(a_folder_rule_with_write_lets_its_members_write_there, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let secret = folder_id(env, &s.ana, &f.w1, json!({ "name": "Secret", "restricted": true })).await;
    let (status, rule) = create_rule(
        env,
        &s.ana,
        &f.w1,
        json!({ "description": "Writers", "type": "t", "role": "editor", "folderId": secret }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let rule = rule["id"].as_str().unwrap().to_string();
    rule_member(env, &s.ana, Method::PUT, &rule, "dora").await;
    let mine = dashboard_id(env, &f.dora, &f.w1, "Mine", Some(&secret)).await;
    let (_, list) = list_objects(env, &f.dora, &f.w1).await;
    assert_eq!(list["objects"][0]["canWrite"], json!(true), "{list}");
    let (_, list) = list_folders(env, &f.dora, &f.w1).await;
    assert_eq!(list["folders"][0]["canWrite"], json!(true), "{list}");
    assert_eq!(list["folders"][0]["canManage"], json!(false), "{list}");
    // A subfolder: open only; the rule's members do not manage the folder.
    folder_id(env, &f.dora, &f.w1, json!({ "name": "Sub", "parentId": secret })).await;
    let (status, _) = create_folder(
        env,
        &f.dora,
        &f.w1,
        json!({ "name": "Sub2", "parentId": secret, "restricted": true }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Only who manages the folder manages its rules.
    assert_eq!(
        rule_member(env, &f.dora, Method::PUT, &rule, "bia").await,
        StatusCode::FORBIDDEN
    );
    // Moving out to the root takes write_objects on the workspace.
    let (status, _) = move_object(env, &f.dora, &mine, json!({ "folderId": null })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
});

db_test!(moving_an_object_swaps_its_relationship, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let sales = folder_id(env, &s.caio, &f.w1, json!({ "name": "Sales" })).await;
    let d = dashboard_id(env, &s.caio, &f.w1, "D", None).await;
    assert_eq!(
        relations_of(env, "object", &d).await,
        [("workspace", f.w1.clone())]
    );

    let (status, _) = move_object(env, &s.bia, &d, json!({ "folderId": sales })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = move_object(env, &s.caio, &d, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = move_object(env, &s.caio, &d, json!({ "folderId": "x" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let other = folder_id(env, &s.ana, &f.w2, json!({ "name": "Other" })).await;
    let (status, _) = move_object(env, &s.ana, &d, json!({ "folderId": other })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let secret = folder_id(env, &s.ana, &f.w1, json!({ "name": "Secret", "restricted": true })).await;
    let (status, _) = move_object(env, &s.caio, &d, json!({ "folderId": secret })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, moved) = move_object(env, &s.caio, &d, json!({ "folderId": sales })).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["folderId"], json!(sales));
    assert_eq!(moved["version"], json!(1));
    assert!(moved["content"].is_null(), "{moved}");
    assert_eq!(
        relations_of(env, "object", &d).await,
        [("folder", sales.clone())]
    );
    let (_, read) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/objects/{d}"),
        Some(&s.bia),
        None,
    )
    .await;
    assert_eq!(read["folderId"], json!(sales), "{read}");
    // Again: nothing changes.
    let (status, _) = move_object(env, &s.caio, &d, json!({ "folderId": sales })).await;
    assert_eq!(status, StatusCode::OK);
    let (status, moved) = move_object(env, &s.ana, &d, json!({ "folderId": secret })).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(
        relations_of(env, "object", &d).await,
        [("folder", secret.clone())]
    );
    let (_, list) = list_objects(env, &s.bia, &f.w1).await;
    assert_eq!(names(&list, "objects"), Vec::<String>::new());
    let (status, moved) = move_object(env, &s.ana, &d, json!({ "folderId": null })).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["folderId"], Value::Null);
    assert_eq!(
        relations_of(env, "object", &d).await,
        [("workspace", f.w1.clone())]
    );

    // Created straight into a folder; deleted with its relationship.
    let inside = dashboard_id(env, &s.caio, &f.w1, "In", Some(&sales)).await;
    assert_eq!(
        relations_of(env, "object", &inside).await,
        [("folder", sales.clone())]
    );
    let (status, _) = create_object(env, &s.ana, &f.w2, {
        let mut d = dashboard("x");
        d["folderId"] = json!(sales);
        d
    })
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/objects/{inside}"),
        Some(&s.caio),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(relations_of(env, "object", &inside).await.is_empty());
});

db_test!(folders_move_and_delete_only_when_allowed, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let a = folder_id(env, &s.caio, &f.w1, json!({ "name": "A" })).await;
    let b = folder_id(env, &s.caio, &f.w1, json!({ "name": "B", "parentId": a })).await;
    let c = folder_id(env, &s.caio, &f.w1, json!({ "name": "C", "parentId": b })).await;

    // Into itself or a descendant: 400.
    for target in [&a, &b, &c] {
        let (status, body) = patch_folder(env, &s.ana, &a, json!({ "parentId": target })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    // Moving takes manage on the folder.
    let (status, _) = patch_folder(env, &s.caio, &c, json!({ "parentId": null })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = patch_folder(env, &s.ana, &c, json!({ "parentId": null })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["parentId"], Value::Null);
    assert_eq!(
        relations_of(env, "folder", &c).await,
        [("inherit_workspace", f.w1.clone()), ("workspace", f.w1.clone())]
    );
    let (status, body) = patch_folder(env, &s.ana, &c, json!({ "parentId": a })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["parentId"], json!(a));
    assert_eq!(
        relations_of(env, "folder", &c).await,
        [("inherit_folder", a.clone()), ("workspace", f.w1.clone())]
    );
    let other = folder_id(env, &s.ana, &f.w2, json!({ "name": "O" })).await;
    let (status, _) = patch_folder(env, &s.ana, &c, json!({ "parentId": other })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Not empty: 409, with a subfolder or with an object.
    let (status, body) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/folders/{a}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "The folder is not empty", "{body}");
    let d = dashboard_id(env, &s.caio, &f.w1, "D", Some(&c)).await;
    let delete = |id: String, token: String| {
        let router = env.router.clone();
        async move {
            send(
                &router,
                Method::DELETE,
                &format!("/cube/v1/folders/{id}"),
                Some(&token),
                None,
            )
            .await
            .0
        }
    };
    assert_eq!(delete(c.clone(), s.ana.clone()).await, StatusCode::CONFLICT);
    // An editor does not manage folders.
    assert_eq!(delete(b.clone(), s.caio.clone()).await, StatusCode::FORBIDDEN);
    assert_eq!(delete(b.clone(), f.dora.clone()).await, StatusCode::NOT_FOUND);

    // An empty folder goes, with the rules scoped to it.
    let (status, rule) = create_rule(
        env,
        &s.ana,
        &f.w1,
        json!({ "description": "R", "type": "t", "role": "viewer", "folderId": b }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let rule = rule["id"].as_str().unwrap().to_string();
    rule_member(env, &s.ana, Method::PUT, &rule, "dora").await;
    assert_eq!(delete(b.clone(), s.ana.clone()).await, StatusCode::NO_CONTENT);
    assert!(relations_of(env, "folder", &b).await.is_empty());
    assert!(relations_of(env, "rule", &rule).await.is_empty());
    assert!(rule_relationships(env, &f.w1).await.is_empty());
    let (status, _) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/rules/{rule}"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(workspace_status(env, &f.dora, &f.w1).await, StatusCode::NOT_FOUND);
    assert_eq!(delete(b.clone(), s.ana.clone()).await, StatusCode::NOT_FOUND);

    // The workspace goes with its folders, their objects and rules.
    let (status, _) = create_rule(
        env,
        &s.ana,
        &f.w1,
        json!({ "description": "R2", "type": "t", "role": "viewer", "folderId": a }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/workspaces/{}", f.w1),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for id in [&a, &c] {
        assert!(relations_of(env, "folder", id).await.is_empty());
        assert!(env.rbac.store.folder(id.parse().unwrap()).await.unwrap().is_none());
    }
    assert!(relations_of(env, "object", &d).await.is_empty());
    assert!(rule_relationships(env, &f.w1).await.is_empty());
});

db_test!(a_group_lists_only_the_folder_rules_its_reader_may_see, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let secret = folder_id(env, &s.ana, &f.w1, json!({ "name": "Secret", "restricted": true })).await;
    let (status, rule) = create_rule(
        env,
        &s.ana,
        &f.w1,
        json!({ "description": "Hidden", "type": "t", "role": "viewer", "folderId": secret }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let rule = rule["id"].as_str().unwrap().to_string();
    let (status, group) = create_group(env, &s.ana, &s.org_a, "G").await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let group = group["id"].as_str().unwrap().to_string();
    assert_eq!(
        group_link(env, &s.ana, Method::PUT, &group, "rules", &rule).await,
        StatusCode::NO_CONTENT
    );
    let path = format!("/cube/v1/groups/{group}/rules");
    // bia views the organization (a viewer of W1), not the folder.
    let (status, body) = send(&env.router, Method::GET, &path, Some(&s.bia), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rules"], json!([]), "{body}");
    let (_, body) = send(&env.router, Method::GET, &path, Some(&s.ana), None).await;
    assert_eq!(body["rules"][0]["folderName"], "Secret", "{body}");
    let (_, body) = send(&env.router, Method::GET, &path, Some(&s.admin), None).await;
    assert_eq!(body["rules"][0]["id"], json!(rule), "{body}");
});

db_test!(a_role_counts_only_the_rules_its_reader_may_see, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let secret = folder_id(env, &s.ana, &f.w1, json!({ "name": "Secret", "restricted": true })).await;
    let (status, role) = create_role(
        env,
        &s.ana,
        &s.org_a,
        json!({ "name": "Folder readers", "permissions": ["read_objects"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let role = role["id"].as_str().unwrap().to_string();
    for folder in [None, Some(&secret)] {
        let mut body = json!({ "description": "R", "type": "t", "roleId": role });
        if let Some(folder) = folder {
            body["folderId"] = json!(folder);
        }
        let (status, rule) = create_rule(env, &s.ana, &f.w1, body).await;
        assert_eq!(status, StatusCode::CREATED, "{rule}");
    }
    let count = |token: String| {
        let router = env.router.clone();
        let (org, role) = (s.org_a.clone(), role.clone());
        async move {
            let (_, list) = send(
                &router,
                Method::GET,
                &format!("/cube/v1/organizations/{org}/roles"),
                Some(&token),
                None,
            )
            .await;
            let listed = list["roles"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == json!(role))
                .unwrap()["rules"]
                .clone();
            let (_, one) = send(
                &router,
                Method::GET,
                &format!("/cube/v1/roles/{role}"),
                Some(&token),
                None,
            )
            .await;
            assert_eq!(one["rules"], listed, "{one}");
            listed
        }
    };
    assert_eq!(count(s.bia.clone()).await, json!(1));
    assert_eq!(count(s.ana.clone()).await, json!(2));
    assert_eq!(count(s.admin.clone()).await, json!(2));
});

db_test!(a_folder_rule_never_restricts_the_workspace_queries, |store| {
    let d = data_scenario(store).await;
    let env = &d.s.env;
    let (status, folder) = create_folder(env, &d.s.ana, &d.w1, json!({ "name": "F" })).await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    let (status, role) = create_role(
        env,
        &d.s.ana,
        &d.s.org_a,
        json!({ "name": "Restricted", "permissions": ["view", "query"], "restrictions": by_region() }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let (status, rule) = create_rule(
        env,
        &d.s.ana,
        &d.w1,
        json!({ "description": "F", "type": "t", "roleId": role["id"], "folderId": folder["id"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let rule = rule["id"].as_str().unwrap().to_string();
    assert_eq!(rule_member(env, &d.s.ana, Method::PUT, &rule, "bia").await, StatusCode::OK);
    // bia (a viewer of W1, no region attribute) queries as before: no
    // filter, no blocked member.
    let (status, body) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"], "dimensions": ["a_orders.margin"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!last_filters(&d).to_string().contains("a_orders.region"), "{body}");
    // The same rule over the whole workspace restricts her.
    let (status, body) = patch_rule(env, &d.s.ana, &rule, json!({ "folderId": null })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = load_in(
        env,
        &d.s.bia,
        Some(&d.w1),
        json!({ "measures": ["a_orders.count"], "dimensions": ["a_orders.margin"] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
});

db_test!(a_folder_with_only_hidden_contents_is_not_empty, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let shared = folder_id(env, &s.ana, &f.w1, json!({ "name": "Shared", "restricted": true })).await;
    let hidden = folder_id(
        env,
        &s.ana,
        &f.w1,
        json!({ "name": "Hidden", "parentId": shared, "restricted": true }),
    )
    .await;
    // dora manages Shared through a folder rule, but not Hidden inside it.
    let (status, rule) = create_rule(
        env,
        &s.ana,
        &f.w1,
        json!({ "description": "Managers", "type": "t", "role": "owner", "folderId": shared }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let rule = rule["id"].as_str().unwrap().to_string();
    rule_member(env, &s.ana, Method::PUT, &rule, "dora").await;
    let (_, list) = list_folders(env, &f.dora, &f.w1).await;
    assert_eq!(names(&list, "folders"), ["Shared"]);
    // Her own folder with the hidden one's name: no conflict to probe with.
    folder_id(env, &f.dora, &f.w1, json!({ "name": "Hidden", "parentId": shared, "restricted": true })).await;
    let (status, body) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/folders/{shared}"),
        Some(&f.dora),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body, json!({ "error": "The folder is not empty" }));
    let (status, _) = patch_folder(env, &f.dora, &hidden, json!({ "name": "X" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(folders_nest_at_most_eight_levels, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let mut chain = vec![folder_id(env, &s.ana, &f.w1, json!({ "name": "1" })).await];
    for level in 2..=8 {
        let parent = chain.last().unwrap().clone();
        chain.push(
            folder_id(
                env,
                &s.ana,
                &f.w1,
                json!({ "name": level.to_string(), "parentId": parent }),
            )
            .await,
        );
    }
    let (status, body) = create_folder(
        env,
        &s.ana,
        &f.w1,
        json!({ "name": "9", "parentId": chain[7] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "Folders nest at most 8 levels");
    // A two-level subtree fits under level 6, not under level 7.
    let top = folder_id(env, &s.ana, &f.w1, json!({ "name": "top" })).await;
    folder_id(env, &s.ana, &f.w1, json!({ "name": "below", "parentId": top })).await;
    let (status, body) = patch_folder(env, &s.ana, &top, json!({ "parentId": chain[6] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "Folders nest at most 8 levels");
    let (status, body) = patch_folder(env, &s.ana, &top, json!({ "parentId": chain[5] })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Moving the chain's top under its own bottom: a cycle, refused.
    let (status, _) = patch_folder(env, &s.ana, &chain[0], json!({ "parentId": chain[7] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
});

db_test!(a_folder_delete_commits_before_its_relationships_go, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let gone = folder_id(env, &s.ana, &f.w1, json!({ "name": "Gone" })).await;
    // SpiceDB refuses writes: the rows still go, the leftovers are harmless.
    env.authz.set_failing_writes(true);
    let (status, body) = send(
        &env.router,
        Method::DELETE,
        &format!("/cube/v1/folders/{gone}"),
        Some(&s.ana),
        None,
    )
    .await;
    env.authz.set_failing_writes(false);
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(env.rbac.store.folder(gone.parse().unwrap()).await.unwrap().is_none());
    let (_, list) = list_folders(env, &s.ana, &f.w1).await;
    assert_eq!(names(&list, "folders"), Vec::<String>::new());
});

db_test!(concurrent_moves_leave_one_consistent_placement, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    let a = folder_id(env, &s.ana, &f.w1, json!({ "name": "A" })).await;
    let b = folder_id(env, &s.ana, &f.w1, json!({ "name": "B" })).await;
    let d = dashboard_id(env, &s.ana, &f.w1, "D", None).await;

    // Many moves of one object at once: it ends in exactly one place, the
    // row's.
    let targets = [json!(a), json!(b), Value::Null, json!(a), json!(b), Value::Null];
    let moves = targets.iter().map(|target| {
        let router = env.router.clone();
        let token = s.ana.clone();
        let path = format!("/cube/v1/objects/{d}/folder");
        let body = json!({ "folderId": target });
        async move { send(&router, Method::PUT, &path, Some(&token), Some(body)).await.0 }
    });
    for status in futures::future::join_all(moves).await {
        assert_eq!(status, StatusCode::OK);
    }
    let rels = relations_of(env, "object", &d).await;
    let row = env.rbac.store.object(d.parse().unwrap()).await.unwrap().unwrap();
    let expected = match row.folder_id {
        Some(folder) => vec![("folder", folder.to_string())],
        None => vec![("workspace", f.w1.clone())],
    };
    assert_eq!(rels, expected);

    // Two folders moved into each other at once: never a cycle.
    let swap = [(a.clone(), b.clone()), (b.clone(), a.clone())].map(|(x, y)| {
        let router = env.router.clone();
        let token = s.ana.clone();
        async move {
            send(
                &router,
                Method::PATCH,
                &format!("/cube/v1/folders/{x}"),
                Some(&token),
                Some(json!({ "parentId": y })),
            )
            .await
            .0
        }
    });
    let statuses = futures::future::join_all(swap).await;
    assert_eq!(
        statuses.iter().filter(|s| **s == StatusCode::OK).count(),
        1,
        "{statuses:?}"
    );
    assert!(statuses.contains(&StatusCode::BAD_REQUEST), "{statuses:?}");

    // A rename and a restriction at once: neither undoes the other.
    let c = folder_id(env, &s.ana, &f.w1, json!({ "name": "C" })).await;
    let patches = [json!({ "name": "C2" }), json!({ "restricted": true })].map(|body| {
        let router = env.router.clone();
        let token = s.ana.clone();
        let path = format!("/cube/v1/folders/{c}");
        async move { send(&router, Method::PATCH, &path, Some(&token), Some(body)).await.0 }
    });
    for status in futures::future::join_all(patches).await {
        assert_eq!(status, StatusCode::OK);
    }
    let row = env.rbac.store.folder(c.parse().unwrap()).await.unwrap().unwrap();
    assert_eq!((row.name.as_str(), row.restricted), ("C2", true));
    assert_eq!(
        relations_of(env, "folder", &c).await,
        [("workspace", f.w1.clone())]
    );
});

db_test!(
    forms_read_with_query_and_write_with_write_data_on_an_organization_connection,
    |store| {
        let d = data_scenario(store).await;
        let (env, w1) = (&d.s.env, &d.w1);
        // The table the form writes to (a_sqlite is released to W1).
        let answer = call(
            &env.router,
            Method::POST,
            "/cube/v1/execute",
            Some(&d.s.admin),
            &[],
            Some(json!({ "connection": "a_sqlite",
                "query": "CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT NOT NULL, age INTEGER)" })),
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());

        let definition = |connection: &str| {
            json!({ "schema": 1, "connection": connection, "items": [
                { "id": "name", "kind": "text", "column": "name", "required": true },
                { "id": "age", "kind": "number", "column": "age" },
                { "id": "save", "kind": "button", "action": { "kind": "insert", "table": "people" } },
                { "id": "grid", "kind": "table", "table": "people", "columns": ["id", "name", "age"],
                  "key": ["id"], "searchColumns": ["name"], "allowDelete": true }
            ]})
            .to_string()
        };
        let form = |name: &str, connection: &str| {
            json!({ "type": "form", "name": name, "contentType": "application/json",
                "content": definition(connection) })
        };
        let (status, created) = create_object(env, &d.s.caio, w1, form("Cadastro", "a_sqlite")).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let run_path = format!("/cube/v1/forms/{}/run", created["id"].as_str().unwrap());
        let run = |token: String, body: Value| {
            let router = env.router.clone();
            let path = run_path.clone();
            async move {
                let (status, body) = send(&router, Method::POST, &path, Some(&token), Some(body)).await;
                (status, body)
            }
        };

        // A viewer reads but does not write.
        let insert = json!({ "element": "save", "values": { "name": "Ana", "age": 30 } });
        let (status, body) = run(d.s.bia.clone(), insert.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert!(body["error"].as_str().unwrap().contains("write_data"), "{body}");
        // The editor writes.
        let (status, body) = run(d.s.caio.clone(), insert).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) =
            run(d.s.caio.clone(), json!({ "element": "save", "values": { "name": "Bruno" } })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Required fields and unmapped columns are refused.
        let (status, body) = run(d.s.caio.clone(), json!({ "element": "save", "values": { "age": 1 } })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, _) =
            run(d.s.caio.clone(), json!({ "element": "save", "values": { "name": "x", "id": 99 } })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, body) = run(d.s.bia.clone(), json!({ "element": "grid", "search": "an" })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["columns"], json!(["id", "name", "age"]));
        assert_eq!(body["rows"], json!([[1, "Ana", 30]]), "{body}");

        // Deleting a row: write_data again.
        let delete = json!({ "element": "grid", "operation": "delete", "key": { "id": 1 } });
        let (status, _) = run(d.s.bia.clone(), delete.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = run(d.s.caio.clone(), delete).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, body) = run(d.s.caio.clone(), json!({ "element": "grid" })).await;
        assert_eq!(body["rows"], json!([[2, "Bruno", null]]), "{body}");

        // Any connection of the organization serves, released to the workspace or not (as the
        // Data Model lists them): b_sqlite is only released to W2, and has no table people.
        let (_, other) = create_object(env, &d.s.caio, w1, form("Outro", "b_sqlite")).await;
        let path = format!("/cube/v1/forms/{}/run", other["id"].as_str().unwrap());
        let (status, body) =
            send(&env.router, Method::POST, &path, Some(&d.s.caio), Some(json!({ "element": "grid" }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("people"), "{body}");
        // A connection the organization does not have runs nothing.
        let (_, foreign) = create_object(env, &d.s.caio, w1, form("Fora", "c_sqlite")).await;
        let path = format!("/cube/v1/forms/{}/run", foreign["id"].as_str().unwrap());
        let (status, body) =
            send(&env.router, Method::POST, &path, Some(&d.s.caio), Some(json!({ "element": "grid" }))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

        // The designer's connections: the organization's.
        let (status, body) = send(
            &env.router,
            Method::GET,
            &format!("/cube/v1/workspaces/{w1}/form-connections"),
            Some(&d.s.bia),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let names: Vec<&str> = body["connections"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["a_sqlite", "b_sqlite"], "{body}");

        // The designer's tables: the organization's connections only.
        let (status, body) = send(
            &env.router,
            Method::GET,
            &format!("/cube/v1/workspaces/{w1}/connections/a_sqlite/tables"),
            Some(&d.s.caio),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["writable"], true);
        assert!(body.to_string().contains("\"people\""), "{body}");
        let (status, _) = send(
            &env.router,
            Method::GET,
            &format!("/cube/v1/workspaces/{w1}/connections/b_sqlite/tables"),
            Some(&d.s.caio),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = send(
            &env.router,
            Method::GET,
            &format!("/cube/v1/workspaces/{w1}/connections/c_sqlite/tables"),
            Some(&d.s.caio),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
);

db_test!(dashboards_and_forms_keep_folders_of_their_own, |store| {
    let d = data_scenario(store).await;
    let (env, w1) = (&d.s.env, &d.w1);
    let object = |kind: &str, name: &str, folder: &str| {
        json!({ "type": kind, "name": name, "contentType": "application/json", "content": "{}", "folderId": folder })
    };
    let (status, dashboards) = create_folder(env, &d.s.caio, w1, json!({ "name": "Fibras" })).await;
    assert_eq!(status, StatusCode::CREATED, "{dashboards}");
    assert_eq!(dashboards["kind"], "dashboard");
    let (status, forms) = create_folder(env, &d.s.caio, w1, json!({ "name": "Fibras", "kind": "form" })).await;
    assert_eq!(status, StatusCode::CREATED, "{forms}");
    let (dash_id, form_id) = (dashboards["id"].as_str().unwrap(), forms["id"].as_str().unwrap());

    // Each page lists its own folders.
    for (kind, id) in [("dashboard", dash_id), ("form", form_id)] {
        let (status, body) = send(&env.router, Method::GET, &format!("/cube/v1/workspaces/{w1}/folders?kind={kind}"), Some(&d.s.caio), None).await;
        assert_eq!(status, StatusCode::OK);
        let ids: Vec<&str> = body["folders"].as_array().unwrap().iter().map(|f| f["id"].as_str().unwrap()).collect();
        assert_eq!(ids, [id], "{kind}: {body}");
    }

    // An object goes only into a folder of its kind, created there or moved.
    let (status, body) = create_object(env, &d.s.caio, w1, object("form", "F", dash_id)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, dash) = create_object(env, &d.s.caio, w1, object("dashboard", "D", dash_id)).await;
    assert_eq!(status, StatusCode::CREATED, "{dash}");
    let (status, body) = send(
        &env.router,
        Method::PUT,
        &format!("/cube/v1/objects/{}/folder", dash["id"].as_str().unwrap()),
        Some(&d.s.caio),
        Some(json!({ "folderId": form_id })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // A subfolder has its parent's kind.
    let (status, _) = create_folder(env, &d.s.caio, w1, json!({ "name": "Sub", "parentId": dash_id, "kind": "form" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/folders/{form_id}"),
        Some(&d.s.ana),
        Some(json!({ "parentId": dash_id })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // The forms folder is empty, whatever the dashboards folder holds.
    let (status, body) = send(&env.router, Method::DELETE, &format!("/cube/v1/folders/{form_id}"), Some(&d.s.ana), None).await;
    assert!(status == StatusCode::NO_CONTENT || status == StatusCode::OK, "{status} {body}");
    let (status, _) = send(&env.router, Method::DELETE, &format!("/cube/v1/folders/{dash_id}"), Some(&d.s.ana), None).await;
    assert_eq!(status, StatusCode::CONFLICT);
});

// ---- storage ----

/// `method path` with a raw body; the status, the body and its content type.
async fn send_raw(
    env: &Env,
    method: Method,
    path: &str,
    token: &str,
    body: Option<(&str, &'static [u8])>,
) -> (StatusCode, Vec<u8>, Option<String>) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let request = match body {
        Some((content_type, bytes)) => request
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(bytes)),
        None => request.body(Body::empty()),
    }
    .unwrap();
    let response = env.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = response.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, bytes, content_type)
}

/// The storage folders of `ws` the caller reads: name → (id, canWrite).
async fn storage_folders(env: &Env, token: &str, ws: &str) -> std::collections::BTreeMap<String, (String, bool)> {
    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{ws}/folders?kind=storage"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["name"].as_str().unwrap().to_string(),
                (f["id"].as_str().unwrap().to_string(), f["canWrite"].as_bool().unwrap()),
            )
        })
        .collect()
}

async fn file_names(env: &Env, token: &str, folder: &str) -> (StatusCode, Vec<String>) {
    let (status, list) = send(
        &env.router,
        Method::GET,
        &format!("/cube/v1/folders/{folder}/files"),
        Some(token),
        None,
    )
    .await;
    let names = list["files"]
        .as_array()
        .map(|files| files.iter().map(|f| f["name"].as_str().unwrap().to_string()).collect())
        .unwrap_or_default();
    (status, names)
}

db_test!(storage_folders_and_files_follow_roles_and_rules, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);

    // Every workspace has its public and private folders; the plain listing
    // keeps showing the objects' folders only.
    let w1 = storage_folders(env, &s.ana, &f.w1).await;
    assert_eq!(w1.keys().collect::<Vec<_>>(), ["private", "public"]);
    let (public, private) = (w1["public"].0.clone(), w1["private"].0.clone());
    let (_, plain) = list_folders(env, &s.ana, &f.w1).await;
    assert_eq!(plain["folders"], json!([]));
    assert_eq!(
        relations_of(env, "folder", &public).await,
        [
            ("inherit_workspace_files", f.w1.clone()),
            ("organization", s.org_a.clone()),
            ("workspace", f.w1.clone())
        ]
    );

    // Without an object store the file routes are 503.
    let (status, _) = file_names(env, &s.ana, &public).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    env.rbac
        .storage
        .set(Arc::new(cubeserver::rbac::storage::MemoryFileStore::default()))
        .unwrap();

    // An editor uploads; a viewer reads but does not write.
    let upload = |token: &str, folder: &str, name: &str, bytes: &'static [u8]| {
        let path = format!("/cube/v1/folders/{folder}/files/{name}");
        let token = token.to_string();
        async move { send_raw(env, Method::PUT, &path, &token, Some(("text/csv", bytes))).await.0 }
    };
    assert_eq!(upload(&s.caio, &private, "a.csv", b"x,y\n1,2\n").await, StatusCode::CREATED);
    assert_eq!(upload(&s.caio, &private, "a.csv", b"x,y\n3,4\n").await, StatusCode::OK);
    assert_eq!(upload(&s.bia, &private, "b.csv", b"1").await, StatusCode::FORBIDDEN);
    assert_eq!(upload(&s.caio, &private, "..", b"1").await, StatusCode::BAD_REQUEST);
    assert_eq!(file_names(env, &s.bia, &private).await, (StatusCode::OK, vec!["a.csv".to_string()]));
    let (status, bytes, content_type) = send_raw(
        env,
        Method::GET,
        &format!("/cube/v1/folders/{private}/files/a.csv"),
        &s.bia,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"x,y\n3,4\n");
    assert_eq!(content_type.as_deref(), Some("text/csv"));
    let bia_folders = storage_folders(env, &s.bia, &f.w1).await;
    assert!(!bia_folders["private"].1, "a viewer cannot write");

    // Someone of the organization but not of W1 (dora, a viewer of W2)
    // reads W1's public folder only.
    assert_eq!(set_role(env, &s.ana, &f.w2, "dora", "viewer").await, StatusCode::OK);
    assert_eq!(upload(&s.caio, &public, "open.txt", b"hi").await, StatusCode::CREATED);
    assert_eq!(file_names(env, &f.dora, &public).await, (StatusCode::OK, vec!["open.txt".to_string()]));
    assert_eq!(file_names(env, &f.dora, &private).await.0, StatusCode::NOT_FOUND);
    assert_eq!(upload(&f.dora, &public, "no.txt", b"x").await, StatusCode::FORBIDDEN);

    // The root folders stay as they are; subfolders go inside them.
    let (status, _) = create_folder(env, &s.caio, &f.w1, json!({ "name": "X", "kind": "storage" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = patch_folder(env, &s.ana, &private, json!({ "name": "secret" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(&env.router, Method::DELETE, &format!("/cube/v1/folders/{public}"), Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let reports = folder_id(
        env,
        &s.caio,
        &f.w1,
        json!({ "name": "Reports", "kind": "storage", "parentId": public }),
    )
    .await;
    assert_eq!(upload(&s.caio, &reports, "r.pdf", b"%PDF").await, StatusCode::CREATED);
    // The organization reads the public folder's subfolders too.
    assert_eq!(file_names(env, &f.dora, &reports).await.0, StatusCode::OK);

    // Rename and move a file; a taken name is 409.
    let (status, moved) = send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/folders/{reports}/files/r.pdf"),
        Some(&s.caio),
        Some(json!({ "name": "r-2026.pdf", "folderId": private })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(file_names(env, &s.caio, &private).await.1, ["a.csv", "r-2026.pdf"]);
    let (status, _) = send(
        &env.router,
        Method::PATCH,
        &format!("/cube/v1/folders/{private}/files/r-2026.pdf"),
        Some(&s.caio),
        Some(json!({ "name": "a.csv" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // A folder with files cannot be deleted; empty, it can.
    assert_eq!(upload(&s.caio, &reports, "keep.txt", b"k").await, StatusCode::CREATED);
    let (status, _) = send(&env.router, Method::DELETE, &format!("/cube/v1/folders/{reports}"), Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _, _) = send_raw(env, Method::DELETE, &format!("/cube/v1/folders/{reports}/files/keep.txt"), &s.caio, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(&env.router, Method::DELETE, &format!("/cube/v1/folders/{reports}"), Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // A role with write_files, through a rule of W2, lets dora write there
    // without writing objects.
    let (status, role) = create_role(env, &s.ana, &s.org_a, json!({ "name": "Uploader", "permissions": ["write_files"] })).await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    assert_eq!(role["permissions"], json!(["view", "read_files", "write_files"]));
    let (status, rule) = create_rule(
        env,
        &s.ana,
        &f.w2,
        json!({ "description": "Uploads", "type": "storage", "roleId": role["id"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let dora_id = uuid_of(env, "dora").await;
    assert_eq!(
        rule_member(env, &s.ana, Method::PUT, rule["id"].as_str().unwrap(), &dora_id).await,
        StatusCode::OK
    );
    let w2 = storage_folders(env, &f.dora, &f.w2).await;
    assert!(w2["private"].1, "the rule's role writes files");
    assert_eq!(upload(&f.dora, &w2["private"].0, "d.txt", b"d").await, StatusCode::CREATED);
    let (status, _) = create_object(env, &f.dora, &f.w2, dashboard("No")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // The monitor is the platform admins': 403 for an organization owner,
    // 503 while it is off.
    let (status, _) = send(&env.router, Method::GET, "/cube/v1/storage/monitor", Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(&env.router, Method::GET, "/cube/v1/storage/monitor", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    // The overview counts what each viewed workspace's readable folders
    // hold, and searches their files by name.
    let (status, overview) = send(&env.router, Method::GET, "/cube/v1/storage/overview?q=CSV", Some(&s.caio), None).await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let w1_stats = overview["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == json!(f.w1))
        .cloned()
        .expect("W1 in caio's overview");
    assert_eq!(w1_stats["files"], json!(3), "{w1_stats}");
    assert_eq!(w1_stats["bytes"], json!(8 + 4 + 2));
    assert_eq!(w1_stats["rootId"], json!(public));
    assert_eq!(
        overview["matches"],
        json!([{ "workspaceId": f.w1, "folderId": private, "path": "private", "name": "a.csv", "size": 8, "modified": null }])
    );
    // dora views W2 only: W1's public files are not in her overview.
    let (_, overview) = send(&env.router, Method::GET, "/cube/v1/storage/overview?q=txt", Some(&f.dora), None).await;
    let ids: Vec<&Value> = overview["workspaces"].as_array().unwrap().iter().map(|w| &w["id"]).collect();
    assert_eq!(ids, [&json!(f.w2)]);
    assert_eq!(overview["matches"].as_array().unwrap().iter().map(|m| m["name"].clone()).collect::<Vec<_>>(), [json!("d.txt")]);
});

// ---- the SQL runner ----

/// `POST /v1/connections/:name/sql` in `workspace`.
async fn run_sql(env: &Env, token: &str, workspace: &str, connection: &str, sql: &str) -> Answer {
    call(
        &env.router,
        Method::POST,
        &format!("/cube/v1/connections/{connection}/sql"),
        Some(token),
        &[("x-cube-workspace", workspace)],
        Some(json!({ "sql": sql })),
    )
    .await
}

/// `POST /v1/connections/:name/sql` with `body` (`sql`, `confirm`) in `workspace`.
async fn run_sql_body(env: &Env, token: &str, workspace: &str, connection: &str, body: Value) -> Answer {
    call(
        &env.router,
        Method::POST,
        &format!("/cube/v1/connections/{connection}/sql"),
        Some(token),
        &[("x-cube-workspace", workspace)],
        Some(body),
    )
    .await
}

/// Whether `/sql-tables` lets `token` write in `workspace`.
async fn can_write_sql(env: &Env, token: &str, workspace: &str) -> Value {
    let answer = call(
        &env.router,
        Method::GET,
        "/cube/v1/connections/a_sqlite/sql-tables",
        Some(token),
        &[("x-cube-workspace", workspace)],
        None,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    answer.json()["canWrite"].clone()
}

db_test!(
    the_sql_runner_writes_for_a_role_with_sql_write_and_asks_before_what_removes_data,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        let sent = || d.queries.statements.lock().unwrap().len();

        // An editor runs SELECTs, not writes: no rule filters a write.
        assert_eq!(can_write_sql(env, &d.s.caio, &d.w1).await, json!(false));
        let answer = run_sql_body(env, &d.s.caio, &d.w1, "a_sqlite", json!({ "sql": "DELETE FROM orders", "confirm": true })).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.json());
        assert_eq!(sent(), 0);

        // A role that grants it; it implies running queries.
        let (status, role) = create_role(env, &d.s.ana, &d.s.org_a, json!({ "name": "SQL writers", "permissions": ["sql_write"] })).await;
        assert_eq!(status, StatusCode::CREATED, "{role}");
        assert_eq!(role["permissions"], json!(["view", "query", "sql_write"]));
        let (status, rule) = create_rule(env, &d.s.ana, &d.w1, json!({ "description": "Writers", "type": "t", "roleId": role["id"] })).await;
        assert_eq!(status, StatusCode::CREATED, "{rule}");
        assert_eq!(rule_member(env, &d.s.ana, Method::PUT, rule["id"].as_str().unwrap(), "caio").await, StatusCode::OK);
        assert_eq!(can_write_sql(env, &d.s.caio, &d.w1).await, json!(true));

        // INSERT runs as written, without a question.
        let answer = run_sql_body(env, &d.s.caio, &d.w1, "a_sqlite", json!({ "sql": "INSERT INTO orders (id) VALUES (3)" })).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        assert_eq!(answer.json()["write"], json!(true));
        assert_eq!(answer.json()["statement"], json!("INSERT"));
        assert_eq!(
            d.queries.statements.lock().unwrap().last().cloned().unwrap(),
            ("a_sqlite".to_string(), "INSERT INTO orders (id) VALUES (3)".to_string())
        );

        // DELETE waits for a confirmation: nothing reaches the database before it.
        let answer = run_sql_body(env, &d.s.caio, &d.w1, "a_sqlite", json!({ "sql": "DELETE FROM orders WHERE id = 3" })).await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.json());
        assert_eq!(answer.json()["problems"], json!({ "confirm": true, "statement": "DELETE" }));
        assert_eq!(sent(), 1);
        let answer = run_sql_body(env, &d.s.caio, &d.w1, "a_sqlite", json!({ "sql": "DELETE FROM orders WHERE id = 3", "confirm": true })).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        assert_eq!(answer.json()["statement"], json!("DELETE"));
        assert_eq!(d.queries.statements.lock().unwrap().last().unwrap().1, "DELETE FROM orders WHERE id = 3");

        // Only in the workspace the rule is in.
        let answer = run_sql_body(env, &d.s.caio, &d.w2, "b_sqlite", json!({ "sql": "DROP TABLE orders", "confirm": true })).await;
        assert!(answer.status == StatusCode::FORBIDDEN || answer.status == StatusCode::NOT_FOUND, "{}", answer.status);
        // A viewer neither.
        let answer = run_sql_body(env, &d.s.bia, &d.w1, "a_sqlite", json!({ "sql": "DROP TABLE orders", "confirm": true })).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.json());
        // The organization's owner and a platform admin do.
        assert_eq!(can_write_sql(env, &d.s.ana, &d.w1).await, json!(true));
        let answer = run_sql_body(env, &d.s.admin, &d.w1, "a_sqlite", json!({ "sql": "DROP TABLE orders", "confirm": true })).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        assert_eq!(answer.json()["statement"], json!("DROP TABLE"));
        assert_eq!(sent(), 3);
    }
);

db_test!(
    the_sql_runner_reads_a_table_through_the_rules_of_the_user,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        restricted_rule(&d, &d.w1, "bia", by_region()).await;
        let (status, _) = set_attributes(
            env,
            &d.s.admin,
            "bia",
            json!({ "attributes": { "region": ["Sul"] } }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // the tables: margin is blocked, and margin_pct reads it
        let answer = call(
            &env.router,
            Method::GET,
            "/cube/v1/connections/a_sqlite/sql-tables",
            Some(&d.s.bia),
            &[("x-cube-workspace", &d.w1)],
            None,
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        let tables = answer.json();
        assert_eq!(tables["restricted"], json!(true));
        assert_eq!(
            tables["tables"],
            json!([{
                "table": "orders",
                "cubes": ["a_orders"],
                "columns": ["id", "status", "region"],
                "rowFiltered": true,
                "modeled": true,
            }])
        );

        // the rows: only her region reaches the database, and no margin
        let answer = run_sql(env, &d.s.bia, &d.w1, "a_sqlite", "SELECT * FROM orders").await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        let body = answer.json();
        assert_eq!(body["columns"], json!(["id", "region"]));
        assert_eq!(body["rows"], json!([[1, "Sul"], [2, null]]));
        assert_eq!(body["restricted"], json!(true));
        assert_eq!(body["sql"], Value::Null, "the rewritten statement stays on the server");
        let (connection, sql) = d.queries.statements.lock().unwrap().last().cloned().unwrap();
        assert_eq!(connection, "a_sqlite");
        assert_eq!(
            sql,
            "SELECT * FROM (SELECT id, status, region FROM orders AS __cube_rbac_t \
             WHERE region IN ('Sul')) AS orders LIMIT 1000"
        );

        // a blocked column, a table outside the model, a write: refused
        let before = d.queries.statements.lock().unwrap().len();
        for (sql, status) in [
            ("SELECT margin FROM orders", StatusCode::BAD_REQUEST),
            ("SELECT * FROM customers", StatusCode::FORBIDDEN),
            // a viewer has no sql_write
            ("DELETE FROM orders", StatusCode::FORBIDDEN),
            ("SELECT * FROM orders; SELECT 1", StatusCode::BAD_REQUEST),
        ] {
            let answer = run_sql(env, &d.s.bia, &d.w1, "a_sqlite", sql).await;
            assert_eq!(answer.status, status, "{sql}: {}", answer.json());
        }
        assert_eq!(d.queries.statements.lock().unwrap().len(), before, "nothing ran");

        // every connection of the organization, released to the workspace
        // or not; none outside it
        let answer = call(
            &env.router,
            Method::GET,
            "/cube/v1/sql-connections",
            Some(&d.s.bia),
            &[("x-cube-workspace", &d.w1)],
            None,
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        let names: Vec<Value> = answer.json()["connections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].clone())
            .collect();
        assert_eq!(names, [json!("a_sqlite"), json!("b_sqlite")]);
        let answer = call(
            &env.router,
            Method::GET,
            "/cube/v1/connections/b_sqlite/sql-tables",
            Some(&d.s.bia),
            &[("x-cube-workspace", &d.w1)],
            None,
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        assert_eq!(answer.json()["restricted"], json!(true));
        let answer = run_sql(env, &d.s.bia, &d.w1, "c_sqlite", "SELECT * FROM orders").await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.json());
        // a workspace not hers
        let answer = run_sql(env, &d.s.bia, &d.w2, "b_sqlite", "SELECT * FROM orders").await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.json());

        // without her attribute, the table is closed to her
        let (status, _) =
            set_attributes(env, &d.s.admin, "bia", json!({ "attributes": {} })).await;
        assert_eq!(status, StatusCode::OK);
        let answer = run_sql(env, &d.s.bia, &d.w1, "a_sqlite", "SELECT id FROM orders").await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.json());
        assert_eq!(d.queries.statements.lock().unwrap().len(), before, "nothing ran");
    }
);

db_test!(
    a_platform_admin_runs_the_statement_as_written_and_confirms_a_drop,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        let answer = run_sql(env, &d.s.admin, &d.w1, "a_sqlite", "SELECT margin FROM orders").await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
        assert_eq!(answer.json()["restricted"], json!(false));
        assert_eq!(
            answer.json()["sql"],
            json!("SELECT margin FROM orders LIMIT 1000")
        );
        // A DROP waits for the confirmation: nothing runs before it.
        let before = d.queries.statements.lock().unwrap().len();
        let answer = run_sql(env, &d.s.admin, &d.w1, "a_sqlite", "DROP TABLE orders").await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.json());
        assert_eq!(d.queries.statements.lock().unwrap().len(), before);
    }
);

db_test!(
    each_user_keeps_their_own_sql_queries,
    |store| {
        let d = data_scenario(store).await;
        let env = &d.s.env;
        let send = |token: &str, method: Method, path: String, body: Option<Value>| {
            let token = token.to_string();
            async move { call(&env.router, method, &path, Some(&token), &[], body).await }
        };

        let created = send(
            &d.s.bia,
            Method::POST,
            "/cube/v1/sql-queries".into(),
            Some(json!({ "connection": "a_sqlite", "name": "Orders", "sql": "SELECT 1" })),
        )
        .await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.json());
        let id = created.json()["id"].as_str().unwrap().to_string();

        let saved = send(
            &d.s.bia,
            Method::PATCH,
            format!("/cube/v1/sql-queries/{id}"),
            Some(json!({ "sql": "SELECT id FROM orders" })),
        )
        .await;
        assert_eq!(saved.status, StatusCode::OK, "{}", saved.json());
        assert_eq!(saved.json()["name"], json!("Orders"));
        assert_eq!(saved.json()["sql"], json!("SELECT id FROM orders"));

        let mine = send(&d.s.bia, Method::GET, "/cube/v1/sql-queries?connection=a_sqlite".into(), None).await;
        assert_eq!(mine.status, StatusCode::OK);
        assert_eq!(mine.json()["queries"].as_array().unwrap().len(), 1);
        let other = send(&d.s.bia, Method::GET, "/cube/v1/sql-queries?connection=b_sqlite".into(), None).await;
        assert_eq!(other.json()["queries"], json!([]));

        // another user neither sees nor changes it
        let theirs = send(&d.s.caio, Method::GET, "/cube/v1/sql-queries".into(), None).await;
        assert_eq!(theirs.json()["queries"], json!([]));
        let answer = send(
            &d.s.caio,
            Method::PATCH,
            format!("/cube/v1/sql-queries/{id}"),
            Some(json!({ "name": "Mine" })),
        )
        .await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);
        let answer = send(&d.s.caio, Method::DELETE, format!("/cube/v1/sql-queries/{id}"), None).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);

        // an empty name is refused; deleting is hers
        let answer = send(
            &d.s.bia,
            Method::PATCH,
            format!("/cube/v1/sql-queries/{id}"),
            Some(json!({ "name": "  " })),
        )
        .await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST);
        let answer = send(&d.s.bia, Method::DELETE, format!("/cube/v1/sql-queries/{id}"), None).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
        let mine = send(&d.s.bia, Method::GET, "/cube/v1/sql-queries".into(), None).await;
        assert_eq!(mine.json()["queries"], json!([]));
    }
);

// ---- deleting users ----

/// Every relationship SpiceDB keeps for `user`, on any kind that relates users.
async fn relationships_of(env: &Env, user: &str) -> Vec<Relationship> {
    let mut all = Vec::new();
    for kind in ["platform", "organization", "workspace", "group", "rule"] {
        all.extend(
            env.authz
                .read(&RelationshipFilter {
                    kind,
                    id: None,
                    relation: None,
                    subject: Some(ObjectRef::new("user", user.to_string())),
                })
                .await
                .unwrap(),
        );
    }
    all
}

db_test!(an_admin_deletes_a_user_with_all_their_access, |store| {
    let s = scenario(store).await;
    let w1 = workspace_id(&s.env, &s.ana, &s.org_a, "W1").await;
    assert!(set_role(&s.env, &s.ana, &w1, "bia", "editor").await.is_success());
    let bia = uuid_of(&s.env, "bia").await;
    assert!(!relationships_of(&s.env, &bia).await.is_empty());

    let (status, body) = send(&s.env.router, Method::DELETE, "/cube/v1/users/bia", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, _) = send(&s.env.router, Method::GET, "/cube/v1/users/bia/access", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(relationships_of(&s.env, &bia).await.is_empty());
    // Their token and their password stop working at once.
    let (status, _) = send(&s.env.router, Method::GET, "/cube/v1/workspaces", Some(&s.bia), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = login(&s.env.router, "bia", "bia-password-1").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // The workspace keeps its other members.
    let (status, members) = send(
        &s.env.router,
        Method::GET,
        &format!("/cube/v1/workspaces/{w1}/members"),
        Some(&s.ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{members}");
    assert!(!members.to_string().contains(&bia));
});

db_test!(only_platform_admins_delete_users, |store| {
    let s = scenario(store).await;
    let (status, _) = send(&s.env.router, Method::DELETE, "/cube/v1/users/caio", Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(&s.env.router, Method::DELETE, "/cube/v1/users/nobody-here", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(&s.env.router, Method::GET, "/cube/v1/users/caio/access", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::OK);
});

db_test!(an_admin_cannot_delete_their_own_account, |store| {
    let s = scenario(store).await;
    let (status, body) = send(&s.env.router, Method::DELETE, "/cube/v1/users/admin", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
});

db_test!(the_last_owner_of_an_organization_is_not_deleted, |store| {
    let s = scenario(store).await;
    let (status, body) = send(&s.env.router, Method::DELETE, "/cube/v1/users/ana", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap().contains('A'), "{body}");
    // Nothing was taken from her.
    let (status, _) = send(&s.env.router, Method::GET, "/cube/v1/workspaces", Some(&s.ana), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = send(
        &s.env.router,
        Method::PUT,
        &format!("/cube/v1/organizations/{}/owners/bia", s.org_a),
        Some(&s.admin),
        None,
    )
    .await;
    assert!(status.is_success(), "{status} {body}");
    let (status, body) = send(&s.env.router, Method::DELETE, "/cube/v1/users/ana", Some(&s.admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
});

// ---- Data pipelines ---------------------------------------------------------------

/// A pipelines call in workspace `ws`, JSON in and out.
async fn pipelines_call(env: &Env, token: &str, ws: &str, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let a = call(&env.router, method, &format!("/cube/v1{path}"), Some(token), &[("x-cube-workspace", ws)], body).await;
    (a.status, a.json())
}

/// A pipelines call with a raw body (`content_type`), answered raw.
async fn pipelines_raw(env: &Env, token: &str, ws: &str, method: Method, path: &str, body: Option<(&str, String)>) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/cube/v1{path}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("x-cube-workspace", ws);
    let request = match body {
        Some((content_type, text)) => {
            request = request.header(header::CONTENT_TYPE, content_type);
            request.body(Body::from(text))
        }
        None => request.body(Body::empty()),
    }
    .unwrap();
    let response = env.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

fn readings_pipeline() -> Value {
    json!({
        "version": 1,
        "mode": "batch",
        "parameters": [{ "name": "minimum", "default": "0" }],
        "nodes": [
            { "id": "src", "type": "source.storage", "name": "Readings", "position": { "x": 0, "y": 0 },
              "config": { "path": "public/readings.dat", "format": "auto", "options": { "delimiter": "|" } } },
            { "id": "flt", "type": "transform.filter", "name": "Valid", "position": { "x": 200, "y": 0 },
              "config": { "sql": "value >= ${minimum}" } },
            { "id": "agg", "type": "transform.aggregate", "name": "Per sensor", "position": { "x": 400, "y": 0 },
              "config": { "groupBy": ["sensor"], "measures": [{ "column": "value", "fn": "sum", "as": "total" }, { "fn": "count", "as": "readings" }] } },
            { "id": "h5", "type": "sink.storage", "name": "HDF5", "position": { "x": 600, "y": 0 },
              "config": { "folder": "public", "fileName": "sensors", "format": "h5" } },
            { "id": "csv", "type": "sink.storage", "name": "CSV", "position": { "x": 600, "y": 120 },
              "config": { "folder": "private", "fileName": "sensors", "format": "csv" } }
        ],
        "edges": [
            { "id": "e1", "from": "src", "to": "flt" },
            { "id": "e2", "from": "flt", "to": "agg" },
            { "id": "e3", "from": "agg", "to": "h5" },
            { "id": "e4", "from": "agg", "to": "csv" }
        ]
    })
}

db_test!(pipelines_are_saved_run_by_id_and_exported_with_the_workspace_roles, |store| {
    let f = folder_scenario(store).await;
    let (s, env) = (&f.s, &f.s.env);
    env.rbac.storage.set(Arc::new(cubeserver::rbac::storage::MemoryFileStore::default())).unwrap();
    let public = storage_folders(env, &s.caio, &f.w1).await["public"].0.clone();
    let (status, _, _) = send_raw(
        env,
        Method::PUT,
        &format!("/cube/v1/folders/{public}/files/readings.dat"),
        &s.caio,
        Some(("text/plain", b"sensor|value\nA|1.5\nA|2.5\nB|4\nB|-1\n")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // A viewer reads but does not save; an editor saves.
    let body = json!({ "name": "Sensors", "description": "DAT to H5", "definition": readings_pipeline() });
    let (status, _) = pipelines_call(env, &s.bia, &f.w1, Method::POST, "/pipelines", Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, created) = pipelines_call(env, &s.caio, &f.w1, Method::POST, "/pipelines", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(id.as_bytes()[14], b'7', "a UUIDv7: {id}");
    assert_eq!(created["version"], 1);
    let (status, list) = pipelines_call(env, &s.bia, &f.w1, Method::GET, "/pipelines", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["pipelines"][0]["name"], "Sensors");
    // Another workspace does not see it.
    let (status, _) = pipelines_call(env, &s.ana, &f.w2, Method::GET, &format!("/pipelines/{id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Validation and the component catalog.
    let (status, v) = pipelines_call(env, &s.bia, &f.w1, Method::POST, "/pipelines/validate", Some(json!({ "definition": readings_pipeline() }))).await;
    assert_eq!((status, v["valid"].clone()), (StatusCode::OK, json!(true)), "{v}");
    let (_, c) = pipelines_call(env, &s.bia, &f.w1, Method::GET, "/pipelines/components", None).await;
    assert!(c["components"].as_array().unwrap().len() >= 30);

    // Saving needs the live version.
    let (status, conflict) = pipelines_call(env, &s.caio, &f.w1, Method::PUT, &format!("/pipelines/{id}"), Some(json!({ "name": "Sensors", "expectedVersion": 7 }))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["problems"]["version"], 1);
    let (status, saved) = pipelines_call(env, &s.caio, &f.w1, Method::PUT, &format!("/pipelines/{id}"), Some(json!({ "description": "DAT to H5 and CSV", "expectedVersion": 1 }))).await;
    assert_eq!((status, saved["version"].clone()), (StatusCode::OK, json!(2)), "{saved}");

    // Running and previewing take `execute`: the owner holds it, an editor does not.
    let (status, _) = pipelines_call(env, &s.caio, &f.w1, Method::POST, &format!("/pipelines/{id}/runs"), Some(json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, preview) = pipelines_call(
        env, &s.ana, &f.w1, Method::POST, "/pipelines/preview",
        Some(json!({ "definition": readings_pipeline(), "node": "agg", "limit": 10, "params": { "minimum": "2" } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["rowCount"], 2);
    assert_eq!(preview["columns"][0]["name"], "sensor");

    // The published endpoint: a run by id, its status, the files it wrote.
    let (status, started) = pipelines_call(env, &s.ana, &f.w1, Method::POST, &format!("/pipelines/{id}/runs"), Some(json!({ "params": { "minimum": "0" } }))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run = started["runId"].as_str().unwrap().to_string();
    assert_eq!(started["statusUrl"], format!("/cube/v1/pipeline-runs/{run}"));
    let mut state = Value::Null;
    for _ in 0..200 {
        let (_, r) = pipelines_call(env, &s.bia, &f.w1, Method::GET, &format!("/pipeline-runs/{run}"), None).await;
        state = r;
        if matches!(state["status"].as_str(), Some("succeeded" | "failed" | "cancelled")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(state["status"], "succeeded", "{state}");
    assert_eq!(state["trigger"], "api");
    assert_eq!(state["nodes"]["src"]["rows"], 4, "{state}");
    assert_eq!(state["nodes"]["h5"]["rows"], 2);
    assert_eq!(state["rowsWritten"], 4);
    assert_eq!(state["outputs"].as_array().unwrap().len(), 2);
    assert_eq!(file_names(env, &s.caio, &public).await.1, ["readings.dat", "sensors.h5"]);

    // `wait: true` answers the run once it ends; a parameter it lacks is 400.
    let (status, waited) = pipelines_call(env, &s.ana, &f.w1, Method::POST, &format!("/pipelines/{id}/runs"), Some(json!({ "wait": true, "params": { "minimum": "3" } }))).await;
    assert_eq!(status, StatusCode::OK, "{waited}");
    assert_eq!(waited["run"]["status"], "succeeded");
    assert_eq!(waited["run"]["nodes"]["agg"]["status"], "succeeded");
    let (status, _) = pipelines_call(env, &s.ana, &f.w1, Method::POST, &format!("/pipelines/{id}/runs"), Some(json!({ "params": { "nope": 1 } }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (_, runs) = pipelines_call(env, &s.bia, &f.w1, Method::GET, &format!("/pipelines/{id}/runs"), None).await;
    assert_eq!(runs["runs"].as_array().unwrap().len(), 2);
    let (_, stats) = pipelines_call(env, &s.bia, &f.w1, Method::GET, "/pipeline-runs/stats?days=7", None).await;
    assert_eq!(stats["total"], 2, "{stats}");
    assert_eq!(stats["successRate"], 1.0);
    let (status, _) = pipelines_call(env, &s.ana, &f.w1, Method::POST, &format!("/pipeline-runs/{run}/cancel"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "an ended run cannot be cancelled");

    // XML out, XML in: a new pipeline with the same definition.
    let (status, xml) = pipelines_raw(env, &s.bia, &f.w1, Method::GET, &format!("/pipelines/{id}/export?format=xml"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(xml.contains("<pipeline xmlns=\"urn:cube:pipeline:1\""), "{xml}");
    let (status, imported) = pipelines_raw(env, &s.caio, &f.w1, Method::POST, "/pipelines/import", Some(("application/xml", xml))).await;
    assert_eq!(status, StatusCode::CREATED, "{imported}");
    let imported: Value = serde_json::from_str(&imported).unwrap();
    assert_ne!(imported["id"], json!(id));
    assert_eq!(imported["definition"], saved["definition"]);
    let (status, _) = pipelines_raw(env, &s.caio, &f.w1, Method::POST, "/pipelines/import", Some(("application/xml", "<dashboard/>".into()))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A schedule runs as who set it; an editor cannot set one.
    let schedule = json!({ "kind": "daily", "at": "02:00", "timezone": "America/Sao_Paulo", "enabled": true });
    let (status, _) = pipelines_call(env, &s.caio, &f.w1, Method::PUT, &format!("/pipelines/{id}/schedule"), Some(schedule.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, scheduled) = pipelines_call(env, &s.ana, &f.w1, Method::PUT, &format!("/pipelines/{id}/schedule"), Some(schedule)).await;
    assert_eq!(status, StatusCode::OK, "{scheduled}");
    assert!(scheduled["schedule"]["nextRunAt"].is_string(), "{scheduled}");

    // Deleting takes its runs with it.
    let (status, _) = pipelines_call(env, &s.caio, &f.w1, Method::DELETE, &format!("/pipelines/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = pipelines_call(env, &s.bia, &f.w1, Method::GET, &format!("/pipeline-runs/{run}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
});

db_test!(custom_components_are_listed_used_and_kept_while_used_and_secrets_never_come_back, |store| {
    let f = folder_scenario(store.clone()).await;
    let (s, env) = (&f.s, &f.s.env);

    // a component: input → filter (${minimum}) → output
    let component = json!({
        "name": "Positive", "kind": "component",
        "definition": {
            "version": 1, "mode": "batch",
            "parameters": [{ "name": "minimum", "default": "0" }],
            "nodes": [
                { "id": "i", "type": "component.input", "config": { "port": "readings", "sample": "v\n1\n-2" } },
                { "id": "f", "type": "transform.filter", "config": { "mode": "sql", "condition": "v >= ${minimum}" } },
                { "id": "o", "type": "component.output", "config": { "port": "kept" } }
            ],
            "edges": [{ "from": "i", "to": "f" }, { "from": "f", "to": "o" }]
        }
    });
    let (status, created) = pipelines_call(env, &s.caio, &f.w1, Method::POST, "/pipelines", Some(component)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let cid = created["id"].as_str().unwrap().to_string();
    // listed apart from the pipelines, with its ports and parameters
    let (_, pipes) = pipelines_call(env, &s.bia, &f.w1, Method::GET, "/pipelines", None).await;
    assert!(pipes["pipelines"].as_array().unwrap().iter().all(|p| p["id"] != json!(cid)));
    let (_, comps) = pipelines_call(env, &s.bia, &f.w1, Method::GET, "/pipeline-components", None).await;
    let c = &comps["components"][0];
    assert_eq!((c["type"].clone(), c["inputs"].clone(), c["outputs"].clone()), (json!(format!("custom.{cid}")), json!(["readings"]), json!(["kept"])), "{comps}");
    // a component is not run itself
    let (status, _) = pipelines_call(env, &s.ana, &f.w1, Method::POST, &format!("/pipelines/{cid}/runs"), Some(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // a pipeline that uses it, in a container, with an e-mail notification after it
    let pipeline = json!({
        "name": "Uses it",
        "definition": {
            "version": 1, "mode": "batch",
            "nodes": [
                { "id": "box", "type": "control.container" },
                { "id": "src", "type": "source.inline", "config": { "text": "v\n5\n-1\n7" }, "parent": "box" },
                { "id": "pos", "type": format!("custom.{cid}"), "config": { "params": { "minimum": "6" } }, "parent": "box" },
                { "id": "dst", "type": "sink.connection", "config": { "connection": "default", "table": "t", "mode": "append" }, "parent": "box" },
                { "id": "mail", "type": "notify.email", "config": { "provider": "smtp", "host": "mail.example.com", "to": "ops@example.com", "password": "hunter22-secret" } }
            ],
            "edges": [
                { "from": "src", "to": "pos", "toPort": "readings" },
                { "from": "pos", "fromPort": "kept", "to": "dst" },
                { "from": "box", "fromPort": "done", "to": "mail", "toPort": "after" }
            ]
        }
    });
    let (status, used) = pipelines_call(env, &s.caio, &f.w1, Method::POST, "/pipelines", Some(pipeline)).await;
    assert_eq!(status, StatusCode::CREATED, "{used}");
    let pid = used["id"].as_str().unwrap().to_string();
    // the password is never sent back, nor in an export
    assert!(!used.to_string().contains("hunter22"), "{used}");
    let (_, read) = pipelines_call(env, &s.bia, &f.w1, Method::GET, &format!("/pipelines/{pid}"), None).await;
    let mail = read["definition"]["nodes"].as_array().unwrap().iter().find(|n| n["id"] == "mail").unwrap().clone();
    assert_eq!(mail["config"]["password"], "••••••••");
    assert_eq!(read["definition"]["nodes"][1]["parent"], "box");
    let (_, xml) = pipelines_raw(env, &s.bia, &f.w1, Method::GET, &format!("/pipelines/{pid}/export?format=xml"), None).await;
    assert!(xml.contains("container=\"box\"") && !xml.contains("hunter22"), "{xml}");
    // saved back as it was read, it keeps the password: still masked, and still there
    let (status, saved) = pipelines_call(env, &s.caio, &f.w1, Method::PUT, &format!("/pipelines/{pid}"), Some(json!({ "definition": read["definition"] }))).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let stored = cubeserver::pipelines::store::get(&store, uuid::Uuid::parse_str(&pid).unwrap()).await.unwrap().unwrap();
    assert!(stored.definition.to_string().contains("hunter22-secret"));

    // the preview of the custom node: the rows its output gives, the parameter applied
    let (status, p) = pipelines_call(env, &s.ana, &f.w1, Method::POST, "/pipelines/preview", Some(json!({ "definition": read["definition"], "node": "pos", "port": "kept", "pipeline": pid }))).await;
    assert_eq!(status, StatusCode::OK, "{p}");
    assert_eq!(p["rows"], json!([[7]]), "{p}");

    // a component in use is not deleted
    let (status, refused) = pipelines_call(env, &s.caio, &f.w1, Method::DELETE, &format!("/pipelines/{cid}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["problems"]["usedBy"], json!(["Uses it"]), "{refused}");
});
