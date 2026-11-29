#![cfg(all(feature = "federation", feature = "sqlite"))]
//! `FederatedDriver` over a temp-file SQLite and the test Postgres.
//!
//! The tests that read Postgres run only when `CUBE_TEST_PG_URL` (or
//! `CUBEJS_TEST_PG_URL`) is set, e.g.
//! `CUBE_TEST_PG_URL=postgres://user:pass@127.0.0.1:55432/postgres?sslmode=disable`.
//! The others only need SQLite.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cubedriver::federation::{ChildFactory, FederatedDriver, DEFAULT_MAX_ROWS};
use cubedriver::{Driver, DriverConfig, DriverError, DriverFactory, QueryOptions};
use futures::FutureExt;
use serde_json::{json, Value};

fn pg_url() -> Option<String> {
    ["CUBE_TEST_PG_URL", "CUBEJS_TEST_PG_URL"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
}

macro_rules! require_pg {
    () => {
        match pg_url() {
            Some(url) => url,
            None => {
                eprintln!("CUBE_TEST_PG_URL is not set, skipping");
                return;
            }
        }
    };
}

/// A child driver as the server builds it: `db_type` set in its config.
fn child(db_type: &str, set: impl FnOnce(&mut DriverConfig)) -> Arc<dyn Driver> {
    let mut config = DriverConfig::default();
    config.data_source.db_type = Some(db_type.to_string());
    set(&mut config);
    DriverFactory::create(db_type, config).unwrap()
}

fn sqlite_child(path: &str) -> Arc<dyn Driver> {
    let path = path.to_string();
    child("sqlite", move |c| c.data_source.database = Some(path))
}

fn pg_child(url: &str) -> Arc<dyn Driver> {
    let url = url.to_string();
    child("postgres", move |c| {
        c.data_source.url = Some(url);
        c.data_source.max_pool_size = Some(2);
    })
}

/// Children made by name; counts how many were built.
fn factory(
    children: HashMap<&'static str, Arc<dyn Fn() -> Arc<dyn Driver> + Send + Sync>>,
) -> (ChildFactory, Arc<AtomicUsize>) {
    let built = Arc::new(AtomicUsize::new(0));
    let counter = built.clone();
    let f: ChildFactory = Arc::new(move |name: String| {
        let made = children.get(name.as_str()).map(|make| make());
        counter.fetch_add(1, Ordering::SeqCst);
        async move { made.ok_or_else(|| DriverError::Config(format!("no child {name}"))) }.boxed()
    });
    (f, built)
}

fn federated(sources: &[&str], children: ChildFactory, memory_mb: usize) -> FederatedDriver {
    let mut config = DriverConfig::default();
    config.data_source.db_type = Some("federated".to_string());
    FederatedDriver::new(
        config,
        sources.iter().map(|s| s.to_string()).collect(),
        children,
        memory_mb,
        DEFAULT_MAX_ROWS,
    )
}

async fn exec(driver: &dyn Driver, sql: &str) {
    driver
        .query(sql, &[], &QueryOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}

/// The SQLite file with `fibercable`.
async fn sqlite_db() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lite.db").to_string_lossy().to_string();
    let lite = sqlite_child(&path);
    exec(
        lite.as_ref(),
        "CREATE TABLE fibercable (id TEXT, manufacturer TEXT, fiber_count INTEGER, manufacturing_date TEXT)",
    )
    .await;
    exec(
        lite.as_ref(),
        "INSERT INTO fibercable VALUES \
         ('c1', 'Furukawa', 12, '2024-01-15 10:00:00'), \
         ('c2', 'Furukawa', 24, '2024-02-20 23:30:00'), \
         ('c3', 'Prysmian', 48, '2024-03-31 01:00:00'), \
         ('c4', 'Prysmian', 6, '2024-05-02 08:00:00')",
    )
    .await;
    lite.release().await.unwrap();
    (dir, path)
}

/// A Postgres schema of this test run, dropped on drop.
struct PgSchema {
    url: String,
    name: String,
}

impl PgSchema {
    async fn create(url: &str, test: &str) -> Self {
        let name = format!("fed_test_{}_{test}", std::process::id());
        let pg = pg_child(url);
        exec(
            pg.as_ref(),
            &format!("DROP SCHEMA IF EXISTS {name} CASCADE"),
        )
        .await;
        exec(pg.as_ref(), &format!("CREATE SCHEMA {name}")).await;
        exec(
            pg.as_ref(),
            &format!(
                "CREATE TABLE {name}.fiberconnection (id TEXT, insertion_loss_db DOUBLE PRECISION)"
            ),
        )
        .await;
        exec(
            pg.as_ref(),
            &format!(
                "INSERT INTO {name}.fiberconnection VALUES ('c1', 0.25), ('c2', 0.5), ('c3', 0.75)"
            ),
        )
        .await;
        pg.release().await.unwrap();
        Self {
            url: url.to_string(),
            name,
        }
    }
}

impl Drop for PgSchema {
    fn drop(&mut self) {
        let url = self.url.clone();
        let sql = format!("DROP SCHEMA IF EXISTS {} CASCADE", self.name);
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let pg = pg_child(&url);
                    let _ = pg.query(&sql, &[], &QueryOptions::default()).await;
                    let _ = pg.release().await;
                })
        })
        .join()
        .unwrap();
    }
}

