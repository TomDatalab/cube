//! History across credential changes, for every API connector, against one
//! in-process fake that answers each connector's verification request
//! (and the Google token endpoint) by who asks and which entity it names.
//! Nothing here calls a platform.
//!
//! Credentials are named `A1`, `A2`, `B1`: the letter is the principal
//! (who the platform knows), the digit its version (a rotated token of the
//! same principal). The fake grants a principal a set of entity ids.
//!
//! Each connector runs the same scenario ([`scenario`]):
//! 1. `A1` reads two entities (one for a single-entity connector, then
//!    another): verified, rows stored for each.
//! 2. Rotated to `A2`: nothing visible, not even by `read_parquet` of the
//!    files, and the health check asks nothing, until a live check passes;
//!    then the same history is visible.
//! 3. `B1`, which may read nothing: the check fails, the rows are never
//!    visible (views or `read_parquet`), and what is logged names the
//!    entity without any secret.
//! 4. Another entity added: the others' history is visible at once.
//! 5. An entity removed: its rows are hidden, its files unreadable.
//!
//! And [`adoption`]: a cache of the layout of before (one directory per
//! connection, named by a hash of its credential) is taken over once, per
//! entity, when the credential that made it passes the check, and is never
//! deleted; one whose credential fails stays where it is, unread.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::*;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};

const TEST_KEY: &str = include_str!("../../test/fixtures/rsa_test_key.pem");

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-gate-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

// ---- Logs -----------------------------------------------------------------

struct Capture;

static LOGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl log::Log for Capture {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            LOGS.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(format!("{} {}", record.level(), record.args()));
        }
    }

    fn flush(&self) {}
}

static CAPTURE: Capture = Capture;

fn capture_logs() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if log::set_logger(&CAPTURE).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
    });
}

fn logs_mentioning(text: &str) -> Vec<String> {
    LOGS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|l| l.contains(text))
        .cloned()
        .collect()
}

fn all_logs() -> Vec<String> {
    LOGS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

// ---- Credentials ------------------------------------------------------------

/// The secret of credential `cred` of `kind` (`tok`, `key`, `rt`).
fn secret(kind: &str, cred: &str) -> String {
    format!("{kind}-{cred}-secret-0123456789")
}

/// A service account of `cred`'s principal; the key id is the version.
fn service_account(cred: &str, endpoint: &str) -> String {
    let principal = cred[..1].to_ascii_lowercase();
    json!({
        "type": "service_account",
        "project_id": "p",
        "client_email": format!("{principal}@p.iam.gserviceaccount.com"),
        "private_key": TEST_KEY,
        "private_key_id": format!("kid-{cred}"),
        "token_uri": format!("{endpoint}/token"),
    })
    .to_string()
}

fn env_of(pairs: Vec<(&str, String)>, root: &Path) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = pairs
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    env.insert(
        "CUBEJS_API_CACHE_DIR".to_string(),
        root.display().to_string(),
    );
    env
}

// ---- The fake -------------------------------------------------------------

/// Which entity ids each principal may read.
#[derive(Clone, Default)]
struct Access(Arc<Mutex<HashMap<char, HashSet<String>>>>);

impl Access {
    fn grant(&self, principal: char, ids: &[&str]) {
        self.0
            .lock()
            .unwrap()
            .entry(principal)
            .or_default()
            .extend(ids.iter().map(|s| s.to_string()));
    }

    /// Takes away everything `principal` may read (a query starts a
    /// refresh in the background, whose check would otherwise pass before
    /// the test looks).
    fn revoke(&self, principal: char) {
        self.0.lock().unwrap().remove(&principal);
    }

    fn may(&self, principal: char, id: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .get(&principal)
            .is_some_and(|ids| ids.contains(id))
    }
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The principal of a token, key or refresh token (`tok-A1-…`, `at-A`).
fn principal_of(value: &str) -> Option<char> {
    let value = value.trim().trim_start_matches("Bearer ").trim();
    value.split('-').nth(1)?.chars().next()
}

/// The principal a request authenticates as.
fn principal_of_request(request: &MockRequest) -> Option<char> {
    for header in ["Access-Token", "X-Goog-Api-Key", "Authorization"] {
        if let Some(v) = request.header(header) {
            return principal_of(v);
        }
    }
    None
}

/// The answer of the Google token endpoint: an access token of the
/// principal of the refresh token or of the service account's assertion.
fn token_answer(request: &MockRequest) -> MockResponse {
    use base64::Engine;
    let form = percent_decoded(&String::from_utf8_lossy(&request.body));
    let mut principal = None;
    for pair in form.split('&') {
        if let Some(rt) = pair.strip_prefix("refresh_token=") {
            principal = principal_of(rt);
        }
        if let Some(jwt) = pair.strip_prefix("assertion=") {
            let payload = jwt.split('.').nth(1).unwrap_or("");
            let claims: Value = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or(Value::Null);
            principal = claims["iss"]
                .as_str()
                .and_then(|iss| iss.chars().next())
                .map(|c| c.to_ascii_uppercase());
        }
    }
    match principal {
        Some(p) => MockResponse::json(
            200,
            "application/json",
            json!({"access_token": format!("at-{p}"), "expires_in": 3600, "token_type": "Bearer"}),
        ),
        None => MockResponse::json(400, "application/json", json!({"error": "invalid_grant"})),
    }
}

/// A success answer to a request of principal `p` about entity `id`.
type Answer = fn(&MockRequest, &str, char) -> Value;

fn forbidden() -> MockResponse {
    MockResponse::json(
        403,
        "application/json",
        json!({"error": {"code": 403, "message": "The caller does not have permission"}}),
    )
}

async fn fake(access: Access, ids: Vec<String>, ok: Answer) -> MockServer {
    fake_with_quota(access, ids, ok, Arc::new(AtomicBool::new(false)), google_quota).await
}

/// [`fake`], answering every call but the token's with `quota()` while
/// `spent` is set.
async fn fake_with_quota(
    access: Access,
    ids: Vec<String>,
    ok: Answer,
    spent: Arc<AtomicBool>,
    quota: fn() -> MockResponse,
) -> MockServer {
    MockServer::start(move |request| {
        if request.target.starts_with("/token") {
            return token_answer(request);
        }
        if spent.load(Ordering::SeqCst) {
            return quota();
        }
        let text = format!(
            "{} {}",
            percent_decoded(&request.target),
            String::from_utf8_lossy(&request.body)
        );
        let id = ids.iter().find(|id| text.contains(id.as_str()));
        match (principal_of_request(request), id) {
            (Some(p), Some(id)) if access.may(p, id) => {
                MockResponse::json(200, "application/json", ok(request, id, p))
            }
            _ => forbidden(),
        }
    })
    .await
}

// ---- The scenario -----------------------------------------------------------

struct Case {
    /// The settings of credential `cred` reading `ids` (raw ids, as the
    /// settings take them).
    env: fn(&str, &Path, &str, &[&str]) -> HashMap<String, String>,
    /// Three raw ids; the third is the one added.
    ids: [&'static str; 3],
    /// The table an entity's rows are stored in, by its entity id.
    table: fn(&str) -> &'static str,
    ok: Answer,
    /// One entity per connection (a property, a site).
    single: bool,
}

/// The raw id `entity` (an [`ApiSource::entities`] id) is of.
fn raw_of<'a>(case: &'a Case, entity: &str) -> &'a str {
    case.ids
        .iter()
        .find(|id| entity.contains(*id))
        .copied()
        .unwrap_or_else(|| panic!("no raw id in {entity}"))
}

