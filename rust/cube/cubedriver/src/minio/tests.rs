use std::collections::HashMap;

use super::layout::{classify, extensions_seen, Dataset, Format};
use super::*;
use crate::aws_test_server::{MockResponse, MockServer};

fn keys(list: &[&str]) -> Vec<String> {
    list.iter().map(|k| k.to_string()).collect()
}

static SCRATCH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Every config gets a catalog directory of its own, so no test writes into
/// the crate's; [`finish`] removes it.
fn config(pairs: &[(&str, &str)]) -> Result<MinioConfig> {
    let dir = std::env::temp_dir().join(format!(
        "cube-minio-driver-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let mut env: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    env.insert("CUBEJS_MINIO_CATALOG_DIR".into(), dir.display().to_string());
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
fn raw_folder_with_a_stray_json_is_a_catalog() {
    let list = keys(&[
        "v1/2024_07_17/D0001.dat",
        "v1/2024_07_17/D0002.dat",
        "v1/2024_07_17/D0003.dat",
        "v1/2024_07_17/D0004.dat",
        "v1/2024_07_17/D0005.dat",
        "v1/meta.json",
    ]);
    assert_eq!(classify(&list), None);
}

#[test]
fn tabular_majority_stays_a_table() {
    assert_eq!(
        classify(&keys(&["a.csv", "b.csv", "c.csv", "notes.pdf"])),
        Some((Format::Csv { ext: "csv" }, false))
    );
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

    assert_eq!(endpoint_of("minio", Some(9100), true, 9000), "https://minio:9100");
    assert_eq!(endpoint_of("http://minio:9000", Some(9100), false, 9000), "http://minio:9000");
    assert_eq!(endpoint_of("https://minio", None, false, 9000), "https://minio:9000");

    assert!(config(&[("CUBEJS_DB_TYPE", "minio")]).is_err());
    assert!(config(&[("CUBEJS_DB_TYPE", "minio"), ("CUBEJS_DB_MINIO_ENDPOINT", "minio:9000")]).is_err());
}

fn config_as(pairs: &[(&str, &str)], flavor: StoreFlavor) -> Result<MinioConfig> {
    let env: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let driver = DriverConfig::from_env_source(&env, None, false)?;
    MinioConfig::from_env_source_as(driver, &env, flavor)
}

#[test]
fn s3_and_ozone_have_their_own_defaults() {
    // Amazon S3 without a host: the region's endpoint, over TLS.
    let c = config_as(&[("CUBEJS_DB_TYPE", "s3"), ("CUBEJS_DB_MINIO_REGION", "sa-east-1")], StoreFlavor::S3).unwrap();
    assert_eq!(c.endpoint, "https://s3.sa-east-1.amazonaws.com");
    assert_eq!(c.region, "sa-east-1");
    let c = config_as(&[("CUBEJS_DB_TYPE", "s3")], StoreFlavor::S3).unwrap();
    assert_eq!(c.endpoint, "https://s3.us-east-1.amazonaws.com");
    // A host of its own (an S3-compatible service): TLS on 443 unless told.
    let c = config_as(&[("CUBEJS_DB_TYPE", "s3"), ("CUBEJS_DB_HOST", "storage.example.org")], StoreFlavor::S3).unwrap();
    assert_eq!(c.endpoint, "https://storage.example.org:443");
    // Ozone's S3 gateway listens on 9878.
    let c = config_as(&[("CUBEJS_DB_TYPE", "ozone"), ("CUBEJS_DB_HOST", "ozone-s3g")], StoreFlavor::Ozone).unwrap();
    assert_eq!(c.endpoint, "http://ozone-s3g:9878");
    // Ceph's RADOS Gateway listens on 7480.
    let c = config_as(&[("CUBEJS_DB_TYPE", "ceph"), ("CUBEJS_DB_HOST", "rgw")], StoreFlavor::Ceph).unwrap();
    assert_eq!(c.endpoint, "http://rgw:7480");
    let err = config_as(&[("CUBEJS_DB_TYPE", "ozone")], StoreFlavor::Ozone).unwrap_err().to_string();
    assert!(err.contains("Apache Ozone needs"), "{err}");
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

/// Waits for the catalog builds under `c`'s directory.
async fn settle(c: &MinioConfig) {
    let dir = c.catalog_dir.clone().unwrap();
    for _ in 0..500 {
        if !lock(&BUILDING).iter().any(|p| p.starts_with(&dir)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// [`settle`], then removes the directory.
async fn finish(c: &MinioConfig) {
    settle(c).await;
    let _ = std::fs::remove_dir_all(c.catalog_dir.clone().unwrap());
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
    let body = if target.contains("delimiter=%2F") && !target.contains("prefix=") {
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
        vec![
            ("vendas", "parquet", true),
            ("clientes", "csv", false),
            ("docs", "catalog", false)
        ]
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

/// What lists the bucket for its tables: the folders and one sample each,
/// not the catalogs' recursive listings.
fn listings(server: &MockServer) -> usize {
    server
        .requests()
        .iter()
        .filter(|r| {
            r.target.contains("list-type=2")
                && ((r.target.contains("delimiter=%2F") && !r.target.contains("prefix="))
                    || r.target.contains("max-keys="))
        })
        .count()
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
    let c2 = c.clone();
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
    finish(&c2).await;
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
    let found = MinioDriver::new(c.clone()).unwrap().cached_datasets().await.unwrap();
    assert_eq!(found.len(), 3);
    finish(&c).await;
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
    let driver = MinioDriver::new(c.clone()).unwrap();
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
    finish(&c).await;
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
    assert_eq!(MinioDriver::new(c.clone()).unwrap().cached_datasets().await.unwrap().len(), 3);
    assert_eq!(listings(&server), read);
    finish(&c).await;
}

/// A bucket `lake` with a table (`vendas`) and a folder of raw files
/// (`das/a.sgy`, served with `Range`, after `delay`). `das/` is listed
/// with its ETag, which `etag` changes.
fn das_answer(
    r: &crate::aws_test_server::MockRequest,
    sgy: &[u8],
    etag: &str,
    delay: Duration,
) -> MockResponse {
    let ns = "http://s3.amazonaws.com/doc/2006-03-01/";
    let (path, query) = r.target.split_once('?').unwrap_or((&r.target, ""));
    if path == "/" {
        return s3_answer(&r.target);
    }
    if r.method == "GET" && path == "/lake/das/a.sgy" {
        std::thread::sleep(delay);
        let range = r.header("range").unwrap().strip_prefix("bytes=").unwrap();
        let (a, b) = range.split_once('-').unwrap();
        let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
        return MockResponse {
            status: 206,
            headers: vec![("content-type".into(), "application/octet-stream".into())],
            body: sgy[a..(b + 1).min(sgy.len())].to_vec(),
        };
    }
    if query.contains("delimiter=%2F") && !query.contains("prefix=") {
        return xml(&format!(
            "<ListBucketResult xmlns=\"{ns}\"><Name>lake</Name><IsTruncated>false</IsTruncated>\
             <CommonPrefixes><Prefix>vendas/</Prefix></CommonPrefixes>\
             <CommonPrefixes><Prefix>das/</Prefix></CommonPrefixes></ListBucketResult>"
        ));
    }
    let contents = if query.contains("prefix=das%2F") {
        format!(
            "<Contents><Key>das/a.sgy</Key><Size>{}</Size><ETag>{etag}</ETag></Contents>",
            sgy.len()
        )
    } else {
        "<Contents><Key>vendas/ano=2026/part-0.parquet</Key><Size>1</Size></Contents>".to_string()
    };
    xml(&format!(
        "<ListBucketResult xmlns=\"{ns}\"><Name>lake</Name><IsTruncated>false</IsTruncated>{contents}</ListBucketResult>"
    ))
}

fn das_config(server: &MockServer) -> MinioConfig {
    config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", &server.endpoint),
        ("CUBEJS_DB_USER", "ak"),
        ("CUBEJS_DB_PASS", "sk"),
    ])
    .unwrap()
}

/// Listings of `das/` itself, one per catalog build.
fn das_builds(server: &MockServer) -> usize {
    server
        .requests()
        .iter()
        .filter(|r| r.target.contains("list-type=2") && r.target.contains("prefix=das%2F"))
        .filter(|r| !r.target.contains("max-keys="))
        .count()
}

/// Waits (up to 5 s) for the catalog of `das` to exist.
async fn wait_for_parquet(driver: &MinioDriver) -> std::path::PathBuf {
    let parquet = catalog::build::paths(
        &driver.catalog_dir(),
        &driver.listing_key(),
        "lake",
        "das",
    )
    .parquet;
    for _ in 0..250 {
        if parquet.exists() {
            return parquet;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the catalog was not built");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_of_raw_files_is_a_catalog_table() {
    let sgy = catalog::tests::segy(true, 500, 100, 5, 3, false);
    let server = MockServer::start(move |r| das_answer(r, &sgy, "e1", Duration::ZERO)).await;
    let c = das_config(&server);
    let driver = MinioDriver::new(c.clone()).unwrap();
    let found: Vec<(String, &str)> = driver
        .cached_datasets()
        .await
        .unwrap()
        .iter()
        .map(|d| (d.folder.clone(), d.format.name()))
        .collect();
    assert_eq!(
        found,
        vec![("vendas".to_string(), "parquet"), ("das".to_string(), "catalog")]
    );
    wait_for_parquet(&driver).await;
    // The Parquet is renamed into place last, before the build lets go.
    let schema = driver.tables_schema().await.unwrap();
    assert_eq!(schema["lake"]["das"].len(), 17);
    let rows = driver
        .query("SELECT format, channel_count FROM lake.das", &[], &QueryOptions::default())
        .await
        .unwrap()
        .rows;
    assert_eq!(rows, vec![vec![serde_json::json!("segy"), serde_json::json!("3")]]);
    finish(&c).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_parquet_no_view() {
    let sgy = catalog::tests::segy(true, 500, 100, 5, 3, false);
    let server =
        MockServer::start(move |r| das_answer(r, &sgy, "e1", Duration::from_millis(500))).await;
    let c = das_config(&server);
    let driver = MinioDriver::new(c.clone()).unwrap();
    // The build waits on the delayed Range GET: the schema comes without it.
    let schema = driver.tables_schema().await.unwrap();
    assert!(!schema.get("lake").is_some_and(|t| t.contains_key("das")), "{schema:?}");
    wait_for_parquet(&driver).await;
    finish(&c).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_marks_the_catalog_due() {
    let sgy = catalog::tests::segy(true, 500, 100, 5, 3, false);
    let server = MockServer::start(move |r| das_answer(r, &sgy, "e1", Duration::ZERO)).await;
    let c = das_config(&server);
    let driver = MinioDriver::new(c.clone()).unwrap();
    driver.cached_datasets().await.unwrap();
    wait_for_parquet(&driver).await;
    settle(&c).await;
    assert_eq!(das_builds(&server), 1);

    // An older listing alone does not rebuild a Parquet younger than the TTL.
    driver.age_listing();
    driver.cached_datasets().await.unwrap();
    for _ in 0..100 {
        if lock(&READING).get(&driver.listing_key()).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    settle(&c).await;
    assert_eq!(das_builds(&server), 1);

    // A write does, whatever the Parquet's age.
    driver.forget_listing();
    driver.cached_datasets().await.unwrap();
    settle(&c).await;
    assert_eq!(das_builds(&server), 2);
    finish(&c).await;
}

#[tokio::test]
async fn a_hidden_top_level_folder_is_not_a_catalog() {
    let server = MockServer::start(|r| {
        let ns = "http://s3.amazonaws.com/doc/2006-03-01/";
        let (path, query) = r.target.split_once('?').unwrap_or((&r.target, ""));
        if path == "/" {
            return s3_answer(&r.target);
        }
        let body = if query.contains("delimiter=%2F") {
            "<CommonPrefixes><Prefix>_staging/</Prefix></CommonPrefixes>\
             <CommonPrefixes><Prefix>.cache/</Prefix></CommonPrefixes>\
             <CommonPrefixes><Prefix>das/</Prefix></CommonPrefixes>"
                .to_string()
        } else {
            let prefix = ["_staging/", ".cache/", "das/"]
                .into_iter()
                .find(|p| query.contains(&format!("prefix={}", p.replace('/', "%2F"))))
                .unwrap_or("das/");
            format!("<Contents><Key>{prefix}a.sgy</Key><Size>1</Size></Contents>")
        };
        xml(&format!(
            "<ListBucketResult xmlns=\"{ns}\"><Name>lake</Name><IsTruncated>false</IsTruncated>{body}</ListBucketResult>"
        ))
    })
    .await;
    let c = das_config(&server);
    let found: Vec<String> = MinioDriver::new(c.clone())
        .unwrap()
        .datasets()
        .await
        .unwrap()
        .into_iter()
        .map(|d| d.folder)
        .collect();
    assert_eq!(found, vec!["das".to_string()]);
    finish(&c).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_panicking_build_lets_go_of_its_claim() {
    let path = std::env::temp_dir().join(format!("cube-claim-test-{}", std::process::id()));
    let claim = claim_build(&path).unwrap();
    assert!(claim_build(&path).is_none(), "claimed once");
    let task = tokio::spawn(async move {
        let _claim = claim;
        panic!("a build that panics");
    });
    assert!(task.await.is_err());
    assert!(!lock(&BUILDING).contains(&path));
    assert!(claim_build(&path).is_some());
}

#[test]
fn the_s3_client_has_timeouts() {
    let driver = MinioDriver::new(MinioConfig {
        endpoint: "http://127.0.0.1:9".into(),
        region: "us-east-1".into(),
        ..Default::default()
    })
    .unwrap();
    let t = driver.s3.config().timeout_config().unwrap();
    assert_eq!(t.operation_timeout(), Some(Duration::from_secs(60)));
    assert_eq!(t.operation_attempt_timeout(), Some(Duration::from_secs(30)));
    // Listing calls wait for slow ListObjectsV2 pages.
    let t = driver.s3_list.config().timeout_config().unwrap();
    assert_eq!(t.operation_timeout(), Some(Duration::from_secs(600)));
    assert_eq!(t.operation_attempt_timeout(), Some(Duration::from_secs(300)));
    assert!(LISTING_TIMEOUT > Duration::from_secs(600));
}

#[tokio::test]
async fn a_slow_list_answer_succeeds_within_the_list_timeout() {
    let server = MockServer::start(|r| {
        std::thread::sleep(Duration::from_secs(2));
        s3_answer(&r.target)
    })
    .await;
    let c = config(&[
        ("CUBEJS_DB_TYPE", "minio"),
        ("CUBEJS_DB_MINIO_ENDPOINT", &server.endpoint),
        ("CUBEJS_DB_USER", "ak"),
        ("CUBEJS_DB_PASS", "sk"),
    ])
    .unwrap();
    let ok = MinioDriver::with_list_timeouts(c.clone(), Duration::from_secs(20), Duration::from_secs(10)).unwrap();
    assert_eq!(ok.folders("lake").await.unwrap(), vec!["vendas", "clientes", "docs"]);
    let short = MinioDriver::with_list_timeouts(c, Duration::from_secs(1), Duration::from_secs(1)).unwrap();
    assert!(short.folders("lake").await.is_err());
}

#[tokio::test]
async fn a_stalled_call_times_out_as_a_connection_error() {
    let e = catalog::build::timed(Duration::from_millis(20), "listing", async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        Ok::<_, DriverError>(())
    })
    .await
    .unwrap_err();
    assert!(matches!(e, DriverError::Connection { .. }), "{e:?}");
    assert!(catalog::retryable(&e));
}