fn lite_and_pg(path: &str, pg_url: &str) -> (ChildFactory, Arc<AtomicUsize>) {
    let path = path.to_string();
    let url = pg_url.to_string();
    let mut children: HashMap<&'static str, Arc<dyn Fn() -> Arc<dyn Driver> + Send + Sync>> =
        HashMap::new();
    children.insert("lite", Arc::new(move || sqlite_child(&path)));
    children.insert("pg", Arc::new(move || pg_child(&url)));
    factory(children)
}

fn lite_only(path: &str) -> ChildFactory {
    let path = path.to_string();
    let mut children: HashMap<&'static str, Arc<dyn Fn() -> Arc<dyn Driver> + Send + Sync>> =
        HashMap::new();
    children.insert("lite", Arc::new(move || sqlite_child(&path)));
    factory(children).0
}

async fn rows(driver: &FederatedDriver, sql: &str, params: &[Value]) -> Vec<Vec<Value>> {
    driver
        .query(sql, params, &QueryOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .rows
}

#[tokio::test]
async fn joins_sqlite_with_postgres() {
    let url = require_pg!();
    let (_dir, path) = sqlite_db().await;
    let schema = PgSchema::create(&url, "join").await;
    let (children, built) = lite_and_pg(&path, &url);
    let fed = federated(&["lite", "pg"], children, 64);

    let sql = format!(
        r#"SELECT c.manufacturer, count(*), sum(f.insertion_loss_db)
           FROM "lite"."main"."fibercable" c
           JOIN "pg"."{}"."fiberconnection" f ON f.id = c.id
           GROUP BY 1 ORDER BY 1"#,
        schema.name
    );
    let result = fed
        .query(&sql, &[], &QueryOptions::default())
        .await
        .unwrap();
    assert_eq!(
        result.rows,
        vec![
            vec![json!("Furukawa"), json!("2"), json!(0.75)],
            vec![json!("Prysmian"), json!("1"), json!(0.75)],
        ]
    );
    assert_eq!(result.columns.len(), 3);

    // The children are built once per connection.
    fed.query(&sql, &[], &QueryOptions::default())
        .await
        .unwrap();
    assert_eq!(built.load(Ordering::SeqCst), 2);

    // The union of the sources' schemas, keyed "<conn>.<schema>".
    let structure = fed.tables_schema().await.unwrap();
    assert!(structure["lite.main"].contains_key("fibercable"));
    let pg_key = format!("pg.{}", schema.name);
    assert_eq!(
        structure[&pg_key]["fiberconnection"]
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["id", "insertion_loss_db"]
    );

    // An uncast text parameter against a Postgres double, pushed down.
    let sql = format!(
        r#"SELECT f.id FROM "pg"."{}"."fiberconnection" f WHERE f.insertion_loss_db > $1 ORDER BY 1"#,
        schema.name
    );
    assert_eq!(
        rows(&fed, &sql, &[json!("0.3")]).await,
        vec![vec![json!("c2")], vec![json!("c3")]]
    );

    fed.test_connection().await.unwrap();
    assert!(fed.read_only());
    // As the Postgres driver quotes.
    assert_eq!(fed.quote_identifier("Orders"), "\"Orders\"");
    fed.release().await.unwrap();
}

/// The SQL the planner emits for a granular time dimension in a time zone
/// (`date_trunc('<g>', (x::timestamptz AT TIME ZONE '<tz>'))`, a date range
/// bound as `$n::timestamptz` text parameters in UTC).
#[tokio::test]
async fn time_granularities_run() {
    let (_dir, path) = sqlite_db().await;
    let fed = federated(&["lite"], lite_only(&path), 64);
    // Q1 2024 in America/Sao_Paulo (UTC-3), as the planner binds it.
    let range = [
        json!("2024-01-01T03:00:00.000"),
        json!("2024-04-01T02:59:59.999"),
    ];
    let expected = [
        (
            "day",
            vec!["2024-01-15", "2024-02-20", "2024-03-30"],
            vec!["1", "1", "1"],
        ),
        (
            "week",
            vec!["2024-01-15", "2024-02-19", "2024-03-25"],
            vec!["1", "1", "1"],
        ),
        (
            "month",
            vec!["2024-01-01", "2024-02-01", "2024-03-01"],
            vec!["1", "1", "1"],
        ),
        ("quarter", vec!["2024-01-01"], vec!["3"]),
        ("year", vec!["2024-01-01"], vec!["3"]),
    ];
    for (g, days, counts) in expected {
        let sql = format!(
            r#"SELECT date_trunc('{g}', ("c".manufacturing_date::timestamptz AT TIME ZONE 'America/Sao_Paulo')) "c__manufacturing_date_{g}", count("c".id) "c__count"
FROM "lite"."main"."fibercable" AS "c"
WHERE ("c".manufacturing_date >= $1::timestamptz AND "c".manufacturing_date <= $2::timestamptz)
GROUP BY 1
ORDER BY  1  ASC"#
        );
        let want: Vec<Vec<Value>> = days
            .iter()
            .zip(&counts)
            .map(|(d, n)| vec![json!(format!("{d}T00:00:00.000")), json!(n)])
            .collect();
        assert_eq!(rows(&fed, &sql, &range).await, want, "{g}");

        // Without a time zone, on a plain timestamp cast.
        let sql = format!(
            r#"SELECT date_trunc('{g}', CAST(c.manufacturing_date AS TIMESTAMP)), count(*)
               FROM "lite"."main"."fibercable" c
               WHERE CAST(c.manufacturing_date AS TIMESTAMP) >= $1::timestamptz
               GROUP BY 1 ORDER BY 1"#
        );
        let got = rows(&fed, &sql, &[json!("2024-03-01T00:00:00.000")]).await;
        assert!(!got.is_empty(), "{g}");
    }
    let sql = r#"SELECT date_trunc('day', CAST(c.manufacturing_date AS TIMESTAMP)) d
                 FROM "lite"."main"."fibercable" c
                 WHERE CAST(c.manufacturing_date AS TIMESTAMP) >= $1::timestamptz ORDER BY 1"#;
    assert_eq!(
        rows(&fed, sql, &[json!("2024-03-01T00:00:00.000")]).await,
        vec![
            vec![json!("2024-03-31T00:00:00.000")],
            vec![json!("2024-05-02T00:00:00.000")]
        ]
    );
}

#[tokio::test]
async fn a_down_source_names_itself_and_does_not_hang() {
    let (_dir, path) = sqlite_db().await;
    let lite_path = path.clone();
    let mut children: HashMap<&'static str, Arc<dyn Fn() -> Arc<dyn Driver> + Send + Sync>> =
        HashMap::new();
    children.insert("lite", Arc::new(move || sqlite_child(&lite_path)));
    children.insert(
        "pg",
        Arc::new(|| pg_child("postgres://nobody:nothing@127.0.0.1:1/none?sslmode=disable")),
    );
    let fed = federated(&["lite", "pg"], factory(children).0, 64);

    let sql = r#"SELECT c.manufacturer, count(*) FROM "lite"."main"."fibercable" c
                 JOIN "pg"."fed_test"."fiberconnection" f ON f.id = c.id GROUP BY 1"#;
    let err = tokio::time::timeout(
        Duration::from_secs(30),
        fed.query(sql, &[], &QueryOptions::default()),
    )
    .await
    .expect("a down source must not hang")
    .unwrap_err()
    .to_string();
    assert!(
        err.starts_with("Federação: a conexão pg falhou ao ler"),
        "{err}"
    );

    let err = fed.test_connection().await.unwrap_err().to_string();
    assert!(err.starts_with("Federação: a conexão pg falhou"), "{err}");

    assert_eq!(
        rows(
            &fed,
            r#"SELECT count(*) FROM "lite"."main"."fibercable""#,
            &[]
        )
        .await,
        vec![vec![json!("4")]]
    );
}

#[tokio::test]
async fn foreign_connections_are_refused() {
    let (_dir, path) = sqlite_db().await;
    let fed = federated(&["lite", "pg"], lite_only(&path), 64);
    let err = fed
        .query(
            r#"SELECT * FROM "outra"."s"."t""#,
            &[],
            &QueryOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "Federação: a conexão outra não faz parte da organização"
    );
}

/// Two `n`-row tables `a(i)` and `b(i)`, and `big(payload)` of `n` 100-char rows.
async fn big_sqlite_db(n: usize) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.db").to_string_lossy().to_string();
    let lite = sqlite_child(&path);
    for t in ["a", "b"] {
        exec(lite.as_ref(), &format!("CREATE TABLE {t} (i INTEGER)")).await;
        exec(
            lite.as_ref(),
            &format!(
                "INSERT INTO {t} (i) WITH RECURSIVE n(i) AS \
                 (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n}) SELECT i FROM n"
            ),
        )
        .await;
    }
    exec(lite.as_ref(), "CREATE TABLE big (payload TEXT)").await;
    exec(
        lite.as_ref(),
        &format!(
            "INSERT INTO big (payload) WITH RECURSIVE n(i) AS \
             (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n}) \
             SELECT printf('%0100d', i) FROM n"
        ),
    )
    .await;
    lite.release().await.unwrap();
    (dir, path)
}