/// The entity id of raw id `raw` in `driver`'s entities.
fn entity_of<S: ApiSource>(driver: &ApiDriver<S>, raw: &str) -> String {
    driver
        .source()
        .entities()
        .into_iter()
        .find(|e| e.contains(raw))
        .unwrap_or_else(|| panic!("no entity for {raw}"))
}

/// `n` rows of `entity`, every column `raw` (cast to its type, so a date
/// or number column of a non-numeric id is null).
async fn seed<S: ApiSource>(case: &Case, driver: &ApiDriver<S>, raw: &str, n: usize) {
    let entity = entity_of(driver, raw);
    let table = (case.table)(&entity);
    let columns = driver.source().columns(table);
    let rows = (0..n)
        .map(|_| columns.iter().map(|_| Value::String(raw.to_string())).collect())
        .collect();
    driver
        .entity_store(&entity)
        .write(table, &columns, rows)
        .await
        .unwrap();
}

async fn count<S: ApiSource>(driver: &ApiDriver<S>, sql: &str) -> std::result::Result<i64, String> {
    let result = driver
        .query(sql, &[], &QueryOptions::default())
        .await
        .map_err(|e| e.to_string())?;
    let v = &result.rows[0][0];
    Ok(v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or_else(|| panic!("not a count: {v:?}")))
}

/// Rows visible in the tables of `raws`' entities.
async fn visible<S: ApiSource>(case: &Case, driver: &ApiDriver<S>, raws: &[&str]) -> i64 {
    let schema = driver.source().schema();
    let mut tables: Vec<&str> = raws
        .iter()
        .map(|raw| (case.table)(&entity_of(driver, raw)))
        .collect();
    tables.sort();
    tables.dedup();
    let mut total = 0;
    for table in tables {
        total += count(driver, &format!("SELECT count(*) FROM {schema}.{table}"))
            .await
            .unwrap();
    }
    total
}

/// `driver`'s DuckDB refuses to read `raw`'s file of another driver.
async fn unreadable<S: ApiSource>(case: &Case, driver: &ApiDriver<S>, file: &Path) {
    assert!(file.is_file(), "{}", file.display());
    let sql = format!("SELECT count(*) FROM read_parquet('{}')", file.display());
    let err = count(driver, &sql).await.expect_err(&sql);
    assert!(
        err.contains("Permission") || err.contains("disabled"),
        "{sql}: {err}"
    );
    let _ = case;
}

fn file_of<S: ApiSource>(case: &Case, driver: &ApiDriver<S>, raw: &str) -> PathBuf {
    let entity = entity_of(driver, raw);
    driver.entity_store(&entity).parquet((case.table)(&entity))
}

fn assert_no_secret(text: &str) {
    for cred in ["A1", "A2", "B1"] {
        for kind in ["tok", "key", "rt"] {
            assert!(!text.contains(&secret(kind, cred)), "a secret in: {text}");
        }
    }
    assert!(!text.contains("PRIVATE KEY"), "a key in: {text}");
}

async fn scenario<S: ApiSource>(case: Case, make: fn(&HashMap<String, String>) -> ApiDriver<S>) {
    capture_logs();
    let [e1, e2, e3] = case.ids;
    let access = Access::default();
    access.grant('A', &case.ids);
    let server = fake(
        access.clone(),
        case.ids.iter().map(|s| s.to_string()).collect(),
        case.ok,
    )
    .await;
    let ep = server.endpoint.clone();
    let root = scratch_dir();
    let conn = |cred: &str, ids: &[&str]| make(&(case.env)(&ep, &root, cred, ids));
    // The entities each connection reads, and the rows they have.
    let both: Vec<&str> = if case.single { vec![e1] } else { vec![e1, e2] };

    // 1. A1: verified, two entities' rows stored.
    let a1 = conn("A1", &both);
    a1.verify_now().await.unwrap();
    seed(&case, &a1, e1, 2).await;
    if case.single {
        let other = conn("A1", &[e2]);
        other.verify_now().await.unwrap();
        seed(&case, &other, e2, 3).await;
        assert_eq!(visible(&case, &other, &[e2]).await, 3);
        assert_eq!(visible(&case, &a1, &[e1]).await, 2);
    } else {
        seed(&case, &a1, e2, 3).await;
        assert_eq!(visible(&case, &a1, &both).await, 5);
    }
    let file1 = file_of(&case, &a1, e1);
    let file2 = {
        let second = [e2];
        let d = conn("A1", if case.single { &second[..] } else { &both[..] });
        file_of(&case, &d, e2)
    };

    // 2. Rotated: hidden until a live check, then the same history.
    access.revoke('A');
    let a2 = conn("A2", &both);
    assert_eq!(visible(&case, &a2, &both).await, 0, "a rotated credential sees rows before its check");
    unreadable(&case, &a2, &file1).await;
    let asked = server.requests().len();
    a2.health_check().await.unwrap();
    assert_eq!(server.requests().len(), asked, "the health check asked the platform");
    access.grant('A', &case.ids);
    a2.verify_now().await.unwrap();
    assert!(server.requests().len() > asked, "no live check");
    let expected = if case.single { 2 } else { 5 };
    assert_eq!(visible(&case, &a2, &both).await, expected);
    // A new driver of the same settings needs no check again.
    let asked = server.requests().len();
    let again = conn("A2", &both);
    assert_eq!(visible(&case, &again, &both).await, expected);
    assert_eq!(server.requests().len(), asked);

    // 3. Another principal, granted nothing: never visible.
    let b1 = conn("B1", &both);
    let err = b1.verify_now().await.expect_err("B1 was verified").to_string();
    assert_no_secret(&err);
    assert_eq!(visible(&case, &b1, &both).await, 0);
    unreadable(&case, &b1, &file1).await;
    unreadable(&case, &b1, &file2).await;
    // Also after a refresh attempt and with a new driver.
    let _ = b1.refresh_now().await;
    assert_eq!(visible(&case, &b1, &both).await, 0);
    let b1 = conn("B1", &both);
    assert_eq!(visible(&case, &b1, &both).await, 0);
    let entity1 = entity_of(&b1, e1);
    let said = logs_mentioning(&entity1);
    assert!(
        said.iter().any(|l| l.starts_with("WARN") && l.contains("hidden")),
        "nothing logged about {entity1}: {:?}",
        all_logs()
    );
    for line in &said {
        assert_no_secret(line);
    }
    if let Some(e) = b1.last_refresh_error() {
        assert_no_secret(&e);
    }

    if case.single {
        // 4/5. Another property: its own history; back: the first's, with
        // no new check.
        let other = conn("A2", &[e2]);
        other.verify_now().await.unwrap();
        assert_eq!(visible(&case, &other, &[e2]).await, 3);
        unreadable(&case, &other, &file1).await;
        let asked = server.requests().len();
        let back = conn("A2", &[e1]);
        assert_eq!(visible(&case, &back, &[e1]).await, 2);
        assert_eq!(server.requests().len(), asked);
        unreadable(&case, &back, &file2).await;
    } else {
        // 4. Added: the others' history at once; the new one after its check.
        let three = conn("A2", &[e1, e2, e3]);
        assert_eq!(visible(&case, &three, &both).await, 5);
        three.verify_now().await.unwrap();
        seed(&case, &three, e3, 4).await;
        assert_eq!(visible(&case, &three, &[e1, e2, e3]).await, 9);
        // 5. Removed: hidden, unreadable.
        let one = conn("A2", &[e1]);
        let tables_of_e1 = visible(&case, &one, &[e1]).await;
        assert_eq!(tables_of_e1, 2, "a removed entity's rows are visible");
        unreadable(&case, &one, &file2).await;
        unreadable(&case, &one, &file_of(&case, &three, e3)).await;
    }
    for line in all_logs() {
        assert_no_secret(&line);
    }
    drop(server);
    let _ = std::fs::remove_dir_all(&root);
}

