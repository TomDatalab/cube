use std::collections::HashMap;

use super::layout::{classify, extensions_seen, Dataset, Format};
use super::*;
use crate::aws_test_server::{MockResponse, MockServer};

fn keys(list: &[&str]) -> Vec<String> {
    list.iter().map(|k| k.to_string()).collect()
}

fn config(pairs: &[(&str, &str)]) -> Result<MinioConfig> {
    let env: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let driver = DriverConfig::from_env_source(&env, None, false)?;
    MinioConfig::from_env_source(driver, &env)
}

#[test]
fn a_folder_reads_as_the_format_most_of_its_files_have() {
    assert_eq!(
        classify(&keys(&["a.parquet", "b.parquet", "notes.csv"])),
        Some((Format::Parquet { ext: "parquet" }, false))
    );
    assert_eq!(
        classify(&keys(&["2026/11/a.csv.gz", "2026/12/b.csv.gz"])),
        Some((Format::Csv { ext: "csv.gz" }, false))
    );
    assert_eq!(
        classify(&keys(&["x.ndjson", "README.md"])),
        Some((Format::Json { ext: "ndjson" }, false))
    );
    assert_eq!(classify(&keys(&["README.md", "empty/"])), None);
    assert_eq!(classify(&[]), None);
}

#[test]
fn hadoop_markers_and_hidden_files_are_not_data() {
    let spark = keys(&[
        "_SUCCESS",
        "._SUCCESS.crc",
        ".part-0.snappy.parquet.crc",
        "_temporary/0/part-9.csv",
        "part-0.snappy.parquet",
    ]);
    assert_eq!(classify(&spark), Some((Format::Parquet { ext: "parquet" }, false)));
    assert_eq!(classify(&keys(&["_SUCCESS"])), None);
}

#[test]
fn partition_folders_are_hive_partitioning() {
    assert_eq!(
        classify(&keys(&["ano=2026/mes=11/part-0.parquet", "ano=2026/mes=12/part-0.parquet"])),
        Some((Format::Parquet { ext: "parquet" }, true))
    );
}

#[test]
fn lakehouse_tables_are_known_by_their_logs() {
    assert_eq!(
        classify(&keys(&["_delta_log/00000000000000000000.json", "part-0.parquet"])),
        Some((Format::Delta, false))
    );
    assert_eq!(
        classify(&keys(&["metadata/v1.metadata.json", "data/00000-0.parquet"])),
        Some((Format::Iceberg, false))
    );
}

#[test]
fn each_format_has_its_reader() {
    let ds = |format, hive| Dataset {
        bucket: "lake".into(),
        folder: "vendas".into(),
        format,
        hive,
    };
    assert_eq!(
        ds(Format::Parquet { ext: "parquet" }, true).reader(),
        "read_parquet('s3://lake/vendas/**/*.parquet', hive_partitioning = true, union_by_name = true)"
    );
    assert_eq!(
        ds(Format::Csv { ext: "csv" }, false).reader(),
        "read_csv('s3://lake/vendas/**/*.csv', hive_partitioning = false, union_by_name = true)"
    );
    assert_eq!(
        ds(Format::Json { ext: "jsonl" }, false).reader(),
        "read_json_auto('s3://lake/vendas/**/*.jsonl', hive_partitioning = false, union_by_name = true)"
    );
    assert_eq!(ds(Format::Delta, false).reader(), "delta_scan('s3://lake/vendas')");
    assert_eq!(
        ds(Format::Iceberg, false).reader(),
        "iceberg_scan('s3://lake/vendas', allow_moved_paths = true)"
    );
    let odd = Dataset {
        bucket: "lake".into(),
        folder: "it's".into(),
        format: Format::Delta,
        hive: false,
    };
    assert_eq!(odd.reader(), "delta_scan('s3://lake/it''s')");
}