const MEMORY_MESSAGE: &str =
    "Federação: a consulta passou do limite de memória de 1 MB (CUBEJS_FEDERATION_MEMORY_MB)";

#[tokio::test]
async fn memory_limit_is_a_clear_error() {
    let (_dir, path) = big_sqlite_db(50_000).await;
    let fed = federated(&["lite"], lite_only(&path), 1);
    let err = tokio::time::timeout(
        Duration::from_secs(120),
        fed.query(
            r#"SELECT a.i, b.i FROM "lite"."main"."a" a CROSS JOIN "lite"."main"."b" b
               ORDER BY a.i + b.i"#,
            &[],
            &QueryOptions::default(),
        ),
    )
    .await
    .expect("the limit stops the query")
    .unwrap_err();
    assert_eq!(err.to_string(), MEMORY_MESSAGE);

    // A failed query leaves nothing behind: a small one still runs.
    assert_eq!(
        rows(&fed, r#"SELECT count(*) FROM "lite"."main"."a""#, &[]).await,
        vec![vec![json!("50000")]]
    );
}

/// The source rows count against the pool too: a table bigger than the
/// limit fails even when nothing above the scan needs memory.
#[tokio::test]
async fn a_source_table_over_the_limit_is_a_clear_error() {
    let (_dir, path) = big_sqlite_db(50_000).await;
    let fed = federated(&["lite"], lite_only(&path), 1);
    let err = fed
        .query(
            r#"SELECT count(t.payload) FROM "lite"."main"."big" t"#,
            &[],
            &QueryOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), MEMORY_MESSAGE);

    let fed = federated(&["lite"], lite_only(&path), 64);
    assert_eq!(
        rows(
            &fed,
            r#"SELECT count(t.payload) FROM "lite"."main"."big" t"#,
            &[]
        )
        .await,
        vec![vec![json!("50000")]]
    );
}