/// The layout of before: one directory per connection, every entity's
/// rows in one file per table.
async fn write_legacy<S: ApiSource>(
    case: &Case,
    driver: &ApiDriver<S>,
    counts: &[(&str, usize)],
) -> TableStore {
    let legacy = TableStore::new(driver.connection_dir());
    let mut by_table: HashMap<&str, Vec<Vec<Value>>> = HashMap::new();
    for (raw, n) in counts {
        let table = (case.table)(&entity_of(driver, raw));
        let columns = driver.source().columns(table);
        for _ in 0..*n {
            by_table
                .entry(table)
                .or_default()
                .push(columns.iter().map(|_| Value::String(raw.to_string())).collect());
        }
    }
    for (table, rows) in by_table {
        legacy
            .write(table, &driver.source().columns(table), rows)
            .await
            .unwrap();
    }
    legacy
}

/// A cache of the layout of before is taken over per entity when its
/// credential passes the check, once, and kept; one whose credential fails
/// is not read.
async fn adoption<S: ApiSource>(case: Case, make: fn(&HashMap<String, String>) -> ApiDriver<S>) {
    capture_logs();
    let [e1, e2, _] = case.ids;
    let access = Access::default();
    access.grant('A', &case.ids);
    let server = fake(
        access.clone(),
        case.ids.iter().map(|s| s.to_string()).collect(),
        case.ok,
    )
    .await;
    let ep = server.endpoint.clone();
    let root = scratch_dir();
    let conn = |cred: &str, ids: &[&str]| make(&(case.env)(&ep, &root, cred, ids));
    let both: Vec<&str> = if case.single { vec![e1] } else { vec![e1, e2] };

    let counts: Vec<(&str, usize)> = if case.single {
        vec![(e1, 2)]
    } else {
        vec![(e1, 2), (e2, 3)]
    };
    let expected: i64 = counts.iter().map(|(_, n)| *n as i64).sum();

    let a1 = conn("A1", &both);
    let legacy = write_legacy(&case, &a1, &counts).await;
    access.revoke('A');
    assert_eq!(visible(&case, &a1, &both).await, 0, "rows visible before the check");
    for raw in &both {
        let table = (case.table)(&entity_of(&a1, raw));
        unreadable(&case, &a1, &legacy.parquet(table)).await;
    }
    access.grant('A', &case.ids);
    a1.verify_now().await.unwrap();
    assert_eq!(visible(&case, &a1, &both).await, expected);
    // Kept, and taken over once only.
    assert!(legacy.dir().is_dir(), "the old cache was removed");
    a1.verify_now().await.unwrap();
    let a1 = conn("A1", &both);
    a1.verify_now().await.unwrap();
    assert_eq!(visible(&case, &a1, &both).await, expected);

    // B1's old cache, its credential refused: not taken over, kept.
    let b1 = conn("B1", &both);
    let b_counts: Vec<(&str, usize)> = counts.iter().map(|(raw, _)| (*raw, 7)).collect();
    let b_legacy = write_legacy(&case, &b1, &b_counts).await;
    assert!(b1.verify_now().await.is_err());
    assert_eq!(visible(&case, &b1, &both).await, 0);
    for raw in &both {
        let table = (case.table)(&entity_of(&b1, raw));
        assert!(b_legacy.has(table));
        unreadable(&case, &b1, &b_legacy.parquet(table)).await;
    }
    // And A, which may read them, does not get B's rows.
    let a2 = conn("A2", &both);
    a2.verify_now().await.unwrap();
    assert_eq!(visible(&case, &a2, &both).await, expected);
    drop(server);
    let _ = std::fs::remove_dir_all(&root);
}

/// A credential the platform stops accepting is refused at the next
/// refresh (its fetch fails, its check is refused) and sees nothing from
/// then on, whatever other connections keep fetching into the entity.
async fn revocation<S: ApiSource>(case: Case, make: fn(&HashMap<String, String>) -> ApiDriver<S>) {
    capture_logs();
    let [e1, _, _] = case.ids;
    let access = Access::default();
    access.grant('A', &case.ids);
    let server = fake(
        access.clone(),
        case.ids.iter().map(|s| s.to_string()).collect(),
        case.ok,
    )
    .await;
    let ep = server.endpoint.clone();
    let root = scratch_dir();
    let conn = |cred: &str| make(&(case.env)(&ep, &root, cred, &[e1]));

    let again = conn("A1");
    again.verify_now().await.unwrap();
    seed(&case, &again, e1, 2).await;
    assert_eq!(visible(&case, &again, &[e1]).await, 2);
    let file = file_of(&case, &again, e1);
    let entity = entity_of(&again, e1);

    // Access taken away at the platform: the next refresh hides the rows.
    access.revoke('A');
    assert!(again.refresh_now().await.is_err());
    assert_eq!(visible(&case, &again, &[e1]).await, 0, "a refused credential still sees rows");
    unreadable(&case, &again, &file).await;
    let later = conn("A1");
    assert_eq!(visible(&case, &later, &[e1]).await, 0);
    unreadable(&case, &later, &file).await;
    assert!(
        logs_mentioning(&entity)
            .iter()
            .any(|l| l.starts_with("WARN") && l.contains("refused")),
        "the refusal is not logged: {:?}",
        logs_mentioning(&entity)
    );
    for line in all_logs() {
        assert_no_secret(&line);
    }
    drop(server);
    let _ = std::fs::remove_dir_all(&root);
}

/// One connection of credential A1 reading `case`'s first entity, its
/// check made and 2 rows stored; the fake answers `quota()` while `spent`
/// is set. Its check is then made `aged` older.
struct Aged<S: ApiSource> {
    server: MockServer,
    access: Access,
    spent: Arc<AtomicBool>,
    root: PathBuf,
    file: PathBuf,
    entity: String,
    make: fn(&HashMap<String, String>) -> ApiDriver<S>,
    env: fn(&str, &Path, &str, &[&str]) -> HashMap<String, String>,
    raw: &'static str,
}