#[test]
fn the_endpoint_comes_from_the_url_or_the_host() {
    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", "https://s3.local:9443/"),
        ("CUBEJS_DB_MINIO_ACCESS_KEY", "ak"),
        ("CUBEJS_DB_MINIO_SECRET_KEY", "sk"),
        ("CUBEJS_DB_MINIO_BUCKET", "lake"),
    ])
    .unwrap();
    assert_eq!(c.endpoint, "https://s3.local:9443");
    assert_eq!(c.duck_endpoint(), ("s3.local:9443".to_string(), true));
    assert_eq!(c.access_key.as_deref(), Some("ak"));
    assert_eq!(c.secret_key.as_deref(), Some("sk"));
    assert_eq!(c.bucket.as_deref(), Some("lake"));
    assert_eq!(c.region, "us-east-1");

    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_HOST", "10.0.0.5"),
        ("CUBEJS_DB_USER", "minioadmin"),
        ("CUBEJS_DB_PASS", "secret"),
        ("CUBEJS_DB_NAME", "/raw/"),
    ])
    .unwrap();
    assert_eq!(c.endpoint, "http://10.0.0.5:9000");
    assert_eq!(c.duck_endpoint(), ("10.0.0.5:9000".to_string(), false));
    assert_eq!(c.access_key.as_deref(), Some("minioadmin"));
    assert_eq!(c.bucket.as_deref(), Some("raw"));

    assert_eq!(endpoint_of("minio", Some(9100), true), "https://minio:9100");
    assert_eq!(endpoint_of("http://minio:9000", Some(9100), false), "http://minio:9000");
    assert_eq!(endpoint_of("https://minio", None, false), "https://minio:9000");

    assert!(config(&[("CUBEJS_DB_TYPE", "minio")]).is_err());
    assert!(config(&[("CUBEJS_DB_TYPE", "minio"), ("CUBEJS_DB_MINIO_ENDPOINT", "minio:9000")]).is_err());
}

#[test]
fn the_secret_key_is_not_in_debug_output() {
    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_HOST", "minio"),
        ("CUBEJS_DB_PASS", "do-not-print"),
    ])
    .unwrap();
    assert!(!format!("{c:?}").contains("do-not-print"));
    let driver = MinioDriver::new(c).unwrap();
    assert!(!format!("{driver:?}").contains("do-not-print"));
}

#[test]
fn copy_statements_write_to_the_bucket() {
    assert!(writes_to_bucket("  copy (SELECT 1) TO 's3://b/t/t.parquet'"));
    assert!(!writes_to_bucket("SELECT 1"));
    assert!(!writes_to_bucket("CO"));
}

fn xml(body: &str) -> MockResponse {
    MockResponse {
        status: 200,
        headers: vec![("content-type".into(), "application/xml".into())],
        body: body.as_bytes().to_vec(),
    }
}

/// A bucket `lake` with three folders: Parquet partitioned by Hive, CSV,
/// and one with only a README.
fn s3_answer(target: &str) -> MockResponse {
    let ns = "http://s3.amazonaws.com/doc/2006-03-01/";
    if target == "/" || target.starts_with("/?") {
        return xml(&format!(
            "<ListAllMyBucketsResult xmlns=\"{ns}\"><Buckets>\
             <Bucket><Name>lake</Name></Bucket></Buckets></ListAllMyBucketsResult>"
        ));
    }
    let contents = |keys: &[&str]| {
        keys.iter()
            .map(|k| format!("<Contents><Key>{k}</Key><Size>1</Size></Contents>"))
            .collect::<String>()
    };
    let body = if target.contains("delimiter=%2F") {
        "<CommonPrefixes><Prefix>vendas/</Prefix></CommonPrefixes>\
         <CommonPrefixes><Prefix>clientes/</Prefix></CommonPrefixes>\
         <CommonPrefixes><Prefix>docs/</Prefix></CommonPrefixes>"
            .to_string()
    } else if target.contains("prefix=vendas%2F") {
        contents(&["vendas/_SUCCESS", "vendas/ano=2026/part-0.parquet"])
    } else if target.contains("prefix=clientes%2F") {
        contents(&["clientes/clientes.csv"])
    } else {
        contents(&["docs/README.md"])
    };
    xml(&format!(
        "<ListBucketResult xmlns=\"{ns}\"><Name>lake</Name><IsTruncated>false</IsTruncated>{body}</ListBucketResult>"
    ))
}

#[tokio::test]
async fn the_folders_with_data_are_the_tables() {
    let server = MockServer::start(|r| s3_answer(&r.target)).await;
    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", &server.endpoint),
        ("CUBEJS_DB_USER", "ak"),
        ("CUBEJS_DB_PASS", "sk"),
    ])
    .unwrap();
    let driver = MinioDriver::new(c).unwrap();
    assert_eq!(driver.buckets().await.unwrap(), vec!["lake"]);
    assert_eq!(
        driver.folders("lake").await.unwrap(),
        vec!["vendas", "clientes", "docs"]
    );
    let datasets = driver.datasets().await.unwrap();
    let found: Vec<(&str, &str, bool)> = datasets
        .iter()
        .map(|d| (d.folder.as_str(), d.format.name(), d.hive))
        .collect();
    assert_eq!(
        found,
        vec![("vendas", "parquet", true), ("clientes", "csv", false)]
    );
    driver.test_connection().await.unwrap();
    let signed = server
        .requests()
        .iter()
        .all(|r| r.header("authorization").is_some_and(|a| a.contains("Credential=ak/")));
    assert!(signed, "every request is signed with the access key");
}