/// The parameter shapes the planner emits: `$n::numeric`, an uncast `$n`
/// against a text column, and `$n::boolean`; all bound as text.
#[tokio::test]
async fn planner_parameter_shapes_bind() {
    let (_dir, path) = sqlite_db().await;
    let fed = federated(&["lite"], lite_only(&path), 64);
    let ids = |v: &[&str]| v.iter().map(|id| vec![json!(id)]).collect::<Vec<_>>();
    let cases: [(&str, Value, Vec<Vec<Value>>); 5] = [
        (
            r#"SELECT "c".id FROM "lite"."main"."fibercable" AS "c" WHERE ("c".fiber_count > $1::numeric) ORDER BY 1"#,
            json!("20"),
            ids(&["c2", "c3"]),
        ),
        (
            r#"SELECT "c".id FROM "lite"."main"."fibercable" AS "c" WHERE ("c".manufacturer = $1) ORDER BY 1"#,
            json!("Furukawa"),
            ids(&["c1", "c2"]),
        ),
        (
            r#"SELECT "c".id FROM "lite"."main"."fibercable" AS "c" WHERE ("c".fiber_count > $1) ORDER BY 1"#,
            json!("20"),
            ids(&["c2", "c3"]),
        ),
        (
            r#"SELECT "c".id FROM "lite"."main"."fibercable" AS "c" WHERE (("c".fiber_count > 20) = $1::boolean) ORDER BY 1"#,
            json!("true"),
            ids(&["c2", "c3"]),
        ),
        (
            r#"SELECT "c".id FROM "lite"."main"."fibercable" AS "c" WHERE (("c".fiber_count > 20) = $1::boolean) ORDER BY 1"#,
            json!("false"),
            ids(&["c1", "c4"]),
        ),
    ];
    for (sql, param, want) in cases {
        assert_eq!(
            rows(&fed, sql, &[param.clone()]).await,
            want,
            "{sql} {param}"
        );
    }
}