impl<S: ApiSource> Aged<S> {
    async fn new(
        case: &Case,
        make: fn(&HashMap<String, String>) -> ApiDriver<S>,
        quota: fn() -> MockResponse,
        aged: Duration,
    ) -> Self {
        capture_logs();
        let [e1, _, _] = case.ids;
        let access = Access::default();
        access.grant('A', &case.ids);
        let spent = Arc::new(AtomicBool::new(false));
        let server = fake_with_quota(
            access.clone(),
            case.ids.iter().map(|s| s.to_string()).collect(),
            case.ok,
            spent.clone(),
            quota,
        )
        .await;
        let root = scratch_dir();
        let a1 = make(&(case.env)(&server.endpoint, &root, "A1", &[e1]));
        a1.verify_now().await.unwrap();
        seed(case, &a1, e1, 2).await;
        assert_eq!(visible(case, &a1, &[e1]).await, 2);
        let file = file_of(case, &a1, e1);
        let entity = entity_of(&a1, e1);
        let cache_root = a1.connection_dir().parent().unwrap().to_path_buf();
        gate::age_checks(&cache_root, &a1.entity_dir(&entity), aged);
        Self {
            server,
            access,
            spent,
            root,
            file,
            entity,
            make,
            env: case.env,
            raw: e1,
        }
    }

    /// A new connection of A1 (nothing of the first one's memory).
    fn conn(&self) -> ApiDriver<S> {
        (self.make)(&(self.env)(&self.server.endpoint, &self.root, "A1", &[self.raw]))
    }
}

impl<S: ApiSource> Drop for Aged<S> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A check older than [`gate::VERIFIED_TTL`] is made again, in the
/// background of the queries: until then, and while the platform cannot
/// answer it (a spent quota, a rate limit), the rows stay visible.
async fn expired_limited<S: ApiSource>(
    case: Case,
    make: fn(&HashMap<String, String>) -> ApiDriver<S>,
    quota: fn() -> MockResponse,
) {
    let aged = Aged::new(&case, make, quota, gate::VERIFIED_TTL + Duration::from_secs(3600)).await;
    aged.spent.store(true, Ordering::SeqCst);
    let again = aged.conn();
    assert_eq!(
        visible(&case, &again, &[aged.raw]).await,
        2,
        "an expired check hid the rows before it was made again"
    );
    let asked = aged.server.requests().len();
    assert!(again.verify_now().await.is_err(), "the quota answer was not a failure");
    assert!(aged.server.requests().len() > asked, "no new live check");
    assert_eq!(visible(&case, &again, &[aged.raw]).await, 2, "a rate-limited re-check hid the rows");
    let raw = format!("SELECT count(*) FROM read_parquet('{}')", aged.file.display());
    assert_eq!(count(&again, &raw).await.unwrap(), 2);
    assert_eq!(visible(&case, &aged.conn(), &[aged.raw]).await, 2);
    // Answered: checked again, no new check until it expires. (A check
    // names its entity; a connector that finds entities through the API,
    // such as Pinterest's user account, may still ask for those.)
    aged.spent.store(false, Ordering::SeqCst);
    again.verify_now().await.unwrap();
    let checks = || {
        aged.server
            .requests()
            .iter()
            .filter(|r| {
                let text = format!(
                    "{} {}",
                    percent_decoded(&r.target),
                    String::from_utf8_lossy(&r.body)
                );
                case.ids.iter().any(|id| text.contains(id))
            })
            .count()
    };
    let asked = checks();
    aged.conn().verify_now().await.unwrap();
    assert_eq!(checks(), asked, "a fresh check was made again");
    assert_eq!(visible(&case, &again, &[aged.raw]).await, 2);
}

/// An expired check made again and refused: hidden at once.
async fn expired_refused<S: ApiSource>(
    case: Case,
    make: fn(&HashMap<String, String>) -> ApiDriver<S>,
    quota: fn() -> MockResponse,
) {
    let aged = Aged::new(&case, make, quota, gate::VERIFIED_TTL + Duration::from_secs(3600)).await;
    aged.access.revoke('A');
    let again = aged.conn();
    assert!(again.verify_now().await.is_err());
    assert_eq!(visible(&case, &again, &[aged.raw]).await, 0, "a refused re-check still shows rows");
    unreadable(&case, &again, &aged.file).await;
    let later = aged.conn();
    assert_eq!(visible(&case, &later, &[aged.raw]).await, 0);
    unreadable(&case, &later, &aged.file).await;
    assert!(
        logs_mentioning(&aged.entity)
            .iter()
            .any(|l| l.starts_with("WARN") && l.contains("refused")),
        "the refusal is not logged: {:?}",
        logs_mentioning(&aged.entity)
    );
    for line in all_logs() {
        assert_no_secret(&line);
    }
}

/// No check of the credential passed for [`gate::VERIFIED_GRACE`] (the
/// platform kept failing to answer it): the rows are hidden until one does.
async fn grace_runs_out<S: ApiSource>(
    case: Case,
    make: fn(&HashMap<String, String>) -> ApiDriver<S>,
    quota: fn() -> MockResponse,
) {
    let aged = Aged::new(&case, make, quota, gate::VERIFIED_GRACE + Duration::from_secs(3600)).await;
    aged.spent.store(true, Ordering::SeqCst);
    let again = aged.conn();
    assert!(again.verify_now().await.is_err());
    assert_eq!(visible(&case, &again, &[aged.raw]).await, 0, "rows shown past the grace period");
    unreadable(&case, &again, &aged.file).await;
    aged.spent.store(false, Ordering::SeqCst);
    again.verify_now().await.unwrap();
    assert_eq!(visible(&case, &again, &[aged.raw]).await, 2);
}

/// The expiry tests of a connector module (its `case`, `make` and `quota`).
macro_rules! expiry_tests {
    () => {
        mod expiry {
            use super::*;

            #[tokio::test]
            async fn expired_check_and_rate_limited_recheck_stays_visible() {
                expired_limited(case(), make, quota).await;
            }

            #[tokio::test]
            async fn expired_check_and_refused_recheck_hides() {
                expired_refused(case(), make, quota).await;
            }

            #[tokio::test]
            async fn seven_days_without_a_passing_check_hides() {
                grace_runs_out(case(), make, quota).await;
            }
        }
    };
}

/// Two connections taking over their caches of before into one shared
/// entity at once: one of them wins whole, the file is sound, no
/// temporary file is left.
async fn concurrent_adoption<S: ApiSource>(
    case: Case,
    make: fn(&HashMap<String, String>) -> ApiDriver<S>,
) {
    let [e1, _, _] = case.ids;
    let access = Access::default();
    access.grant('A', &case.ids);
    let server = fake(
        access.clone(),
        case.ids.iter().map(|s| s.to_string()).collect(),
        case.ok,
    )
    .await;
    let ep = server.endpoint.clone();
    let root = scratch_dir();
    let a1 = make(&(case.env)(&ep, &root, "A1", &[e1]));
    let a2 = make(&(case.env)(&ep, &root, "A2", &[e1]));
    write_legacy(&case, &a1, &[(e1, 2)]).await;
    write_legacy(&case, &a2, &[(e1, 5)]).await;
    let (r1, r2) = tokio::join!(a1.verify_now(), a2.verify_now());
    r1.unwrap();
    r2.unwrap();
    let n = visible(&case, &a1, &[e1]).await;
    assert!(n == 2 || n == 5, "{n} rows: not one cache whole");
    assert_eq!(visible(&case, &a2, &[e1]).await, n);
    let dir = a1.entity_dir(&entity_of(&a1, e1));
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    drop(server);
    let _ = std::fs::remove_dir_all(&root);
}

