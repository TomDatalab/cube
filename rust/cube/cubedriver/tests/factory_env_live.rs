//! Builds the MySQL and Oracle drivers the way the connection form does
//! (`CUBEJS_DB_*` through `DriverFactory::create_with_env`) and checks them
//! against real databases.
//!
//! Skipped unless both `CUBEJS_TEST_MYSQL_URL` and `CUBEJS_TEST_ORACLE_URL`
//! are set, e.g. `mysql://root:test@127.0.0.1:13306/test` and
//! `oracle://cube:cube_pw@127.0.0.1:16901/FREEPDB1`.

use std::collections::HashMap;
use std::sync::Arc;

use cubedriver::{Driver, DriverConfig, DriverFactory, QueryOptions};
use serde_json::{json, Value};

fn url_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

/// `scheme://user:pass@host:port/name` into the `CUBEJS_DB_*` variables.
fn env_from_url(db_type: &str, url: &str) -> HashMap<String, String> {
    let rest = url.split_once("://").expect("scheme").1;
    let (auth, rest) = rest.split_once('@').expect("credentials");
    let (user, pass) = auth.split_once(':').expect("user:pass");
    let (hostport, name) = rest.split_once('/').expect("database");
    let (host, port) = hostport.split_once(':').expect("host:port");
    [
        ("CUBEJS_DB_TYPE", db_type),
        ("CUBEJS_DB_HOST", host),
        ("CUBEJS_DB_PORT", port),
        ("CUBEJS_DB_NAME", name),
        ("CUBEJS_DB_USER", user),
        ("CUBEJS_DB_PASS", pass),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn build(db_type: &str, url: &str) -> Arc<dyn Driver> {
    let env = env_from_url(db_type, url);
    let config = DriverConfig::from_env_source(&env, None, false).unwrap();
    DriverFactory::create_with_env(db_type, config, &env).unwrap()
}

async fn run(driver: &Arc<dyn Driver>, sql: &str) -> cubedriver::QueryResult {
    driver
        .query(sql, &[], &QueryOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

struct Case {
    db_type: &'static str,
    url: String,
    create: &'static str,
    insert: &'static str,
}

#[tokio::test]
async fn drivers_built_from_env_round_trip_real_tables() {
    let (Some(mysql), Some(oracle)) = (
        url_var("CUBEJS_TEST_MYSQL_URL"),
        url_var("CUBEJS_TEST_ORACLE_URL"),
    ) else {
        eprintln!("CUBEJS_TEST_MYSQL_URL / CUBEJS_TEST_ORACLE_URL not both set, skipping");
        return;
    };
    let cases = [
        Case {
            db_type: "mysql",
            url: mysql,
            create: "CREATE TABLE factory_env_live (i INT, d DECIMAL(10,2), v VARCHAR(20), \
                     dt DATE, ts TIMESTAMP NULL, n INT NULL)",
            insert: "INSERT INTO factory_env_live VALUES \
                     (7, 12.50, 'hello', '2024-03-05', '2024-03-05 10:20:30', NULL)",
        },
        Case {
            db_type: "oracle",
            url: oracle,
            create: "CREATE TABLE factory_env_live (i INT, d DECIMAL(10,2), v VARCHAR2(20), \
                     dt DATE, ts TIMESTAMP, n INT)",
            insert: "INSERT INTO factory_env_live VALUES \
                     (7, 12.50, 'hello', DATE '2024-03-05', \
                     TIMESTAMP '2024-03-05 10:20:30', NULL)",
        },
    ];

    for case in cases {
        let driver = build(case.db_type, &case.url);
        driver
            .test_connection()
            .await
            .unwrap_or_else(|e| panic!("{} test_connection: {e}", case.db_type));

        let _ = driver
            .query("DROP TABLE factory_env_live", &[], &QueryOptions::default())
            .await;
        run(&driver, case.create).await;
        run(&driver, case.insert).await;

        let result = run(&driver, "SELECT i, d, v, dt, ts, n FROM factory_env_live").await;
        let t = case.db_type;
        assert_eq!(result.rows.len(), 1, "{t}: one row");
        let get = |c: &str| {
            let idx = result
                .columns
                .iter()
                .position(|col| col.name.eq_ignore_ascii_case(c))
                .unwrap_or_else(|| panic!("{t}: column {c} in {:?}", result.columns));
            result.rows[0][idx].clone()
        };
        let num = |v: Value| match v {
            Value::String(s) => s.parse::<f64>().unwrap(),
            other => other
                .as_f64()
                .unwrap_or_else(|| panic!("{t}: not a number {other}")),
        };
        assert_eq!(num(get("i")), 7.0, "{t}: int");
        assert_eq!(num(get("d")), 12.5, "{t}: decimal");
        assert_eq!(get("v"), json!("hello"), "{t}: varchar");
        let dt = get("dt").as_str().unwrap().to_string();
        assert!(dt.starts_with("2024-03-05"), "{t}: date {dt}");
        let ts = get("ts").as_str().unwrap().to_string();
        // MySQL keeps the server's own rendering (`dateStrings: true`, as in Node).
        assert!(
            ts.starts_with("2024-03-05T10:20:30") || ts.starts_with("2024-03-05 10:20:30"),
            "{t}: timestamp {ts}"
        );
        assert_eq!(get("n"), Value::Null, "{t}: NULL");

        let schema = driver.tables_schema().await.unwrap();
        let columns = schema
            .values()
            .flat_map(|tables| tables.iter())
            .find(|(name, _)| name.eq_ignore_ascii_case("factory_env_live"))
            .unwrap_or_else(|| panic!("{t}: table missing from tables_schema"))
            .1;
        let mut names: Vec<String> = columns.iter().map(|c| c.name.to_lowercase()).collect();
        names.sort();
        assert_eq!(names, ["d", "dt", "i", "n", "ts", "v"], "{t}: columns");

        run(&driver, "DROP TABLE factory_env_live").await;
    }
}