/// A child without `db_type` would get the wrong pushdown (SQLite dates
/// compared as text): it is refused, and not cached.
#[tokio::test]
async fn a_child_without_db_type_is_refused() {
    let (_dir, path) = sqlite_db().await;
    let mut children: HashMap<&'static str, Arc<dyn Fn() -> Arc<dyn Driver> + Send + Sync>> =
        HashMap::new();
    children.insert(
        "lite",
        Arc::new(move || {
            let mut config = DriverConfig::default();
            config.data_source.database = Some(path.clone());
            DriverFactory::create("sqlite", config).unwrap()
        }),
    );
    let (children, built) = factory(children);
    let fed = federated(&["lite"], children, 64);
    let message = "Federação: a conexão lite não informa o tipo do banco (CUBEJS_DB_TYPE)";
    for _ in 0..2 {
        let err = fed
            .query(
                r#"SELECT count(*) FROM "lite"."main"."fibercable""#,
                &[],
                &QueryOptions::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::Config(_)), "{err:?}");
        assert_eq!(err.to_string(), message);
    }
    assert_eq!(built.load(Ordering::SeqCst), 2, "not cached");
    assert_eq!(
        fed.test_connection().await.unwrap_err().to_string(),
        message
    );
}

/// A driver recording the SQL it receives, around a real one.
struct Recording {
    inner: Arc<dyn Driver>,
    sql: Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl Driver for Recording {
    fn config(&self) -> &DriverConfig {
        self.inner.config()
    }

    async fn test_connection(&self) -> cubedriver::Result<()> {
        self.inner.test_connection().await
    }

    async fn query(
        &self,
        sql: &str,
        params: &[Value],
        options: &QueryOptions,
    ) -> cubedriver::Result<cubedriver::types::QueryResult> {
        self.sql.lock().unwrap().push(sql.to_string());
        self.inner.query(sql, params, options).await
    }

    fn quote_identifier(&self, identifier: &str) -> String {
        self.inner.quote_identifier(identifier)
    }

    fn to_generic_type(
        &self,
        db_type: &str,
        precision: Option<i64>,
        scale: Option<i64>,
    ) -> cubedriver::types::GenericType {
        self.inner.to_generic_type(db_type, precision, scale)
    }

    fn wrap_query_with_limit(&self, query: &str, limit: u64) -> String {
        self.inner.wrap_query_with_limit(query, limit)
    }

    async fn table_column_types(&self, table: &str) -> cubedriver::Result<cubedriver::types::TableStructure> {
        self.inner.table_column_types(table).await
    }

    async fn tables_schema(&self) -> cubedriver::Result<cubedriver::types::DatabaseStructure> {
        self.inner.tables_schema().await
    }

    async fn release(&self) -> cubedriver::Result<()> {
        self.inner.release().await
    }
}

/// A date range on a real Postgres `timestamp` column, as the planner binds
/// it (`$n::timestamptz` text parameters in UTC): the right rows, and the
/// bounds reach Postgres in the WHERE.
#[tokio::test]
async fn a_timestamp_range_is_pushed_to_postgres() {
    let url = require_pg!();
    let schema = PgSchema::create(&url, "tsrange").await;
    let pg = pg_child(&url);
    exec(
        pg.as_ref(),
        &format!(
            "CREATE TABLE {}.events (id TEXT, d TIMESTAMP)",
            schema.name
        ),
    )
    .await;
    exec(
        pg.as_ref(),
        &format!(
            "INSERT INTO {}.events VALUES ('e1', '2024-01-31 23:59:59.999'), \
             ('e2', '2024-02-01 00:00:00'), ('e3', '2024-02-15 12:00:00'), \
             ('e4', '2024-03-01 00:00:00')",
            schema.name
        ),
    )
    .await;
    pg.release().await.unwrap();

    let sql = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = sql.clone();
    let child_url = url.clone();
    let mut children: HashMap<&'static str, Arc<dyn Fn() -> Arc<dyn Driver> + Send + Sync>> =
        HashMap::new();
    children.insert(
        "pg",
        Arc::new(move || {
            Arc::new(Recording {
                inner: pg_child(&child_url),
                sql: recorded.clone(),
            }) as Arc<dyn Driver>
        }),
    );
    let fed = federated(&["pg"], factory(children).0, 64);
    let query = format!(
        r#"SELECT "t".id FROM "pg"."{}"."events" AS "t"
           WHERE ("t"."d" >= $1::timestamptz AND "t"."d" < $2::timestamptz) ORDER BY 1"#,
        schema.name
    );
    assert_eq!(
        rows(
            &fed,
            &query,
            &[json!("2024-02-01T00:00:00.000"), json!("2024-03-01T00:00:00.000")]
        )
        .await,
        vec![vec![json!("e2")], vec![json!("e3")]]
    );
    let sent: Vec<String> = sql
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.contains("events"))
        .cloned()
        .collect();
    assert_eq!(
        sent,
        vec![format!(
            r#"SELECT * FROM (SELECT "id" FROM "{}"."events" WHERE ("d" >= '2024-02-01 00:00:00.000000' AND "d" < '2024-03-01 00:00:00.000000')) AS t LIMIT {}"#,
            schema.name,
            DEFAULT_MAX_ROWS + 1
        )],
        "the bounds reach Postgres"
    );
    fed.release().await.unwrap();
}