/// An empty credential fingerprint is never noted nor accepted (its hash
/// would be shared by every connection without that credential).
#[test]
fn an_empty_credential_is_never_verified() {
    let root = scratch_dir();
    let dir = gate::entity_dir(&root, "s", "scope", "e");
    assert!(gate::record_verified(&root, &dir, "").is_err());
    assert!(!gate::is_verified(&root, &dir, ""));
    gate::record_verified(&root, &dir, "abc").unwrap();
    assert!(gate::is_verified(&root, &dir, "abc"));
    gate::forget_verified(&root, &dir, "abc").unwrap();
    assert!(!gate::is_verified(&root, &dir, "abc"));
    let _ = std::fs::remove_dir_all(&root);
}

/// Google's answer to a spent quota: 403, as Google Analytics, Search
/// Console, YouTube and Google Ads may send it.
fn google_quota() -> MockResponse {
    MockResponse::json(
        403,
        "application/json",
        json!({"error": {"code": 403, "status": "RESOURCE_EXHAUSTED",
            "message": "Quota exceeded for quota metric 'Requests' and limit 'Requests per day'.",
            "errors": [{"reason": "quotaExceeded", "message": "Quota exceeded"}]}}),
    )
}

/// A spent quota or a rate limit answered with 403 while the entity was
/// being fetched, and its check answered the same: no refusal, the entity
/// stays visible (views and its files).
async fn quota_keeps_rows<S: ApiSource>(
    case: Case,
    make: fn(&HashMap<String, String>) -> ApiDriver<S>,
    quota: fn() -> MockResponse,
) {
    let [e1, _, _] = case.ids;
    let access = Access::default();
    access.grant('A', &case.ids);
    let spent = Arc::new(AtomicBool::new(false));
    let server = fake_with_quota(
        access.clone(),
        case.ids.iter().map(|s| s.to_string()).collect(),
        case.ok,
        spent.clone(),
        quota,
    )
    .await;
    let ep = server.endpoint.clone();
    let root = scratch_dir();
    let conn = || make(&(case.env)(&ep, &root, "A1", &[e1]));
    let a1 = conn();
    a1.verify_now().await.unwrap();
    seed(&case, &a1, e1, 2).await;
    assert_eq!(visible(&case, &a1, &[e1]).await, 2);
    let file = file_of(&case, &a1, e1);

    spent.store(true, Ordering::SeqCst);
    let asked = server.requests().len();
    assert!(a1.refresh_now().await.is_err(), "the quota answer was not a failure");
    assert!(server.requests().len() > asked);
    assert_eq!(visible(&case, &a1, &[e1]).await, 2, "a spent quota hid the rows");
    let raw = format!("SELECT count(*) FROM read_parquet('{}')", file.display());
    assert_eq!(count(&a1, &raw).await.unwrap(), 2);
    let later = conn();
    assert_eq!(visible(&case, &later, &[e1]).await, 2);
    spent.store(false, Ordering::SeqCst);
    drop(server);
    let _ = std::fs::remove_dir_all(&root);
}

/// `DriverConfig` of `env`.
fn driver_config(env: &HashMap<String, String>) -> crate::config::DriverConfig {
    crate::config::DriverConfig::from_env_source(env, None, false).unwrap()
}

// ---- The connectors ---------------------------------------------------------

#[cfg(feature = "ga4")]
mod ga4 {
    use super::*;

    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "ga4".to_string()),
                ("CUBEJS_DB_GA4_PROPERTY_ID", ids[0].to_string()),
                ("CUBEJS_DB_GA4_CREDENTIALS", service_account(cred, ep)),
                ("CUBEJS_DB_GA4_API_URL", ep.to_string()),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<Ga4Source> {
        let config = Ga4Config::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(Ga4Source::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["730110", "730220", "730330"],
            table: |_| "daily",
            ok: |_, _, _| json!({"rows": [], "rowCount": 0}),
            single: true,
        }
    }

    #[tokio::test]
    async fn ga4_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn ga4_adopts_the_old_cache_once() {
        adoption(case(), make).await;
    }

    #[tokio::test]
    async fn ga4_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn ga4_adoptions_of_one_entity_do_not_race() {
        concurrent_adoption(case(), make).await;
    }

    /// A model's SQL reads the entities' directories (the views), and may
    /// write nowhere: not into a file another connection is served from,
    /// not into a new file there, not by a statement run ahead of a SELECT.
    /// Cube's own SELECT / WITH queries, with parameters and streamed,
    /// still answer.
    #[tokio::test]
    async fn a_model_cannot_write_into_an_entity_dir() {
        use futures::StreamExt;
        let case = case();
        let [e1, _, _] = case.ids;
        let access = Access::default();
        access.grant('A', &case.ids);
        let server = fake(access.clone(), case.ids.iter().map(|s| s.to_string()).collect(), case.ok).await;
        let root = scratch_dir();
        let a1 = make(&(case.env)(&server.endpoint, &root, "A1", &[e1]));
        a1.verify_now().await.unwrap();
        seed(&case, &a1, e1, 2).await;
        let file = file_of(&case, &a1, e1);
        let dir = file.parent().unwrap().to_path_buf();
        let before = std::fs::read(&file).unwrap();
        let f = file.display();
        let d = dir.display();
        let writes = [
            format!("COPY (SELECT 1 AS x) TO '{f}' (FORMAT parquet)"),
            format!("COPY (SELECT 1 AS x) TO '{d}/other.parquet' (FORMAT parquet)"),
            format!("COPY (SELECT 1 AS x) TO '{f}' (FORMAT parquet); SELECT 1"),
            format!("SELECT 1; COPY (SELECT 1 AS x) TO '{f}' (FORMAT parquet)"),
            format!("EXPORT DATABASE '{d}/exported'"),
            format!("EXPLAIN ANALYZE COPY (SELECT 1 AS x) TO '{f}' (FORMAT parquet)"),
            "CREATE TABLE t AS SELECT 1 AS x".to_string(),
        ];
        for sql in &writes {
            let queried = a1.query(sql, &[], &QueryOptions::default()).await;
            assert!(queried.is_err(), "ran: {sql}");
            let streamed = a1.stream(sql, &[], &StreamOptions::default()).await;
            assert!(streamed.is_err(), "streamed: {sql}");
        }
        assert_eq!(std::fs::read(&file).unwrap(), before, "the entity's file was written");
        assert!(!dir.join("other.parquet").exists());
        assert!(!dir.join("exported").exists());
        assert_eq!(visible(&case, &a1, &[e1]).await, 2);

        // Cube's queries.
        let with = "WITH t AS (SELECT * FROM ga4.daily) SELECT count(*) FROM t WHERE 1 = ?";
        let n = a1.query(with, &[json!(1)], &QueryOptions::default()).await.unwrap();
        assert_eq!(n.rows[0][0].as_i64().or_else(|| n.rows[0][0].as_str().and_then(|s| s.parse().ok())), Some(2));
        let mut rows = a1
            .stream("SELECT * FROM ga4.daily ORDER BY 1", &[], &StreamOptions::default())
            .await
            .unwrap()
            .rows;
        let mut seen = 0;
        while let Some(row) = rows.next().await {
            row.unwrap();
            seen += 1;
        }
        assert_eq!(seen, 2);
        drop(server);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Rows taken over from the cache of before keep its age: a cache older
    /// than the refresh TTL is fetched at the first refresh, not a full TTL
    /// after the migration.
    #[tokio::test]
    async fn adopted_rows_keep_the_age_of_the_old_cache() {
        let case = case();
        let [e1, _, _] = case.ids;
        let access = Access::default();
        access.grant('A', &case.ids);
        let server = fake(access.clone(), case.ids.iter().map(|s| s.to_string()).collect(), case.ok).await;
        let root = scratch_dir();
        let a1 = make(&(case.env)(&server.endpoint, &root, "A1", &[e1]));
        let legacy = write_legacy(&case, &a1, &[(e1, 2)]).await;
        let old = std::time::SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
        std::fs::File::options()
            .write(true)
            .open(legacy.parquet("daily"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        a1.verify_now().await.unwrap();
        // (Before any query: a query starts the refresh that is due.)
        let adopted = std::fs::metadata(file_of(&case, &a1, e1)).unwrap().modified().unwrap();
        let off = adopted
            .duration_since(old)
            .unwrap_or_else(|e| e.duration());
        assert!(off < Duration::from_secs(2), "the adopted file looks {off:?} newer than its cache");
        assert!(a1.layout().due(), "an old cache taken over is not due a refresh");
        assert_eq!(visible(&case, &a1, &[e1]).await, 2);
        drop(server);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn ga4_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        google_quota()
    }

    expiry_tests!();
}

#[cfg(feature = "searchconsole")]
mod searchconsole {
    use super::*;

    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "searchconsole".to_string()),
                ("CUBEJS_DB_SEARCHCONSOLE_SITE_URL", format!("sc-domain:{}.example.com", ids[0])),
                ("CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS", service_account(cred, ep)),
                ("CUBEJS_DB_SEARCHCONSOLE_API_URL", ep.to_string()),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<SearchConsoleSource> {
        let config = SearchConsoleConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(SearchConsoleSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["site-73011", "site-73022", "site-73033"],
            table: |_| "daily",
            ok: |_, _, _| json!({"rows": []}),
            single: true,
        }
    }

    #[tokio::test]
    async fn searchconsole_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn searchconsole_adopts_the_old_cache_once() {
        adoption(case(), make).await;
    }

    #[tokio::test]
    async fn searchconsole_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn searchconsole_adoptions_of_one_entity_do_not_race() {
        concurrent_adoption(case(), make).await;
    }

    #[tokio::test]
    async fn searchconsole_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        google_quota()
    }

    expiry_tests!();
}

