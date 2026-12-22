//! The MinIO driver against a real S3 API: writes Parquet (partitioned),
//! CSV and JSON folders through DuckDB, reads them back as tables, and
//! creates an empty table as Create in database does.
//!
//! Gated on `MINIO_LIVE_ENDPOINT` (`http://127.0.0.1:9000`), with
//! `MINIO_LIVE_ACCESS_KEY` / `MINIO_LIVE_SECRET_KEY`.
#![cfg(feature = "minio")]

use std::collections::HashMap;

use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use cubedriver::{Driver, DriverConfig, MinioConfig, MinioDriver};
use cubedriver::types::QueryOptions;
use serde_json::Value;

fn live() -> Option<(String, String, String)> {
    let endpoint = std::env::var("MINIO_LIVE_ENDPOINT").ok()?;
    let key = std::env::var("MINIO_LIVE_ACCESS_KEY").unwrap_or_else(|_| "minioadmin".into());
    let secret = std::env::var("MINIO_LIVE_SECRET_KEY").unwrap_or_else(|_| "minioadmin".into());
    Some((endpoint, key, secret))
}

async fn run(driver: &MinioDriver, sql: &str) -> Vec<Vec<Value>> {
    driver
        .query(sql, &[], &QueryOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .rows
}

#[tokio::test]
async fn folders_are_tables_that_read_and_write() {
    let _ = env_logger::builder().is_test(true).try_init();
    let Some((endpoint, key, secret)) = live() else {
        eprintln!("skipping: MINIO_LIVE_ENDPOINT is not set");
        return;
    };
    let bucket = format!("cube-live-{}", std::process::id());
    let s3 = aws_sdk_s3::Client::from_conf(
        aws_sdk_s3::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .credentials_provider(Credentials::new(&key, &secret, None, None, "test"))
            .endpoint_url(&endpoint)
            .force_path_style(true)
            .build(),
    );
    s3.create_bucket().bucket(&bucket).send().await.unwrap();

    let env: HashMap<String, String> = [
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", endpoint.as_str()),
        ("CUBEJS_DB_USER", key.as_str()),
        ("CUBEJS_DB_PASS", secret.as_str()),
        ("CUBEJS_DB_NAME", bucket.as_str()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver = MinioDriver::new(MinioConfig::from_env_source(config, &env).unwrap()).unwrap();
    driver.test_connection().await.unwrap();

    let b = &bucket;
    run(&driver, &format!(
        "COPY (SELECT i AS id, 'p' || i AS nome, 2025 + i % 2 AS ano FROM range(1, 11) t(i)) \
         TO 's3://{b}/vendas' (FORMAT parquet, PARTITION_BY (ano))"
    ))
    .await;
    run(&driver, &format!(
        "COPY (SELECT 1 AS id, 'Ana' AS cliente UNION ALL SELECT 2, 'Rui') \
         TO 's3://{b}/clientes/clientes.csv' (HEADER)"
    ))
    .await;
    run(&driver, &format!(
        "COPY (SELECT 7 AS id, 'login' AS evento) TO 's3://{b}/eventos/e.ndjson' (FORMAT json)"
    ))
    .await;
    // What Create in database runs for a new table.
    run(&driver, &format!(
        "COPY (SELECT CAST(NULL AS INTEGER) AS \"id\", CAST(NULL AS VARCHAR) AS \"Nome Completo\" LIMIT 0) \
         TO 's3://{b}/novos/novos.parquet' (FORMAT parquet)"
    ))
    .await;

    let structure = driver.tables_schema().await.unwrap();
    let tables = structure.get(b.as_str()).expect("the bucket is a schema");
    let names: Vec<&str> = tables.keys().map(String::as_str).collect();
    assert_eq!(names, vec!["clientes", "eventos", "novos", "vendas"]);
    // In name order, as every connector's structure is.
    let cols = |t: &str| -> Vec<(String, String)> {
        let mut c: Vec<_> = tables[t].iter().map(|c| (c.name.clone(), c.type_.clone())).collect();
        c.sort();
        c
    };
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    };
    assert_eq!(cols("vendas"), pairs(&[("ano", "BIGINT"), ("id", "BIGINT"), ("nome", "VARCHAR")]));
    assert_eq!(cols("clientes"), pairs(&[("cliente", "VARCHAR"), ("id", "BIGINT")]));
    assert_eq!(cols("eventos"), pairs(&[("evento", "VARCHAR"), ("id", "BIGINT")]));
    assert_eq!(cols("novos"), pairs(&[("Nome Completo", "VARCHAR"), ("id", "INTEGER")]));

    let rows = run(&driver, &format!(
        "SELECT count(*), sum(id) FROM \"{b}\".\"vendas\" WHERE ano = 2026"
    ))
    .await;
    assert_eq!(rows, vec![vec![Value::from("5"), Value::from("25")]]);
    let rows = run(&driver, &format!("SELECT cliente FROM \"{b}\".\"clientes\" ORDER BY id")).await;
    assert_eq!(rows, vec![vec![Value::from("Ana")], vec![Value::from("Rui")]]);
    let rows = run(&driver, &format!("SELECT count(*) FROM \"{b}\".\"novos\"")).await;
    assert_eq!(rows, vec![vec![Value::from("0")]]);
}