/// `CUBEJS_FEDERATION_MAX_ROWS`: a source table that reads more rows than
/// the limit fails the query with a clear message; under it, it runs.
#[tokio::test]
async fn a_table_over_max_rows_is_a_clear_error() {
    let (_dir, path) = sqlite_db().await;
    let mut config = DriverConfig::default();
    config.data_source.db_type = Some("federated".to_string());
    let fed = FederatedDriver::new(config, vec!["lite".to_string()], lite_only(&path), 64, 3);
    let err = fed
        .query(
            r#"SELECT count(*) FROM "lite"."main"."fibercable""#,
            &[],
            &QueryOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "Federação: a tabela main.fibercable da conexão lite passou de 3 linhas (CUBEJS_FEDERATION_MAX_ROWS)"
    );
    // The filter reaches SQLite: 2 rows read.
    assert_eq!(
        rows(
            &fed,
            r#"SELECT count(*) FROM "lite"."main"."fibercable" c WHERE c.fiber_count > 20"#,
            &[]
        )
        .await,
        vec![vec![json!("2")]]
    );
    // A pushed limit under the maximum reads only that.
    assert_eq!(
        rows(&fed, r#"SELECT id FROM "lite"."main"."fibercable" LIMIT 2"#, &[]).await.len(),
        2
    );
}