#[cfg(feature = "youtube")]
mod youtube {
    use super::*;

    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "youtube".to_string()),
                ("CUBEJS_DB_YOUTUBE_API_KEY", secret("key", cred)),
                ("CUBEJS_DB_YOUTUBE_CHANNEL_IDS", ids.join(",")),
                ("CUBEJS_DB_YOUTUBE_API_URL", ep.to_string()),
                ("CUBEJS_DB_YOUTUBE_ANALYTICS_URL", ep.to_string()),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<YoutubeSource> {
        let config = YoutubeConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(YoutubeSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: [
                "UCaaaaaaaaaaaaaaaaaa73011",
                "UCbbbbbbbbbbbbbbbbbb73022",
                "UCcccccccccccccccccc73033",
            ],
            table: |_| "videos",
            ok: |_, id, _| json!({"items": [{"id": id}]}),
            single: false,
        }
    }

    #[tokio::test]
    async fn youtube_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn youtube_adopts_the_old_cache_once() {
        adoption(case(), make).await;
    }

    #[tokio::test]
    async fn youtube_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn youtube_adoptions_of_one_entity_do_not_race() {
        concurrent_adoption(case(), make).await;
    }

    #[tokio::test]
    async fn youtube_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        MockResponse::json(
            403,
            "application/json",
            json!({"error": {"code": 403, "message": "The request cannot be completed because you have exceeded your quota.",
                "errors": [{"domain": "youtube.quota", "reason": "quotaExceeded"}]}}),
        )
    }

    expiry_tests!();

    /// The Analytics tables (the owner's data) are an entity of their own:
    /// shown only to an OAuth token shown to read that channel's
    /// Analytics, whatever API key reads its public data.
    #[tokio::test]
    async fn youtube_analytics_only_for_a_token_that_reads_them() {
        capture_logs();
        let channel = case().ids[0];
        let access = Access::default();
        access.grant('A', &[channel]);
        let server = fake(access.clone(), vec![channel.to_string()], case().ok).await;
        let ep = server.endpoint.clone();
        let root = scratch_dir();
        let conn = |key: &str, rt: &str| {
            let mut env = env(&ep, &root, key, &[channel]);
            env.insert("CUBEJS_DB_YOUTUBE_CLIENT_ID".into(), "client".into());
            env.insert("CUBEJS_DB_YOUTUBE_CLIENT_SECRET".into(), "client-secret-0123".into());
            env.insert("CUBEJS_DB_YOUTUBE_REFRESH_TOKEN".into(), secret("rt", rt));
            env.insert("CUBEJS_DB_GOOGLE_TOKEN_URL".into(), format!("{ep}/token"));
            make(&env)
        };
        let analytics = format!("analytics:{channel}");
        let daily = "SELECT count(*) FROM youtube.channel_daily";

        // The owner: its Analytics found and checked; rows stored.
        let owner = conn("A1", "A1");
        owner.verify_now().await.unwrap();
        assert!(owner.visible_entities().contains(&analytics), "{:?}", owner.visible_entities());
        let columns = owner.source().columns("channel_daily");
        owner
            .entity_store(&analytics)
            .write("channel_daily", &columns, vec![columns.iter().map(|_| json!("1")).collect(); 4])
            .await
            .unwrap();
        assert_eq!(count(&owner, daily).await.unwrap(), 4);
        let file = owner.entity_store(&analytics).parquet("channel_daily");

        // The same key, another account's token: the public data, never
        // the Analytics.
        let other = conn("A1", "B1");
        assert!(other.verify_now().await.is_err());
        assert_eq!(other.visible_entities(), vec![format!("channel:{channel}")]);
        assert_eq!(count(&other, daily).await.unwrap(), 0);
        unreadable(&case(), &other, &file).await;

        // The owner's rotated token: the same history after its check.
        access.revoke('A');
        let rotated = conn("A1", "A2");
        assert_eq!(count(&rotated, daily).await.unwrap(), 0);
        access.grant('A', &[channel]);
        rotated.verify_now().await.unwrap();
        assert_eq!(count(&rotated, daily).await.unwrap(), 4);
        for line in all_logs() {
            assert_no_secret(&line);
        }
        drop(server);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(feature = "meta")]