#[tokio::test]
async fn a_missing_bucket_is_a_connection_error() {
    let server = MockServer::start(|_| MockResponse {
        status: 404,
        headers: vec![],
        body: Vec::new(),
    })
    .await;
    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", &server.endpoint),
        ("CUBEJS_DB_MINIO_BUCKET", "nope"),
    ])
    .unwrap();
    let err = MinioDriver::new(c).unwrap().test_connection().await.unwrap_err();
    assert!(matches!(err, DriverError::Connection { .. }), "{err:?}");
    assert!(err.to_string().contains("nope"), "{err}");
}

/// What lists the bucket's objects (not the bucket list itself).
fn listings(server: &MockServer) -> usize {
    server.requests().iter().filter(|r| r.target.contains("list-type=2")).count()
}

#[tokio::test]
async fn the_listing_is_kept_for_the_next_driver() {
    let server = MockServer::start(|r| s3_answer(&r.target)).await;
    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", &server.endpoint),
        ("CUBEJS_DB_USER", "ak"),
        ("CUBEJS_DB_PASS", "sk"),
    ])
    .unwrap();
    let first = MinioDriver::new(c.clone()).unwrap().cached_datasets().await.unwrap();
    let read = listings(&server);
    // The folder list and one sample per folder.
    assert_eq!(read, 4);
    // Each request makes a driver of its own: the next one does not list.
    let second = MinioDriver::new(c.clone()).unwrap();
    assert_eq!(second.cached_datasets().await.unwrap(), first);
    assert_eq!(listings(&server), read);

    // Another key may see other buckets: it lists for itself.
    let mut other = c.clone();
    other.access_key = Some("other".into());
    MinioDriver::new(other).unwrap().cached_datasets().await.unwrap();
    assert_eq!(listings(&server), read * 2);

    // A write to the bucket drops it, for every driver.
    second.forget_listing();
    let third = MinioDriver::new(c).unwrap().cached_datasets().await.unwrap();
    assert_eq!(third, first);
    assert_eq!(listings(&server), read * 3);
}

#[tokio::test]
async fn a_failed_listing_is_not_kept() {
    let fail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let failing = fail.clone();
    let server = MockServer::start(move |r| {
        if failing.load(Ordering::SeqCst) {
            MockResponse { status: 500, headers: vec![], body: Vec::new() }
        } else {
            s3_answer(&r.target)
        }
    })
    .await;
    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", &server.endpoint),
        ("CUBEJS_DB_MINIO_BUCKET", "lake"),
    ])
    .unwrap();
    assert!(MinioDriver::new(c.clone()).unwrap().cached_datasets().await.is_err());
    fail.store(false, Ordering::SeqCst);
    let found = MinioDriver::new(c).unwrap().cached_datasets().await.unwrap();
    assert_eq!(found.len(), 2);
}

#[test]
fn a_folder_without_data_says_what_it_holds() {
    assert_eq!(
        extensions_seen(&keys(&["a/1.H5", "a/2.h5", "b.json", "README", "dir/", ".hidden"])),
        "(no extension) ×2, h5 ×2, json ×1"
    );
    assert_eq!(extensions_seen(&[]), "none");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_listing_answers_while_a_new_one_is_read() {
    let server = MockServer::start(|r| s3_answer(&r.target)).await;
    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", &server.endpoint),
        ("CUBEJS_DB_USER", "stale"),
    ])
    .unwrap();
    let driver = MinioDriver::new(c).unwrap();
    let first = driver.cached_datasets().await.unwrap();
    let read = listings(&server);
    driver.age_listing();
    // At once, with what was kept; the bucket is read behind it.
    assert_eq!(driver.cached_datasets().await.unwrap(), first);
    for _ in 0..100 {
        if listings(&server) == read * 2 && lock(&READING).get(&driver.listing_key()).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(listings(&server), read * 2);
    // Fresh again: no read.
    driver.cached_datasets().await.unwrap();
    assert_eq!(listings(&server), read * 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_is_kept_when_its_caller_gives_up() {
    let server = MockServer::start(|r| {
        std::thread::sleep(Duration::from_millis(150));
        s3_answer(&r.target)
    })
    .await;
    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", &server.endpoint),
        ("CUBEJS_DB_USER", "slow"),
    ])
    .unwrap();
    let driver = MinioDriver::new(c.clone()).unwrap();
    // As the tree does: a timeout shorter than the listing.
    let gave_up = tokio::time::timeout(Duration::from_millis(50), driver.cached_datasets()).await;
    assert!(gave_up.is_err());
    for _ in 0..200 {
        if driver.listing_kept() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(driver.listing_kept(), "the read went on and was kept");
    let read = listings(&server);
    assert_eq!(MinioDriver::new(c).unwrap().cached_datasets().await.unwrap().len(), 2);
    assert_eq!(listings(&server), read);
}