mod meta {
    use super::*;

    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "meta".to_string()),
                ("CUBEJS_DB_META_ACCESS_TOKEN", secret("tok", cred)),
                ("CUBEJS_DB_META_PAGE_IDS", ids.join(",")),
                ("CUBEJS_DB_META_API_URL", ep.to_string()),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<MetaSource> {
        let config = MetaConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(MetaSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["73011", "73022", "73033"],
            table: |_| "page_daily",
            // The page, with its own token (of the same principal).
            ok: |_, id, p| json!({"id": id, "name": "Page", "access_token": format!("tok-{p}-page")}),
            single: false,
        }
    }

    #[tokio::test]
    async fn meta_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn meta_adopts_the_old_cache_once() {
        adoption(case(), make).await;
    }

    #[tokio::test]
    async fn meta_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn meta_adoptions_of_one_entity_do_not_race() {
        concurrent_adoption(case(), make).await;
    }

    #[tokio::test]
    async fn meta_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        MockResponse::json(
            403,
            "application/json",
            json!({"error": {"message": "(#4) Application request limit reached", "code": 4}}),
        )
    }

    expiry_tests!();
}

#[cfg(feature = "metaads")]
mod metaads {
    use super::*;

    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "metaads".to_string()),
                ("CUBEJS_DB_METAADS_ACCESS_TOKEN", secret("tok", cred)),
                ("CUBEJS_DB_METAADS_ACCOUNT_IDS", ids.join(",")),
                ("CUBEJS_DB_METAADS_API_URL", ep.to_string()),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<MetaAdsSource> {
        let config = MetaAdsConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(MetaAdsSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["act_73011", "act_73022", "act_73033"],
            table: |_| "campaigns",
            ok: |_, id, _| {
                json!({"id": id, "account_id": id.trim_start_matches("act_"), "name": "A", "currency": "EUR"})
            },
            single: false,
        }
    }

    #[tokio::test]
    async fn metaads_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn metaads_adopts_the_old_cache_once() {
        adoption(case(), make).await;
    }

    #[tokio::test]
    async fn metaads_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn metaads_adoptions_of_one_entity_do_not_race() {
        concurrent_adoption(case(), make).await;
    }

    #[tokio::test]
    async fn metaads_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        MockResponse::json(
            403,
            "application/json",
            json!({"error": {"message": "(#17) User request limit reached", "code": 17,
                "error_subcode": 2446079}}),
        )
    }

    expiry_tests!();
}

#[cfg(feature = "googleads")]
mod googleads {
    use super::*;

    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "googleads".to_string()),
                ("CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN", "devtoken-0123456789".to_string()),
                ("CUBEJS_DB_GOOGLEADS_CLIENT_ID", "client.apps.googleusercontent.com".to_string()),
                ("CUBEJS_DB_GOOGLEADS_CLIENT_SECRET", "client-secret-0123".to_string()),
                ("CUBEJS_DB_GOOGLEADS_REFRESH_TOKEN", secret("rt", cred)),
                ("CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS", ids.join(",")),
                ("CUBEJS_DB_GOOGLEADS_API_URL", ep.to_string()),
                ("CUBEJS_DB_GOOGLE_TOKEN_URL", format!("{ep}/token")),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<GoogleAdsSource> {
        let config = GoogleAdsConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(GoogleAdsSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["7301173011", "7302273022", "7303373033"],
            table: |_| "campaigns",
            ok: |_, id, _| json!([{"results": [{"customer": {"id": id}}]}]),
            single: false,
        }
    }

    #[tokio::test]
    async fn googleads_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn googleads_adopts_the_old_cache_once() {
        adoption(case(), make).await;
    }

    #[tokio::test]
    async fn googleads_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn googleads_adoptions_of_one_entity_do_not_race() {
        concurrent_adoption(case(), make).await;
    }

    #[tokio::test]
    async fn googleads_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        google_quota()
    }

    expiry_tests!();
}

#[cfg(feature = "linkedin")]
mod linkedin {
    use super::*;

    /// 73022 is an ad account; the others organizations.
    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        let orgs: Vec<&str> = ids.iter().copied().filter(|i| *i != "73022").collect();
        let accounts: Vec<&str> = ids.iter().copied().filter(|i| *i == "73022").collect();
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "linkedin".to_string()),
                ("CUBEJS_DB_LINKEDIN_ACCESS_TOKEN", secret("tok", cred)),
                ("CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS", orgs.join(",")),
                ("CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS", accounts.join(",")),
                ("CUBEJS_DB_LINKEDIN_API_URL", ep.to_string()),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<LinkedInSource> {
        let config = LinkedInConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(LinkedInSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["73011", "73022", "73033"],
            table: |entity| {
                if entity.contains("73022") {
                    "ad_daily"
                } else {
                    "page_daily"
                }
            },
            ok: |_, _, _| json!({"elements": []}),
            single: false,
        }
    }

    #[tokio::test]
    async fn linkedin_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn linkedin_adopts_the_old_cache_once() {
        adoption(case(), make).await;
    }

    #[tokio::test]
    async fn linkedin_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn linkedin_adoptions_of_one_entity_do_not_race() {
        concurrent_adoption(case(), make).await;
    }

    #[tokio::test]
    async fn linkedin_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        MockResponse::json(
            429,
            "application/json",
            json!({"status": 429, "message": "Resource level throttle limit for calls to this resource is reached."}),
        )
    }

    expiry_tests!();
}

#[cfg(feature = "tiktok")]
mod tiktok {
    use super::*;

    /// 73022 is the business account; the others advertisers.
    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        let advertisers: Vec<&str> = ids.iter().copied().filter(|i| *i != "73022").collect();
        let mut pairs = vec![
            ("CUBEJS_DB_TYPE", "tiktok".to_string()),
            ("CUBEJS_DB_TIKTOK_API_URL", ep.to_string()),
        ];
        if !advertisers.is_empty() {
            pairs.push(("CUBEJS_DB_TIKTOK_ACCESS_TOKEN", secret("tok", cred)));
            pairs.push(("CUBEJS_DB_TIKTOK_ADVERTISER_IDS", advertisers.join(",")));
        }
        if ids.contains(&"73022") {
            pairs.push(("CUBEJS_DB_TIKTOK_BUSINESS_ID", "73022".to_string()));
            pairs.push(("CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN", secret("tok", cred)));
        }
        env_of(pairs, root)
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<TikTokSource> {
        let config = TikTokConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(TikTokSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["73011", "73022", "73033"],
            table: |entity| {
                if entity.contains("73022") {
                    "account_daily"
                } else {
                    "ad_daily"
                }
            },
            ok: |_, id, _| {
                json!({"code": 0, "message": "OK", "data": {
                    "list": [{"advertiser_id": id, "name": "Adv"}],
                    "username": "u", "display_name": "U", "metrics": []
                }})
            },
            single: false,
        }
    }

    #[tokio::test]
    async fn tiktok_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn tiktok_adopts_the_old_cache_once() {
        adoption(case(), make).await;
    }

    #[tokio::test]
    async fn tiktok_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn tiktok_adoptions_of_one_entity_do_not_race() {
        concurrent_adoption(case(), make).await;
    }

    #[tokio::test]
    async fn tiktok_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        MockResponse::json(
            403,
            "application/json",
            json!({"code": 51010, "message": "Too many requests. Please retry in some time."}),
        )
    }

    expiry_tests!();
}

#[cfg(feature = "gbp")]
mod gbp {
    use super::*;

    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "gbp".to_string()),
                ("CUBEJS_DB_GBP_CLIENT_ID", "client.apps.googleusercontent.com".to_string()),
                ("CUBEJS_DB_GBP_CLIENT_SECRET", "client-secret-0123".to_string()),
                ("CUBEJS_DB_GBP_REFRESH_TOKEN", secret("rt", cred)),
                ("CUBEJS_DB_GBP_LOCATION_IDS", ids.join(",")),
                ("CUBEJS_DB_GBP_API_URL", ep.to_string()),
                ("CUBEJS_DB_GOOGLE_TOKEN_URL", format!("{ep}/token")),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<GbpSource> {
        let config = GbpConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(GbpSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["73011", "73022", "73033"],
            table: |_| "location_daily",
            // Business Information's location, read with the user's token.
            ok: |_, id, _| json!({"name": format!("locations/{id}")}),
            single: false,
        }
    }

    // No adoption tests: `gbp` is new, there is no cache of before to take
    // over (`legacy_rows` is the default `None`).

    #[tokio::test]
    async fn gbp_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn gbp_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn gbp_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        google_quota()
    }

    expiry_tests!();
}

#[cfg(feature = "threads")]
mod threads {
    use super::*;

    /// One Threads user per token: the configured user id.
    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "threads".to_string()),
                ("CUBEJS_DB_THREADS_ACCESS_TOKEN", secret("tok", cred)),
                ("CUBEJS_DB_THREADS_USER_ID", ids.join(",")),
                ("CUBEJS_DB_THREADS_API_URL", ep.to_string()),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<ThreadsSource> {
        let config = ThreadsConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(ThreadsSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["73011", "73022", "73033"],
            table: |_| "user_daily",
            // `/{user-id}?fields=id`: the user the token is.
            ok: |_, id, _| json!({"id": id}),
            single: true,
        }
    }

    // No adoption tests: `threads` is new, there is no cache of before to
    // take over (`legacy_rows` is the default `None`).

    #[tokio::test]
    async fn threads_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn threads_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn threads_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        MockResponse::json(
            403,
            "application/json",
            json!({"error": {"message": "(#4) Application request limit reached", "code": 4}}),
        )
    }

    expiry_tests!();
}

#[cfg(feature = "whatsapp")]
mod whatsapp {
    use super::*;

    /// WhatsApp Business accounts (WABAs), read with one system-user token.
    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "whatsapp".to_string()),
                ("CUBEJS_DB_WHATSAPP_ACCESS_TOKEN", secret("tok", cred)),
                ("CUBEJS_DB_WHATSAPP_WABA_IDS", ids.join(",")),
                ("CUBEJS_DB_WHATSAPP_API_URL", ep.to_string()),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<WhatsAppSource> {
        let config = WhatsAppConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(WhatsAppSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["73011", "73022", "73033"],
            table: |_| "phone_numbers",
            // `/{waba-id}?fields=id`.
            ok: |_, id, _| json!({"id": id}),
            single: false,
        }
    }

    // No adoption tests: `whatsapp` is new, there is no cache of before to
    // take over (`legacy_rows` is the default `None`).

    #[tokio::test]
    async fn whatsapp_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn whatsapp_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn whatsapp_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        MockResponse::json(
            400,
            "application/json",
            json!({"error": {"message": "(#80008) There have been too many calls to this WhatsApp Business account.",
                "type": "OAuthException", "code": 80008}}),
        )
    }

    expiry_tests!();
}

#[cfg(feature = "pinterest")]
mod pinterest {
    use super::*;

    /// Ad accounts, read with one access token. The user account the
    /// token is (`/v5/user_account`, which names no id) is refused by the
    /// fake with 403, as a token without `user_accounts:read` is: it is
    /// left out, the ad accounts are read.
    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "pinterest".to_string()),
                ("CUBEJS_DB_PINTEREST_ACCESS_TOKEN", secret("tok", cred)),
                ("CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS", ids.join(",")),
                ("CUBEJS_DB_PINTEREST_API_URL", ep.to_string()),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<PinterestSource> {
        let config = PinterestConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(PinterestSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["73011", "73022", "73033"],
            table: |_| "ad_accounts",
            // `GET /v5/ad_accounts/{id}`.
            ok: |_, id, _| json!({"id": id, "name": "Account", "currency": "USD"}),
            single: false,
        }
    }

    // No adoption tests: `pinterest` is new, there is no cache of before to
    // take over (`legacy_rows` is the default `None`).

    #[tokio::test]
    async fn pinterest_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn pinterest_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn pinterest_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    fn quota() -> MockResponse {
        MockResponse::json(
            429,
            "application/json",
            json!({"code": 8, "message": "You have exceeded your rate limit. Try again later."}),
        )
    }

    expiry_tests!();
}

#[cfg(feature = "microsoftads")]
mod microsoftads {
    use super::*;

    /// Ad accounts of one customer, read with an access token from the
    /// fake's `/token` (the refresh token's principal); the developer
    /// token, customer and account go in headers, the account also in the
    /// check's body (`Campaigns/QueryByAccountId`), which is where the
    /// fake (and the fresh-check count of [`expired_limited`]) finds it.
    fn env(ep: &str, root: &Path, cred: &str, ids: &[&str]) -> HashMap<String, String> {
        env_of(
            vec![
                ("CUBEJS_DB_TYPE", "microsoftads".to_string()),
                ("CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN", "developer-token-0123".to_string()),
                ("CUBEJS_DB_MICROSOFTADS_CLIENT_ID", "client-id".to_string()),
                ("CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN", secret("rt", cred)),
                ("CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID", "251000001".to_string()),
                ("CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS", ids.join(",")),
                ("CUBEJS_DB_MICROSOFTADS_API_URL", ep.to_string()),
                ("CUBEJS_DB_MICROSOFTADS_TOKEN_URL", format!("{ep}/token")),
            ],
            root,
        )
    }

    fn make(env: &HashMap<String, String>) -> ApiDriver<MicrosoftAdsSource> {
        let config = MicrosoftAdsConfig::from_env_source(driver_config(env), env).unwrap();
        ApiDriver::idle(MicrosoftAdsSource::new(config)).unwrap()
    }

    fn case() -> Case {
        Case {
            env,
            ids: ["73011", "73022", "73033"],
            table: |_| "campaign_daily",
            // `GetCampaignsByAccountId` of the account.
            ok: |_, _, _| json!({"Campaigns": []}),
            single: false,
        }
    }

    // No adoption tests: `microsoftads` is new, there is no cache of before
    // to take over (`legacy_rows` is the default `None`).

    #[tokio::test]
    async fn microsoftads_history_survives_credential_changes() {
        scenario(case(), make).await;
    }

    #[tokio::test]
    async fn microsoftads_hides_rows_from_a_refused_credential() {
        revocation(case(), make).await;
    }

    #[tokio::test]
    async fn microsoftads_a_spent_quota_is_no_refusal() {
        quota_keeps_rows(case(), make, quota).await;
    }

    /// Code 117 (`CallRateExceeded`), in the body of a 400.
    fn quota() -> MockResponse {
        MockResponse::json(
            400,
            "application/json",
            json!({"TrackingId": "t", "Type": "AdApiFaultDetail", "Errors": [{"Code": 117,
                "Detail": null, "ErrorCode": "CallRateExceeded",
                "Message": "You have exceeded the number of calls that you are allowed to make in a minute."}]}),
        )
    }

    expiry_tests!();
}
